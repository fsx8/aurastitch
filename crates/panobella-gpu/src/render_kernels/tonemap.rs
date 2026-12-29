//! GPU port of the per-pixel tonemap stage.
//!
//! Mirrors [`crate`] CPU reference `panobella-core/src/hdr.rs:1087`
//! (`hdr::apply_tonemap_to_pixel_with_mode`, with `apply_exposure_scale_to_pixel`
//! hdr.rs:1047, `hable_curve` hdr.rs:1060, `tonemap_operator_curve` hdr.rs:1076):
//! exposure (EV stops) → operator compression (Classic / ExtendedReinhard /
//! FilmicHable) → contrast S-curve → saturation around Rec.709 luma → gamma.
//!
//! * Parity bound: ≤1e-3 linear vs an f64 CPU mirror (the warp kernel bar,
//!   ADR-0026). The residual is f32 transcendental implementation noise
//!   (pow/exp2: libm vs GPU); measured in the gates. A secondary gate compares
//!   against the actual f32 CPU arithmetic to keep it near f32 rounding.
//! * Determinism: pure per-pixel function, one writer per output element, no
//!   atomics — bitwise stable run-to-run on a given adapter.
//! * Integration status (2026-10-14): wired on the u8 path
//!   (`PhaseEGpuPixelStages`); since the v2 fast-follow, eligible u8 tiles
//!   run the VERBATIM copy of this kernel's arithmetic inside the fused
//!   tonemap+encode+dither kernel ([`super::fused_pixel`], byte-gated by a
//!   composition test against this runner), and this separable runner remains
//!   the parity reference plus the fallback path (non-fused configs and the
//!   fused kernel's disable-on-failure). The rgb16 (`:2874`) and f32 radiance
//!   (`:3288`) call shapes stay CPU per the u8-only wiring contract.
//!   Sanitization stays on the CPU exactly like the CPU call
//!   (`apply_tonemap_to_pixel_with_mode` sanitizes per call;
//!   `ToneMapParams::sanitized` is hdr.rs:638); `ToneMapOperator` /
//!   `ToneMapApplicationMode` map to the u32 discriminants below.
//!
//! Dispatch shape: the kernel indexes the linear pixel buffer through a 2D
//! swizzle (`p = gid.y * dispatch_stride + gid.x`) so a single dispatch never
//! exceeds the per-dimension workgroup limit
//! (`max_compute_workgroups_per_dimension`, 65535 on conformant adapters). A
//! naive 1D dispatch over `pixel_count` would fail for plausible large
//! quality-render tiles (a 4096-wide tile is 16.7M pixels = 262k workgroups
//! on x). The swizzle is exercised by a forced-stride gate.

use wgpu::util::DeviceExt as _;

const TONEMAP_WGSL: &str = include_str!("../shaders/tonemap.wgsl");

/// `TonemapParamsGpu::operator`: historical `x / (1 + x)`
/// ([`hdr::ToneMapOperator::Classic`] equivalent).
pub const OPERATOR_CLASSIC: u32 = 0;
/// `TonemapParamsGpu::operator`: extended Reinhard with white-point shoulder.
pub const OPERATOR_EXTENDED_REINHARD: u32 = 1;
/// `TonemapParamsGpu::operator`: Hable (Uncharted 2) filmic curve.
pub const OPERATOR_FILMIC_HABLE: u32 = 2;
/// `TonemapParamsGpu::mode`: full pipeline.
pub const MODE_FULL: u32 = 0;
/// `TonemapParamsGpu::mode`: exposure stage only.
pub const MODE_EXPOSURE_ONLY: u32 = 1;

/// C-layout mirror of the WGSL `TonemapParams`. Values must be pre-sanitized
/// on the CPU (`ToneMapParams::sanitized()`), matching the call-site contract.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TonemapParamsGpu {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    pub white_point: f32,
    /// [`OPERATOR_CLASSIC`] / [`OPERATOR_EXTENDED_REINHARD`] / [`OPERATOR_FILMIC_HABLE`].
    pub operator: u32,
    /// [`MODE_FULL`] / [`MODE_EXPOSURE_ONLY`].
    pub mode: u32,
    /// Pixel count; filled in by [`Tonemap::apply`] from the buffer length,
    /// callers pass 0.
    pub pixel_count: u32,
    /// Dispatch swizzle stride in pixels (workgroup columns × 64); filled in
    /// by [`Tonemap::apply`], callers pass 0.
    pub dispatch_stride: u32,
    /// Explicit 16-byte-multiple padding (matches the WGSL `TonemapParams`).
    pub _pad0: u32,
    pub _pad1: u32,
    pub _pad2: u32,
}

