//! GPU multiband (Laplacian pyramid) blend.
//!
//! CPU reference: `aurastitch-core::blend::pyramid` + `blend::multiband`.
//! The port is per-tile by construction: the quality render already feeds
//! each blender a halo-padded work tile and the CPU blender builds its
//! pyramids with tile-edge clamping and no cross-tile context, so the GPU
//! mirrors the CPU tile-for-tile (no pyramid halo emulation needed).
//!
//! Storage layout: one buffer per (family, pyramid level). Per-image slices
//! are addressed by binding offsets padded to `BINDING_ALIGN` (256): WebGPU
//! validates every storage-buffer binding offset against
//! `min_storage_buffer_offset_alignment` (256 by default and on Metal), so a
//! dense `px * k` stride would fail bind-group creation for odd tile sizes.
//! The `blend_level` kernel reads whole (multi-image) buffers from offset 0
//! and walks the padded stride via uniform params. The blend/up/blur buffers
//! are single-image and stay dense.
//!
//! Precision contract (ADR note, 2026-10-13): the CPU accumulates the 5x5
//! convolutions and the cross-image blend in f64 and rounds every stored
//! pyramid level to f32. WGSL has no f64, so the kernels accumulate in f32
//! with identical operand pairs and tap order. This stage is therefore NOT
//! byte-exact vs CPU by design; the honest contract is the measured one:
//! kernel goldens <= 1e-3 linear vs an f64 CPU mirror (measured ~1e-6),
//! end-to-end u8 deltas measured and bounded in
//! `aurastitch-core/tests/gpu_parity.rs`.
//!
//! Determinism: all kernels are pure per-pixel functions; the cross-image
//! reduction runs inside one invocation in fixed ascending image order; no
//! atomics; dispatch grids are fixed per tile shape. `blend_tile` is
//! run-to-run byte-deterministic (pinned by a golden test).

use crate::shaders;
use wgpu::util::DeviceExt as _;

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
struct BlendParams {
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    /// Pixels in the level (dense). In `blend_level` this is the per-pixel
    /// index base; the per-image strides below carry the padded layout.
    px: u32,
    n_images: u32,
    has_scores: u32,
    /// Per-image stride of the rgb/lap buffers, in f32 elements.
    stride_rgb: u32,
    /// Per-image stride of the weight/score buffers, in f32 elements.
    stride_scalar: u32,
    // Feather-soften extension (wave 2). The pyramid kernels ignore this;
    // `blend_tile_prepared` sets it on its own dispatches.
    radius: u32,
}

unsafe impl bytemuck::Zeroable for BlendParams {}
unsafe impl bytemuck::Pod for BlendParams {}

/// Uniform arena slot stride; every adapter's `min_uniform_buffer_offset_alignment`
/// is <= 256.
const UNIFORM_SLOT: u64 = 256;
/// Storage binding offsets are validated against
/// `min_storage_buffer_offset_alignment` (256 by default and on Metal); all
/// per-image slice strides are padded to this so offsets are always valid.
const BINDING_ALIGN: u64 = 256;
const WORKGROUP: u32 = 16;

fn align_up(v: u64, align: u64) -> u64 {
    v.div_ceil(align) * align
}

/// Padded byte stride of one image slice in a packed rgb/lap buffer.
fn stride_rgb_bytes(px: u64) -> u64 {
    align_up(px * 12, BINDING_ALIGN)
}

/// Padded byte stride of one image slice in a weight/score buffer.
fn stride_scalar_bytes(px: u64) -> u64 {
    align_up(px * 4, BINDING_ALIGN)
}

/// Pyramid level dimensions for a base tile, mirroring
/// `blend::pyramid::build_gaussian_pyramid_*`: successive `div_ceil(2)`
/// downsamples, stopping once both dimensions are <= 1 (or `levels` built).
pub fn pyramid_level_dims(w: u32, h: u32, levels: u32) -> Vec<(u32, u32)> {
    let mut out = vec![(w, h)];
    if w == 0 || h == 0 {
        return out;
    }
    let mut cur = (w, h);
    for _ in 1..levels.max(1) {
        cur = (cur.0.div_ceil(2), cur.1.div_ceil(2));
        out.push(cur);
        if cur.0 <= 1 && cur.1 <= 1 {
            break;
        }
    }
    out
}

/// Per-tile blend inputs, mirroring `blend::BlendTileContext`. Weights must
/// already be resolved (seam/mask adjusted and feather-softened when
/// requested) — exactly what the CPU blender's `weight_at` would return.
pub struct BlendTileInputs<'a> {
    pub tile_w: u32,
    pub tile_h: u32,
    pub image_tiles_rgb: &'a [Vec<f32>],
    pub weight_tiles: &'a [Vec<f32>],
    pub score_tiles: Option<&'a [Vec<f32>]>,
}

/// Per-tile inputs for [`GpuMultiBandBlender::blend_tile_prepared`]: the
/// device computes the feather-radius weight softening; the fusion score
/// tiles (if any) are CPU-precomputed and uploaded — `aurastitch_core::
/// blend::score` is the single score implementation (the default fusion
/// recipe's encoded-luma Gaussian + 9×9 blurred contrast has no GPU
/// kernel), and the pyramid blend itself is a domain-agnostic weighted
/// average that consumes whatever scores it receives.
pub struct PreparedTileInputs<'a> {
    pub tile_w: u32,
    pub tile_h: u32,
    pub image_tiles_rgb: &'a [Vec<f32>],
    /// RAW (pre-softening) per-image weight tiles; the device-side soften
    /// kernels apply `feather_radius` to these.
    pub weight_tiles: &'a [Vec<f32>],
    /// CPU-precomputed per-image score tiles (exposure fusion), or `None`.
    /// Capacity must have been prepared with `with_scores = true` when
    /// present.
    pub score_tiles: Option<&'a [Vec<f32>]>,
    /// Per-image "sample present" masks (coverage convention, see the
    /// `aurastitch_core::blend` module docs): 1 where the plate holds a
    /// real sample. The device-side soften clips its spread to these
    /// (zeroing the weight exactly where the mask is 0 — the CPU
    /// `softened_weights` clip; any nonzero mask value clips nothing).
    /// `None` = legacy unclipped semantics. Consumed only when
    /// `feather_radius > 0` (radius 0 is the CPU identity, whose raw
    /// weights are already 0 at unsampled pixels). A set shorter than the
    /// image count is clipped per image like the CPU (`v.get(i)`): images
    /// missing from the set are treated as fully valid.
    pub validity_tiles: Option<&'a [Vec<u8>]>,
    /// Feather-radius softening of the raw weights (0 disables, mirroring
    /// `blend::softened_weights`' radius==0 identity).
    pub feather_radius: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kernel {
    GaussDownRgb,
    GaussDownScalar,
    BilinearUpRgb,
    Blur5SubRgb,
    Blur5AddRgb,
    BlendLevel,
    SoftenX,
    SoftenY,
    ApplyValidity,
}

/// Which bind-group layout a kernel uses (kernels with the same binding
/// signature share one layout).
fn kernel_bgl(k: Kernel) -> usize {
    match k {
        // uniform + read + read_write: gauss down, bilinear up, the scalar
        // soften pair (src/dst), and the validity clip (read mask + rw w).
        Kernel::GaussDownRgb | Kernel::GaussDownScalar | Kernel::BilinearUpRgb => 0,
        Kernel::SoftenX | Kernel::SoftenY | Kernel::ApplyValidity => 0,
        Kernel::Blur5SubRgb => 1,
        Kernel::Blur5AddRgb => 2,
        Kernel::BlendLevel => 3,
    }
}

const fn kernel_entry(k: Kernel) -> &'static str {
    match k {
        Kernel::GaussDownRgb => "gauss_down_rgb",
        Kernel::GaussDownScalar => "gauss_down_scalar",
        Kernel::BilinearUpRgb => "bilinear_up_rgb",
        Kernel::Blur5SubRgb => "blur5_sub_rgb",
        Kernel::Blur5AddRgb => "blur5_add_rgb",
        Kernel::BlendLevel => "blend_level",
        Kernel::SoftenX => "soften_x_scalar",
        Kernel::SoftenY => "soften_y_scalar",
        Kernel::ApplyValidity => "apply_validity_scalar",
    }
}

/// Buffers for one pyramid level (the `s` family is bound to a dummy when
/// scores are absent). `rgb`/`lap`/`w`/`s` hold `n` padded per-image slices;
/// `blend`/`up`/`blur` are single-image dense.
struct LevelBufs {
    rgb: wgpu::Buffer,
    lap: wgpu::Buffer,
    w: wgpu::Buffer,
    s: Option<wgpu::Buffer>,
    blend: wgpu::Buffer,
    up: wgpu::Buffer,
}

/// GPU multiband blender: owns the pipelines and persistent buffers for the
/// max work tile of one quality render. One instance per render.
pub struct GpuMultiBandBlender {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bgls: [wgpu::BindGroupLayout; 4],
    pipelines: Vec<(Kernel, wgpu::ComputePipeline)>,
    cap: Option<BlendCapacity>,
    levels: Vec<LevelBufs>,
    arena: Option<wgpu::Buffer>,
    arena_slots: u64,
    dummy: wgpu::Buffer,
    /// Level-0 scalar scratch pair for the GPU-side feather softening: the
    /// raw-weight upload target and the x-pass intermediate. Always allocated
    /// with the capacity (cheap: one scalar slice each).
    w_raw: wgpu::Buffer,
    w_tmp: wgpu::Buffer,
    /// Per-image validity planes (f32 0/1, coverage convention) for the
    /// device-side soften clip. Always allocated with the capacity.
    validity: wgpu::Buffer,
}

/// Prepared per-level buffer budgets. Capacity is a *resource* budget, not a
/// shape contract: a tile fits when every level of ITS pyramid fits inside the
/// prepared per-level allocations. A tile smaller than the prepared max in
/// both dimensions always fits; a tile that is only narrower (e.g. 24x31
/// against a 37x23 max) can also fit, and the per-level check below decides
/// that instead of a width/height shape check, which would reject valid tiles
/// and force spurious CPU fallbacks at render time (clipped edge tiles are
/// never larger, but the buffer math is what actually matters).
struct BlendCapacity {
    n: usize,
    /// Tile shape the capacity was prepared from (diagnostics/messages; the
    /// fit decision is the per-level budget check in `blend_tile`).
    max_w: u32,
    max_h: u32,
    /// `levels` parameter the capacity was prepared with (tiles are blended at
    /// this level count; degenerate tiles may stop earlier).
    levels_param: u32,
    with_scores: bool,
    /// Per level: prepared per-image slice bytes (`stride_rgb_bytes(px_l)`,
    /// `stride_scalar_bytes(px_l)`) and dense blend/up bytes (`px_l * 12`).
    slice_rgb: Vec<u64>,
    slice_scalar: Vec<u64>,
    dense: Vec<u64>,
}

