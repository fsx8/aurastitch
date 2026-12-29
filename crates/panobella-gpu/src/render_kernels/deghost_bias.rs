//! GPU port of the deghost bias consensus stages (ADR-0029 wave-2 residual —
//! the last deferred streaming kernel).
//!
//! Mirrors the CPU reference `crates/panobella-core/src/deghost/mod.rs`,
//! `DeghostBias` post-gather stages inside `compute_deghost_bias` (now
//! `finish_deghost_bias` after the byte-identical gather/finish split):
//! per-pixel median + deviation consensus (`:412-438`), Sobel texture gate on
//! the median signal (`:441-452`, `sobel_grad_mag` `:234-259`), threshold
//! normalization (`:454-458`) and the separable clamp-to-edge box blur
//! (`box_blur_1ch` `:261-302`). One bounded dispatch per stage
//! (`median_deviate`, `texture_gate`, `blur_h`, `blur_v`), 16x16 workgroups
//! over the ghost grid.
//!
//! * Parity bound (the contract that is provable, and the one that matters):
//!   the selection outputs — `median`, `ghost_raw` and `preferred_label` —
//!   are exact element selections over the uploaded f32 values (no
//!   arithmetic), so the gates assert them **bitwise-equal** to the CPU
//!   mirror, ties included (upper median `sorted[n/2]`; preferred =
//!   strict-minimum deviation scan in ascending image order, ties to the
//!   lowest image index, mirroring the CPU's stable `sort_by`). The float
//!   outputs — `dev` (f32 `abs`/sub rounding) and `ghost` (the box-blur
//!   accumulator, f64 on CPU / f32 here) — are gated at the 1e-3 linear bar
//!   vs an f64 CPU mirror; measured ~1e-6. Because the seam consumer reads
//!   `preferred_label` exactly and `dev`/`ghost` as costs scaled by
//!   `bias_weight` (default 1.0) against a 0.15 threshold, the provable
//!   downstream contract for a CPU-gather + GPU-consensus wiring is:
//!   identical hard-mode label decisions everywhere, and soft-mode cost
//!   deltas bounded by `bias_weight * 1e-3` — no label flip except at exact
//!   cost ties, where either choice is equivalent by symmetry.
//! * Determinism: fixed-stencil per-pixel math over read-only inputs, one
//!   writer per output element, no atomics; insertion sorts are sequential
//!   and branch-deterministic. Bitwise stable run-to-run on a given adapter
//!   (asserted by a gate).
//! * Integration point (wiring ticket): the deghost call site is
//!   `crates/panobella-pipeline/src/lib.rs:3217`
//!   (`Pipeline::compute_deghost_bias`, calling
//!   `panobella_core::deghost::compute_deghost_bias` at `:3282`). With the
//!   byte-identical gather/finish split now in core, the narrow wiring is:
//!   call `gather_deghost_lumas` (CPU, unchanged), then when GPU-prefer is on
//!   and the maps shape is supported (n <= [`MAX_DEGHOST_PLANES`], radius <=
//!   [`MAX_DEGHOST_BLUR_RADIUS`]) upload the flat lumas/vis maps and run
//!   [`DeghostBias::compute`], falling back to
//!   `panobella_core::deghost::finish_deghost_bias` on any `Err` (and when
//!   disabled or on CPU path, exactly as today). Field mapping:
//!   `min_views = params.min_views as u32` (0 is accepted: the kernel floors
//!   the cull check at 1 view exactly like the CPU's ADR-0033 zero-visibility
//!   guard, so zero-visibility pixels produce the canonical skip state —
//!   byte-for-byte the CPU's output for that shape), `dev_max =
//!   params.dev_max.max(1e-6)`,
//!   `texture_grad_min = params.texture_grad_min.max(0.0)`,
//!   `threshold = params.threshold.max(1e-6)`, `smooth_radius =
//!   params.smooth_radius` (pre-`max()`ed effective values, matching the
//!   CPU's per-use clamps). Telemetry under the ADR-0027 contract (e.g.
//!   `QualityRenderDiagnostics.gpu_deghost`); note the pipeline JSON-caches
//!   the bias (`key_for_deghost`), so a wired GPU path must either fold a
//!   backend marker into that key or accept cross-backend cache hits with
//!   the parity residual above.
//!
//! Deferred (measured): the projection/gather stage (`deghost/mod.rs:351-405`)
//! stays on the CPU — it is the f64 output-projection surface (10
//! `Projection` variants with per-projection compression settings, transverse
//! / stereographic wrappers, crop/view offsets, global rotation) times the
//! input lens dispatch (pinhole+radtan / equidistant fisheye) plus viewpoint
//! translations, `LocalWarpSet` displacement and per-image masks. Porting it
//! is a warp-surface rewrite, not a focused kernel; an f32 gather would also
//! move luma values at warp-kernel tolerance (~2.5e-4, more through the
//! fisheye `acos`), which the selection outputs amplify into preferred-label
//! flips — the bitwise contract above could not be kept. Reopen only if a
//! profile shows the gather dominating a render with deghost enabled at
//! higher `ghost_res`.

use wgpu::util::DeviceExt as _;

const DEGHOST_WGSL: &str = include_str!("../shaders/deghost_bias.wgsl");

/// Maximum image-plane count the kernels accept (local sort arrays are sized
/// for it). The CPU has no explicit bound; beyond this the runner returns
/// `Err` and callers fall back to the CPU stage.
pub const MAX_DEGHOST_PLANES: u32 = 32;

/// Maximum box-blur radius the kernels accept (129 taps per axis at worst).
pub const MAX_DEGHOST_BLUR_RADIUS: u32 = 64;

const WG: u32 = 16;

/// `preferred_label` sentinel for "fewer than `min_views` visible images"
/// (CPU: `u16::MAX`).
pub const PREFERRED_NONE: u16 = u16::MAX;