unsafe impl bytemuck::Zeroable for TonemapParamsGpu {}
unsafe impl bytemuck::Pod for TonemapParamsGpu {}

/// Tonemap runner.
pub struct Tonemap {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
}

impl Tonemap {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> anyhow::Result<Self> {
        let shader_src = TONEMAP_WGSL;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tonemap_wgsl"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tonemap_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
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
            label: Some("tonemap_pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("tonemap_pipeline"),
            layout: Some(&pl),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        Ok(Self {
            device,
            queue,
            pipeline,
            bgl,
        })
    }

    /// Tonemap a linear RGBA f32 tile (`w*h*4`); alpha is copied through
    /// untouched. Returns a fresh buffer; the input slice is not modified.
    pub fn apply(&self, rgba: &[f32], params: TonemapParamsGpu) -> anyhow::Result<Vec<f32>> {
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension;
        self.apply_with_dispatch(rgba, params, max_wg)
    }

    /// [`Self::apply`] with an overridable per-dimension workgroup cap, so
    /// the gates can force the multi-row dispatch swizzle on small buffers.
    fn apply_with_dispatch(
        &self,
        rgba: &[f32],
        params: TonemapParamsGpu,
        max_wg: u32,
    ) -> anyhow::Result<Vec<f32>> {
        anyhow::ensure!(
            rgba.len().is_multiple_of(4) && !rgba.is_empty(),
            "tonemap input must be a non-empty RGBA f32 buffer"
        );
        crate::validate_storage_bytes(&self.device.limits(), std::mem::size_of_val(rgba) as u64)?;
        let px = rgba.len() / 4;
        anyhow::ensure!(
            params.mode == MODE_FULL || params.mode == MODE_EXPOSURE_ONLY,
            "invalid tonemap mode"
        );
        anyhow::ensure!(max_wg > 0, "workgroup cap must be positive");

        const WG: u32 = 64;
        // 2D swizzle: cols is the flattened workgroup count per row (capped at
        // the device limit), rows tiles that count. The kernel recovers the
        // linear pixel index as p = gid.y * (cols*64) + gid.x, so the covered
        // index space stays contiguous and gap-free.
        let total_wgs = (px as u32).div_ceil(WG);
        let cols = total_wgs.min(max_wg);
        let rows = total_wgs.div_ceil(max_wg);
        let stride = cols * WG;

        let in_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tonemap_in_buf"),
                contents: bytemuck::cast_slice(rgba),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let out_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tonemap_out_buf"),
            size: rgba.len() as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let gpu_params = TonemapParamsGpu {
            pixel_count: px as u32,
            dispatch_stride: stride,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
            ..params
        };
        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tonemap_params_buf"),
                contents: bytemuck::bytes_of(&gpu_params),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tonemap_bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: in_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: out_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tonemap_readback"),
            size: rgba.len() as u64 * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tonemap_encoder"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("tonemap_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(cols, rows, 1);
        }
        enc.copy_buffer_to_buffer(&out_buf, 0, &readback, 0, rgba.len() as u64 * 4);
        self.queue.submit(Some(enc.finish()));

        map_read_f32(&self.device, &readback, rgba.len())
    }
}