impl GpuMultiBandBlender {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> anyhow::Result<Self> {
        anyhow::ensure!(
            device.limits().min_uniform_buffer_offset_alignment as u64 <= UNIFORM_SLOT,
            "gpu blend: min_uniform_buffer_offset_alignment {:?} exceeds slot stride {UNIFORM_SLOT}",
            device.limits().min_uniform_buffer_offset_alignment,
        );
        anyhow::ensure!(
            device.limits().min_storage_buffer_offset_alignment as u64 <= BINDING_ALIGN,
            "gpu blend: min_storage_buffer_offset_alignment {:?} exceeds slice alignment {BINDING_ALIGN}",
            device.limits().min_storage_buffer_offset_alignment,
        );
        let shader_src = shaders::blend_multiband_wgsl();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blend_multiband_wgsl"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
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
        // 0: uniform(dyn) + read + read_write (gauss down rgb/scalar, bilinear up,
        // scalar soften src/dst)
        let bgl0 = mk_bgl(
            "blend_bgl0",
            &[uniform_dyn, storage(1, true), storage(2, false)],
        );
        // 1: uniform(dyn) + read + read + read_write (blur5 subtract)
        let bgl1 = mk_bgl(
            "blend_bgl1",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, false),
            ],
        );
        // 2: uniform(dyn) + read_write + read (blur5 add)
        let bgl2 = mk_bgl(
            "blend_bgl2",
            &[uniform_dyn, storage(1, false), storage(2, true)],
        );
        // 3: uniform(dyn) + read x3 + read_write (per-level blend)
        let bgl3 = mk_bgl(
            "blend_bgl3",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, false),
            ],
        );

        let kernels = [
            Kernel::GaussDownRgb,
            Kernel::GaussDownScalar,
            Kernel::BilinearUpRgb,
            Kernel::Blur5SubRgb,
            Kernel::Blur5AddRgb,
            Kernel::BlendLevel,
            Kernel::SoftenX,
            Kernel::SoftenY,
            Kernel::ApplyValidity,
        ];
        let mut built: Vec<(Kernel, wgpu::ComputePipeline)> = Vec::with_capacity(kernels.len());
        for &k in &kernels {
            let bgl: &wgpu::BindGroupLayout = match kernel_bgl(k) {
                0 => &bgl0,
                1 => &bgl1,
                2 => &bgl2,
                _ => &bgl3,
            };
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("blend_pl_layout"),
                bind_group_layouts: &[bgl],
                push_constant_ranges: &[],
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("blend_pipeline"),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some(kernel_entry(k)),
                compilation_options: Default::default(),
                cache: None,
            });
            built.push((k, pipeline));
        }

        let dummy = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blend_dummy_s"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });

        // Pre-capacity placeholders for the level-0 soften scratch (replaced
        // by ensure_capacity; never dispatched before capacity exists).
        let mk_placeholder = |label: &'static str, dev: &wgpu::Device| {
            dev.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 4,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let w_raw = mk_placeholder("blend_w_raw_placeholder", &device);
        let w_tmp = mk_placeholder("blend_w_tmp_placeholder", &device);
        let validity = mk_placeholder("blend_validity_placeholder", &device);

        Ok(Self {
            device,
            queue,
            bgls: [bgl0, bgl1, bgl2, bgl3],
            pipelines: built,
            cap: None,
            levels: Vec::new(),
            arena: None,
            arena_slots: 0,
            dummy,
            w_raw,
            w_tmp,
            validity,
        })
    }

    /// (Re)allocate persistent buffers for the given max tile. Errors with a
    /// descriptive reason when the required buffers exceed device limits
    /// (the caller records that reason and falls back to CPU blend).
    pub fn ensure_capacity(
        &mut self,
        n: usize,
        max_w: u32,
        max_h: u32,
        levels: u32,
        with_scores: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(n >= 1, "gpu blend needs at least one image");
        anyhow::ensure!(
            max_w >= 1 && max_h >= 1,
            "gpu blend tile dimensions must be non-zero"
        );
        if let Some(cap) = &self.cap {
            if cap.n == n
                && cap.max_w == max_w
                && cap.max_h == max_h
                && cap.levels_param == levels
                && cap.with_scores == with_scores
                && !self.levels.is_empty()
            {
                return Ok(());
            }
        }

        let level_dims = pyramid_level_dims(max_w, max_h, levels);
        let l = level_dims.len();
        let px: Vec<u64> = level_dims
            .iter()
            .map(|&(lw, lh)| u64::from(lw) * u64::from(lh))
            .collect();
        let stride_rgb: Vec<u64> = px.iter().map(|&p| stride_rgb_bytes(p)).collect();
        let stride_scalar: Vec<u64> = px.iter().map(|&p| stride_scalar_bytes(p)).collect();

        let limits = self.device.limits();
        // Largest single buffer AND largest storage binding (blend_level binds
        // whole multi-image buffers from offset 0 with `size: None`, so the
        // bound size is the full buffer; both limits apply).
        let largest = stride_rgb
            .iter()
            .zip(stride_scalar.iter())
            .zip(px.iter())
            .map(|((&sr, &ss), &p)| (n as u64 * sr).max(n as u64 * ss).max(p * 12))
            .max()
            .unwrap_or(4);
        anyhow::ensure!(
            largest <= limits.max_buffer_size
                && largest <= u64::from(limits.max_storage_buffer_binding_size),
            "gpu blend buffers exceed device limits: largest buffer/binding needs \
             {largest} bytes (max_buffer_size={}, max_storage_buffer_binding_size={}) \
             for tile {max_w}x{max_h} with {n} images at {levels} levels",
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

        let mut levels_bufs = Vec::with_capacity(l);
        for idx in 0..l {
            let rgb_bytes = n as u64 * stride_rgb[idx];
            let scalar_bytes = n as u64 * stride_scalar[idx];
            let dense_bytes = px[idx] * 12;
            levels_bufs.push(LevelBufs {
                rgb: mk("blend_rgb", rgb_bytes, wgpu::BufferUsages::COPY_SRC),
                lap: mk("blend_lap", rgb_bytes, wgpu::BufferUsages::COPY_SRC),
                w: mk("blend_w", scalar_bytes, wgpu::BufferUsages::empty()),
                s: with_scores.then(|| mk("blend_s", scalar_bytes, wgpu::BufferUsages::empty())),
                blend: mk("blend_out", dense_bytes, wgpu::BufferUsages::COPY_SRC),
                up: mk("blend_up", dense_bytes, wgpu::BufferUsages::empty()),
            });
        }

        // Level-0 soften scratch: raw-weight upload target + x-pass
        // intermediate (the y-pass writes straight into levels[0].w). Both
        // hold ALL n image planes: the soften dispatches bind the whole
        // buffers and process every plane in one z-extended dispatch, and
        // the raw upload writes image i at plane offset i.
        let w_raw = mk(
            "blend_w_raw",
            n as u64 * stride_scalar[0],
            wgpu::BufferUsages::COPY_SRC,
        );
        let w_tmp = mk(
            "blend_w_tmp",
            n as u64 * stride_scalar[0],
            wgpu::BufferUsages::COPY_SRC,
        );
        // Per-image validity planes (f32 0/1) for the soften clip; one scalar
        // slice set like the soften scratch.
        let validity = mk(
            "blend_validity",
            n as u64 * stride_scalar[0],
            wgpu::BufferUsages::COPY_SRC,
        );

        // Slot plan per tile (tile-level count L = `levels`):
        //   [0 .. n*(L-1))              gauss (shared rgb/scalar dims)
        //   [n*(L-1) .. 2*n*(L-1))      bilinear up (lap path; recon reuses i=0)
        //   [2*n*(L-1) .. 3*n*(L-1))    blur5 (lap path; recon reuses i=0)
        //   [3*n*(L-1) .. +L)           per-level blend
        //   [+L .. +L+3)                soften x/y + validity clip (whole-
        //                               buffer dispatches)
        let slots = (n as u64 * (l as u64).saturating_sub(1) * 3 + l as u64 + 3).max(1);
        let arena = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("blend_params"),
                contents: &vec![0u8; (slots * UNIFORM_SLOT) as usize],
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        self.levels = levels_bufs;
        self.arena = Some(arena);
        self.arena_slots = slots;
        self.w_raw = w_raw;
        self.w_tmp = w_tmp;
        self.validity = validity;
        self.cap = Some(BlendCapacity {
            n,
            max_w,
            max_h,
            levels_param: levels,
            with_scores,
            slice_rgb: stride_rgb,
            slice_scalar: stride_scalar,
            dense: px.iter().map(|&p| p * 12).collect(),
        });
        Ok(())
    }

    /// Total bytes this blender would allocate for the given tile (planner helper).
    pub fn required_bytes(n: usize, w: u32, h: u32, levels: u32, with_scores: bool) -> u64 {
        let dims = pyramid_level_dims(w, h, levels);
        let level_bytes: u64 = dims
            .iter()
            .map(|&(lw, lh)| {
                let p = u64::from(lw) * u64::from(lh);
                let rgb = n as u64 * stride_rgb_bytes(p);
                let scalar = n as u64 * stride_scalar_bytes(p);
                let dense = p * 12;
                rgb + rgb + scalar + if with_scores { scalar } else { 0 } + dense + dense
            })
            .sum();
        let soften_scratch = 2 * stride_scalar_bytes(u64::from(w) * u64::from(h));
        level_bytes + soften_scratch + UNIFORM_SLOT * 64
    }

    /// Blend one work tile on the GPU. Returns the reconstructed tile as
    /// interleaved RGB f32 (tile_w*tile_h*3), matching the CPU recon buffer.
    ///
    /// Run-to-run byte-deterministic (no atomics, fixed dispatch sizes, fixed
    /// reduction order; pinned by the golden tests).
    pub fn blend_tile(&mut self, inputs: &BlendTileInputs) -> anyhow::Result<Vec<f32>> {
        let w = inputs.tile_w;
        let h = inputs.tile_h;
        let n = inputs.image_tiles_rgb.len().min(inputs.weight_tiles.len());
        anyhow::ensure!(n >= 1, "gpu blend needs at least one image");
        anyhow::ensure!(
            w >= 1 && h >= 1,
            "gpu blend tile dimensions must be non-zero"
        );
        // Mirror the CPU: score tiles shorter than n are ignored entirely.
        let score_tiles = inputs.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);

        let levels_req = self
            .cap
            .as_ref()
            .expect("gpu blend: call ensure_capacity first")
            .levels_param;
        let level_dims = pyramid_level_dims(w, h, levels_req);
        let levels = level_dims.len();
        let px: Vec<u64> = level_dims
            .iter()
            .map(|&(lw, lh)| u64::from(lw) * u64::from(lh))
            .collect();
        let stride_rgb: Vec<u64> = px.iter().map(|&p| stride_rgb_bytes(p)).collect();
        let stride_scalar: Vec<u64> = px.iter().map(|&p| stride_scalar_bytes(p)).collect();
        let px0 = (w as usize) * (h as usize);

        // Fit check: capacity is a per-level resource budget (see
        // `BlendCapacity`), not a width/height shape contract. Every level of
        // THIS tile's pyramid must fit inside the prepared allocations; a
        // shape-only check would reject valid tiles (narrower-but-taller than
        // the prepared max) whose buffers actually hold.
        self.check_tile_fits(w, h, n, &level_dims, &px, &stride_rgb, &stride_scalar)?;
        {
            let cap = self
                .cap
                .as_ref()
                .expect("gpu blend: call ensure_capacity first");
            anyhow::ensure!(
                !score_tiles.is_some() || cap.with_scores,
                "gpu blend capacity lacks score planes; call ensure_capacity with_scores=true"
            );
        }

        // ---- uploads (write_buffer is ordered before this submit's commands) ----
        for i in 0..n {
            let src = &inputs.image_tiles_rgb[i];
            anyhow::ensure!(
                src.len() >= px0 * 3,
                "gpu blend image tile {i} too short: {} < {}",
                src.len(),
                px0 * 3
            );
            let bytes: &[u8] = bytemuck::cast_slice(&src[..px0 * 3]);
            self.queue
                .write_buffer(&self.levels[0].rgb, (i as u64) * stride_rgb[0], bytes);
            let wt = &inputs.weight_tiles[i];
            anyhow::ensure!(
                wt.len() >= px0,
                "gpu blend weight tile {i} too short: {} < {px0}",
                wt.len()
            );
            let wbytes: &[u8] = bytemuck::cast_slice(&wt[..px0]);
            self.queue
                .write_buffer(&self.levels[0].w, (i as u64) * stride_scalar[0], wbytes);
            if let Some(s) = score_tiles {
                let st = &s[i];
                anyhow::ensure!(
                    st.len() >= px0,
                    "gpu blend score tile {i} too short: {} < {px0}",
                    st.len()
                );
                let sbytes: &[u8] = bytemuck::cast_slice(&st[..px0]);
                let sbuf = self.levels[0].s.as_ref().expect("with_scores capacity");
                self.queue
                    .write_buffer(sbuf, (i as u64) * stride_scalar[0], sbytes);
            }
        }

        // ---- uniform arena ----
        let mut arena_bytes = vec![0u8; (self.arena_slots * UNIFORM_SLOT) as usize];
        // Slot plan per tile (tile-level count L = `levels`):
        //   [0 .. n*(L-1))              gauss (shared rgb/scalar dims)
        //   [n*(L-1) .. 2*n*(L-1))      bilinear up (lap path; recon reuses i=0)
        //   [2*n*(L-1) .. 3*n*(L-1))    blur5 (lap path; recon reuses i=0)
        //   [3*n*(L-1) .. +L)           per-level blend
        let l_span = (levels as u64).saturating_sub(1);
        let slot_gauss = |i: usize, l: usize| (i as u64) * l_span + (l as u64 - 1);
        let slot_up = |i: usize, l: usize| (n as u64) * l_span + (i as u64) * l_span + l as u64;
        let slot_blur =
            |i: usize, l: usize| 2 * (n as u64) * l_span + (i as u64) * l_span + l as u64;
        let slot_blend_base = 3 * (n as u64) * l_span;
        anyhow::ensure!(
            slot_blend_base + levels as u64 <= self.arena_slots,
            "gpu blend uniform arena too small"
        );

        let set = |dst: &mut Vec<u8>, slot: u64, p: BlendParams| {
            let off = (slot * UNIFORM_SLOT) as usize;
            dst[off..off + std::mem::size_of::<BlendParams>()]
                .copy_from_slice(bytemuck::bytes_of(&p));
        };
        for i in 0..n {
            for l in 1..levels {
                let (sw, sh) = level_dims[l - 1];
                let (dw, dh) = level_dims[l];
                set(
                    &mut arena_bytes,
                    slot_gauss(i, l),
                    BlendParams {
                        src_w: sw,
                        src_h: sh,
                        dst_w: dw,
                        dst_h: dh,
                        ..Default::default()
                    },
                );
            }
            for l in 0..levels.saturating_sub(1) {
                let (sw, sh) = level_dims[l + 1];
                let (dw, dh) = level_dims[l];
                set(
                    &mut arena_bytes,
                    slot_up(i, l),
                    BlendParams {
                        src_w: sw,
                        src_h: sh,
                        dst_w: dw,
                        dst_h: dh,
                        ..Default::default()
                    },
                );
                let (lw, lh) = level_dims[l];
                set(
                    &mut arena_bytes,
                    slot_blur(i, l),
                    BlendParams {
                        dst_w: lw,
                        dst_h: lh,
                        ..Default::default()
                    },
                );
            }
        }
        for l in 0..levels {
            let (lw, lh) = level_dims[l];
            set(
                &mut arena_bytes,
                slot_blend_base + l as u64,
                BlendParams {
                    dst_w: lw,
                    dst_h: lh,
                    px: px[l] as u32,
                    n_images: n as u32,
                    has_scores: u32::from(score_tiles.is_some()),
                    stride_rgb: (stride_rgb[l] / 4) as u32,
                    stride_scalar: (stride_scalar[l] / 4) as u32,
                    ..Default::default()
                },
            );
        }
        let arena = self.arena.as_ref().expect("capacity");
        self.queue.write_buffer(arena, 0, &arena_bytes);

        // ---- encode ----
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("blend_encoder"),
            });

        // The blend output is only written where accumulated weight > 1e-12
        // (exactly like the CPU, which starts from a zeroed buffer); clear it
        // so reused capacity buffers cannot leak the previous tile's pixels
        // into uncovered regions.
        for (l, level) in self.levels.iter().enumerate().take(levels) {
            enc.clear_buffer(&level.blend, 0, Some(px[l] * 12));
        }

        self.encode_tile(
            &mut enc,
            &level_dims,
            &px,
            &stride_rgb,
            &stride_scalar,
            n,
            score_tiles.is_some(),
        )?;

        // Read back the reconstructed level 0.
        let out_bytes = (px0 as u64) * 12;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blend_readback"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        enc.copy_buffer_to_buffer(&self.levels[0].blend, 0, &readback, 0, out_bytes);
        self.queue.submit(Some(enc.finish()));

        read_back(&self.device, &readback, out_bytes)
    }

    /// Shared per-tile resource-budget check (see the comment inside
    /// `blend_tile`): every level of THIS tile's pyramid must fit inside the
    /// prepared per-level allocations.
    #[allow(clippy::too_many_arguments)]
    fn check_tile_fits(
        &self,
        w: u32,
        h: u32,
        n: usize,
        level_dims: &[(u32, u32)],
        px: &[u64],
        stride_rgb: &[u64],
        stride_scalar: &[u64],
    ) -> anyhow::Result<()> {
        let cap = self
            .cap
            .as_ref()
            .expect("gpu blend: call ensure_capacity first");
        let levels = level_dims.len();
        anyhow::ensure!(
            n == cap.n,
            "gpu blend tile {w}x{h} x{n} exceeds prepared capacity (n={})",
            cap.n
        );
        anyhow::ensure!(
            levels <= cap.slice_rgb.len(),
            "gpu blend tile {w}x{h} x{n} exceeds prepared capacity {}x{}: tile needs \
             {levels} pyramid levels, capacity prepared {}",
            cap.max_w,
            cap.max_h,
            cap.slice_rgb.len()
        );
        for (l, &need) in stride_rgb.iter().enumerate() {
            anyhow::ensure!(
                need <= cap.slice_rgb[l],
                "gpu blend tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} rgb slice needs {need} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                cap.slice_rgb[l]
            );
        }
        for (l, &need) in stride_scalar.iter().enumerate() {
            anyhow::ensure!(
                need <= cap.slice_scalar[l],
                "gpu blend tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} scalar slice needs {need} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                cap.slice_scalar[l]
            );
        }
        for (l, &need) in px.iter().enumerate() {
            anyhow::ensure!(
                need * 12 <= cap.dense[l],
                "gpu blend tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} blend buffer needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                need * 12,
                cap.dense[l]
            );
        }
        Ok(())
    }

    /// Blend one work tile with GPU-side weight preparation: the raw
    /// weights are uploaded once and the device computes the feather-radius
    /// weight softening; the fusion score tiles (if any) are CPU-precomputed
    /// ([`aurastitch_core::blend::score`] is the single score
    /// implementation — the default fusion recipe's encoded-luma Gaussian +
    /// blurred contrast has no GPU kernel) and uploaded alongside, exactly
    /// the CPU ordering: scores from RAW weights, blending on SOFTENED
    /// weights.
    ///
    /// Precision contract: the CPU softens in f64; the soften kernels mirror
    /// the same tap order in f32 (documented ~1e-7 relative residual,
    /// measured in the gates). The score tiles arrive bit-identical to the
    /// CPU blend's (same computation); the pyramid blend accumulates in f32
    /// like every kernel here. Not byte-exact vs CPU by design; kernel
    /// goldens bar 1e-3 linear, and the end-to-end u8 bound (including
    /// fused renders) lives in `aurastitch-core/tests/gpu_parity.rs`.
    ///
    /// Run-to-run byte-deterministic (pure per-pixel kernels, fixed
    /// dispatches; pinned by a golden test).
    pub fn blend_tile_prepared(&mut self, inputs: &PreparedTileInputs) -> anyhow::Result<Vec<f32>> {
        let w = inputs.tile_w;
        let h = inputs.tile_h;
        let n = inputs.image_tiles_rgb.len().min(inputs.weight_tiles.len());
        anyhow::ensure!(n >= 1, "gpu blend needs at least one image");
        anyhow::ensure!(
            w >= 1 && h >= 1,
            "gpu blend tile dimensions must be non-zero"
        );
        let feather_radius = inputs.feather_radius;
        // Mirror the CPU: score tiles shorter than n are ignored entirely.
        let score_tiles = inputs.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);
        // Validity planes (coverage convention): consumed by the soften clip
        // only when a radius is active (the CPU identity path at radius 0
        // never clips). The CPU clips PER IMAGE (`softened_weights` uses
        // `validity_tiles.and_then(|v| v.get(i))`; a missing image is fully
        // valid), so pad a shorter-than-n set with all-valid planes instead
        // of dropping it wholesale (the old dropped-set behavior skipped the
        // clip for every image).
        let validity_tiles: Option<Vec<Option<&[u8]>>> = inputs
            .validity_tiles
            .filter(|_| feather_radius > 0)
            .map(|v| (0..n).map(|i| v.get(i).map(|t| t.as_slice())).collect());

        let levels_req = self
            .cap
            .as_ref()
            .expect("gpu blend: call ensure_capacity first")
            .levels_param;
        let level_dims = pyramid_level_dims(w, h, levels_req);
        let levels = level_dims.len();
        let px: Vec<u64> = level_dims
            .iter()
            .map(|&(lw, lh)| u64::from(lw) * u64::from(lh))
            .collect();
        let stride_rgb: Vec<u64> = px.iter().map(|&p| stride_rgb_bytes(p)).collect();
        let stride_scalar: Vec<u64> = px.iter().map(|&p| stride_scalar_bytes(p)).collect();
        let px0 = (w as usize) * (h as usize);

        self.check_tile_fits(w, h, n, &level_dims, &px, &stride_rgb, &stride_scalar)?;
        {
            let cap = self
                .cap
                .as_ref()
                .expect("gpu blend: call ensure_capacity first");
            anyhow::ensure!(
                score_tiles.is_none() || cap.with_scores,
                "gpu blend capacity lacks score planes; call ensure_capacity with_scores=true"
            );
        }

        // ---- uploads: rgb tiles + RAW weights + (CPU-precomputed) scores
        // (write_buffer is ordered before this submit's commands) ----
        for i in 0..n {
            let src = &inputs.image_tiles_rgb[i];
            anyhow::ensure!(
                src.len() >= px0 * 3,
                "gpu blend image tile {i} too short: {} < {}",
                src.len(),
                px0 * 3
            );
            let bytes: &[u8] = bytemuck::cast_slice(&src[..px0 * 3]);
            self.queue
                .write_buffer(&self.levels[0].rgb, (i as u64) * stride_rgb[0], bytes);
            let wt = &inputs.weight_tiles[i];
            anyhow::ensure!(
                wt.len() >= px0,
                "gpu blend weight tile {i} too short: {} < {px0}",
                wt.len()
            );
            let wbytes: &[u8] = bytemuck::cast_slice(&wt[..px0]);
            self.queue
                .write_buffer(&self.w_raw, (i as u64) * stride_scalar[0], wbytes);
            if let Some(s) = score_tiles {
                let st = &s[i];
                let sbuf = self.levels[0].s.as_ref().expect("with_scores capacity");
                if let Some(full) = st.get(..px0) {
                    let sbytes: &[u8] = bytemuck::cast_slice(full);
                    self.queue
                        .write_buffer(sbuf, (i as u64) * stride_scalar[0], sbytes);
                } else {
                    // Short per-image score tile: the CPU `effective_weight`
                    // zero-fills missing score pixels
                    // (`tile.get(pixel).copied().unwrap_or(0.0)`), so pad the
                    // upload with zeros — every device read then sees exactly
                    // `st[p]` for p < st.len() and 0.0 beyond (the old ensure
                    // errored the whole tile instead).
                    let mut padded = vec![0.0f32; px0];
                    padded[..st.len()].copy_from_slice(st);
                    let sbytes: &[u8] = bytemuck::cast_slice(&padded);
                    self.queue
                        .write_buffer(sbuf, (i as u64) * stride_scalar[0], sbytes);
                }
            }
            if let Some(v) = validity_tiles.as_deref() {
                match v[i] {
                    Some(vt) => {
                        anyhow::ensure!(
                            vt.len() >= px0,
                            "gpu blend validity tile {i} too short: {} < {px0}",
                            vt.len()
                        );
                        // u8 0/1 mask uploaded as the kernel's f32 0/1 plane.
                        let vf: Vec<f32> = vt[..px0].iter().map(|&b| f32::from(b.min(1))).collect();
                        let vbytes: &[u8] = bytemuck::cast_slice(&vf);
                        self.queue.write_buffer(
                            &self.validity,
                            (i as u64) * stride_scalar[0],
                            vbytes,
                        );
                    }
                    None => {
                        // Image missing from a shorter-than-n set: fully
                        // valid on the CPU — upload an all-ones plane (the
                        // clip kernel keeps any nonzero validity verbatim).
                        let ones = vec![1.0f32; px0];
                        let vbytes: &[u8] = bytemuck::cast_slice(&ones);
                        self.queue.write_buffer(
                            &self.validity,
                            (i as u64) * stride_scalar[0],
                            vbytes,
                        );
                    }
                }
            }
        }

        // ---- uniform arena ----
        let mut arena_bytes = vec![0u8; (self.arena_slots * UNIFORM_SLOT) as usize];
        // Shared slot plan (see the comment in `blend_tile` for the pyramid
        // slots); the soften kernels append whole-buffer dispatches after
        // them.
        let l_span = (levels as u64).saturating_sub(1);
        let slot_gauss = |i: usize, l: usize| (i as u64) * l_span + (l as u64 - 1);
        let slot_up = |i: usize, l: usize| (n as u64) * l_span + (i as u64) * l_span + l as u64;
        let slot_blur =
            |i: usize, l: usize| 2 * (n as u64) * l_span + (i as u64) * l_span + l as u64;
        let slot_blend_base = 3 * (n as u64) * l_span;
        let slot_prep_base = slot_blend_base + levels as u64;
        anyhow::ensure!(
            slot_prep_base + 3 <= self.arena_slots,
            "gpu blend uniform arena too small"
        );
        let (slot_soften_x, slot_soften_y) = (slot_prep_base, slot_prep_base + 1);
        let slot_validity = slot_prep_base + 2;

        let set = |dst: &mut Vec<u8>, slot: u64, p: BlendParams| {
            let off = (slot * UNIFORM_SLOT) as usize;
            dst[off..off + std::mem::size_of::<BlendParams>()]
                .copy_from_slice(bytemuck::bytes_of(&p));
        };
        for i in 0..n {
            for l in 1..levels {
                let (sw, sh) = level_dims[l - 1];
                let (dw, dh) = level_dims[l];
                set(
                    &mut arena_bytes,
                    slot_gauss(i, l),
                    BlendParams {
                        src_w: sw,
                        src_h: sh,
                        dst_w: dw,
                        dst_h: dh,
                        ..Default::default()
                    },
                );
            }
            for l in 0..levels.saturating_sub(1) {
                let (sw, sh) = level_dims[l + 1];
                let (dw, dh) = level_dims[l];
                set(
                    &mut arena_bytes,
                    slot_up(i, l),
                    BlendParams {
                        src_w: sw,
                        src_h: sh,
                        dst_w: dw,
                        dst_h: dh,
                        ..Default::default()
                    },
                );
                let (lw, lh) = level_dims[l];
                set(
                    &mut arena_bytes,
                    slot_blur(i, l),
                    BlendParams {
                        dst_w: lw,
                        dst_h: lh,
                        ..Default::default()
                    },
                );
            }
        }
        for l in 0..levels {
            let (lw, lh) = level_dims[l];
            set(
                &mut arena_bytes,
                slot_blend_base + l as u64,
                BlendParams {
                    dst_w: lw,
                    dst_h: lh,
                    px: px[l] as u32,
                    n_images: n as u32,
                    has_scores: u32::from(score_tiles.is_some()),
                    stride_rgb: (stride_rgb[l] / 4) as u32,
                    stride_scalar: (stride_scalar[l] / 4) as u32,
                    ..Default::default()
                },
            );
        }
        if feather_radius > 0 {
            let prep_dims = BlendParams {
                dst_w: w,
                dst_h: h,
                n_images: n as u32,
                stride_scalar: (stride_scalar[0] / 4) as u32,
                radius: u32::from(feather_radius),
                ..Default::default()
            };
            for slot in [slot_soften_x, slot_soften_y, slot_validity] {
                set(&mut arena_bytes, slot, prep_dims);
            }
        }
        let arena = self.arena.as_ref().expect("capacity");
        self.queue.write_buffer(arena, 0, &arena_bytes);

        // ---- encode ----
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("blend_prepared_encoder"),
            });

        // The blend output is only written where accumulated weight > 1e-12
        // (exactly like the CPU, which starts from a zeroed buffer); clear it
        // so reused capacity buffers cannot leak the previous tile's pixels
        // into uncovered regions.
        for (l, level) in self.levels.iter().enumerate().take(levels) {
            enc.clear_buffer(&level.blend, 0, Some(px[l] * 12));
        }

        // Feather softening: raw weights -> x-pass scratch -> level-0
        // weights, then the validity clip (coverage convention — the CPU
        // `softened_weights` multiply; dispatched only when validity planes
        // were uploaded AND a radius is active). Radius 0 is the CPU's
        // `softened_weights` identity: the raw upload reaches the blender
        // through an exact device-side copy. The uploaded score tiles are
        // consumed untouched (scores from RAW weights, blending on SOFTENED
        // weights — the CPU order).
        if feather_radius > 0 {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("blend_pass_soften"),
                timestamp_writes: None,
            });
            let src = wgpu::BufferBinding {
                buffer: &self.w_raw,
                offset: 0,
                size: None,
            };
            let tmp = wgpu::BufferBinding {
                buffer: &self.w_tmp,
                offset: 0,
                size: None,
            };
            let dst = wgpu::BufferBinding {
                buffer: &self.levels[0].w,
                offset: 0,
                size: None,
            };
            self.dispatch_prep(
                &mut pass,
                Kernel::SoftenX,
                slot_soften_x,
                &[src, tmp.clone()],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                n as u32,
            );
            self.dispatch_prep(
                &mut pass,
                Kernel::SoftenY,
                slot_soften_y,
                &[tmp, dst.clone()],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                n as u32,
            );
            if validity_tiles.is_some() {
                let vbind = wgpu::BufferBinding {
                    buffer: &self.validity,
                    offset: 0,
                    size: None,
                };
                self.dispatch_prep(
                    &mut pass,
                    Kernel::ApplyValidity,
                    slot_validity,
                    &[vbind, dst],
                    w.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    n as u32,
                );
            }
        } else {
            for i in 0..n {
                enc.copy_buffer_to_buffer(
                    &self.w_raw,
                    (i as u64) * stride_scalar[0],
                    &self.levels[0].w,
                    (i as u64) * stride_scalar[0],
                    px0 as u64 * 4,
                );
            }
        }

        self.encode_tile(
            &mut enc,
            &level_dims,
            &px,
            &stride_rgb,
            &stride_scalar,
            n,
            score_tiles.is_some(),
        )?;

        // Read back the reconstructed level 0.
        let out_bytes = (px0 as u64) * 12;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blend_readback"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        enc.copy_buffer_to_buffer(&self.levels[0].blend, 0, &readback, 0, out_bytes);
        self.queue.submit(Some(enc.finish()));

        read_back(&self.device, &readback, out_bytes)
    }

    /// One prep-kernel dispatch: whole-buffer bindings (no per-image offsets),
    /// a z-extended grid covers the images, and each kernel owns one uniform
    /// arena slot.
    #[allow(clippy::too_many_arguments)]
    fn dispatch_prep<'a>(
        &'a self,
        pass: &mut wgpu::ComputePass<'a>,
        kernel: Kernel,
        slot: u64,
        entries: &[wgpu::BufferBinding<'a>],
        gw: u32,
        gh: u32,
        gz: u32,
    ) {
        let bgl = &self.bgls[kernel_bgl(kernel)];
        let mut resources: Vec<wgpu::BindGroupEntry> = Vec::with_capacity(entries.len() + 1);
        resources.push(wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: self.arena.as_ref().expect("capacity"),
                offset: 0,
                size: Some(std::num::NonZeroU64::new(UNIFORM_SLOT).unwrap()),
            }),
        });
        for (idx, e) in entries.iter().enumerate() {
            resources.push(wgpu::BindGroupEntry {
                binding: idx as u32 + 1,
                resource: wgpu::BindingResource::Buffer(e.clone()),
            });
        }
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blend_prep_bg"),
            layout: bgl,
            entries: &resources,
        });
        let pl = &self
            .pipelines
            .iter()
            .find(|(k, _)| *k == kernel)
            .expect("pipeline registered")
            .1;
        pass.set_pipeline(pl);
        pass.set_bind_group(
            0,
            &bg,
            &[u32::try_from(slot * UNIFORM_SLOT).expect("slot fits u32")],
        );
        pass.dispatch_workgroups(gw, gh, gz);
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_tile(
        &self,
        enc: &mut wgpu::CommandEncoder,
        level_dims: &[(u32, u32)],
        px: &[u64],
        stride_rgb: &[u64],
        stride_scalar: &[u64],
        n: usize,
        with_scores: bool,
    ) -> anyhow::Result<()> {
        let l_span = (level_dims.len() as u64).saturating_sub(1);
        let slot_gauss = |i: usize, l: usize| (i as u64) * l_span + (l as u64 - 1);
        let slot_up = |i: usize, l: usize| (n as u64) * l_span + (i as u64) * l_span + l as u64;
        let slot_blur =
            |i: usize, l: usize| 2 * (n as u64) * l_span + (i as u64) * l_span + l as u64;
        let slot_blend_base = 3 * (n as u64) * l_span;

        let arena = self.arena.as_ref().expect("capacity");

        let dispatch = |pass: &mut wgpu::ComputePass,
                        kernel: Kernel,
                        slot: u64,
                        entries: &[wgpu::BufferBinding],
                        dw: u32,
                        dh: u32| {
            let bgl = &self.bgls[kernel_bgl(kernel)];
            let mut resources: Vec<wgpu::BindGroupEntry> = Vec::with_capacity(entries.len() + 1);
            resources.push(wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: arena,
                    offset: 0,
                    size: Some(std::num::NonZeroU64::new(UNIFORM_SLOT).unwrap()),
                }),
            });
            for (idx, e) in entries.iter().enumerate() {
                resources.push(wgpu::BindGroupEntry {
                    binding: idx as u32 + 1,
                    resource: wgpu::BindingResource::Buffer(e.clone()),
                });
            }
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("blend_bg"),
                layout: bgl,
                entries: &resources,
            });
            let pl = &self
                .pipelines
                .iter()
                .find(|(k, _)| *k == kernel)
                .expect("pipeline registered")
                .1;
            pass.set_pipeline(pl);
            pass.set_bind_group(
                0,
                &bg,
                &[u32::try_from(slot * UNIFORM_SLOT).expect("slot fits u32")],
            );
            pass.dispatch_workgroups(dw.div_ceil(WORKGROUP), dh.div_ceil(WORKGROUP), 1);
        };

        fn bind<'a>(buf: &'a wgpu::Buffer, offset: u64) -> wgpu::BufferBinding<'a> {
            wgpu::BufferBinding {
                buffer: buf,
                offset,
                size: None,
            }
        }

        // Pass A: gaussian chains + laplacian construction.
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("blend_pass_pyramids"),
                timestamp_writes: None,
            });
            for i in 0..n {
                for l in 1..level_dims.len() {
                    let (dw, dh) = level_dims[l];
                    let lv = &self.levels[l];
                    let lv_prev = &self.levels[l - 1];
                    dispatch(
                        &mut pass,
                        Kernel::GaussDownRgb,
                        slot_gauss(i, l),
                        &[
                            bind(&lv_prev.rgb, (i as u64) * stride_rgb[l - 1]),
                            bind(&lv.rgb, (i as u64) * stride_rgb[l]),
                        ],
                        dw,
                        dh,
                    );
                    dispatch(
                        &mut pass,
                        Kernel::GaussDownScalar,
                        slot_gauss(i, l),
                        &[
                            bind(&lv_prev.w, (i as u64) * stride_scalar[l - 1]),
                            bind(&lv.w, (i as u64) * stride_scalar[l]),
                        ],
                        dw,
                        dh,
                    );
                    if with_scores {
                        let s_prev = lv_prev.s.as_ref().expect("with_scores capacity");
                        let s_cur = lv.s.as_ref().expect("with_scores capacity");
                        dispatch(
                            &mut pass,
                            Kernel::GaussDownScalar,
                            slot_gauss(i, l),
                            &[
                                bind(s_prev, (i as u64) * stride_scalar[l - 1]),
                                bind(s_cur, (i as u64) * stride_scalar[l]),
                            ],
                            dw,
                            dh,
                        );
                    }
                }
            }

            // lap[i][l] = rgb[i][l] - blur5(up(rgb[i][l+1])).
            for i in 0..n {
                for l in 0..level_dims.len() - 1 {
                    let (dw, dh) = level_dims[l];
                    let lv = &self.levels[l];
                    let lv_hi = &self.levels[l + 1];
                    dispatch(
                        &mut pass,
                        Kernel::BilinearUpRgb,
                        slot_up(i, l),
                        &[
                            bind(&lv_hi.rgb, (i as u64) * stride_rgb[l + 1]),
                            bind(&lv.up, 0),
                        ],
                        dw,
                        dh,
                    );
                    dispatch(
                        &mut pass,
                        Kernel::Blur5SubRgb,
                        slot_blur(i, l),
                        &[
                            bind(&lv.rgb, (i as u64) * stride_rgb[l]),
                            bind(&lv.up, 0),
                            bind(&lv.lap, (i as u64) * stride_rgb[l]),
                        ],
                        dw,
                        dh,
                    );
                }
            }
        }

        // Top laplacian level = top gaussian level (exact device-side copy),
        // ordered after pass A produced rgb[top].
        let top = level_dims.len() - 1;
        for i in 0..n {
            enc.copy_buffer_to_buffer(
                &self.levels[top].rgb,
                (i as u64) * stride_rgb[top],
                &self.levels[top].lap,
                (i as u64) * stride_rgb[top],
                px[top] * 12,
            );
        }

        // Pass B: per-level blend, then downward reconstruction.
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("blend_pass_blend"),
                timestamp_writes: None,
            });
            for (l, (dw, dh)) in level_dims.iter().copied().enumerate() {
                let lv = &self.levels[l];
                let s_buf: &wgpu::Buffer = match (&lv.s, with_scores) {
                    (Some(s), true) => s,
                    _ => &self.dummy,
                };
                dispatch(
                    &mut pass,
                    Kernel::BlendLevel,
                    slot_blend_base + l as u64,
                    &[
                        bind(&lv.lap, 0),
                        bind(&lv.w, 0),
                        bind(s_buf, 0),
                        bind(&lv.blend, 0),
                    ],
                    dw,
                    dh,
                );
            }

            // recon = blend[top]; then for l downward: blend[l] += blur5(up(blend[l+1])).
            for l in (0..level_dims.len() - 1).rev() {
                let (dw, dh) = level_dims[l];
                let lv = &self.levels[l];
                let lv_hi = &self.levels[l + 1];
                dispatch(
                    &mut pass,
                    Kernel::BilinearUpRgb,
                    slot_up(0, l),
                    &[bind(&lv_hi.blend, 0), bind(&lv.up, 0)],
                    dw,
                    dh,
                );
                dispatch(
                    &mut pass,
                    Kernel::Blur5AddRgb,
                    slot_blur(0, l),
                    &[bind(&lv.blend, 0), bind(&lv.up, 0)],
                    dw,
                    dh,
                );
            }
        }
        Ok(())
    }
}