/// Caller-facing stage parameters. The `*_eff` fields must be pre-`max()`ed
/// exactly as the CPU computes them per use (`dev_max.max(1e-6)`,
/// `texture_grad_min.max(0.0)`, `threshold.max(1e-6)`); see the module docs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeghostBiasParams {
    /// `DeghostParams::min_views`. `0` means "no extra minimum" (CPU ADR-0033
    /// semantics): pixels with zero visible views keep the canonical skip
    /// state (all-zero maps + [`PREFERRED_NONE`]) because the kernel floors
    /// the cull check at 1 view, exactly like the CPU reference.
    pub min_views: u32,
    /// `DeghostParams::dev_max.max(1e-6)`.
    pub dev_max_eff: f32,
    /// `DeghostParams::texture_grad_min.max(0.0)`.
    pub texture_grad_min_eff: f32,
    /// `DeghostParams::threshold.max(1e-6)`.
    pub threshold_eff: f32,
    /// `DeghostParams::smooth_radius`.
    pub smooth_radius: u32,
}

/// C-layout mirror of the WGSL `DeghostParams` uniform.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct DeghostUniform {
    gw: u32,
    gh: u32,
    n: u32,
    min_views: u32,
    dev_max_eff: f32,
    texture_grad_min_eff: f32,
    threshold_eff: f32,
    radius: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    _pad3: u32,
}

unsafe impl bytemuck::Zeroable for DeghostUniform {}
unsafe impl bytemuck::Pod for DeghostUniform {}

/// Flat ghost-grid input maps (CPU shape `Vec<Vec<_>>` per image, plane-major
/// here: plane `i` occupies `[i*len, (i+1)*len)` with `len = gw*gh`).
pub struct DeghostBiasGpuInput<'a> {
    /// Ghost grid width (CPU: `DeghostBias.w` / gather `gw`).
    pub gw: u32,
    /// Ghost grid height (CPU: `DeghostBias.h` / gather `gh`).
    pub gh: u32,
    /// Per-image linear luminance planes, `n * gw * gh` f32 values.
    pub lumas: &'a [f32],
    /// Per-image visibility flags, `n * gw * gh` values; any nonzero counts
    /// as visible (CPU stores 0/1 u8).
    pub vis: &'a [u8],
    pub params: DeghostBiasParams,
}

/// Consensus-stage outputs (plane-major, mirroring `DeghostBias`).
pub struct DeghostBiasGpuOutput {
    /// Per-pixel consensus luminance (CPU local `median` map; the Sobel gate
    /// input).
    pub median: Vec<f32>,
    /// Winning image index per pixel, [`PREFERRED_NONE`] when culled
    /// (CPU `DeghostBias.preferred_label`).
    pub preferred: Vec<u16>,
    /// Per-image clamped deviations, `n * gw * gh` (CPU `DeghostBias.dev`).
    pub dev: Vec<f32>,
    /// Unclamped 75th-percentile deviation map before normalization/gating
    /// (CPU local `ghost_raw`).
    pub ghost_raw: Vec<f32>,
    /// Normalized, gated, box-blurred ghost probability in [0, 1]
    /// (CPU `DeghostBias.ghost`).
    pub ghost: Vec<f32>,
}

/// Deghost consensus-stage runner (4 pipelines, one bind group, one submit).
pub struct DeghostBias {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline_median: wgpu::ComputePipeline,
    pipeline_gate: wgpu::ComputePipeline,
    pipeline_blur_h: wgpu::ComputePipeline,
    pipeline_blur_v: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
}