fn map_read_f32(
    device: &wgpu::Device,
    readback: &wgpu::Buffer,
    floats: usize,
) -> anyhow::Result<Vec<f32>> {
    let slice = readback.slice(..);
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
    let out: Vec<f32> = bytemuck::cast_slice(&data).to_vec();
    drop(data);
    readback.unmap();
    anyhow::ensure!(out.len() == floats, "tonemap readback length mismatch");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// f64 mirror of the CPU tonemap (hdr.rs:1087 and helpers), used as the
    /// parity reference at the kernel's f32 precision bar.
    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    fn tonemap_f64_mirror(
        rgb: [f64; 3],
        exposure: f64,
        contrast: f64,
        saturation: f64,
        gamma: f64,
        white_point: f64,
        operator: u32,
        mode: u32,
    ) -> [f64; 3] {
        let scale = 2.0f64.powf(exposure);
        let mut c = [rgb[0] * scale, rgb[1] * scale, rgb[2] * scale];
        if mode == MODE_EXPOSURE_ONLY {
            return c;
        }
        let hable = |v: f64| -> f64 {
            const A: f64 = 0.15;
            const B: f64 = 0.50;
            const C: f64 = 0.10;
            const D: f64 = 0.20;
            const E: f64 = 0.02;
            const F: f64 = 0.30;
            ((v * (A * v + C * B) + D * E) / (v * (A * v + B) + D * F)) - E / F
        };
        let curve = |v: f64| -> f64 {
            let x = v.max(0.0);
            match operator {
                OPERATOR_CLASSIC => x / (1.0 + x),
                OPERATOR_EXTENDED_REINHARD => {
                    x * (1.0 + x / (white_point * white_point)) / (1.0 + x)
                }
                OPERATOR_FILMIC_HABLE => hable(x) / hable(11.2),
                _ => x,
            }
        };
        let contrast_fn = |v: f64| -> f64 {
            if (contrast - 1.0).abs() < 1e-6 {
                return v;
            }
            let v = v.clamp(0.0, 1.0);
            if v < 0.5 {
                0.5 * (2.0 * v).powf(contrast)
            } else {
                1.0 - 0.5 * (2.0 * (1.0 - v)).powf(contrast)
            }
        };
        for ch in &mut c {
            *ch = curve(*ch);
        }
        for ch in &mut c {
            *ch = contrast_fn(*ch);
        }
        let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for ch in &mut c {
            *ch = luma + saturation * (*ch - luma);
        }
        if (gamma - 2.2).abs() > 1e-6 {
            let inv = 1.0 / (gamma / 2.2);
            for ch in &mut c {
                *ch = ch.clamp(0.0, 1.0).powf(inv);
            }
        }
        c
    }

    /// The actual f32 CPU arithmetic (the mirror above at f32), for a
    /// secondary gate that pins the GPU residual near f32 rounding rather
    /// than f64-vs-f32 pipeline distance.
    fn tonemap_f32_cpu(rgb: [f32; 3], p: TonemapParamsGpu) -> [f32; 3] {
        let scale = 2.0f32.powf(p.exposure);
        let mut c = [rgb[0] * scale, rgb[1] * scale, rgb[2] * scale];
        if p.mode == MODE_EXPOSURE_ONLY {
            return c;
        }
        let hable = |v: f32| -> f32 {
            let (a, b, cc, d, e, f) = (0.15f32, 0.50f32, 0.10f32, 0.20f32, 0.02f32, 0.30f32);
            ((v * (a * v + cc * b) + d * e) / (v * (a * v + b) + d * f)) - e / f
        };
        let curve = |v: f32| -> f32 {
            let x = v.max(0.0);
            match p.operator {
                OPERATOR_CLASSIC => x / (1.0 + x),
                OPERATOR_EXTENDED_REINHARD => {
                    x * (1.0 + x / (p.white_point * p.white_point)) / (1.0 + x)
                }
                OPERATOR_FILMIC_HABLE => hable(x) / hable(11.2),
                _ => x,
            }
        };
        let contrast_fn = |v: f32| -> f32 {
            if (p.contrast - 1.0).abs() < 1e-6 {
                return v;
            }
            let v = v.clamp(0.0, 1.0);
            if v < 0.5 {
                0.5 * (2.0 * v).powf(p.contrast)
            } else {
                1.0 - 0.5 * (2.0 * (1.0 - v)).powf(p.contrast)
            }
        };
        for ch in &mut c {
            *ch = curve(*ch);
        }
        for ch in &mut c {
            *ch = contrast_fn(*ch);
        }
        let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for ch in &mut c {
            *ch = luma + p.saturation * (*ch - luma);
        }
        if (p.gamma - 2.2).abs() > 1e-6 {
            let inv = 1.0 / (p.gamma / 2.2);
            for ch in &mut c {
                *ch = ch.clamp(0.0, 1.0).powf(inv);
            }
        }
        c
    }

    fn lcg_rgba(px: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        let mut v = Vec::with_capacity(px * 4);
        for _ in 0..px {
            let mut ch = [0.0f32; 3];
            for c in &mut ch {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                // Spread across 0..=2.5 so HDR-style values > 1 exercise the
                // unclamped operator outputs and the finishing clamps.
                *c = ((s >> 33) % 2501) as f32 / 1000.0;
            }
            v.extend_from_slice(&ch);
            v.push(1.0);
        }
        v
    }

    #[test]
    fn wgsl_parses_and_validates() {
        crate::render_kernels::validate_wgsl(TONEMAP_WGSL);
    }

    struct Case {
        name: &'static str,
        exposure: f32,
        contrast: f32,
        saturation: f32,
        gamma: f32,
        white_point: f32,
        operator: u32,
        mode: u32,
    }

    fn tonemap_case(case: &Case) -> anyhow::Result<(f32, f32)> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let tm = Tonemap::new(_device, _queue)?;

        let px = 1024usize;
        let rgba = lcg_rgba(px, 0xC0FFEE);
        let params = TonemapParamsGpu {
            exposure: case.exposure,
            contrast: case.contrast,
            saturation: case.saturation,
            gamma: case.gamma,
            white_point: case.white_point,
            operator: case.operator,
            mode: case.mode,
            pixel_count: 0,
            dispatch_stride: 0,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
        };
        let gpu = tm.apply(&rgba, params)?;

        let mut max_f64_err = 0.0f32;
        let mut max_f32_err = 0.0f32;
        for p in 0..px {
            let lin = [rgba[p * 4], rgba[p * 4 + 1], rgba[p * 4 + 2]];
            let g = [gpu[p * 4], gpu[p * 4 + 1], gpu[p * 4 + 2]];
            // Alpha must copy through untouched.
            assert_eq!(gpu[p * 4 + 3], rgba[p * 4 + 3], "alpha changed at {p}");
            let r64 = tonemap_f64_mirror(
                lin.map(f64::from),
                f64::from(case.exposure),
                f64::from(case.contrast),
                f64::from(case.saturation),
                f64::from(case.gamma),
                f64::from(case.white_point),
                case.operator,
                case.mode,
            );
            let r32 = tonemap_f32_cpu(lin, params);
            for ch in 0..3 {
                max_f64_err = max_f64_err.max((g[ch] - r64[ch] as f32).abs());
                max_f32_err = max_f32_err.max((g[ch] - r32[ch]).abs());
            }
        }
        Ok((max_f64_err, max_f32_err))
    }

    const PARITY_BAR: f32 = 1e-3;

    #[test]
    fn gpu_tonemap_matches_f64_mirror_all_operators() {
        let cases = [
            Case {
                name: "classic-defaults",
                exposure: 0.0,
                contrast: 1.0,
                saturation: 1.0,
                gamma: 2.2,
                white_point: 4.0,
                operator: OPERATOR_CLASSIC,
                mode: MODE_FULL,
            },
            Case {
                name: "extended-reinhard",
                exposure: 0.7,
                contrast: 1.35,
                saturation: 1.2,
                gamma: 2.2,
                white_point: 4.0,
                operator: OPERATOR_EXTENDED_REINHARD,
                mode: MODE_FULL,
            },
            Case {
                name: "hable-full-finish",
                exposure: -0.5,
                contrast: 1.8,
                saturation: 0.6,
                gamma: 2.0,
                white_point: 4.0,
                operator: OPERATOR_FILMIC_HABLE,
                mode: MODE_FULL,
            },
            Case {
                name: "exposure-only",
                exposure: 1.25,
                contrast: 1.35,
                saturation: 0.8,
                gamma: 2.0,
                white_point: 4.0,
                operator: OPERATOR_CLASSIC,
                mode: MODE_EXPOSURE_ONLY,
            },
        ];
        for case in &cases {
            match tonemap_case(case) {
                Ok((f64_err, f32_err)) => {
                    eprintln!(
                        "tonemap parity ({}): f64-mirror max_abs={f64_err:.3e}, f32-cpu max_abs={f32_err:.3e}",
                        case.name
                    );
                    assert!(
                        f64_err <= PARITY_BAR,
                        "{}: f64-mirror parity {f64_err} > {PARITY_BAR}",
                        case.name
                    );
                    // Secondary: the GPU must sit close to the actual f32 CPU
                    // arithmetic (pure transcendental noise, not pipeline
                    // drift). Measured 3.0e-7 max on Metal.
                    assert!(
                        f32_err <= 5e-4,
                        "{}: f32-CPU parity {f32_err} > 5e-4",
                        case.name
                    );
                }
                Err(e) => {
                    if crate::render_kernels::is_adapter_absent(&e) {
                        eprintln!("skipping gpu tonemap test: {e:#}");
                        return;
                    }
                    panic!("gpu tonemap parity failed ({}): {e:#}", case.name);
                }
            }
        }
    }

    #[test]
    fn gpu_tonemap_is_bitwise_deterministic() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let tm = Tonemap::new(_device, _queue)?;
            let rgba = lcg_rgba(999, 42);
            let params = TonemapParamsGpu {
                exposure: 0.3,
                contrast: 1.2,
                saturation: 1.1,
                gamma: 2.0,
                white_point: 4.0,
                operator: OPERATOR_FILMIC_HABLE,
                mode: MODE_FULL,
                pixel_count: 0,
                dispatch_stride: 0,
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            let a = tm.apply(&rgba, params)?;
            let b = tm.apply(&rgba, params)?;
            assert_eq!(a, b, "tonemap kernel must be bitwise deterministic");
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu tonemap determinism test: {e:#}");
                return;
            }
            panic!("gpu tonemap determinism test failed: {e:#}");
        }
    }

    #[test]
    fn gpu_tonemap_rejects_bad_shapes_and_modes() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let tm = Tonemap::new(_device, _queue)?;
            let ok = TonemapParamsGpu {
                exposure: 0.0,
                contrast: 1.0,
                saturation: 1.0,
                gamma: 2.2,
                white_point: 4.0,
                operator: OPERATOR_CLASSIC,
                mode: MODE_FULL,
                pixel_count: 0,
                dispatch_stride: 0,
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            assert!(tm.apply(&[0.5; 3], ok).is_err(), "non-RGBA buffer");
            assert!(tm.apply(&[], ok).is_err(), "empty buffer");
            let bad_mode = TonemapParamsGpu { mode: 9, ..ok };
            assert!(tm.apply(&[0.5; 4], bad_mode).is_err(), "invalid mode");
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu tonemap validation test: {e:#}");
                return;
            }
            panic!("gpu tonemap validation test failed: {e:#}");
        }
    }

    #[test]
    fn gpu_tonemap_dispatch_swizzle_covers_multi_row_dispatch() {
        // Anti-vacuous for the large-tile dispatch shape: force one workgroup
        // per dimension so every workgroup lands on its own gid.y row, then
        // require every pixel to be covered exactly through the
        // p = gid.y * dispatch_stride + gid.x swizzle. This is the path a
        // naive 1D dispatch cannot express within the per-dimension
        // workgroup limit.
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let tm = Tonemap::new(_device, _queue)?;
            let px = 300usize;
            let rgba = lcg_rgba(px, 0xABCD);
            let params = TonemapParamsGpu {
                exposure: 0.4,
                contrast: 1.4,
                saturation: 1.1,
                gamma: 2.0,
                white_point: 4.0,
                operator: OPERATOR_FILMIC_HABLE,
                mode: MODE_FULL,
                pixel_count: 0,
                dispatch_stride: 0,
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            let gpu = tm.apply_with_dispatch(&rgba, params, 1)?;
            for p in 0..px {
                let lin = [rgba[p * 4], rgba[p * 4 + 1], rgba[p * 4 + 2]];
                let r32 = tonemap_f32_cpu(lin, params);
                for ch in 0..3 {
                    let g = gpu[p * 4 + ch];
                    assert!(
                        (g - r32[ch]).abs() <= 5e-4,
                        "swizzled dispatch mismatch at pixel {p} ch{ch}: gpu={g} cpu={}",
                        r32[ch]
                    );
                }
            }
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu tonemap swizzle test: {e:#}");
                return;
            }
            panic!("gpu tonemap dispatch swizzle test failed: {e:#}");
        }
    }
}
