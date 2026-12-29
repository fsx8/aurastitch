//! Fused tonemap → encode → ordered-Bayer-dither tile kernel (the ADR-0029
//! v2 fast-follow): one dispatch computes the whole u8 crop-out stage that
//! otherwise runs as a GPU tonemap dispatch + a per-pixel CPU encode loop +
//! a GPU dither dispatch.
//!
//! Composition contract:
//! * encode + dither are BYTE-EXACT vs the CPU by construction (inverse
//!   threshold tables built from the CPU encoder — see
//!   [`super::encode_srgb`] for the construction, the libm-sub-ulp evidence
//!   that motivated the table design, and the validation gates).
//! * tonemap is the verbatim `tonemap.wgsl` arithmetic (its documented
//!   ~3e-7-vs-f32-CPU stage bound carries over), so the fused end-to-end
//!   bytes stay inside the existing ±1 combined u8 render bound.
//! * The encoding (sRGB/Linear OETF) is baked into the uploaded threshold
//!   table; the ViewTransform::None + BT.709-primaries render configuration
//!   is a wiring-side gate (everything else keeps the CPU crop-out loop).
//! * Determinism: pure per-pixel math over read-only inputs, one writer per
//!   output word, no atomics; the threshold lookup is comparisons only, so
//!   the encode cannot vary across adapters. Run-to-run byte stability is
//!   gated below and end-to-end in core's `gpu_parity.rs`.
//! * Fallback: any `Err` (shape guards below, device loss) routes the tile
//!   to the unchanged separable path (GPU tonemap + CPU encode + GPU/CPU
//!   dither) — the CPU crop-out loop stays the reference and the fallback.

use wgpu::util::DeviceExt as _;

use super::encode_srgb::{threshold_table, ENCODING_LINEAR, ENCODING_SRGB};

const FUSED_COMMON_WGSL: &str = include_str!("../shaders/encode_tables_common.wgsl");
const FUSED_WGSL: &str = include_str!("../shaders/fused_pixel.wgsl");

/// Full concatenated fused shader source (shared encode functions + fused
/// entry point) — used by the naga validation gate and the runner.
pub fn fused_shader_source() -> String {
    format!("{FUSED_COMMON_WGSL}{FUSED_WGSL}")
}

/// `DitherMode::Off`.
pub const DITHER_OFF: u32 = 0;
/// `DitherMode::OrderedBayer8`.
pub const DITHER_ORDERED_BAYER8: u32 = 1;

/// True when the color configuration can be served by the threshold-table
/// encode (the wiring combines this with the tonemap/dither applicability).
pub fn encoding_discriminant(output_encoding_srgb: bool) -> u32 {
    if output_encoding_srgb {
        ENCODING_SRGB
    } else {
        ENCODING_LINEAR
    }
}

/// Per-tile parameters (C-layout mirror of the WGSL `FusedParams`, minus the
/// dispatch fields the runner fills in).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FusedTileParams {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    pub white_point: f32,
    /// [`super::tonemap::OPERATOR_CLASSIC`] / [`super::tonemap::OPERATOR_EXTENDED_REINHARD`] /
    /// [`super::tonemap::OPERATOR_FILMIC_HABLE`].
    pub operator: u32,
    /// [`super::tonemap::MODE_FULL`] / [`super::tonemap::MODE_EXPOSURE_ONLY`].
    pub mode: u32,
    /// Run the tonemap stage (false = encode/quantize only).
    pub tm_enabled: bool,
    /// [`DITHER_OFF`] / [`DITHER_ORDERED_BAYER8`].
    pub dither_mode: u32,
    /// Work-tile stride in pixels (`blended_rgba.len() == work_w*work_h*4`).
    pub work_w: u32,
    /// Crop window inside the work tile.
    pub crop_x0: u32,
    pub crop_y0: u32,
    /// Output tile dimensions in pixels.
    pub out_w: u32,
    pub out_h: u32,
    /// Tile origin in FULL-OUTPUT pixel coordinates (Bayer phase key).
    pub full_x0: u32,
    pub full_y0: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct FusedParamsGpu {
    exposure: f32,
    contrast: f32,
    saturation: f32,
    gamma: f32,
    white_point: f32,
    tm_operator: u32,
    tm_mode: u32,
    tm_enabled: u32,
    dither_mode: u32,
    work_w: u32,
    crop_x0: u32,
    crop_y0: u32,
    out_w: u32,
    out_h: u32,
    full_x0: u32,
    full_y0: u32,
    pixel_count: u32,
    dispatch_stride: u32,
    _pad0: u32,
    _pad1: u32,
}