/// Shared MAP_READ readback used by both blender stages (multiband + the
/// pinned fusion port).
pub(crate) fn read_back(
    device: &wgpu::Device,
    buf: &wgpu::Buffer,
    bytes: u64,
) -> anyhow::Result<Vec<f32>> {
    let slice = buf.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    device
        .poll(wgpu::PollType::Wait)
        .map_err(|e| anyhow::anyhow!("wgpu poll failed: {e:?}"))?;
    let map_res = rx
        .recv()
        .map_err(|_| anyhow::anyhow!("wgpu map_async callback dropped"))?;
    map_res.map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
    let data = slice.get_mapped_range();
    let floats: &[f32] = bytemuck::cast_slice(&data);
    let mut out = Vec::with_capacity((bytes / 4) as usize);
    out.extend_from_slice(floats);
    drop(data);
    buf.unmap();
    anyhow::ensure!(
        out.len() == (bytes / 4) as usize,
        "gpu blend readback length mismatch"
    );
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    //! Kernel goldens vs an f64 CPU mirror, full-tile golden + determinism,
    //! anti-vacuous sensitivity, and a GPU-vs-mirror perf smoke. Every test
    //! errors with "no wgpu adapter available" / "request_device failed" when
    //! the host has no adapter; lib.rs's test harness turns those into skips
    //! (ADR-0027 contract: execution gates where an adapter exists).

    use super::*;
    use crate::wgpu_device;

    // The fixed 5x5 Gaussian, byte-identical to `blend::pyramid::GAUSSIAN_5X5`.
    const GAUSS: [[f32; 5]; 5] = [
        [0.003765, 0.015019, 0.023792, 0.015019, 0.003765],
        [0.015019, 0.059912, 0.094907, 0.059912, 0.015019],
        [0.023792, 0.094907, 0.150342, 0.094907, 0.023792],
        [0.015019, 0.059912, 0.094907, 0.059912, 0.015019],
        [0.003765, 0.015019, 0.023792, 0.015019, 0.003765],
    ];

    const KERNEL_BAR: f32 = 1e-3;

    fn test_device() -> anyhow::Result<(wgpu::Device, wgpu::Queue)> {
        let (device, queue, _info) = pollster::block_on(wgpu_device::request_device(None))?;
        Ok((device, queue))
    }

    /// Deterministic pseudo-random f32 in [-1.5, 1.5] (LCG; no external deps).
    struct Lcg(u64);
    impl Lcg {
        fn next_f32(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let v = ((self.0 >> 33) & 0xffff) as f32 / u16::MAX as f32;
            v * 3.0 - 1.5
        }
        fn fill(&mut self, n: usize) -> Vec<f32> {
            (0..n).map(|_| self.next_f32()).collect()
        }
    }

    fn clamp_i(v: i32, lo: i32, hi: i32) -> i32 {
        v.max(lo).min(hi)
    }

    // ------------------------------------------------------------------
    // f64 CPU mirrors (exactly `blend::pyramid` semantics: f64 accumulate,
    // f32 store per level; bilinear up is pure f32 like the CPU).
    // ------------------------------------------------------------------

    fn mirror_blur5_rgb(src: &[f32], w: u32, h: u32, scale: f32) -> Vec<f32> {
        let (wi, hi) = (w as i32, h as i32);
        let wu = w as usize;
        let mut out = vec![0f32; (w as usize) * (h as usize) * 3];
        for y in 0..hi {
            for x in 0..wi {
                let mut acc = [0f64; 3];
                for ky in 0..5i32 {
                    for kx in 0..5i32 {
                        let sx = clamp_i(x + kx - 2, 0, wi - 1) as usize;
                        let sy = clamp_i(y + ky - 2, 0, hi - 1) as usize;
                        let wgt = f64::from(GAUSS[ky as usize][kx as usize] * scale);
                        let si = (sy * wu + sx) * 3;
                        for c in 0..3 {
                            acc[c] += f64::from(src[si + c]) * wgt;
                        }
                    }
                }
                let di = (y as usize * wu + x as usize) * 3;
                for c in 0..3 {
                    out[di + c] = acc[c] as f32;
                }
            }
        }
        out
    }

    fn mirror_gauss_down_rgb(src: &[f32], sw: u32, sh: u32) -> (Vec<f32>, u32, u32) {
        let (dw, dh) = (sw.div_ceil(2), sh.div_ceil(2));
        let (swi, shi) = (sw as i32, sh as i32);
        let mut out = vec![0f32; (dw as usize) * (dh as usize) * 3];
        for oy in 0..dh as i32 {
            for ox in 0..dw as i32 {
                let (cx, cy) = (ox * 2, oy * 2);
                let mut acc = [0f64; 3];
                for ky in 0..5i32 {
                    for kx in 0..5i32 {
                        let sx = clamp_i(cx + kx - 2, 0, swi - 1) as usize;
                        let sy = clamp_i(cy + ky - 2, 0, shi - 1) as usize;
                        let wgt = f64::from(GAUSS[ky as usize][kx as usize]);
                        let si = (sy * (sw as usize) + sx) * 3;
                        for c in 0..3 {
                            acc[c] += f64::from(src[si + c]) * wgt;
                        }
                    }
                }
                let di = (oy as usize * (dw as usize) + ox as usize) * 3;
                for c in 0..3 {
                    out[di + c] = acc[c] as f32;
                }
            }
        }
        (out, dw, dh)
    }

    fn mirror_gauss_down_scalar(src: &[f32], sw: u32, sh: u32) -> (Vec<f32>, u32, u32) {
        let (dw, dh) = (sw.div_ceil(2), sh.div_ceil(2));
        let (swi, shi) = (sw as i32, sh as i32);
        let mut out = vec![0f32; (dw as usize) * (dh as usize)];
        for oy in 0..dh as i32 {
            for ox in 0..dw as i32 {
                let (cx, cy) = (ox * 2, oy * 2);
                let mut acc = 0f64;
                for ky in 0..5i32 {
                    for kx in 0..5i32 {
                        let sx = clamp_i(cx + kx - 2, 0, swi - 1) as usize;
                        let sy = clamp_i(cy + ky - 2, 0, shi - 1) as usize;
                        acc += f64::from(src[sy * (sw as usize) + sx])
                            * f64::from(GAUSS[ky as usize][kx as usize]);
                    }
                }
                out[(oy as usize) * (dw as usize) + ox as usize] = acc as f32;
            }
        }
        (out, dw, dh)
    }

    /// Bilinear upsample — pure f32, exactly `blend::pyramid::pyr_up_rgb`
    /// stage 1 (stride-2-consistent mapping fx = x*0.5 clamped; must stay in
    /// sync with the CPU operator and the `bilinear_up_rgb` WGSL kernel).
    fn mirror_bilinear_up_rgb(src: &[f32], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<f32> {
        let mut up = vec![0f32; (dw as usize) * (dh as usize) * 3];
        for y in 0..dh as usize {
            for x in 0..dw as usize {
                let fx = (x as f32) * 0.5;
                let fy = (y as f32) * 0.5;
                let x0 = fx.floor() as i32;
                let y0 = fy.floor() as i32;
                let x1 = (x0 + 1).min(sw as i32 - 1);
                let y1 = (y0 + 1).min(sh as i32 - 1);
                let tx = fx - (x0 as f32);
                let ty = fy - (y0 as f32);
                let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
                let p = |xx: i32, yy: i32, c: usize| -> f32 {
                    let xx = xx.max(0) as usize;
                    let yy = yy.max(0) as usize;
                    src[(yy * (sw as usize) + xx) * 3 + c]
                };
                let di = (y * (dw as usize) + x) * 3;
                for c in 0..3 {
                    let a0 = lerp(p(x0, y0, c), p(x1, y0, c), tx);
                    let a1 = lerp(p(x0, y1, c), p(x1, y1, c), tx);
                    up[di + c] = lerp(a0, a1, ty);
                }
            }
        }
        up
    }

    /// Full multiband tile mirror: exact CPU semantics (f64 accumulate per
    /// level with f32 storage boundaries, f32 recon adds, zero default where
    /// accumulated weight <= 1e-12). Returns reconstructed RGB (w*h*3).
    /// `pub` within the cfg(test) module: the fusion module's anti-vacuous
    /// gate reuses it as the "wrong operator" reference.
    pub fn mirror_multiband_tile(
        inputs: &BlendTileInputs,
        levels: u32,
        blur_scale: f32,
    ) -> Vec<f32> {
        let w = inputs.tile_w;
        let h = inputs.tile_h;
        let n = inputs.image_tiles_rgb.len().min(inputs.weight_tiles.len());
        let score_tiles = inputs.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);

        let dims = pyramid_level_dims(w, h, levels);
        let l = dims.len();

        // Gaussian pyramids per image (rgb + weight [+ score]).
        type LevelPyramid = Vec<(u32, u32, Vec<f32>)>;
        let mut rgb_pyrs: Vec<LevelPyramid> = Vec::with_capacity(n);
        let mut w_pyrs: Vec<LevelPyramid> = Vec::with_capacity(n);
        let mut s_pyrs: Option<Vec<LevelPyramid>> = score_tiles.map(|_| Vec::new());
        for i in 0..n {
            let px0 = (w as usize) * (h as usize);
            let mut rp: Vec<(u32, u32, Vec<f32>)> =
                vec![(w, h, inputs.image_tiles_rgb[i][..px0 * 3].to_vec())];
            let mut wp: Vec<(u32, u32, Vec<f32>)> =
                vec![(w, h, inputs.weight_tiles[i][..px0].to_vec())];
            for l in 1..l {
                let (sw, sh, sdata) = &rp[l - 1];
                let (d, dw2, dh2) = mirror_gauss_down_rgb(sdata, *sw, *sh);
                rp.push((dw2, dh2, d));
                let (sww, shh, wsdata) = &wp[l - 1];
                let (wd, ww2, wh2) = mirror_gauss_down_scalar(wsdata, *sww, *shh);
                wp.push((ww2, wh2, wd));
            }
            if let (Some(s), Some(out)) = (score_tiles, s_pyrs.as_mut()) {
                let mut sp: Vec<(u32, u32, Vec<f32>)> = vec![(w, h, s[i][..px0].to_vec())];
                for sl in 1..l {
                    let (sww, shh, ssdata) = &sp[sl - 1];
                    let (sd, sw2, sh2) = mirror_gauss_down_scalar(ssdata, *sww, *shh);
                    sp.push((sw2, sh2, sd));
                }
                out.push(sp);
            }
            rgb_pyrs.push(rp);
            w_pyrs.push(wp);
        }

        // Laplacian pyramids: lap[l] = rgb[l] - blur5(up(rgb[l+1])); top = rgb.
        let mut lap_pyrs: Vec<Vec<(u32, u32, Vec<f32>)>> = Vec::with_capacity(n);
        for rp in &rgb_pyrs {
            let mut lp = Vec::with_capacity(rp.len());
            for li in 0..rp.len() {
                if li + 1 == rp.len() {
                    lp.push(rp[li].clone());
                } else {
                    let (lw, lh, ldata) = &rp[li];
                    let (hw, hh, hdata) = &rp[li + 1];
                    let up = mirror_bilinear_up_rgb(hdata, *hw, *hh, *lw, *lh);
                    let blur = mirror_blur5_rgb(&up, *lw, *lh, blur_scale);
                    let data: Vec<f32> = ldata.iter().zip(&blur).map(|(d, u)| d - u).collect();
                    lp.push((*lw, *lh, data));
                }
            }
            lap_pyrs.push(lp);
        }

        // Per-level weighted blend (f64 accumulate, zero default).
        let mut blended: Vec<(u32, u32, Vec<f32>)> = Vec::with_capacity(l);
        for li in 0..l {
            let (lw, lh) = dims[li];
            let px = (lw as usize) * (lh as usize);
            let mut acc = vec![0f64; px * 3];
            let mut accw = vec![0f64; px];
            for i in 0..n {
                let (_, _, lap) = &lap_pyrs[i][li];
                let (_, _, wgt) = &w_pyrs[i][li];
                let s_level = |p: usize| -> f64 {
                    match &s_pyrs {
                        Some(sp) => f64::from(sp[i][li.min(sp[i].len() - 1)].2[p].max(0.0)),
                        None => 1.0,
                    }
                };
                for p in 0..px {
                    let wv = f64::from(wgt[p].max(0.0)) * s_level(p);
                    if wv <= 0.0 {
                        continue;
                    }
                    accw[p] += wv;
                    for c in 0..3 {
                        acc[p * 3 + c] += f64::from(lap[p * 3 + c]) * wv;
                    }
                }
            }
            let mut out = vec![0f32; px * 3];
            for p in 0..px {
                if accw[p] > 1e-12 {
                    for c in 0..3 {
                        out[p * 3 + c] = (acc[p * 3 + c] / accw[p]) as f32;
                    }
                }
            }
            blended.push((lw, lh, out));
        }

        // Downward reconstruction (f32 adds, exactly like the CPU).
        let mut recon = blended[l - 1].clone();
        for li in (0..l - 1).rev() {
            let (rw, rh, rdata) = &recon;
            let (bw, bh, bdata) = &blended[li];
            let up = mirror_bilinear_up_rgb(rdata, *rw, *rh, *bw, *bh);
            let up = mirror_blur5_rgb(&up, *bw, *bh, blur_scale);
            let data: Vec<f32> = bdata.iter().zip(&up).map(|(d, u)| d + u).collect();
            recon = (*bw, *bh, data);
        }
        recon.2
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max)
    }

    // Single-kernel dispatch harness: builds fresh buffers, runs one
    // dispatch, reads the destination back. Uses the blender's pipelines and
    // bind-group layouts directly (tests are a child module). `dst_binding`
    // is the kernel's read-write slot (bgl0/bgl1: last, bgl2: 1, bgl3: 4);
    // `dst_len` sizes the destination in f32 elements; `dst_init` seeds it
    // (blur5_add) or must be empty (zero-initialized destination).
    fn golden_run(
        blender: &GpuMultiBandBlender,
        kernel: Kernel,
        p: BlendParams,
        reads: &[(u32, Vec<f32>)],
        dst_binding: u32,
        dst_init: &[f32],
        dst_len: usize,
    ) -> anyhow::Result<Vec<f32>> {
        let device = &blender.device;
        let queue = &blender.queue;

        let mut uniform = [0u8; UNIFORM_SLOT as usize];
        uniform[..std::mem::size_of::<BlendParams>()].copy_from_slice(bytemuck::bytes_of(&p));
        let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("golden_uniform"),
            contents: &uniform,
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let src_bufs: Vec<wgpu::Buffer> = reads
            .iter()
            .map(|(_, r)| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("golden_src"),
                    contents: bytemuck::cast_slice(r),
                    usage: wgpu::BufferUsages::STORAGE,
                })
            })
            .collect();
        let dst = if dst_init.is_empty() {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("golden_dst"),
                size: ((dst_len * 4) as u64).max(4),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        } else {
            debug_assert_eq!(dst_init.len(), dst_len);
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("golden_dst"),
                contents: bytemuck::cast_slice(dst_init),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            })
        };

        let bgl = &blender.bgls[kernel_bgl(kernel)];
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: ubuf.as_entire_binding(),
        }];
        for (i, b) in src_bufs.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: reads[i].0,
                resource: b.as_entire_binding(),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: dst_binding,
            resource: dst.as_entire_binding(),
        });
        entries.sort_by_key(|e| e.binding);
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("golden_bg"),
            layout: bgl,
            entries: &entries,
        });
        let pl = &blender
            .pipelines
            .iter()
            .find(|(k, _)| *k == kernel)
            .expect("pipeline registered")
            .1;

        let out_bytes = (dst_len * 4) as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("golden_readback"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("golden_enc"),
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("golden_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pl);
            pass.set_bind_group(0, &bg, &[0]);
            pass.dispatch_workgroups(p.dst_w.div_ceil(WORKGROUP), p.dst_h.div_ceil(WORKGROUP), 1);
        }
        enc.copy_buffer_to_buffer(&dst, 0, &readback, 0, out_bytes);
        queue.submit(Some(enc.finish()));
        read_back(device, &readback, out_bytes)
    }

    fn params(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> BlendParams {
        BlendParams {
            src_w,
            src_h,
            dst_w,
            dst_h,
            ..Default::default()
        }
    }

    fn blend_level_params(
        px: u32,
        n_images: u32,
        has_scores: bool,
        lw: u32,
        lh: u32,
    ) -> BlendParams {
        BlendParams {
            dst_w: lw,
            dst_h: lh,
            px,
            n_images,
            has_scores: u32::from(has_scores),
            stride_rgb: (stride_rgb_bytes(u64::from(px)) / 4) as u32,
            stride_scalar: (stride_scalar_bytes(u64::from(px)) / 4) as u32,
            ..Default::default()
        }
    }

    // ------------------------------------------------------------------
    // The three harness-referenced gates (aurastitch-gpu/src/lib.rs).
    // ------------------------------------------------------------------

    /// Kernel-level goldens: every kernel vs an f64 CPU mirror evaluated at
    /// the same operands (fixed tap order). Bar 1e-3 linear — same bar as the
    /// warp kernels (ADR-0026/0027); measured residual is f32 accumulation
    /// noise (~1e-6).
    pub fn gpu_blend_kernels_match_f64_reference() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let blender = GpuMultiBandBlender::new(device, queue)?;
        let mut rng = Lcg(0x9E3779B97F4A7C15);

        // gauss_down_rgb
        let (sw, sh) = (17u32, 12u32);
        let src = rng.fill((sw * sh * 3) as usize);
        let (dw, dh) = (sw.div_ceil(2), sh.div_ceil(2));
        let got = golden_run(
            &blender,
            Kernel::GaussDownRgb,
            params(sw, sh, dw, dh),
            &[(1, src.clone())],
            2,
            &[],
            (dw * dh * 3) as usize,
        )?;
        let (want, _, _) = mirror_gauss_down_rgb(&src, sw, sh);
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "gauss_down_rgb diff {d} > {KERNEL_BAR}");

        // gauss_down_scalar
        let src = rng.fill((sw * sh) as usize);
        let got = golden_run(
            &blender,
            Kernel::GaussDownScalar,
            params(sw, sh, dw, dh),
            &[(1, src.clone())],
            2,
            &[],
            (dw * dh) as usize,
        )?;
        let (want, _, _) = mirror_gauss_down_scalar(&src, sw, sh);
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "gauss_down_scalar diff {d} > {KERNEL_BAR}");

        // bilinear_up_rgb (non-integer scale + exact-double scale)
        for (dw, dh) in [(11u32, 9u32), (sw * 2, sh * 2)] {
            let src = rng.fill((sw * sh * 3) as usize);
            let got = golden_run(
                &blender,
                Kernel::BilinearUpRgb,
                params(sw, sh, dw, dh),
                &[(1, src.clone())],
                2,
                &[],
                (dw * dh * 3) as usize,
            )?;
            let want = mirror_bilinear_up_rgb(&src, sw, sh, dw, dh);
            let d = max_abs_diff(&got, &want);
            assert!(
                d <= KERNEL_BAR,
                "bilinear_up_rgb {dw}x{dh} diff {d} > {KERNEL_BAR}"
            );
        }

        // blur5_sub_rgb (laplacian subtract)
        let (w, h) = (13u32, 9u32);
        let a = rng.fill((w * h * 3) as usize);
        let b = rng.fill((w * h * 3) as usize);
        let got = golden_run(
            &blender,
            Kernel::Blur5SubRgb,
            params(0, 0, w, h),
            &[(1, a.clone()), (2, b.clone())],
            3,
            &[],
            (w * h * 3) as usize,
        )?;
        let blur = mirror_blur5_rgb(&b, w, h, 1.0);
        let want: Vec<f32> = a.iter().zip(&blur).map(|(x, y)| x - y).collect();
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "blur5_sub_rgb diff {d} > {KERNEL_BAR}");

        // blur5_add_rgb (reconstruction add, dst += blur5(up)); dst is
        // binding 1, the upsampled source binding 2.
        let dst_init = rng.fill((w * h * 3) as usize);
        let up = rng.fill((w * h * 3) as usize);
        let got = golden_run(
            &blender,
            Kernel::Blur5AddRgb,
            params(0, 0, w, h),
            &[(2, up.clone())],
            1,
            &dst_init,
            (w * h * 3) as usize,
        )?;
        let blur = mirror_blur5_rgb(&up, w, h, 1.0);
        let want: Vec<f32> = dst_init.iter().zip(&blur).map(|(x, y)| x + y).collect();
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "blur5_add_rgb diff {d} > {KERNEL_BAR}");

        // blend_level: with and without scores; negative/zero weights exercise
        // the skip + zero-default paths.
        for has_scores in [false, true] {
            let (w, h, n) = (9u32, 7u32, 4u32);
            let px = (w * h) as usize;
            let stride_rgb_elems = (stride_rgb_bytes(u64::from(w * h)) / 4) as usize;
            let stride_scalar_elems = (stride_scalar_bytes(u64::from(w * h)) / 4) as usize;
            let mut lap = vec![0f32; n as usize * stride_rgb_elems];
            let mut wgt = vec![0f32; n as usize * stride_scalar_elems];
            let mut scores = vec![0f32; n as usize * stride_scalar_elems];
            for i in 0..n as usize {
                let l = rng.fill(px * 3);
                lap[i * stride_rgb_elems..i * stride_rgb_elems + px * 3].copy_from_slice(&l);
                let mut ww = rng.fill(px);
                if i == 1 {
                    // Force zeros and negatives into one weight tile.
                    for (p, w) in ww.iter_mut().enumerate() {
                        if p % 5 == 0 {
                            *w = 0.0;
                        } else if p % 7 == 0 {
                            *w = -0.5;
                        }
                    }
                }
                wgt[i * stride_scalar_elems..i * stride_scalar_elems + px].copy_from_slice(&ww);
                let mut ss = rng.fill(px);
                if has_scores && i == 2 {
                    for (p, s) in ss.iter_mut().enumerate() {
                        if p % 3 == 0 {
                            *s = -1.0;
                        }
                    }
                }
                scores[i * stride_scalar_elems..i * stride_scalar_elems + px].copy_from_slice(&ss);
            }
            let got = golden_run(
                &blender,
                Kernel::BlendLevel,
                blend_level_params(w * h, n, has_scores, w, h),
                &[(1, lap.clone()), (2, wgt.clone()), (3, scores.clone())],
                4,
                &[],
                px * 3,
            )?;
            // f64 mirror of the per-level blend.
            let mut accw = vec![0f64; px];
            let mut acc = vec![0f64; px * 3];
            for i in 0..n as usize {
                for p in 0..px {
                    let mut wv = f64::from(wgt[i * stride_scalar_elems + p].max(0.0));
                    if has_scores {
                        wv *= f64::from(scores[i * stride_scalar_elems + p].max(0.0));
                    }
                    if wv <= 0.0 {
                        continue;
                    }
                    accw[p] += wv;
                    for c in 0..3 {
                        acc[p * 3 + c] += f64::from(lap[i * stride_rgb_elems + p * 3 + c]) * wv;
                    }
                }
            }
            let want: Vec<f32> = (0..px * 3)
                .map(|p| {
                    if accw[p / 3] > 1e-12 {
                        (acc[p] / accw[p / 3]) as f32
                    } else {
                        0.0
                    }
                })
                .collect();
            let d = max_abs_diff(&got, &want);
            assert!(
                d <= KERNEL_BAR,
                "blend_level (scores={has_scores}) diff {d} > {KERNEL_BAR}"
            );
        }

        // apply_validity: the coverage-convention clip — weight 0 where the
        // validity plane is 0, weight kept verbatim elsewhere (a 0/1 plane
        // also satisfies the older multiply reading; the SOFT case is pinned
        // separately below). Binding 1 = the validity plane (read), binding
        // 2 = the weight plane (masked in place). The kernel is z-extended
        // over image planes; the golden harness dispatches z=1, so one plane
        // is verified per run.
        {
            let (w, h) = (11u32, 7u32);
            let px = (w * h) as usize;
            let stride_elems = (stride_scalar_bytes(u64::from(w * h)) / 4) as usize;
            let wgt: Vec<f32> = (0..px).map(|p| 0.25 + 0.5 * (p % 7) as f32 / 7.0).collect();
            let validity: Vec<f32> = (0..px)
                .map(|p| if p % 3 == 0 { 0.0 } else { 1.0 })
                .collect();
            let got = golden_run(
                &blender,
                Kernel::ApplyValidity,
                BlendParams {
                    dst_w: w,
                    dst_h: h,
                    n_images: 1,
                    stride_scalar: stride_elems as u32,
                    ..Default::default()
                },
                &[(1, validity.clone())],
                2,
                &wgt,
                wgt.len(),
            )?;
            let want: Vec<f32> = wgt.iter().zip(&validity).map(|(wv, v)| wv * v).collect();
            let d = max_abs_diff(&got, &want);
            assert!(d <= KERNEL_BAR, "apply_validity diff {d} > {KERNEL_BAR}");
        }
        Ok(())
    }

    /// Anti-vacuous vs the OLD `apply_validity_scalar`, which MULTIPLIED the
    /// weight by the validity value and therefore scaled soft masks on the
    /// GPU only (the CPU `softened_weights` clip is "zero iff 0, else keep
    /// verbatim" for ANY nonzero u8). A plane with 0.0 / 0.5 / 1.0 entries
    /// must come back with the 0.5-entry weights UNCHANGED (old kernel:
    /// halved) and the 0-entries zeroed — the assertion below fails against
    /// the multiply kernel.
    pub fn gpu_blend_apply_validity_soft_mask_matches_cpu() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let blender = GpuMultiBandBlender::new(device, queue)?;

        let (w, h) = (11u32, 7u32);
        let px = (w * h) as usize;
        let stride_elems = (stride_scalar_bytes(u64::from(w * h)) / 4) as usize;
        let wgt: Vec<f32> = (0..px).map(|p| 0.25 + 0.5 * (p % 7) as f32 / 7.0).collect();
        // Cycle the validity plane through 0 / soft (0.5) / 1 entries.
        let validity: Vec<f32> = (0..px).map(|p| (p % 3) as f32 * 0.5).collect();
        let got = golden_run(
            &blender,
            Kernel::ApplyValidity,
            BlendParams {
                dst_w: w,
                dst_h: h,
                n_images: 1,
                stride_scalar: stride_elems as u32,
                ..Default::default()
            },
            &[(1, validity.clone())],
            2,
            &wgt,
            wgt.len(),
        )?;
        // CPU reference: `softened_weights` — zero iff validity == 0.
        let want: Vec<f32> = wgt
            .iter()
            .zip(&validity)
            .map(|(&wv, &v)| if v == 0.0 { 0.0 } else { wv })
            .collect();
        let d = max_abs_diff(&got, &want);
        assert!(
            d <= KERNEL_BAR,
            "apply_validity soft mask: gpu vs cpu clip {d} > {KERNEL_BAR}"
        );
        // Discrimination: the old multiply behavior differs by ~50% on the
        // soft entries — far beyond the bar.
        let old_behavior: Vec<f32> = wgt.iter().zip(&validity).map(|(wv, v)| wv * v).collect();
        let d_old = max_abs_diff(&want, &old_behavior);
        assert!(
            d_old > KERNEL_BAR,
            "fixture does not discriminate: cpu clip vs old multiply diff {d_old} <= {KERNEL_BAR}"
        );
        Ok(())
    }

    #[test]
    fn gpu_blend_apply_validity_soft_mask_gate() {
        let res = gpu_blend_apply_validity_soft_mask_matches_cpu();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu blend soft-validity gate failed: {msg}");
        }
    }

    /// f64 box blur exactly like `aurastitch_core::blend::soften_weights`
    /// (clamped edges, horizontal pass then vertical pass; same mirror as
    /// `fusion_multires::tests::mirror_soften`).
    fn mirror_soften(weights: &[f32], w: usize, h: usize, radius: u32) -> Vec<f32> {
        if radius == 0 {
            return weights.to_vec();
        }
        let r = radius as usize;
        let window = 2 * r + 1;
        let window_f = window as f64;
        let mut tmp = vec![0.0f64; w * h];
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let mut acc = 0.0f64;
                for dx in -(r as i32)..=(r as i32) {
                    let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    acc += weights[row + sx] as f64;
                }
                tmp[row + x] = acc / window_f;
            }
        }
        let mut out = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0f64;
                for dy in -(r as i32)..=(r as i32) {
                    let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    acc += tmp[sy * w + x];
                }
                out[y * w + x] = (acc / window_f) as f32;
            }
        }
        out
    }

    /// Shorter-than-n validity set through `blend_tile_prepared`: the CPU
    /// clips PER IMAGE (`softened_weights` uses `v.get(i)`; a missing image
    /// is fully valid), while the OLD GPU dropped the whole set when
    /// `v.len() < n` — skipping the clip for every image. The fixture gives
    /// the first two images disjoint supports with softening across the
    /// seam and clips them with per-image masks; the third image is absent
    /// from the set. The expected output is the f64 mirror run on the
    /// in-test CPU-softened + per-image-clipped weights.
    pub fn gpu_blend_prepared_short_validity_set_clips_per_image() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuMultiBandBlender::new(device, queue)?;

        let (w, h, n, levels, radius) = (64u32, 32u32, 3usize, 5u32, 6u16);
        let px0 = (w * h) as usize;
        blender.ensure_capacity(n, w, h, levels, false)?;

        // Image 0 owns the left half, image 1 the right half; image 2 has
        // zero raw weight (it exists to make the validity set shorter than
        // n meaningful while contributing nothing either way).
        let image_tiles: Vec<Vec<f32>> = vec![
            vec![0.2f32; px0 * 3],
            vec![0.8f32; px0 * 3],
            vec![0.5f32; px0 * 3],
        ];
        let seam = (w / 2) as usize;
        let mut weight_tiles: Vec<Vec<f32>> = vec![vec![0.0f32; px0]; n];
        let mut validity: Vec<Vec<u8>> = vec![vec![1u8; px0]; 2];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = y * w as usize + x;
                if x < seam {
                    weight_tiles[0][p] = 1.0;
                } else {
                    weight_tiles[1][p] = 1.0;
                    // Clip image 1 on the LEFT of the seam; image 0's mask
                    // already excludes the right half implicitly (raw weight
                    // 0 there) — still record it so both masks are explicit.
                    validity[1][p] = 0;
                }
            }
        }
        for y in 0..h as usize {
            for x in seam..w as usize {
                let p = y * w as usize + x;
                validity[0][p] = 0;
            }
        }

        let inputs = PreparedTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: None,
            validity_tiles: Some(&validity),
            feather_radius: radius,
        };
        let got = blender.blend_tile_prepared(&inputs)?;

        // Expected: CPU soften (f64) + per-image clip (image 2 missing from
        // the set = unclipped), then the f64 multiband mirror on those
        // prepared weights.
        let clipped: Vec<Vec<f32>> = (0..n)
            .map(|i| {
                let softened =
                    mirror_soften(&weight_tiles[i], w as usize, h as usize, u32::from(radius));
                match validity.get(i) {
                    Some(v) => softened
                        .iter()
                        .zip(v.iter())
                        .map(|(&wv, &valid)| if valid == 0 { 0.0 } else { wv })
                        .collect(),
                    None => softened,
                }
            })
            .collect();
        let expected_inputs = BlendTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &clipped,
            score_tiles: None,
        };
        let want = mirror_multiband_tile(&expected_inputs, levels, 1.0);
        let d = max_abs_diff(&got, &want);
        assert!(
            d <= KERNEL_BAR,
            "short validity set: gpu vs per-image-clipped mirror {d} > {KERNEL_BAR}"
        );

        // Anti-vacuous: the UNCLIPPED soften (what the old dropped-set
        // behavior effectively computed) must separate from the clipped
        // expectation beyond the bar across the seam band.
        let unclipped: Vec<Vec<f32>> = (0..n)
            .map(|i| mirror_soften(&weight_tiles[i], w as usize, h as usize, u32::from(radius)))
            .collect();
        let unclipped_inputs = BlendTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &unclipped,
            score_tiles: None,
        };
        let want_unclipped = mirror_multiband_tile(&unclipped_inputs, levels, 1.0);
        let d_disc = max_abs_diff(&want, &want_unclipped);
        assert!(
            d_disc > KERNEL_BAR,
            "fixture does not discriminate: clipped vs unclipped diff {d_disc} <= {KERNEL_BAR}"
        );
        Ok(())
    }

    #[test]
    fn gpu_blend_prepared_short_validity_set_gate() {
        let res = gpu_blend_prepared_short_validity_set_clips_per_image();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu blend short-validity gate failed: {msg}");
        }
    }

    /// Full-tile golden: `blend_tile` vs the exact CPU-semantics f64 mirror,
    /// plus run-to-run byte determinism including a different-shape tile in
    /// between (state-pollution check on the reused capacity buffers).
    pub fn gpu_blend_tile_matches_f64_mirror_and_is_deterministic() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuMultiBandBlender::new(device, queue)?;

        let (mut rng, w, h, n, levels) = (Lcg(0xDEADBEEF), 37u32, 23u32, 3usize, 5u32);
        let px0 = (w * h) as usize;
        let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0 * 3)).collect();
        let weight_tiles: Vec<Vec<f32>> = (0..n)
            .map(|i| {
                let mut t = rng.fill(px0);
                if i == 0 {
                    for (p, v) in t.iter_mut().enumerate() {
                        if p % 4 == 0 {
                            *v = 0.0;
                        } else if p % 11 == 0 {
                            *v = -1.0;
                        }
                    }
                }
                t
            })
            .collect();
        let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();

        let inputs = BlendTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
        };
        blender.ensure_capacity(n, w, h, levels, true)?;
        let gpu_out = blender.blend_tile(&inputs)?;
        let want = mirror_multiband_tile(&inputs, levels, 1.0);
        let d = max_abs_diff(&gpu_out, &want);
        assert!(
            d <= KERNEL_BAR,
            "gpu blend tile vs f64 mirror: {d} > {KERNEL_BAR}"
        );

        // No-scores path (uses the dummy score binding).
        let inputs_nos = BlendTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: None,
        };
        let got = blender.blend_tile(&inputs_nos)?;
        let want = mirror_multiband_tile(&inputs_nos, levels, 1.0);
        let d = max_abs_diff(&got, &want);
        assert!(
            d <= KERNEL_BAR,
            "gpu blend tile (no scores): {d} > {KERNEL_BAR}"
        );

        // 1x1 tile edge case (degenerate pyramid).
        let inputs_px = BlendTileInputs {
            tile_w: 1,
            tile_h: 1,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
        };
        let got = blender.blend_tile(&inputs_px)?;
        let want = mirror_multiband_tile(&inputs_px, levels, 1.0);
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "gpu blend 1x1 tile: {d} > {KERNEL_BAR}");

        // Determinism: same tile after shape churn (different tile sizes
        // exercise the reused capacity buffers) must be byte-identical.
        let run1 = blender.blend_tile(&inputs)?;
        let _ = blender.blend_tile(&inputs_px)?;
        let (mut rng2, w2, h2) = (Lcg(0xABCDEF), 24u32, 31u32);
        let px2 = (w2 * h2) as usize;
        let inputs2 = BlendTileInputs {
            tile_w: w2,
            tile_h: h2,
            image_tiles_rgb: &(0..n).map(|_| rng2.fill(px2 * 3)).collect::<Vec<_>>(),
            weight_tiles: &(0..n).map(|_| rng2.fill(px2)).collect::<Vec<_>>(),
            score_tiles: Some(&(0..n).map(|_| rng2.fill(px2)).collect::<Vec<_>>()),
        };
        let _ = blender.blend_tile(&inputs2)?;
        let run2 = blender.blend_tile(&inputs)?;
        assert_eq!(
            bytemuck::cast_slice::<f32, u8>(&run1),
            bytemuck::cast_slice::<f32, u8>(&run2),
            "gpu blend must be run-to-run byte-deterministic"
        );
        Ok(())
    }

    /// Anti-vacuous: prove the 1e-3 gate actually discriminates. The GPU
    /// output must sit within the bar of the correct mirror, and clearly
    /// OUTSIDE the bar of (a) a perturbed-blur mirror and (b) a naive
    /// single-level weighted average — i.e. a kernel or ordering regression
    /// would trip the golden loudly.
    pub fn gpu_blend_anti_vacuous_gate() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuMultiBandBlender::new(device, queue)?;

        let (mut rng, w, h, n, levels) = (Lcg(0xC0FFEE), 41u32, 27u32, 3usize, 4u32);
        let px0 = (w * h) as usize;
        // High-frequency fixture: the pyramid construction must matter.
        let image_tiles: Vec<Vec<f32>> = (0..n)
            .map(|i| {
                (0..px0 * 3)
                    .map(|p| {
                        let hf = if (p / 3 + i) % 2 == 0 { 1.2 } else { -1.2 };
                        hf * 0.5 + rng.next_f32() * 0.1
                    })
                    .collect()
            })
            .collect();
        let weight_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
        let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
        let inputs = BlendTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
        };
        blender.ensure_capacity(n, w, h, levels, true)?;
        let gpu_out = blender.blend_tile(&inputs)?;

        let correct = mirror_multiband_tile(&inputs, levels, 1.0);
        let d_correct = max_abs_diff(&gpu_out, &correct);
        assert!(
            d_correct <= KERNEL_BAR,
            "correct mirror outside bar: {d_correct} > {KERNEL_BAR}"
        );

        // (a) Perturbed blur kernel (all taps scaled 1.02): a real kernel
        // regression of that size must exceed the bar.
        let wrong_blur = mirror_multiband_tile(&inputs, levels, 1.02);
        let d_blur = max_abs_diff(&gpu_out, &wrong_blur);
        assert!(
            d_blur > KERNEL_BAR * 2.0,
            "perturbed-blur mirror indistinguishable from correct ({d_blur}) — gate would be vacuous"
        );

        // (b) Naive single-level weighted average (no pyramid): the golden
        // must be sensitive to the multiband structure itself.
        let mut naive = vec![0f64; px0 * 3];
        let mut wsum = vec![0f64; px0];
        for i in 0..n {
            for p in 0..px0 {
                let wv =
                    f64::from(weight_tiles[i][p].max(0.0)) * f64::from(score_tiles[i][p].max(0.0));
                if wv <= 0.0 {
                    continue;
                }
                wsum[p] += wv;
                for c in 0..3 {
                    naive[p * 3 + c] += f64::from(image_tiles[i][p * 3 + c]) * wv;
                }
            }
        }
        let naive: Vec<f32> = (0..px0 * 3)
            .map(|p| {
                if wsum[p / 3] > 1e-12 {
                    (naive[p] / wsum[p / 3]) as f32
                } else {
                    0.0
                }
            })
            .collect();
        let d_naive = max_abs_diff(&gpu_out, &naive);
        assert!(
            d_naive > KERNEL_BAR * 5.0,
            "naive average indistinguishable from multiband ({d_naive}) — gate would be vacuous"
        );
        Ok(())
    }

    /// Perf smoke (blender level): GPU tile vs the CPU-mirror pipeline on a
    /// representative desktop work tile. The authoritative CPU-vs-GPU
    /// measurement (real `MultiBandBlender`) lives in
    /// `aurastitch-core/tests/gpu_parity.rs`; this one keeps a same-build
    /// sanity ratio and prints both timings.
    pub fn gpu_blend_tile_perf_smoke() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuMultiBandBlender::new(device, queue)?;

        let (mut rng, w, h, n, levels) = (Lcg(0x5EED), 512u32, 512u32, 4usize, 5u32);
        let px0 = (w * h) as usize;
        let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0 * 3)).collect();
        let weight_tiles: Vec<Vec<f32>> = (0..n)
            .map(|_| {
                (0..px0)
                    .map(|p| if p % 16 == 0 { 0.0 } else { 0.5 })
                    .collect()
            })
            .collect();
        let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
        let inputs = BlendTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
        };
        blender.ensure_capacity(n, w, h, levels, true)?;

        // Warmup (pipeline/shader compilation caches).
        let _ = blender.blend_tile(&inputs)?;

        let gpu_started = std::time::Instant::now();
        for _ in 0..3 {
            let _ = blender.blend_tile(&inputs)?;
        }
        let gpu_elapsed = gpu_started.elapsed();

        let cpu_started = std::time::Instant::now();
        let _ = mirror_multiband_tile(&inputs, levels, 1.0);
        let _ = mirror_multiband_tile(&inputs, levels, 1.0);
        let _ = mirror_multiband_tile(&inputs, levels, 1.0);
        let cpu_elapsed = cpu_started.elapsed();

        println!(
            "gpu blend perf smoke ({w}x{h} tile, {n} images, {levels} levels): \
             gpu 3 tiles {:?} ({:?}/tile), cpu-mirror 3 tiles {:?} ({:?}/tile)",
            gpu_elapsed,
            gpu_elapsed / 3,
            cpu_elapsed,
            cpu_elapsed / 3,
        );
        // Smoke bound only: the GPU stage must not be a catastrophic
        // regression vs the CPU-mirror math on this host (real gate in core).
        assert!(
            gpu_elapsed.as_secs_f64() <= cpu_elapsed.as_secs_f64() * 3.0 + 0.5,
            "gpu blend unexpectedly slow: gpu {gpu_elapsed:?} vs cpu-mirror {cpu_elapsed:?}"
        );
        Ok(())
    }

    /// Coverage-convention regression (device side): two identical
    /// constant 0.5 sources with crossfade weights, full-coverage validity
    /// and an ACTIVE feather radius must blend to exactly 0.5 through the
    /// prepared path (device soften -> validity clip -> pyramid -> blend).
    /// Independent geometric expectation (constant fields), not parity with
    /// the CPU: a shared wrong operator would pass parity.
    pub fn gpu_blend_prepared_flat_field_is_constant() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuMultiBandBlender::new(device, queue)?;

        let (w, h, n, levels) = (256u32, 64u32, 2usize, 6u32);
        let px0 = (w * h) as usize;
        blender.ensure_capacity(n, w, h, levels, false)?;

        for crossfade in [false, true] {
            let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| vec![0.5f32; px0 * 3]).collect();
            let mut weight_tiles: Vec<Vec<f32>> = vec![vec![0.0f32; px0]; n];
            let validity: Vec<Vec<u8>> = vec![vec![1u8; px0]; n];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let p = y * w as usize + x;
                    let raw = if crossfade {
                        ((x as f32 - 124.0) / 8.0).clamp(0.0, 1.0)
                    } else if x < w as usize / 2 {
                        1.0
                    } else {
                        0.0
                    };
                    weight_tiles[0][p] = raw;
                    weight_tiles[1][p] = 1.0 - raw;
                }
            }
            let inputs = PreparedTileInputs {
                tile_w: w,
                tile_h: h,
                image_tiles_rgb: &image_tiles,
                weight_tiles: &weight_tiles,
                score_tiles: None,
                validity_tiles: Some(&validity),
                feather_radius: 8,
            };
            let got = blender.blend_tile_prepared(&inputs)?;
            let vals: &[f32] = &got;
            let min = vals.iter().copied().fold(f32::INFINITY, f32::min);
            let max = vals.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let tol = 1.0 / 1024.0;
            assert!(
                (min - 0.5).abs() <= tol && (max - 0.5).abs() <= tol,
                "crossfade={crossfade}: gpu flat field min={min} max={max}, expected 0.5 ± {tol}"
            );
        }
        Ok(())
    }
}
