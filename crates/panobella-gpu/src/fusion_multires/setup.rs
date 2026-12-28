//! Pipelines and buffers of the blender, and the tile size checks.

use super::*;

/// Persistent buffers for the max work tile (capacity). Per-image planes
/// hold `n` padded slices; the dense scratch is single-image (one image's
/// chain runs at a time; passes are ordered, so the scratch is safe to
/// share across the per-image dispatches and across the pyramid stages).
pub(super) struct FusionBufs {
    // Per-image planes (n padded slices each).
    /// Level-0 code-space plates (uploaded).
    pub(super) g0: wgpu::Buffer,
    /// Level-1 Gaussian plates (built by the pinned reduce).
    pub(super) g1: wgpu::Buffer,
    /// Level-2 Gaussian plates (the coarse band's input).
    pub(super) g2: wgpu::Buffer,
    /// Level-0 laplacian bands.
    pub(super) l0: wgpu::Buffer,
    /// Level-1 laplacian bands.
    pub(super) l1: wgpu::Buffer,
    /// RAW (pre-softening) weight upload target.
    pub(super) w_raw: wgpu::Buffer,
    /// Soften x-pass intermediate (whole-buffer dispatches).
    pub(super) w_tmp: wgpu::Buffer,
    /// Softened weights (the alpha kernel's input).
    pub(super) w_soft: wgpu::Buffer,
    /// Per-image validity planes (f32 0/1) for the soften clip.
    pub(super) validity: wgpu::Buffer,
    /// CPU-precomputed fusion scores (uploaded; content unused when
    /// `has_scores == 0`).
    pub(super) scores: wgpu::Buffer,
    pub(super) alpha0: wgpu::Buffer,
    pub(super) mask0: wgpu::Buffer,
    pub(super) alpha1: wgpu::Buffer,
    pub(super) mask1: wgpu::Buffer,
    pub(super) alpha2: wgpu::Buffer,
    pub(super) mask2: wgpu::Buffer,
    // Single-image dense scratch.
    /// Vertical reduce tmp (rgb chains).
    pub(super) red_tmp_rgb: wgpu::Buffer,
    /// Vertical reduce tmp (scalar chains).
    pub(super) red_tmp_sca: wgpu::Buffer,
    /// Vertical expand tmp ((sw x dh) — shared, passes are ordered).
    pub(super) exp_tmp_rgb: wgpu::Buffer,
    /// Level-2 fused coarse band.
    pub(super) m2: wgpu::Buffer,
    /// expand(m2) at level 1.
    pub(super) up_m2: wgpu::Buffer,
    /// Level-1 fused band.
    pub(super) b1: wgpu::Buffer,
    /// expand(b1) at level 0.
    pub(super) up_b1: wgpu::Buffer,
    /// Fused level-0 output (read back).
    pub(super) out: wgpu::Buffer,
    /// Per-pixel coverage (total > 0) at level 0.
    pub(super) coverage: wgpu::Buffer,
}

/// Prepared per-level buffer budgets (same resource-budget-not-shape-
/// contract semantics as blend.rs's `BlendCapacity`): a tile fits when every
/// level of ITS fixed 3-band pyramid fits inside the prepared allocations.
pub(super) struct FusionCapacity {
    pub(super) n: usize,
    /// Tile shape the capacity was prepared from (diagnostics/messages; the
    /// fit decision is the per-level budget check in `blend_tile_prepared`).
    max_w: u32,
    max_h: u32,
    /// Per level: prepared per-image slice bytes (`stride_rgb_bytes(px_l)` /
    /// `stride_scalar_bytes(px_l)`) and dense rgb/scalar bytes.
    slice_rgb: [u64; 3],
    slice_scalar: [u64; 3],
    dense_rgb: [u64; 3],
    dense_scalar: [u64; 3],
}

/// GPU multi-resolution fusion blender: owns the pipelines and persistent
/// buffers for the max work tile of one quality render. One instance per
/// render. The pyramid is FIXED at 3 bands; the capacity is always
/// score-capable (fusion renders carry scores in practice, but
/// `score_tiles: None` is supported — alpha is then the normalized softened
/// weights, exactly like the CPU blender).
pub struct GpuFusionMultiResBlender {
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) bgls: [wgpu::BindGroupLayout; 5],
    pub(super) pipelines: Vec<(Kernel, wgpu::ComputePipeline)>,
    cap: Option<FusionCapacity>,
    pub(super) bufs: Option<FusionBufs>,
    pub(super) arena: Option<wgpu::Buffer>,
    pub(super) arena_slots: u64,
}

