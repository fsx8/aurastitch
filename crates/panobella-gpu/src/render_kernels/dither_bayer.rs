//! GPU port of ordered-Bayer 8x8 output dithering.
//!
//! Mirrors [`crate`] CPU reference `panobella-core/src/dither.rs:108`
//! (`quantize_bayer_f32`, driven by `quantize_rgb_f32_tile` in
//! `DitherMode::OrderedBayer8`): `floor(clamp(v,0,1)*255 + (B+0.5)/64)` with
//! the Bayer phase keyed on full-output pixel coordinates.
//!
//! * Parity bound: BYTE-EXACT vs the CPU quantizer for finite inputs (both
//!   sides are f32 with identical op order and no transcendentals); the gates
//!   assert exact u8 equality, which is strictly stronger than the warp
//!   kernel's ≤1e-3 linear bar.
//! * Determinism: pure per-pixel function of (input, x, y), no atomics —
//!   bitwise stable run-to-run. The full-output-coordinate phase key means a
//!   tiled GPU render equals a whole-image pass, exactly like the CPU tile
//!   contract (pinned by a tile-phase gate).
//! * Floyd–Steinberg stays on the CPU: sequential serpentine error diffusion
//!   (each output byte depends on accumulated error from up to 4
//!   predecessors); no parallel reordering can reproduce the pinned byte
//!   goldens (see `render_kernels/mod.rs`).
//! * Integration status (2026-10-14): wired on the u8 path; since the v2
//!   fast-follow, eligible u8 tiles quantize inside the fused
//!   tonemap+encode+dither kernel ([`super::fused_pixel`], the same
//!   full-output-coordinate phase and the same byte-exact contract), and
//!   this separable runner remains the parity reference plus the fallback
//!   (non-fused configs and the fused kernel's disable-on-failure). The
//!   packed-u32 output unpacks into the tile's RGB8 bytes (alpha is written
//!   by the coverage loop and is untouched here). `Off` and `FloydSteinberg`
//!   keep the CPU path (byte-identity gate; FS is serial).

use wgpu::util::DeviceExt as _;

const DITHER_BAYER_WGSL: &str = include_str!("../shaders/dither_bayer.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct DitherParams {
    w: u32,
    h: u32,
    /// Tile origin in full-output pixel coordinates (Bayer phase key).
    x0: u32,
    y0: u32,
}

unsafe impl bytemuck::Zeroable for DitherParams {}
unsafe impl bytemuck::Pod for DitherParams {}

/// Ordered-Bayer quantizer runner.
pub struct DitherBayer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
}