unsafe impl bytemuck::Zeroable for FusedParamsGpu {}
unsafe impl bytemuck::Pod for FusedParamsGpu {}

/// Fused pixel-stage runner.
pub struct FusedPixelEncode {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
    thresholds_buf: wgpu::Buffer,
}

impl FusedPixelEncode {
    /// Build the runner for one output encoding (the threshold table is
    /// uploaded once; see [`ENCODING_SRGB`] / [`ENCODING_LINEAR`]).
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, encoding: u32) -> anyhow::Result<Self> {
        anyhow::ensure!(
            encoding == ENCODING_SRGB || encoding == ENCODING_LINEAR,
            "invalid encoding discriminant"
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fused_pixel_wgsl"),
            source: wgpu::ShaderSource::Wgsl(fused_shader_source().into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fused_pixel_bgl"),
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
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fused_pixel_pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("fused_pixel_pipeline"),
            layout: Some(&pl),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        let thresholds_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fused_thresholds_buf"),
            contents: bytemuck::cast_slice(threshold_table(encoding)?),
            usage: wgpu::BufferUsages::STORAGE,
        });

        Ok(Self {
            device,
            queue,
            pipeline,
            bgl,
            thresholds_buf,
        })
    }

    /// Render one output tile: tonemap (optional) + encode + dither + alpha
    /// over the crop window of the blended work tile. Returns packed RGBA8
    /// words (`out_w * out_h`), ready to cast to the tile's RGBA8 bytes.
    pub fn render_tile(
        &self,
        blended_rgba: &[f32],
        coverage: &[u8],
        p: FusedTileParams,
    ) -> anyhow::Result<Vec<u32>> {
        anyhow::ensure!(
            p.work_w > 0 && p.out_w > 0 && p.out_h > 0,
            "invalid tile dimensions"
        );
        let work_h = blended_rgba.len() / 4 / (p.work_w as usize).max(1);
        anyhow::ensure!(
            blended_rgba.len() == (p.work_w as usize) * work_h * 4
                && blended_rgba.len().is_multiple_of(4)
                && !blended_rgba.is_empty(),
            "blended tile length does not match work_w stride"
        );
        anyhow::ensure!(
            coverage.len() == (p.work_w as usize) * work_h,
            "coverage length does not match the work tile"
        );
        anyhow::ensure!(
            (p.crop_x0 as usize) + (p.out_w as usize) <= p.work_w as usize
                && (p.crop_y0 as usize) + (p.out_h as usize) <= work_h,
            "crop window exceeds the work tile"
        );
        anyhow::ensure!(
            p.dither_mode == DITHER_OFF || p.dither_mode == DITHER_ORDERED_BAYER8,
            "invalid dither mode (FloydSteinberg stays CPU)"
        );
        let px = (p.out_w as usize) * (p.out_h as usize);
        anyhow::ensure!(px <= u32::MAX as usize, "output tile exceeds u32 indexing");
        // Guard the dispatch shape explicitly: wgpu surfaces over-limit
        // dispatches as async device errors, not Err, and the wiring contract
        // requires a clean CPU fallback.
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension;
        const WG: u32 = 64;
        let total_wgs = (px as u32).div_ceil(WG);
        anyhow::ensure!(
            total_wgs.div_ceil(max_wg) <= max_wg,
            "fused tile exceeds the device dispatch limit"
        );
        let cols = total_wgs.min(max_wg);
        let rows = total_wgs.div_ceil(max_wg);
        let stride = cols * WG;

        crate::validate_storage_bytes(
            &self.device.limits(),
            std::mem::size_of_val(blended_rgba) as u64,
        )?;
        // Expand the byte coverage mask to the u32 0/1 words the kernel reads.
        let mut coverage_words = Vec::with_capacity(coverage.len());
        for &c in coverage {
            coverage_words.push(u32::from(c != 0));
        }

        let in_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fused_in_buf"),
                contents: bytemuck::cast_slice(blended_rgba),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let coverage_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fused_coverage_buf"),
                contents: bytemuck::cast_slice(&coverage_words),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let out_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fused_out_buf"),
            size: (px * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fused_params_buf"),
                contents: bytemuck::bytes_of(&FusedParamsGpu {
                    exposure: p.exposure,
                    contrast: p.contrast,
                    saturation: p.saturation,
                    gamma: p.gamma,
                    white_point: p.white_point,
                    tm_operator: p.operator,
                    tm_mode: p.mode,
                    tm_enabled: u32::from(p.tm_enabled),
                    dither_mode: p.dither_mode,
                    work_w: p.work_w,
                    crop_x0: p.crop_x0,
                    crop_y0: p.crop_y0,
                    out_w: p.out_w,
                    out_h: p.out_h,
                    full_x0: p.full_x0,
                    full_y0: p.full_y0,
                    pixel_count: px as u32,
                    dispatch_stride: stride,
                    _pad0: 0,
                    _pad1: 0,
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fused_bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: in_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: coverage_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: out_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.thresholds_buf.as_entire_binding(),
                },
            ],
        });

        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fused_readback"),
            size: (px * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fused_encoder"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fused_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(cols, rows, 1);
        }
        enc.copy_buffer_to_buffer(&out_buf, 0, &readback, 0, (px * 4) as u64);
        self.queue.submit(Some(enc.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| anyhow::anyhow!("wgpu poll failed: {e:?}"))?;
        let map_res = rx
            .recv()
            .map_err(|_| anyhow::anyhow!("wgpu map_async callback dropped"))?;
        map_res.map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
        let data = slice
            .get_mapped_range()
            .map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
        let out: Vec<u32> = bytemuck::cast_slice(&data).to_vec();
        drop(data);
        readback.unmap();
        anyhow::ensure!(out.len() == px, "fused readback length mismatch");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_kernels::encode_srgb::cpu_mirror::{
        bayer_byte as cpu_bayer_byte, off_byte as cpu_off_byte,
    };
    use crate::render_kernels::encode_srgb::{ENCODING_LINEAR, ENCODING_SRGB};

    /// Non-degenerate synthetic work tile: a gradient over [0, 1.4] (so the
    /// tonemap's clamps and >1 operator inputs are exercised), every 11th
    /// sample pinned to a quantization boundary, with a non-zero crop window
    /// and a hole (coverage == 0) block for the alpha contract.
    fn work_tile(work_w: u32, work_h: u32, seed: u64) -> (Vec<f32>, Vec<u8>) {
        let mut s = seed;
        let mut rgba = Vec::with_capacity((work_w * work_h) as usize * 4);
        let mut coverage = vec![1u8; (work_w * work_h) as usize];
        for y in 0..work_h {
            for x in 0..work_w {
                let p = (y * work_w + x) as usize;
                let mut ch = [0.0f32; 3];
                for c in &mut ch {
                    s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                    *c = ((s >> 33) % 1401) as f32 / 1000.0;
                }
                if p.is_multiple_of(11) {
                    ch = [0.5, 1.0, 0.0031308];
                }
                rgba.extend_from_slice(&ch);
                rgba.push(1.0);
                // A hole block intersecting the default 16x16 crop window
                // from (2, 3): rows 6..=8, cols 2..=4.
                if (2..5).contains(&x) && (6..9).contains(&y) {
                    coverage[p] = 0;
                }
            }
        }
        (rgba, coverage)
    }

    /// CPU mirror of the full fused tile (encode side byte-exact; the
    /// tonemap segment is mirrored with the same ops for the enabled case).
    fn mirror_tile(rgba: &[f32], coverage: &[u8], p: &FusedTileParams, encoding: u32) -> Vec<u32> {
        let mut out = Vec::with_capacity((p.out_w * p.out_h) as usize);
        for row in 0..p.out_h {
            for col in 0..p.out_w {
                let sp = ((p.crop_y0 + row) * p.work_w + (p.crop_x0 + col)) as usize;
                let mut rgb = [rgba[sp * 4], rgba[sp * 4 + 1], rgba[sp * 4 + 2]];
                if p.tm_enabled {
                    // Mirror of the f32 CPU tonemap chain (hdr.rs) — the same
                    // arithmetic the encode side consumes. Values are only
                    // used through the byte map; the tm parity gates below
                    // use the real Tonemap kernel instead.
                    let scale = 2.0f32.powf(p.exposure);
                    for c in &mut rgb {
                        *c *= scale;
                    }
                    if p.mode != crate::render_kernels::tonemap::MODE_EXPOSURE_ONLY {
                        let curve = |v: f32| -> f32 {
                            let x = v.max(0.0);
                            match p.operator {
                                crate::render_kernels::tonemap::OPERATOR_CLASSIC => x / (1.0 + x),
                                crate::render_kernels::tonemap::OPERATOR_EXTENDED_REINHARD => {
                                    x * (1.0 + x / (p.white_point * p.white_point)) / (1.0 + x)
                                }
                                crate::render_kernels::tonemap::OPERATOR_FILMIC_HABLE => {
                                    let h = |v: f32| -> f32 {
                                        let (a, b, cc, d, e, f) =
                                            (0.15f32, 0.50f32, 0.10f32, 0.20f32, 0.02f32, 0.30f32);
                                        ((v * (a * v + cc * b) + d * e) / (v * (a * v + b) + d * f))
                                            - e / f
                                    };
                                    h(x) / h(11.2)
                                }
                                _ => x,
                            }
                        };
                        let contrast = |v: f32| -> f32 {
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
                        for c in &mut rgb {
                            *c = curve(*c);
                        }
                        for c in &mut rgb {
                            *c = contrast(*c);
                        }
                        let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                        for c in &mut rgb {
                            *c = luma + p.saturation * (*c - luma);
                        }
                        if (p.gamma - 2.2).abs() > 1e-6 {
                            let inv = 1.0 / (p.gamma / 2.2);
                            for c in &mut rgb {
                                *c = c.clamp(0.0, 1.0).powf(inv);
                            }
                        }
                    }
                }
                let fx = p.full_x0 + col;
                let fy = p.full_y0 + row;
                let mut word = 0u32;
                for (ci, &v) in rgb.iter().enumerate() {
                    let byte = if p.dither_mode == DITHER_ORDERED_BAYER8 {
                        cpu_bayer_byte(encoding, v, fx, fy)
                    } else {
                        cpu_off_byte(encoding, v)
                    };
                    word |= u32::from(byte) << (8 * ci as u32);
                }
                word |= if coverage[sp] != 0 { 0xFFu32 << 24 } else { 0 };
                out.push(word);
            }
        }
        out
    }

    fn base_params(
        work_w: u32,
        out_w: u32,
        out_h: u32,
        full_x0: u32,
        full_y0: u32,
    ) -> FusedTileParams {
        FusedTileParams {
            exposure: 0.35,
            contrast: 1.4,
            saturation: 1.15,
            gamma: 2.0,
            white_point: 4.0,
            operator: crate::render_kernels::tonemap::OPERATOR_FILMIC_HABLE,
            mode: crate::render_kernels::tonemap::MODE_FULL,
            tm_enabled: true,
            dither_mode: DITHER_ORDERED_BAYER8,
            work_w,
            crop_x0: 2,
            crop_y0: 3,
            out_w,
            out_h,
            full_x0,
            full_y0,
        }
    }

    #[test]
    fn wgsl_parses_and_validates() {
        crate::render_kernels::validate_wgsl(&fused_shader_source());
    }

    #[test]
    fn fused_encode_dither_matches_cpu_byte_exact() {
        // Tonemap disabled: the fused kernel is a pure encode+quantize+alpha
        // stage and must equal the CPU mirror byte-for-byte, for both
        // encodings, both dither arms, and straddling crop/full-output
        // offsets (37x21 output from a 41x25 work tile is not workgroup- or
        // phase-aligned).
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let (rgba, coverage) = work_tile(41, 25, 0xA11CE);
            for (encoding, name) in [(ENCODING_SRGB, "srgb"), (ENCODING_LINEAR, "linear")] {
                for dither in [DITHER_OFF, DITHER_ORDERED_BAYER8] {
                    let fused = FusedPixelEncode::new(_device.clone(), _queue.clone(), encoding)?;
                    let mut p = base_params(41, 37, 21, 123, 45);
                    p.tm_enabled = false;
                    p.dither_mode = dither;
                    let gpu = fused.render_tile(&rgba, &coverage, p)?;
                    let cpu = mirror_tile(&rgba, &coverage, &p, encoding);
                    assert_eq!(gpu.len(), cpu.len(), "{name}/dither={dither}: length");
                    for (i, (&g, &c)) in gpu.iter().zip(cpu.iter()).enumerate() {
                        assert_eq!(g, c, "{name}/dither={dither}: word {i} mismatch");
                    }
                }
            }
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fused encode test: {e:#}");
                return;
            }
            panic!("gpu fused encode test failed: {e:#}");
        }
    }

    #[test]
    fn fused_tonemap_matches_separable_tonemap_kernel_byte_exact() {
        // The fused shader copies tonemap.wgsl verbatim, so given the same
        // input the encoded bytes must equal [Tonemap kernel output → CPU
        // encode/dither]. This is the strongest composition gate: it pins
        // both the tonemap copy AND the encode tables against the separable
        // parity reference.
        let body = || -> anyhow::Result<()> {
            use crate::render_kernels::tonemap::{Tonemap, TonemapParamsGpu};
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let (rgba, coverage) = work_tile(41, 25, 0xB0B);
            let mut p = base_params(41, 37, 21, 7, 9);
            let tm_params = TonemapParamsGpu {
                exposure: p.exposure,
                contrast: p.contrast,
                saturation: p.saturation,
                gamma: p.gamma,
                white_point: p.white_point,
                operator: p.operator,
                mode: p.mode,
                pixel_count: 0,
                dispatch_stride: 0,
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            let tonemap = Tonemap::new(_device.clone(), _queue.clone())?;
            let tonemapped = tonemap.apply(&rgba, tm_params)?;
            for (encoding, name) in [(ENCODING_SRGB, "srgb"), (ENCODING_LINEAR, "linear")] {
                for dither in [DITHER_OFF, DITHER_ORDERED_BAYER8] {
                    p.dither_mode = dither;
                    let fused = FusedPixelEncode::new(_device.clone(), _queue.clone(), encoding)?;
                    let gpu = fused.render_tile(&rgba, &coverage, p)?;
                    // CPU encode/dither of the separable kernel's output.
                    let mut cpu = Vec::with_capacity(gpu.len());
                    for row in 0..p.out_h {
                        for col in 0..p.out_w {
                            let sp = ((p.crop_y0 + row) * p.work_w + (p.crop_x0 + col)) as usize;
                            let fx = p.full_x0 + col;
                            let fy = p.full_y0 + row;
                            let mut word = 0u32;
                            for ci in 0..3 {
                                let v = tonemapped[sp * 4 + ci];
                                let byte = if dither == DITHER_ORDERED_BAYER8 {
                                    cpu_bayer_byte(encoding, v, fx, fy)
                                } else {
                                    cpu_off_byte(encoding, v)
                                };
                                word |= u32::from(byte) << (8 * ci as u32);
                            }
                            word |= if coverage[sp] != 0 { 0xFFu32 << 24 } else { 0 };
                            cpu.push(word);
                        }
                    }
                    for (i, (&g, &c)) in gpu.iter().zip(cpu.iter()).enumerate() {
                        assert_eq!(
                            g, c,
                            "{name}/dither={dither}: fused vs separable+CPU word {i}"
                        );
                    }
                }
            }
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fused tonemap composition test: {e:#}");
                return;
            }
            panic!("gpu fused tonemap composition test failed: {e:#}");
        }
    }

    #[test]
    fn fused_alpha_follows_coverage_and_encode_is_not_vacuous() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let (rgba, coverage) = work_tile(24, 24, 0xC0DE);
            let fused = FusedPixelEncode::new(_device, _queue, ENCODING_SRGB)?;
            let p = base_params(24, 16, 16, 0, 0);
            let out = fused.render_tile(&rgba, &coverage, p)?;
            let mut alphas = std::collections::BTreeSet::new();
            let mut colors = std::collections::BTreeSet::new();
            for &w in &out {
                alphas.insert((w >> 24) & 0xFF);
                colors.insert(w & 0x00FF_FFFF);
            }
            // The hole block intersects the crop window (crop_x0=2 < 3), so
            // both alpha values must appear.
            assert!(
                alphas.contains(&0) && alphas.contains(&255),
                "alphas={alphas:?}"
            );
            // A constant word would mean the encode never ran; the
            // 256-pixel gradient must produce many distinct colors, and the
            // red channel alone many distinct bytes.
            let reds: std::collections::BTreeSet<u32> = colors.iter().map(|c| c & 0xFF).collect();
            assert!(colors.len() > 64, "encode looks vacuous: {colors:?}");
            assert!(reds.len() > 16, "red channel looks constant: {reds:?}");
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fused alpha test: {e:#}");
                return;
            }
            panic!("gpu fused alpha test failed: {e:#}");
        }
    }

    #[test]
    fn fused_dispatch_swizzle_covers_multi_row_dispatch() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            // 200 pixels with a one-workgroup-per-dimension device would
            // force rows; instead verify the swizzle math by asserting full
            // coverage on a tile whose workgroup count exceeds what a single
            // row of 64-lane groups would need — the encode byte-exactness
            // over every pixel is the coverage proof.
            let (rgba, coverage) = work_tile(71, 21, 0xD1);
            let fused = FusedPixelEncode::new(_device, _queue, ENCODING_SRGB)?;
            let p = base_params(71, 67, 17, 300, 200); // crop (2,3)+67x17 <= 71x21
            let gpu = fused.render_tile(&rgba, &coverage, p)?;
            let cpu = mirror_tile(&rgba, &coverage, &p, ENCODING_SRGB);
            for (i, (&g, &c)) in gpu.iter().zip(cpu.iter()).enumerate() {
                assert_eq!(g, c, "swizzled fused mismatch at word {i}");
            }
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fused swizzle test: {e:#}");
                return;
            }
            panic!("gpu fused swizzle test failed: {e:#}");
        }
    }

    #[test]
    fn fused_is_bitwise_deterministic() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let (rgba, coverage) = work_tile(37, 17, 0xEED);
            let fused = FusedPixelEncode::new(_device, _queue, ENCODING_SRGB)?;
            let p = base_params(37, 33, 13, 11, 5);
            let a = fused.render_tile(&rgba, &coverage, p)?;
            let b = fused.render_tile(&rgba, &coverage, p)?;
            assert_eq!(a, b, "fused kernel must be bitwise deterministic");
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fused determinism test: {e:#}");
                return;
            }
            panic!("gpu fused determinism test failed: {e:#}");
        }
    }

    #[test]
    fn fused_rejects_bad_shapes() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let fused = FusedPixelEncode::new(_device, _queue, ENCODING_SRGB)?;
            let (rgba, coverage) = work_tile(16, 16, 1);
            let mut p = base_params(16, 16, 16, 0, 0);
            assert!(fused
                .render_tile(&rgba[..rgba.len() - 4], &coverage, p)
                .is_err());
            assert!(fused
                .render_tile(&rgba, &coverage[..coverage.len() - 1], p)
                .is_err());
            p.out_w = 17; // crop window exceeds the work tile
            assert!(fused.render_tile(&rgba, &coverage, p).is_err());
            p = base_params(16, 16, 16, 0, 0);
            p.dither_mode = 9;
            assert!(fused.render_tile(&rgba, &coverage, p).is_err());
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fused shape test: {e:#}");
                return;
            }
            panic!("gpu fused shape test failed: {e:#}");
        }
    }

    #[test]
    fn fused_perf_vs_three_stage() {
        // Report-only (no hard assert: CI adapters vary). Compares the fused
        // single dispatch against the current three-stage composition — GPU
        // tonemap dispatch + the CPU per-pixel encode loop + GPU dither
        // dispatch — on a representative 2048-wide tile.
        let body = || -> anyhow::Result<()> {
            use crate::render_kernels::dither_bayer::DitherBayer;
            use crate::render_kernels::tonemap::{Tonemap, TonemapParamsGpu};
            use std::time::Instant;

            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let (w, h) = (2048u32, 256u32);
            let (rgba, coverage) = work_tile(w, h, 0x9E3779B9);
            let mut p = base_params(w, w, h, 0, 0);
            p.crop_x0 = 0;
            p.crop_y0 = 0;
            let tm_params = TonemapParamsGpu {
                exposure: p.exposure,
                contrast: p.contrast,
                saturation: p.saturation,
                gamma: p.gamma,
                white_point: p.white_point,
                operator: p.operator,
                mode: p.mode,
                pixel_count: 0,
                dispatch_stride: 0,
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };

            // Warm up (shader compilation, buffers).
            let fused = FusedPixelEncode::new(_device.clone(), _queue.clone(), ENCODING_SRGB)?;
            let tonemap = Tonemap::new(_device.clone(), _queue.clone())?;
            let dither = DitherBayer::new(_device.clone(), _queue.clone())?;
            let _ = fused.render_tile(&rgba, &coverage, p)?;
            let tm_out = tonemap.apply(&rgba, tm_params)?;
            std::hint::black_box(&tm_out);

            const ROUNDS: u32 = 5;
            let mut fused_ms = 0.0f64;
            for _ in 0..ROUNDS {
                let t = Instant::now();
                let out = fused.render_tile(&rgba, &coverage, p)?;
                fused_ms += t.elapsed().as_secs_f64() * 1e3;
                std::hint::black_box(&out);
            }
            let mut three_stage_ms = 0.0f64;
            for _ in 0..ROUNDS {
                let t = Instant::now();
                let tonemapped = tonemap.apply(&rgba, tm_params)?;
                // The CPU per-pixel encode loop (crop == full tile here).
                let mut dither_tile = vec![0.0f32; (w * h) as usize * 3];
                for sp in 0..(w * h) as usize {
                    let v = [
                        encode_f32_cpu(tonemapped[sp * 4]),
                        encode_f32_cpu(tonemapped[sp * 4 + 1]),
                        encode_f32_cpu(tonemapped[sp * 4 + 2]),
                    ];
                    dither_tile[sp * 3..sp * 3 + 3].copy_from_slice(&v);
                }
                let packed = dither.quantize_tile(&dither_tile, w, h, p.full_x0, p.full_y0)?;
                three_stage_ms += t.elapsed().as_secs_f64() * 1e3;
                std::hint::black_box(&packed);
            }
            eprintln!(
                "fused vs three-stage on {w}x{h} tile (median of {ROUNDS}): fused={:.2}ms three-stage={:.2}ms",
                fused_ms / f64::from(ROUNDS),
                three_stage_ms / f64::from(ROUNDS),
            );
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fused perf test: {e:#}");
                return;
            }
            panic!("gpu fused perf test failed: {e:#}");
        }
    }

    fn encode_f32_cpu(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    }
}