impl DeghostBias {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> anyhow::Result<Self> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("deghost_bias_wgsl"),
            source: wgpu::ShaderSource::Wgsl(DEGHOST_WGSL.into()),
        });

        // 8 storage bindings + 1 uniform: exactly the default
        // max_storage_buffers_per_shader_stage limit of 8.
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("deghost_bias_bgl"),
            entries: &[
                storage_entry(0, true),  // lumas
                storage_entry(1, true),  // vis
                storage_entry(2, false), // median
                storage_entry(3, false), // preferred
                storage_entry(4, false), // dev
                storage_entry(5, false), // ghost_raw
                storage_entry(6, false), // ghost_tmp
                storage_entry(7, false), // ghost
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("deghost_bias_pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let make_pipeline = |label: &'static str, entry: &'static str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipeline_median = make_pipeline("deghost_median_pipeline", "median_deviate");
        let pipeline_gate = make_pipeline("deghost_gate_pipeline", "texture_gate");
        let pipeline_blur_h = make_pipeline("deghost_blur_h_pipeline", "blur_h");
        let pipeline_blur_v = make_pipeline("deghost_blur_v_pipeline", "blur_v");

        Ok(Self {
            device,
            queue,
            pipeline_median,
            pipeline_gate,
            pipeline_blur_h,
            pipeline_blur_v,
            bgl,
        })
    }

    /// Run the consensus stages over gathered luminance/visibility maps.
    /// Validates every shape/limit host-side and returns `Err` (→ clean CPU
    /// fallback at the call site) on any unsupported input.
    pub fn compute(&self, input: &DeghostBiasGpuInput<'_>) -> anyhow::Result<DeghostBiasGpuOutput> {
        let DeghostBiasGpuInput {
            gw,
            gh,
            lumas,
            vis,
            params,
        } = *input;
        anyhow::ensure!(
            gw >= 1 && gh >= 1,
            "deghost grid must be non-empty (gw={gw}, gh={gh})"
        );
        let len = (gw as usize).saturating_mul(gh as usize);
        let n = (lumas.len() / len).max(1);
        anyhow::ensure!(
            (1..=MAX_DEGHOST_PLANES as usize).contains(&n),
            "deghost plane count {n} outside 1..={MAX_DEGHOST_PLANES}"
        );
        anyhow::ensure!(
            lumas.len() == len * n && vis.len() == len * n,
            "deghost map lengths must be n*gw*gh = {} (lumas {}, vis {})",
            len * n,
            lumas.len(),
            vis.len()
        );
        // `min_views == 0` is a valid CPU shape (ADR-0033: no extra minimum —
        // zero-visibility pixels keep the skip state), and the WGSL mirrors it
        // with the same 1-view floor, so it is accepted here like every other
        // semantic parameter. `Err` stays reserved for inputs the kernels
        // physically cannot run (plane cap, buffer size, dispatch limits,
        // blur radius) — those are what the CPU fallback contract covers.
        anyhow::ensure!(
            params.smooth_radius <= MAX_DEGHOST_BLUR_RADIUS,
            "deghost blur radius {} > {MAX_DEGHOST_BLUR_RADIUS}",
            params.smooth_radius
        );

        let limits = self.device.limits();
        let max_storage = limits.max_storage_buffer_binding_size as usize;
        let plane_bytes = len * 4;
        anyhow::ensure!(
            plane_bytes * n <= max_storage && plane_bytes <= max_storage,
            "deghost buffers exceed max_storage_buffer_binding_size"
        );
        let wgs_x = gw.div_ceil(WG);
        let wgs_y = gh.div_ceil(WG);
        anyhow::ensure!(
            wgs_x <= limits.max_compute_workgroups_per_dimension
                && wgs_y <= limits.max_compute_workgroups_per_dimension,
            "deghost dispatch exceeds max_compute_workgroups_per_dimension"
        );

        let vis_u32: Vec<u32> = vis.iter().map(|&v| u32::from(v != 0)).collect();
        let uniform = DeghostUniform {
            gw,
            gh,
            n: n as u32,
            min_views: params.min_views,
            dev_max_eff: params.dev_max_eff,
            texture_grad_min_eff: params.texture_grad_min_eff,
            threshold_eff: params.threshold_eff,
            radius: params.smooth_radius,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
            _pad3: 0,
        };

        let lumas_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("deghost_lumas_buf"),
                contents: bytemuck::cast_slice(lumas),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let vis_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("deghost_vis_buf"),
                contents: bytemuck::cast_slice(&vis_u32),
                usage: wgpu::BufferUsages::STORAGE,
            });
        // wgpu zero-initializes buffers: exactly the CPU's pre-zero local
        // maps (median, dev, ghost_raw, ghost_tmp, ghost). The preferred
        // sentinel needs 0xFFFFFFFF, so that one buffer is created mapped.
        let preferred_init: Vec<u32> = vec![u32::MAX; len];
        let median_buf = self.storage_buffer("deghost_median_buf", plane_bytes);
        let preferred_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("deghost_preferred_buf"),
                contents: bytemuck::cast_slice(&preferred_init),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            });
        let dev_buf = self.storage_buffer("deghost_dev_buf", plane_bytes * n);
        let ghost_raw_buf = self.storage_buffer("deghost_ghost_raw_buf", plane_bytes);
        let ghost_tmp_buf = self.storage_buffer("deghost_ghost_tmp_buf", plane_bytes);
        let ghost_buf = self.storage_buffer("deghost_ghost_buf", plane_bytes);
        let uniform_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("deghost_uniform_buf"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("deghost_bias_bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: lumas_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: vis_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: median_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: preferred_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: dev_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: ghost_raw_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: ghost_tmp_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: ghost_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: uniform_buf.as_entire_binding(),
                },
            ],
        });

        // Readback staging: median | preferred | dev | ghost_raw | ghost —
        // (4 + n) f32-sized planes total.
        let dev_bytes = plane_bytes * n;
        let staging_bytes = ((4 + n) * plane_bytes) as u64;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("deghost_readback"),
            size: staging_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let off_median: u64 = 0;
        let off_preferred = plane_bytes as u64;
        let off_dev = off_preferred + 4 * len as u64;
        let off_ghost_raw = off_dev + dev_bytes as u64;
        let off_ghost = off_ghost_raw + plane_bytes as u64;

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("deghost_encoder"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("deghost_median_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline_median);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wgs_x, wgs_y, 1);
        }
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("deghost_gate_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline_gate);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wgs_x, wgs_y, 1);
        }
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("deghost_blur_h_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline_blur_h);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wgs_x, wgs_y, 1);
        }
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("deghost_blur_v_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline_blur_v);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wgs_x, wgs_y, 1);
        }
        enc.copy_buffer_to_buffer(&median_buf, 0, &readback, off_median, plane_bytes as u64);
        enc.copy_buffer_to_buffer(&preferred_buf, 0, &readback, off_preferred, 4 * len as u64);
        enc.copy_buffer_to_buffer(&dev_buf, 0, &readback, off_dev, dev_bytes as u64);
        enc.copy_buffer_to_buffer(
            &ghost_raw_buf,
            0,
            &readback,
            off_ghost_raw,
            plane_bytes as u64,
        );
        enc.copy_buffer_to_buffer(&ghost_buf, 0, &readback, off_ghost, plane_bytes as u64);
        self.queue.submit(Some(enc.finish()));

        let data = map_read(&self.device, &readback, staging_bytes as usize)?;
        let f32_at = |byte_off: usize, floats: usize| {
            bytemuck::cast_slice::<u8, f32>(&data[byte_off..byte_off + floats * 4]).to_vec()
        };
        let median = f32_at(off_median as usize, len);
        let preferred_u32: Vec<u32> = {
            let bytes = &data[off_preferred as usize..off_preferred as usize + 4 * len];
            bytemuck::cast_slice(bytes).to_vec()
        };
        let mut preferred = Vec::with_capacity(len);
        for (p, v) in preferred_u32.into_iter().enumerate() {
            // The kernel's sentinel is the u32 bit pattern 0xFFFFFFFF (the
            // init fill / WGSL literal), mirroring the CPU's u16::MAX after
            // conversion.
            anyhow::ensure!(
                v == u32::MAX || (v as u64) < n as u64,
                "deghost kernel wrote invalid preferred label {v} at {p}"
            );
            preferred.push(v as u16);
        }
        let dev = f32_at(off_dev as usize, len * n);
        let ghost_raw = f32_at(off_ghost_raw as usize, len);
        let ghost = f32_at(off_ghost as usize, len);

        Ok(DeghostBiasGpuOutput {
            median,
            preferred,
            dev,
            ghost_raw,
            ghost,
        })
    }

    fn storage_buffer(&self, label: &'static str, byte_size: usize) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: byte_size as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    }
}

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn map_read(device: &wgpu::Device, buffer: &wgpu::Buffer, bytes: usize) -> anyhow::Result<Vec<u8>> {
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| anyhow::anyhow!("wgpu poll failed: {e:?}"))?;
    let map_res = rx
        .recv()
        .map_err(|_| anyhow::anyhow!("wgpu map_async callback dropped"))?;
    map_res.map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
    let data = slice
        .get_mapped_range()
        .map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
    let out = data.to_vec();
    drop(data);
    buffer.unmap();
    anyhow::ensure!(out.len() == bytes, "deghost readback length mismatch");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------------------------------------------
    // f64 CPU mirrors (the parity reference). These reimplement
    // deghost/mod.rs finish stages op-for-op at f64, lifted from the same
    // f32 inputs the GPU receives — the tonemap-module pattern.
    // ------------------------------------------------------------------

    /// Mirror of deghost/mod.rs:407-438 (median + deviation consensus).
    /// Returns (median, preferred, dev planes, ghost_raw). The cull check is
    /// floored at 1 view exactly like the CPU reference's ADR-0033
    /// zero-visibility guard (`values.len() < min_views.max(1)`), so
    /// `min_views == 0` behaves as "no extra minimum".
    fn median_deviate_f64(
        lumas: &[Vec<f64>],
        vis: &[Vec<u8>],
        min_views: usize,
        dev_max_eff: f64,
    ) -> (Vec<f64>, Vec<u16>, Vec<Vec<f64>>, Vec<f64>) {
        let n = lumas.len();
        let len = lumas[0].len();
        let mut median = vec![0.0f64; len];
        let mut preferred = vec![u16::MAX; len];
        let mut dev_maps = vec![vec![0.0f64; len]; n];
        let mut ghost_raw = vec![0.0f64; len];
        for p in 0..len {
            let mut values: Vec<(usize, f64)> = Vec::with_capacity(n);
            for i in 0..n {
                if vis[i][p] != 0 {
                    values.push((i, lumas[i][p]));
                }
            }
            if values.len() < min_views.max(1) {
                continue;
            }
            let mut sorted = values.iter().map(|(_, v)| *v).collect::<Vec<f64>>();
            sorted.sort_by(f64::total_cmp);
            let med = sorted[sorted.len() / 2];
            median[p] = med;

            let mut devs: Vec<(usize, f64)> =
                values.iter().map(|(i, v)| (*i, (*v - med).abs())).collect();
            devs.sort_by(|a, b| a.1.total_cmp(&b.1));
            preferred[p] = devs[0].0 as u16;
            for (i, d) in &devs {
                dev_maps[*i][p] = (*d).clamp(0.0, dev_max_eff);
            }
            let mut dev_only = devs.iter().map(|(_, d)| *d).collect::<Vec<f64>>();
            dev_only.sort_by(f64::total_cmp);
            let k = ((dev_only.len() * 3) / 4).min(dev_only.len().saturating_sub(1));
            ghost_raw[p] = dev_only[k];
        }
        (median, preferred, dev_maps, ghost_raw)
    }

    /// Mirror of deghost/mod.rs:234-259 + :441-452 (Sobel texture gate).
    fn texture_gate_f64(
        median: &[f64],
        gw: usize,
        gh: usize,
        preferred: &[u16],
        grad_min_eff: f64,
        ghost_raw: &mut [f64],
        dev: &mut [Vec<f64>],
    ) {
        let len = gw * gh;
        let mut grad = vec![0.0f64; len];
        for y in 0..gh {
            for x in 0..gw {
                let get = |xx: i64, yy: i64| -> f64 {
                    let cx = xx.clamp(0, gw as i64 - 1) as usize;
                    let cy = yy.clamp(0, gh as i64 - 1) as usize;
                    median[cy * gw + cx]
                };
                let gx = -get(x as i64 - 1, y as i64 - 1) + get(x as i64 + 1, y as i64 - 1)
                    - 2.0 * get(x as i64 - 1, y as i64)
                    + 2.0 * get(x as i64 + 1, y as i64)
                    - get(x as i64 - 1, y as i64 + 1)
                    + get(x as i64 + 1, y as i64 + 1);
                let gy = -get(x as i64 - 1, y as i64 - 1)
                    - 2.0 * get(x as i64, y as i64 - 1)
                    - get(x as i64 + 1, y as i64 - 1)
                    + get(x as i64 - 1, y as i64 + 1)
                    + 2.0 * get(x as i64, y as i64 + 1)
                    + get(x as i64 + 1, y as i64 + 1);
                grad[y * gw + x] = (gx * gx + gy * gy).sqrt();
            }
        }
        for p in 0..len {
            if preferred[p] == u16::MAX {
                continue;
            }
            if grad[p] < grad_min_eff {
                ghost_raw[p] = 0.0;
                for dev in dev.iter_mut() {
                    dev[p] = 0.0;
                }
            }
        }
    }

    /// Mirror of deghost/mod.rs:454-462 + box_blur_1ch :261-302.
    fn normalize_blur_f64(
        ghost_raw: &[f64],
        gw: usize,
        gh: usize,
        thr_eff: f64,
        radius: u32,
    ) -> Vec<f64> {
        let mut ghost: Vec<f64> = ghost_raw
            .iter()
            .map(|g| (g / thr_eff).clamp(0.0, 1.0))
            .collect();
        if radius == 0 {
            return ghost;
        }
        let r = radius as i64;
        let mut tmp = ghost.clone();
        for y in 0..gh {
            for x in 0..gw {
                let mut sum = 0.0f64;
                let mut cnt = 0.0f64;
                for dx in -r..=r {
                    let xx = (x as i64 + dx).clamp(0, gw as i64 - 1) as usize;
                    sum += tmp[y * gw + xx];
                    cnt += 1.0;
                }
                ghost[y * gw + x] = sum / cnt;
            }
        }
        tmp.copy_from_slice(&ghost);
        for y in 0..gh {
            for x in 0..gw {
                let mut sum = 0.0f64;
                let mut cnt = 0.0f64;
                for dy in -r..=r {
                    let yy = (y as i64 + dy).clamp(0, gh as i64 - 1) as usize;
                    sum += tmp[yy * gw + x];
                    cnt += 1.0;
                }
                ghost[y * gw + x] = (sum / cnt).clamp(0.0, 1.0);
            }
        }
        ghost
    }

    // ------------------------------------------------------------------
    // Test data
    // ------------------------------------------------------------------

    struct Stack {
        gw: u32,
        gh: u32,
        /// n planes of f32 (uploaded to the GPU) ...
        lumas_f32: Vec<f32>,
        vis: Vec<u8>,
        params: DeghostBiasParams,
        /// ... and the f64 lifts (mirror reference).
        lumas_f64: Vec<Vec<f64>>,
    }

    /// LCG with values quantized to 1/16 steps: quantization forces many
    /// exact duplicates, so tie paths (equal luminances, equal deviations)
    /// are exercised on essentially every pixel.
    fn lcg_stack(
        n: u32,
        gw: u32,
        gh: u32,
        vis_prob: u32,
        seed: u64,
        params: DeghostBiasParams,
    ) -> Stack {
        let len = (gw * gh) as usize;
        let mut s = seed;
        let mut lumas_f32 = Vec::with_capacity(len * n as usize);
        let mut vis = vec![0u8; len * n as usize];
        for i in 0..n as usize {
            for p in 0..len {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                let raw = ((s >> 33) % 1500) as f32 / 1000.0;
                lumas_f32.push((raw * 16.0).round() / 16.0);
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                vis[i * len + p] = u8::from((s >> 33) % 100 < u64::from(vis_prob));
            }
        }
        // Force full-coverage and zero-coverage columns so the cull and the
        // k-th-selection paths both hit.
        for p in 0..len {
            if p % 17 == 0 {
                for i in 0..n as usize {
                    vis[i * len + p] = 1;
                }
            } else if p % 23 == 0 {
                for i in 0..n as usize {
                    vis[i * len + p] = 0;
                }
            }
        }
        let lumas_f64 = (0..n as usize)
            .map(|i| {
                (0..len)
                    .map(|p| f64::from(lumas_f32[i * len + p]))
                    .collect()
            })
            .collect();
        Stack {
            gw,
            gh,
            lumas_f32,
            vis,
            params,
            lumas_f64,
        }
    }

    /// Flat constant stack: median is constant, so the Sobel gate fires
    /// everywhere grad_min_eff > 0 while deviations are nonzero.
    fn constant_stack(n: u32, gw: u32, gh: u32, params: DeghostBiasParams) -> Stack {
        let len = (gw * gh) as usize;
        let mut lumas_f32 = Vec::with_capacity(len * n as usize);
        for i in 0..n {
            lumas_f32.extend(std::iter::repeat_n(0.25 + 0.125 * i as f32, len));
        }
        let vis = vec![1u8; len * n as usize];
        let lumas_f64 = (0..n as usize)
            .map(|i| {
                (0..len)
                    .map(|p| f64::from(lumas_f32[i * len + p]))
                    .collect()
            })
            .collect();
        Stack {
            gw,
            gh,
            lumas_f32,
            vis,
            params,
            lumas_f64,
        }
    }

    fn gpu_output(stack: &Stack) -> anyhow::Result<DeghostBiasGpuOutput> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let runner = DeghostBias::new(_device, _queue)?;
        runner.compute(&DeghostBiasGpuInput {
            gw: stack.gw,
            gh: stack.gh,
            lumas: &stack.lumas_f32,
            vis: &stack.vis,
            params: stack.params,
        })
    }

    /// Consensus-stage mirror output: (median, preferred, flat dev, ghost,
    /// gated ghost_raw).
    type MirrorOutput = (Vec<f64>, Vec<u16>, Vec<f64>, Vec<f64>, Vec<f64>);

    fn mirror_output(stack: &Stack) -> MirrorOutput {
        let len = (stack.gw * stack.gh) as usize;
        let vis_planes: Vec<Vec<u8>> = stack.vis.chunks(len).map(<[u8]>::to_vec).collect();
        let (median, preferred, mut dev, mut ghost_raw) = median_deviate_f64(
            &stack.lumas_f64,
            &vis_planes,
            stack.params.min_views as usize,
            f64::from(stack.params.dev_max_eff),
        );
        texture_gate_f64(
            &median,
            stack.gw as usize,
            stack.gh as usize,
            &preferred,
            f64::from(stack.params.texture_grad_min_eff),
            &mut ghost_raw,
            &mut dev,
        );
        let ghost = normalize_blur_f64(
            &ghost_raw,
            stack.gw as usize,
            stack.gh as usize,
            f64::from(stack.params.threshold_eff),
            stack.params.smooth_radius,
        );
        let dev_flat: Vec<f64> = dev.into_iter().flatten().collect();
        (median, preferred, dev_flat, ghost, ghost_raw)
    }

    const PARITY_BAR: f32 = 1e-3;

    /// Full-parity gate over one stack: selection outputs must be bitwise
    /// equal; float outputs within their residual bars. Returns measured
    /// maxima for reporting.
    fn check_stack(stack: &Stack) -> anyhow::Result<(f32, f32)> {
        let gpu = gpu_output(stack)?;
        let (m_med, m_pref, m_dev, m_ghost, m_ghost_raw) = mirror_output(stack);
        let len = (stack.gw * stack.gh) as usize;

        // Selection outputs: bitwise equality (exact element selections over
        // the same f32 inputs — ties included, via the total order).
        for p in 0..len {
            let gm = f64::from(gpu.median[p]);
            assert_eq!(
                gm.total_cmp(&m_med[p]),
                std::cmp::Ordering::Equal,
                "median mismatch at {p}: gpu={} mirror={}",
                gpu.median[p],
                m_med[p]
            );
            assert_eq!(
                gpu.preferred[p], m_pref[p],
                "preferred label mismatch at {p}: gpu={} mirror={}",
                gpu.preferred[p], m_pref[p]
            );
            let gr = f64::from(gpu.ghost_raw[p]);
            assert_eq!(
                gr.total_cmp(&m_ghost_raw[p]),
                std::cmp::Ordering::Equal,
                "ghost_raw mismatch at {p}: gpu={} mirror={}",
                gpu.ghost_raw[p],
                m_ghost_raw[p]
            );
        }

        // Float outputs: residual bars (overall contract bar 1e-3, asserted
        // at much tighter working bars to catch real drift).
        let mut max_dev = 0.0f32;
        for (g, m) in gpu.dev.iter().zip(m_dev.iter()) {
            max_dev = max_dev.max((f64::from(*g) - *m).abs() as f32);
        }
        let mut max_ghost = 0.0f32;
        for (g, m) in gpu.ghost.iter().zip(m_ghost.iter()) {
            max_ghost = max_ghost.max((f64::from(*g) - *m).abs() as f32);
        }
        assert!(max_dev <= 1e-6, "dev parity {max_dev} > 1e-6 vs f64 mirror");
        let ghost_bar = if stack.params.smooth_radius > 16 {
            1e-4
        } else {
            1e-5
        };
        assert!(
            max_ghost <= ghost_bar,
            "ghost parity {max_ghost} > {ghost_bar} vs f64 mirror"
        );
        assert!(max_dev as f64 <= f64::from(PARITY_BAR));
        assert!(max_ghost as f64 <= f64::from(PARITY_BAR));
        Ok((max_dev, max_ghost))
    }

    #[test]
    fn wgsl_parses_and_validates() {
        crate::render_kernels::validate_wgsl(DEGHOST_WGSL);
    }

    #[test]
    fn gpu_deghost_matches_f64_mirror_random_stacks() {
        let cases: Vec<(&str, Stack)> = vec![
            (
                "n2-default-r2",
                lcg_stack(
                    2,
                    37,
                    23,
                    80,
                    0xDE01,
                    DeghostBiasParams {
                        min_views: 2,
                        dev_max_eff: 0.35,
                        texture_grad_min_eff: 0.02,
                        threshold_eff: 0.15,
                        smooth_radius: 2,
                    },
                ),
            ),
            (
                "n8-minviews3-r2",
                lcg_stack(
                    8,
                    33,
                    21,
                    70,
                    0xDE02,
                    DeghostBiasParams {
                        min_views: 3,
                        dev_max_eff: 0.35,
                        texture_grad_min_eff: 0.02,
                        threshold_eff: 0.15,
                        smooth_radius: 2,
                    },
                ),
            ),
            (
                "n1-minviews1-r0",
                lcg_stack(
                    1,
                    19,
                    13,
                    100,
                    0xDE03,
                    DeghostBiasParams {
                        min_views: 1,
                        dev_max_eff: 0.35,
                        texture_grad_min_eff: 0.0,
                        threshold_eff: 0.05,
                        smooth_radius: 0,
                    },
                ),
            ),
            (
                "n4-minviews5-all-culled",
                lcg_stack(
                    4,
                    17,
                    11,
                    90,
                    0xDE04,
                    DeghostBiasParams {
                        min_views: 5,
                        dev_max_eff: 0.35,
                        texture_grad_min_eff: 0.02,
                        threshold_eff: 0.15,
                        smooth_radius: 2,
                    },
                ),
            ),
            (
                "n5-r9-stress-taps",
                lcg_stack(
                    5,
                    29,
                    19,
                    85,
                    0xDE05,
                    DeghostBiasParams {
                        min_views: 2,
                        dev_max_eff: 0.5,
                        texture_grad_min_eff: 0.0,
                        threshold_eff: 0.1,
                        smooth_radius: 9,
                    },
                ),
            ),
            (
                "n6-flat-gated",
                constant_stack(
                    6,
                    21,
                    17,
                    DeghostBiasParams {
                        min_views: 2,
                        dev_max_eff: 0.35,
                        texture_grad_min_eff: 0.02,
                        threshold_eff: 0.15,
                        smooth_radius: 2,
                    },
                ),
            ),
            (
                "n6-r64-radius-cap",
                lcg_stack(
                    6,
                    13,
                    9,
                    90,
                    0xDE06,
                    DeghostBiasParams {
                        min_views: 2,
                        dev_max_eff: 0.35,
                        texture_grad_min_eff: 0.0,
                        threshold_eff: 0.15,
                        smooth_radius: 64,
                    },
                ),
            ),
        ];
        for (name, stack) in &cases {
            match check_stack(stack) {
                Ok((dev_res, ghost_res)) => {
                    eprintln!(
                        "deghost parity ({name}): dev max_abs={dev_res:.3e}, ghost max_abs={ghost_res:.3e}"
                    );
                }
                Err(e) => {
                    if crate::render_kernels::is_adapter_absent(&e) {
                        eprintln!("skipping gpu deghost parity test: {e:#}");
                        return;
                    }
                    panic!("gpu deghost parity failed ({name}): {e:#}");
                }
            }
        }
        // The all-culled case must produce exactly the CPU skip state.
        let culled = &cases[3].1;
        let gpu = gpu_output(culled).unwrap();
        assert!(
            gpu.preferred.iter().all(|&p| p == PREFERRED_NONE),
            "min_views > n must cull every pixel"
        );
        assert!(gpu.dev.iter().all(|&d| d == 0.0));
        assert!(gpu.ghost.iter().all(|&g| g == 0.0));
        assert!(gpu.ghost_raw.iter().all(|&g| g == 0.0));
        assert!(gpu.median.iter().all(|&m| m == 0.0));
    }

    #[test]
    fn gpu_deghost_tie_handling_matches_cpu() {
        // Every pixel has exactly two visible images with IDENTICAL luma:
        // deviation ties everywhere, preferred must be the lowest index
        // (stable-sort first element), median the shared value.
        let body = || -> anyhow::Result<()> {
            let gw = 9u32;
            let gh = 7u32;
            let len = (gw * gh) as usize;
            let n = 4u32;
            let lumas: Vec<f32> = (0..n as usize)
                .flat_map(|i| vec![0.25 + 0.25 * i as f32; len])
                .collect();
            // Images 1 and 2 share values at every pixel; 0 and 3 differ.
            let mut tied = lumas.clone();
            for p in 0..len {
                tied[len + p] = 0.5;
                tied[2 * len + p] = 0.5;
            }
            let vis = vec![1u8; len * n as usize];
            let params = DeghostBiasParams {
                min_views: 2,
                dev_max_eff: 0.35,
                texture_grad_min_eff: 0.0,
                threshold_eff: 0.05,
                smooth_radius: 0,
            };
            let tied_f64: Vec<Vec<f64>> = tied
                .chunks(len)
                .map(|c| c.iter().map(|&v| f64::from(v)).collect())
                .collect();
            let gpu = gpu_output(&Stack {
                gw,
                gh,
                lumas_f32: tied,
                vis,
                params,
                lumas_f64: tied_f64,
            })?;
            // With values {0.25, 0.5, 0.5, 1.0}: median (upper of sorted
            // [0.25, 0.5, 0.5, 1.0]) = 0.5; devs: 0.25, 0, 0, 0.5 → the two
            // zero deviations tie; preferred must be image 1 (lowest index).
            for p in 0..len {
                assert_eq!(gpu.preferred[p], 1, "tie must pick lowest index at {p}");
                assert_eq!(gpu.median[p], 0.5, "upper median at {p}");
                // k = min(3*4/4, 3) = 3 → largest deviation 0.5.
                assert!((gpu.ghost_raw[p] - 0.5).abs() < 1e-6, "k-th dev at {p}");
            }
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu deghost tie test: {e:#}");
                return;
            }
            panic!("gpu deghost tie test failed: {e:#}");
        }
    }

    #[test]
    fn gpu_deghost_min_views_zero_keeps_skip_state_and_matches_cpu() {
        // ADR-0033 parity at the min_views = 0 boundary: "no extra minimum".
        // A zero-visibility pixel has no consensus to form, so the CPU keeps
        // the canonical skip state (all-zero maps + u16::MAX preferred) via
        // its 1-view floor; the GPU runner accepts the same shape and the
        // kernel applies the same floor, so the outputs must match the f64
        // CPU mirror. Pixel classes: p % 4 == 0 fully invisible (skip state),
        // p % 4 == 1 exactly one visible view (the floored-minimum consensus
        // path — visible under 0, culled by any min_views >= 2), the rest
        // three visible views. Quantized lumas force exact ties through the
        // total order.
        let body = || -> anyhow::Result<()> {
            let gw = 11u32;
            let gh = 7u32;
            let len = (gw * gh) as usize;
            let n = 3u32;
            let lumas_f32: Vec<f32> = (0..n as usize)
                .flat_map(|i| (0..len).map(move |p| ((p * 7 + i * 13) % 24) as f32 / 16.0))
                .collect();
            let mut vis = vec![1u8; len * n as usize];
            for p in 0..len {
                if p % 4 == 0 {
                    for i in 0..n as usize {
                        vis[i * len + p] = 0;
                    }
                } else if p % 4 == 1 {
                    for i in 1..n as usize {
                        vis[i * len + p] = 0;
                    }
                }
            }
            let params = DeghostBiasParams {
                min_views: 0,
                dev_max_eff: 0.35,
                texture_grad_min_eff: 0.02,
                threshold_eff: 0.15,
                smooth_radius: 2,
            };
            let lumas_f64 = (0..n as usize)
                .map(|i| {
                    (0..len)
                        .map(|p| f64::from(lumas_f32[i * len + p]))
                        .collect()
                })
                .collect();
            let stack = Stack {
                gw,
                gh,
                lumas_f32,
                vis,
                params,
                lumas_f64,
            };
            let (dev_res, ghost_res) = check_stack(&stack)?;
            eprintln!(
                "deghost min_views=0 parity: dev max_abs={dev_res:.3e}, ghost max_abs={ghost_res:.3e}"
            );

            // The skip-state pixels themselves: exactly the canonical state
            // (pre-blur maps; the ghost map is post-blur and legitimately
            // receives from consensus neighbors).
            let gpu = gpu_output(&stack)?;
            for p in 0..len {
                if p % 4 == 0 {
                    assert_eq!(
                        gpu.preferred[p], PREFERRED_NONE,
                        "zero-visibility pixel {p} must keep the skip-state preferred"
                    );
                    assert_eq!(gpu.median[p], 0.0, "skip-state median at {p}");
                    assert_eq!(gpu.ghost_raw[p], 0.0, "skip-state ghost_raw at {p}");
                    // dev planes are plane-major: pixel p lives at
                    // p, len + p, 2*len + p, ...
                    assert!(
                        (0..n as usize).all(|i| gpu.dev[i * len + p] == 0.0),
                        "skip-state dev planes at {p}"
                    );
                } else {
                    assert_ne!(
                        gpu.preferred[p], PREFERRED_NONE,
                        "min_views=0 must not cull the >=1-view pixel at {p}"
                    );
                }
            }
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu deghost min_views=0 test: {e:#}");
                return;
            }
            panic!("gpu deghost min_views=0 test failed: {e:#}");
        }
    }

    #[test]
    fn gpu_deghost_is_bitwise_deterministic() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let runner = DeghostBias::new(_device, _queue)?;
            let stack = lcg_stack(
                5,
                31,
                27,
                75,
                42,
                DeghostBiasParams {
                    min_views: 2,
                    dev_max_eff: 0.35,
                    texture_grad_min_eff: 0.02,
                    threshold_eff: 0.15,
                    smooth_radius: 2,
                },
            );
            let input = DeghostBiasGpuInput {
                gw: stack.gw,
                gh: stack.gh,
                lumas: &stack.lumas_f32,
                vis: &stack.vis,
                params: stack.params,
            };
            let a = runner.compute(&input)?;
            let b = runner.compute(&input)?;
            assert_eq!(a.median, b.median);
            assert_eq!(a.preferred, b.preferred);
            assert_eq!(a.dev, b.dev);
            assert_eq!(a.ghost_raw, b.ghost_raw);
            assert_eq!(a.ghost, b.ghost);
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu deghost determinism test: {e:#}");
                return;
            }
            panic!("gpu deghost determinism test failed: {e:#}");
        }
    }

    #[test]
    fn gpu_deghost_rejects_bad_shapes_and_params() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let runner = DeghostBias::new(_device, _queue)?;
            let ok_params = DeghostBiasParams {
                min_views: 2,
                dev_max_eff: 0.35,
                texture_grad_min_eff: 0.0,
                threshold_eff: 0.15,
                smooth_radius: 2,
            };
            let len = 16usize; // 4x4
            let lumas_33: Vec<f32> = vec![0.5; len * 33];
            let lumas_2: Vec<f32> = vec![0.5; len * 2];
            let vis_full: Vec<u8> = vec![1; len * 33];
            let vis_2: Vec<u8> = vec![1; len * 2];

            // 33 planes over the cap: local sort arrays are sized for 32.
            let over = DeghostBiasGpuInput {
                gw: 4,
                gh: 4,
                lumas: &lumas_33,
                vis: &vis_full,
                params: ok_params,
            };
            assert!(
                runner.compute(&over).is_err(),
                "plane count over the cap must be rejected"
            );
            // Radius over the cap.
            let big_radius = DeghostBiasGpuInput {
                params: DeghostBiasParams {
                    smooth_radius: MAX_DEGHOST_BLUR_RADIUS + 1,
                    ..ok_params
                },
                gw: 4,
                gh: 4,
                lumas: &lumas_2,
                vis: &vis_2,
            };
            assert!(
                runner.compute(&big_radius).is_err(),
                "oversized radius must be rejected"
            );
            // Mismatched lengths.
            let mismatched = DeghostBiasGpuInput {
                gw: 4,
                gh: 4,
                lumas: &[0.5f32; 16],
                vis: &[1u8; 32],
                params: ok_params,
            };
            assert!(
                runner.compute(&mismatched).is_err(),
                "length mismatch must be rejected"
            );
            // Empty grid.
            let empty = DeghostBiasGpuInput {
                gw: 0,
                gh: 4,
                lumas: &[],
                vis: &[],
                params: ok_params,
            };
            assert!(
                runner.compute(&empty).is_err(),
                "empty grid must be rejected"
            );
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu deghost validation test: {e:#}");
                return;
            }
            panic!("gpu deghost validation test failed: {e:#}");
        }
    }

    /// Wall-time evidence for the wave-2 verdict at the production-relevant
    /// size (24 MP output at 1/8 res: 750x500 ghost pixels, n=6, radius 2).
    /// Compares the GPU consensus stages (including upload + readback) against
    /// the f64 mirror running the same stages on the CPU — in a dev-profile
    /// test binary, so the CPU side is an upper bound relative to an optimized
    /// build (noted in the wiring ticket). Print-only: no timing assertions.
    #[test]
    fn gpu_deghost_perf_at_24mp_eighth_res() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let runner = DeghostBias::new(_device, _queue)?;
            let stack = lcg_stack(
                6,
                750,
                500,
                90,
                0xDEB1A5,
                DeghostBiasParams {
                    min_views: 2,
                    dev_max_eff: 0.35,
                    texture_grad_min_eff: 0.02,
                    threshold_eff: 0.15,
                    smooth_radius: 2,
                },
            );
            let input = DeghostBiasGpuInput {
                gw: stack.gw,
                gh: stack.gh,
                lumas: &stack.lumas_f32,
                vis: &stack.vis,
                params: stack.params,
            };
            let t0 = std::time::Instant::now();
            let out = runner.compute(&input)?;
            let gpu_wall = t0.elapsed();

            let t1 = std::time::Instant::now();
            let _ = mirror_output(&stack);
            let cpu_wall = t1.elapsed();

            eprintln!(
                "deghost consensus perf @ {}x{} n=6 r=2 (dev profile): gpu (incl. transfer) {:?}, cpu f64 mirror {:?}",
                stack.gw,
                stack.gh,
                gpu_wall,
                cpu_wall
            );
            assert_eq!(out.preferred.len(), 750 * 500);
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu deghost perf test: {e:#}");
                return;
            }
            panic!("gpu deghost perf test failed: {e:#}");
        }
    }
}