impl DitherBayer {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> anyhow::Result<Self> {
        let shader_src = DITHER_BAYER_WGSL;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("dither_bayer_wgsl"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dither_bayer_bgl"),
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
            label: Some("dither_bayer_pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("dither_bayer_pipeline"),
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

    /// Quantize a packed-RGB f32 tile (output-encoded values, nominal 0..=1,
    /// `w*h*3`) to packed-RGB u8 (`w*h*3`) under the canonical 8x8 Bayer
    /// pattern, `(x0, y0)` being the tile origin in full-output pixel
    /// coordinates. Mirrors `dither::quantize_rgb_f32_tile(..,
    /// OrderedBayer8)` input/output shapes.
    pub fn quantize_tile(
        &self,
        rgb_f32: &[f32],
        w: u32,
        h: u32,
        x0: u32,
        y0: u32,
    ) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(w > 0 && h > 0, "invalid dither tile dimensions");
        let px = (w as usize) * (h as usize);
        anyhow::ensure!(rgb_f32.len() == px * 3, "rgb tile length mismatch");
        crate::validate_storage_bytes(
            &self.device.limits(),
            std::mem::size_of_val(rgb_f32) as u64,
        )?;
        // Guard the dispatch shape explicitly: wgpu surfaces over-limit
        // dispatches as async device errors, not Err, and the wiring contract
        // requires a clean CPU fallback.
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension;
        anyhow::ensure!(
            w.div_ceil(16) <= max_wg && h.div_ceil(16) <= max_wg,
            "dither tile dimensions exceed the device dispatch limit"
        );

        let in_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("dither_in_buf"),
                contents: bytemuck::cast_slice(rgb_f32),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let out_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dither_out_buf"),
            size: (px * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let params = DitherParams { w, h, x0, y0 };
        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("dither_params_buf"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dither_bg"),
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
            label: Some("dither_readback"),
            size: (px * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("dither_bayer_encoder"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("dither_bayer_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            let wg = 16u32;
            pass.dispatch_workgroups(w.div_ceil(wg), h.div_ceil(wg), 1);
        }
        enc.copy_buffer_to_buffer(&out_buf, 0, &readback, 0, (px * 4) as u64);
        self.queue.submit(Some(enc.finish()));

        let packed = map_read_u32(&self.device, &readback, px)?;
        let mut out = Vec::with_capacity(px * 3);
        for v in packed {
            out.push((v & 0xFF) as u8);
            out.push(((v >> 8) & 0xFF) as u8);
            out.push(((v >> 16) & 0xFF) as u8);
        }
        Ok(out)
    }
}

fn map_read_u32(
    device: &wgpu::Device,
    readback: &wgpu::Buffer,
    words: usize,
) -> anyhow::Result<Vec<u32>> {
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
    let out: Vec<u32> = bytemuck::cast_slice(&data).to_vec();
    drop(data);
    readback.unmap();
    anyhow::ensure!(out.len() == words, "dither readback length mismatch");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// f32 mirror of `dither::quantize_bayer_f32` (dither.rs:108) + the
    /// `OrderedBayer8` arm of `quantize_rgb_f32_tile` (dither.rs:136), with
    /// the canonical Bayer table copied verbatim from dither.rs:80.
    const BAYER_8X8: [[u8; 8]; 8] = [
        [0, 32, 8, 40, 2, 34, 10, 42],
        [48, 16, 56, 24, 50, 18, 58, 26],
        [12, 44, 4, 36, 14, 46, 6, 38],
        [60, 28, 52, 20, 62, 30, 54, 22],
        [3, 35, 11, 43, 1, 33, 9, 41],
        [51, 19, 59, 27, 49, 17, 57, 25],
        [15, 47, 7, 39, 13, 45, 5, 37],
        [63, 31, 55, 23, 61, 29, 53, 21],
    ];

    fn bayer_threshold(x: u32, y: u32) -> f32 {
        (f32::from(BAYER_8X8[(y & 7) as usize][(x & 7) as usize]) + 0.5) / 64.0
    }

    fn quantize_bayer_f32(v: f32, x: u32, y: u32) -> u8 {
        let level = v.clamp(0.0, 1.0) * 255.0 + bayer_threshold(x, y);
        level.floor().clamp(0.0, 255.0) as u8
    }

    fn quantize_tile_mirror(rgb: &[f32], w: u32, h: u32, x0: u32, y0: u32) -> Vec<u8> {
        let mut out = vec![0u8; (w as usize) * (h as usize) * 3];
        for row in 0..h as usize {
            for col in 0..w as usize {
                let p = row * (w as usize) + col;
                for c in 0..3 {
                    out[p * 3 + c] =
                        quantize_bayer_f32(rgb[p * 3 + c], x0 + col as u32, y0 + row as u32);
                }
            }
        }
        out
    }

    /// Mixed-level tile: a diagonal gradient plus clamped endpoints, so every
    /// threshold row of the Bayer matrix is exercised with values near
    /// quantization boundaries.
    fn gradient_rgb(w: u32, h: u32) -> Vec<f32> {
        let n = (w as usize) * (h as usize);
        let mut v = Vec::with_capacity(n * 3);
        for p in 0..n {
            let x = p % w as usize;
            let y = p / w as usize;
            let t = (x + y * 3) as f32 / ((w + h * 3 - 3).max(1)) as f32;
            // Keep one channel pinned at the clamp boundaries every 11px.
            let boundary = if (p % 11) == 0 { 1.0 } else { t };
            v.extend_from_slice(&[t, 1.0 - t, boundary]);
        }
        v
    }

    #[test]
    fn wgsl_parses_and_validates() {
        crate::render_kernels::validate_wgsl(DITHER_BAYER_WGSL);
    }

    fn dither_case(w: u32, h: u32, x0: u32, y0: u32) -> anyhow::Result<()> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let dither = DitherBayer::new(_device, _queue)?;

        let rgb = gradient_rgb(w, h);
        let gpu = dither.quantize_tile(&rgb, w, h, x0, y0)?;
        let cpu = quantize_tile_mirror(&rgb, w, h, x0, y0);
        assert_eq!(gpu.len(), cpu.len());
        for (i, (&g, &c)) in gpu.iter().zip(cpu.iter()).enumerate() {
            assert_eq!(g, c, "byte mismatch at sample {i}: gpu={g} cpu={c}");
        }
        Ok(())
    }

    #[test]
    fn gpu_bayer_is_byte_exact_vs_cpu() {
        // Sizes that straddle workgroup boundaries (37x29 is not a multiple
        // of 16) plus a non-zero tile phase.
        let cases = [(37u32, 29u32, 0u32, 0u32), (16, 16, 123, 45), (5, 3, 8, 4)];
        for (w, h, x0, y0) in cases {
            if let Err(e) = dither_case(w, h, x0, y0) {
                if crate::render_kernels::is_adapter_absent(&e) {
                    eprintln!("skipping gpu dither test: {e:#}");
                    return;
                }
                panic!("gpu dither byte-exactness failed for {w}x{h}@({x0},{y0}): {e:#}");
            }
        }
    }

    #[test]
    fn gpu_bayer_tile_phase_matches_whole_image_pass() {
        // The dither phase is keyed on full-output coordinates: a GPU tile at
        // offset (8, 4) must equal the matching window of a whole-image pass.
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let dither = DitherBayer::new(_device, _queue)?;
            let (w, h) = (17u32, 9u32);
            let rgb = gradient_rgb(w, h);
            let whole = dither.quantize_tile(&rgb, w, h, 0, 0)?;

            let (sub_w, sub_h) = (5u32, 3u32);
            let mut sub = Vec::with_capacity((sub_w * sub_h * 3) as usize);
            for row in 0..sub_h {
                for col in 0..sub_w {
                    let p = (((4 + row) * w + (8 + col)) as usize) * 3;
                    sub.extend_from_slice(&rgb[p..p + 3]);
                }
            }
            let tiled = dither.quantize_tile(&sub, sub_w, sub_h, 8, 4)?;
            for row in 0..sub_h {
                for col in 0..sub_w {
                    let whole_p = (((4 + row) * w + (8 + col)) as usize) * 3;
                    let tiled_p = ((row * sub_w + col) as usize) * 3;
                    assert_eq!(
                        &tiled[tiled_p..tiled_p + 3],
                        &whole[whole_p..whole_p + 3],
                        "tile phase mismatch at ({col},{row})"
                    );
                }
            }
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu dither tile-phase test: {e:#}");
                return;
            }
            panic!("gpu dither tile-phase test failed: {e:#}");
        }
    }

    #[test]
    fn gpu_bayer_dithers_flat_gray_across_levels() {
        // Anti-vacuous: a broken kernel that round-to-nearests would collapse
        // flat gray to one level; the ordered pattern must span several.
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let dither = DitherBayer::new(_device, _queue)?;
            let flat = vec![0.5f32; 16 * 16 * 3];
            let out = dither.quantize_tile(&flat, 16, 16, 0, 0)?;
            let uniq: std::collections::BTreeSet<u8> = out.iter().copied().collect();
            anyhow::ensure!(uniq.len() >= 2, "flat gray collapsed: {uniq:?}");
            let mean = out.iter().map(|&v| f64::from(v)).sum::<f64>() / out.len() as f64;
            anyhow::ensure!(
                (mean - 127.5).abs() < 2.0,
                "dither mean should preserve the level, got {mean}"
            );
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu dither flat-gray test: {e:#}");
                return;
            }
            panic!("gpu dither flat-gray test failed: {e:#}");
        }
    }

    #[test]
    fn gpu_bayer_is_bitwise_deterministic() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let dither = DitherBayer::new(_device, _queue)?;
            let rgb = gradient_rgb(33, 21);
            let a = dither.quantize_tile(&rgb, 33, 21, 7, 9)?;
            let b = dither.quantize_tile(&rgb, 33, 21, 7, 9)?;
            assert_eq!(a, b, "dither kernel must be bitwise deterministic");
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu dither determinism test: {e:#}");
                return;
            }
            panic!("gpu dither determinism test failed: {e:#}");
        }
    }
}