impl GpuFusionMultiResBlender {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> anyhow::Result<Self> {
        anyhow::ensure!(
            device.limits().min_uniform_buffer_offset_alignment as u64 <= UNIFORM_SLOT,
            "gpu fusion: min_uniform_buffer_offset_alignment {:?} exceeds slot stride {UNIFORM_SLOT}",
            device.limits().min_uniform_buffer_offset_alignment,
        );
        anyhow::ensure!(
            device.limits().min_storage_buffer_offset_alignment as u64 <= BINDING_ALIGN,
            "gpu fusion: min_storage_buffer_offset_alignment {:?} exceeds slice alignment {BINDING_ALIGN}",
            device.limits().min_storage_buffer_offset_alignment,
        );

        // Two shader modules: the fusion kernels, plus the blend_multiband
        // module for the REUSED feather-soften entry points (see the module
        // doc — not duplicated).
        let fusion_src = shaders::blend_fusion_multires_wgsl();
        let fusion_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blend_fusion_multires_wgsl"),
            source: wgpu::ShaderSource::Wgsl(fusion_src.into()),
        });
        let blend_src = shaders::blend_multiband_wgsl();
        let blend_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blend_multiband_wgsl (fusion soften reuse)"),
            source: wgpu::ShaderSource::Wgsl(blend_src.into()),
        });

        let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let uniform_dyn = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: None,
            },
            count: None,
        };
        let mk_bgl = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        // 0: uniform(dyn) + read + read_write (reduce v/h rgb/scalar, expand
        // v/h, reused soften x/y).
        let bgl0 = mk_bgl(
            "fusion_bgl0",
            &[uniform_dyn, storage(1, true), storage(2, false)],
        );
        // 1: uniform(dyn) + read + read + read_write (expand fused subtract)
        let bgl1 = mk_bgl(
            "fusion_bgl1",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, false),
            ],
        );
        // 2: uniform(dyn) + read x2 + read_write x3 (fusion_alpha)
        let bgl2 = mk_bgl(
            "fusion_bgl2",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, false),
                storage(4, false),
                storage(5, false),
            ],
        );
        // 3: uniform(dyn) + read x3 + read_write (fusion_coarse, fusion_band1)
        let bgl3 = mk_bgl(
            "fusion_bgl3",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, false),
            ],
        );
        // 4: uniform(dyn) + read x4 + read_write (fusion_finish)
        let bgl4 = mk_bgl(
            "fusion_bgl4",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, true),
                storage(5, false),
            ],
        );

        let kernels = [
            Kernel::ReduceVRgb,
            Kernel::ReduceHRgb,
            Kernel::ReduceVScalar,
            Kernel::ReduceHScalar,
            Kernel::ExpandVRgb,
            Kernel::ExpandHRgb,
            Kernel::ExpandSubRgb,
            Kernel::Alpha,
            Kernel::Coarse,
            Kernel::Band1,
            Kernel::Finish,
            Kernel::SoftenX,
            Kernel::SoftenY,
            Kernel::ApplyValidity,
        ];
        let mut built: Vec<(Kernel, wgpu::ComputePipeline)> = Vec::with_capacity(kernels.len());
        for &k in &kernels {
            // The soften pair is built on the blend_multiband module; every
            // fusion kernel on the fusion module.
            let module = match k {
                Kernel::SoftenX | Kernel::SoftenY | Kernel::ApplyValidity => &blend_shader,
                _ => &fusion_shader,
            };
            let bgl: &wgpu::BindGroupLayout = match kernel_bgl(k) {
                0 => &bgl0,
                1 => &bgl1,
                2 => &bgl2,
                3 => &bgl3,
                _ => &bgl4,
            };
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("fusion_pl_layout"),
                bind_group_layouts: &[bgl],
                push_constant_ranges: &[],
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("fusion_pipeline"),
                layout: Some(&pl),
                module,
                entry_point: Some(kernel_entry(k)),
                compilation_options: Default::default(),
                cache: None,
            });
            built.push((k, pipeline));
        }

        Ok(Self {
            device,
            queue,
            bgls: [bgl0, bgl1, bgl2, bgl3, bgl4],
            pipelines: built,
            cap: None,
            bufs: None,
            arena: None,
            arena_slots: 0,
        })
    }

    /// (Re)allocate persistent buffers for the given max tile. The pyramid
    /// is fixed at 3 bands and the capacity is always score-capable, so
    /// there are no `levels`/`with_scores` knobs (the multiband blender's
    /// signature shrinks accordingly for this stage). Errors with a
    /// descriptive reason when the required buffers exceed device limits
    /// (the caller records that reason and falls back to CPU blend).
    pub fn ensure_capacity(&mut self, n: usize, max_w: u32, max_h: u32) -> anyhow::Result<()> {
        anyhow::ensure!(n >= 1, "gpu fusion needs at least one image");
        anyhow::ensure!(
            max_w >= 1 && max_h >= 1,
            "gpu fusion tile dimensions must be non-zero"
        );
        if let Some(cap) = &self.cap {
            if cap.n == n && cap.max_w == max_w && cap.max_h == max_h {
                return Ok(());
            }
        }

        let dims = fusion_level_dims(max_w, max_h);
        let px: [u64; 3] = dims
            .iter()
            .map(|&(lw, lh)| u64::from(lw) * u64::from(lh))
            .collect::<Vec<_>>()
            .try_into()
            .expect("3 levels");
        let slice_rgb: [u64; 3] = px.map(stride_rgb_bytes);
        let slice_scalar: [u64; 3] = px.map(stride_scalar_bytes);
        let dense_rgb: [u64; 3] = px.map(|p| p * 12);
        let dense_scalar: [u64; 3] = px.map(|p| p * 4);

        let limits = self.device.limits();
        // Largest single buffer AND largest storage binding (the cross-image
        // kernels bind whole multi-image buffers from offset 0 with
        // `size: None`, so the bound size is the full buffer; both limits
        // apply).
        let multi_rgb_max = slice_rgb.map(|s| n as u64 * s);
        let multi_scalar_max = slice_scalar.map(|s| n as u64 * s);
        let largest = multi_rgb_max
            .into_iter()
            .chain(multi_scalar_max)
            .chain(dense_rgb)
            .chain(dense_scalar)
            .max()
            .unwrap_or(4);
        anyhow::ensure!(
            largest <= limits.max_buffer_size
                && largest <= u64::from(limits.max_storage_buffer_binding_size),
            "gpu fusion buffers exceed device limits: largest buffer/binding needs \
             {largest} bytes (max_buffer_size={}, max_storage_buffer_binding_size={}) \
             for tile {max_w}x{max_h} with {n} images (fixed 3 bands)",
            limits.max_buffer_size,
            limits.max_storage_buffer_binding_size,
        );

        let mk = |label: &'static str, bytes: u64, extra: wgpu::BufferUsages| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes.max(4),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra,
                mapped_at_creation: false,
            })
        };

        let bufs = FusionBufs {
            g0: mk("fusion_g0", multi_rgb_max[0], wgpu::BufferUsages::empty()),
            g1: mk("fusion_g1", multi_rgb_max[1], wgpu::BufferUsages::empty()),
            g2: mk("fusion_g2", multi_rgb_max[2], wgpu::BufferUsages::empty()),
            l0: mk("fusion_l0", multi_rgb_max[0], wgpu::BufferUsages::empty()),
            l1: mk("fusion_l1", multi_rgb_max[1], wgpu::BufferUsages::empty()),
            // w_raw/w_tmp carry COPY_SRC: the radius-0 identity path copies
            // the raw upload to w_soft with exact device copies (and
            // blend.rs's soften scratch does the same).
            w_raw: mk(
                "fusion_w_raw",
                multi_scalar_max[0],
                wgpu::BufferUsages::COPY_SRC,
            ),
            w_tmp: mk(
                "fusion_w_tmp",
                multi_scalar_max[0],
                wgpu::BufferUsages::COPY_SRC,
            ),
            w_soft: mk(
                "fusion_w_soft",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            // Per-image validity planes (f32 0/1, coverage convention) for
            // the soften clip.
            validity: mk(
                "fusion_validity",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            scores: mk(
                "fusion_scores",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            alpha0: mk(
                "fusion_alpha0",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            mask0: mk(
                "fusion_mask0",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            alpha1: mk(
                "fusion_alpha1",
                multi_scalar_max[1],
                wgpu::BufferUsages::empty(),
            ),
            mask1: mk(
                "fusion_mask1",
                multi_scalar_max[1],
                wgpu::BufferUsages::empty(),
            ),
            alpha2: mk(
                "fusion_alpha2",
                multi_scalar_max[2],
                wgpu::BufferUsages::empty(),
            ),
            mask2: mk(
                "fusion_mask2",
                multi_scalar_max[2],
                wgpu::BufferUsages::empty(),
            ),
            red_tmp_rgb: mk(
                "fusion_red_tmp_rgb",
                dense_rgb[0],
                wgpu::BufferUsages::empty(),
            ),
            red_tmp_sca: mk(
                "fusion_red_tmp_sca",
                dense_scalar[0],
                wgpu::BufferUsages::empty(),
            ),
            exp_tmp_rgb: mk(
                "fusion_exp_tmp_rgb",
                dense_rgb[0],
                wgpu::BufferUsages::empty(),
            ),
            m2: mk("fusion_m2", dense_rgb[2], wgpu::BufferUsages::empty()),
            up_m2: mk("fusion_up_m2", dense_rgb[1], wgpu::BufferUsages::empty()),
            b1: mk("fusion_b1", dense_rgb[1], wgpu::BufferUsages::empty()),
            up_b1: mk("fusion_up_b1", dense_rgb[0], wgpu::BufferUsages::empty()),
            out: mk("fusion_out", dense_rgb[0], wgpu::BufferUsages::COPY_SRC),
            coverage: mk(
                "fusion_coverage",
                dense_scalar[0],
                wgpu::BufferUsages::empty(),
            ),
        };

        let slots = slot_count(n);
        let arena = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fusion_params"),
                contents: &vec![0u8; (slots * UNIFORM_SLOT) as usize],
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        self.bufs = Some(bufs);
        self.arena = Some(arena);
        self.arena_slots = slots;
        self.cap = Some(FusionCapacity {
            n,
            max_w,
            max_h,
            slice_rgb,
            slice_scalar,
            dense_rgb,
            dense_scalar,
        });
        Ok(())
    }

    /// Per-tile resource-budget check (see `FusionCapacity`): every level of
    /// THIS tile's fixed 3-band pyramid must fit inside the prepared
    /// per-level allocations. A shape-only width/height check would reject
    /// valid narrower-but-taller tiles whose buffers actually hold (same
    /// rationale as blend.rs's `check_tile_fits`).
    pub(super) fn check_tile_fits(
        &self,
        w: u32,
        h: u32,
        n: usize,
        px: &[u64; 3],
        stride_rgb: &[u64; 3],
        stride_scalar: &[u64; 3],
    ) -> anyhow::Result<()> {
        let cap = self
            .cap
            .as_ref()
            .expect("gpu fusion: call ensure_capacity first");
        anyhow::ensure!(
            n == cap.n,
            "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity (n={})",
            cap.n
        );
        for l in 0..3 {
            anyhow::ensure!(
                stride_rgb[l] <= cap.slice_rgb[l],
                "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} rgb slice needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                stride_rgb[l],
                cap.slice_rgb[l]
            );
            anyhow::ensure!(
                stride_scalar[l] <= cap.slice_scalar[l],
                "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} scalar slice needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                stride_scalar[l],
                cap.slice_scalar[l]
            );
            anyhow::ensure!(
                px[l] * 12 <= cap.dense_rgb[l],
                "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} dense rgb needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                px[l] * 12,
                cap.dense_rgb[l]
            );
            anyhow::ensure!(
                px[l] * 4 <= cap.dense_scalar[l],
                "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} dense scalar needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                px[l] * 4,
                cap.dense_scalar[l]
            );
        }
        Ok(())
    }
}
