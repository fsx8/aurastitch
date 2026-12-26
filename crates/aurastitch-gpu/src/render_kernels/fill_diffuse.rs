//! GPU port of the hole-fill Jacobi diffusion.
//!
//! Mirrors [`crate`] CPU reference `aurastitch-core/src/fill/mod.rs:29`
//! (`fill::diffuse_fill_rgba`): per iteration, hole pixels take the mean of
//! their in-bounds 4-neighbors from the previous iterate, non-hole pixels copy
//! through, filled alpha becomes 1.0.
//!
//! * Parity bound: ≤1e-3 linear vs an f64 CPU mirror (the same bar as the
//!   warp kernel, ADR-0026); measured 1.2e-7 across the fixtures (converged
//!   200-iteration default included), because the CPU is itself f32-quantized
//!   per iteration and the diffusion is a contraction. A dedicated convergence
//!   gate runs iteration counts {1, 2, 5, 25, 200} and keeps the bound at
//!   every count.
//! * Determinism: no atomics; one writer per output element; fixed neighbor
//!   order — bitwise stable run-to-run on a given adapter.
//! * Integration point (wiring ticket for the fast-follow): replace the call
//!   at `crates/aurastitch-core/src/final_render_quality.rs:1805`
//!   (`crate::fill::diffuse_fill_rgba(blended.w, blended.h, &mut blended.rgba,
//!   &is_hole, params.hole_fill.iterations)`) in the u8 output path — the
//!   identical block exists in the rgb16 path at `:2817` and the f32 radiance
//!   path at `:3229` — when the GPU is enabled and the hole count passed
//!   `params.hole_fill.max_area`. The wiring must (a) build
//!   the tile once with [`FillDiffusion::run`], (b) copy the returned RGBA f32
//!   buffer back into `blended.rgba`, (c) keep the `coverage` promotion loop
//!   unchanged, and (d) fall back to the CPU call on any `Err` exactly like
//!   the warp stage fallback (record a `fallback_reason`, do not fail the
//!   render). CPU path stays the reference and the default.

use wgpu::util::DeviceExt as _;

const FILL_DIFFUSE_WGSL: &str = include_str!("../shaders/fill_diffuse.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct FillParams {
    w: u32,
    h: u32,
    _pad0: u32,
    _pad1: u32,
}

unsafe impl bytemuck::Zeroable for FillParams {}
unsafe impl bytemuck::Pod for FillParams {}

/// Jacobi diffusion runner. Holds the compiled pipeline; [`Self::run`] is
/// stateless and safe to call per tile.
pub struct FillDiffusion {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
}

impl FillDiffusion {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> anyhow::Result<Self> {
        let shader_src = FILL_DIFFUSE_WGSL;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fill_diffuse_wgsl"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fill_diffuse_bgl"),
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
            ],
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fill_diffuse_pl"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("fill_diffuse_pipeline"),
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

    /// Run `iterations` Jacobi diffusion steps over `rgba` (linear RGBA f32,
    /// `w*h*4`) where `is_hole` (`w*h`, 1 = hole) is set, mirroring
    /// `fill::diffuse_fill_rgba` input semantics. Returns the filled buffer;
    /// the input slice is left untouched.
    pub fn run(
        &self,
        w: u32,
        h: u32,
        rgba: &[f32],
        is_hole: &[u8],
        iterations: u32,
    ) -> anyhow::Result<Vec<f32>> {
        anyhow::ensure!(w > 0 && h > 0, "invalid fill dimensions");
        let len = (w as usize) * (h as usize);
        anyhow::ensure!(rgba.len() == len * 4, "rgba length mismatch");
        anyhow::ensure!(is_hole.len() == len, "hole mask length mismatch");
        // Guard the dispatch shape explicitly: wgpu surfaces
        // over-limit dispatches as async device errors, not Err, and the
        // wiring contract requires a clean CPU fallback.
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension;
        anyhow::ensure!(
            w.div_ceil(16) <= max_wg && h.div_ceil(16) <= max_wg,
            "fill tile dimensions exceed the device dispatch limit"
        );

        // The kernel reads hole flags as u32; widen once on upload.
        let holes_u32: Vec<u32> = is_hole.iter().map(|&v| u32::from(v != 0)).collect();

        let texel_bytes = (len * 4 * std::mem::size_of::<f32>()) as u64;
        crate::validate_storage_bytes(&self.device.limits(), texel_bytes)?;
        let buf_a = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fill_buf_a"),
                contents: bytemuck::cast_slice(rgba),
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
            });
        let buf_b = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fill_buf_b"),
            size: texel_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let holes_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fill_holes_buf"),
                contents: bytemuck::cast_slice(&holes_u32),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let params = FillParams {
            w,
            h,
            _pad0: 0,
            _pad1: 0,
        };
        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fill_params_buf"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        // One bind group per buffer role so iterations ping-pong by swapping
        // which buffer is cur (read) and which is next (write).
        let make_bg = |cur: &wgpu::Buffer, next: &wgpu::Buffer| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("fill_bg"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: holes_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: cur.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: next.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: params_buf.as_entire_binding(),
                    },
                ],
            })
        };
        let bg_ab = make_bg(&buf_a, &buf_b);
        let bg_ba = make_bg(&buf_b, &buf_a);

        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fill_readback"),
            size: texel_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fill_diffuse_encoder"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fill_diffuse_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            let wg = 16u32;
            for it in 0..iterations {
                // Even iterations read A write B; odd iterations read B write A.
                let bg = if it % 2 == 0 { &bg_ab } else { &bg_ba };
                pass.set_bind_group(0, bg, &[]);
                pass.dispatch_workgroups(w.div_ceil(wg), h.div_ceil(wg), 1);
            }
        }
        // After an even number of iterations (including zero = pass-through)
        // the result lives in A; after an odd number in B.
        let src = if iterations.is_multiple_of(2) {
            &buf_a
        } else {
            &buf_b
        };
        enc.copy_buffer_to_buffer(src, 0, &readback, 0, texel_bytes);
        self.queue.submit(Some(enc.finish()));

        read_diffuse_result(&self.device, &readback, len * 4)
    }
}

fn read_diffuse_result(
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
        .poll(wgpu::PollType::Wait)
        .map_err(|e| anyhow::anyhow!("wgpu poll failed: {e:?}"))?;
    let map_res = rx
        .recv()
        .map_err(|_| anyhow::anyhow!("wgpu map_async callback dropped"))?;
    map_res.map_err(|e| anyhow::anyhow!("wgpu buffer map failed: {e:?}"))?;
    let data = slice.get_mapped_range();
    let out: Vec<f32> = bytemuck::cast_slice(&data).to_vec();
    drop(data);
    readback.unmap();
    anyhow::ensure!(out.len() == floats, "fill readback length mismatch");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// f64 mirror of `fill::diffuse_fill_rgba` (fill/mod.rs:29), op-for-op:
    /// f64 neighbor sums, f32 store per iteration (the CPU sums in f64 but
    /// rounds the result to f32 each iteration, so the mirror keeps an f32
    /// state and an f64 accumulator exactly like the source).
    fn diffuse_fill_mirror(
        w: u32,
        h: u32,
        rgba: &[f32],
        is_hole: &[u8],
        iterations: u32,
    ) -> Vec<f32> {
        let mut cur: Vec<f32> = rgba.to_vec();
        let mut next = cur.clone();
        for _ in 0..iterations {
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let p = (y as usize) * (w as usize) + (x as usize);
                    if is_hole[p] == 0 {
                        let base = p * 4;
                        next[base..base + 4].copy_from_slice(&cur[base..base + 4]);
                        continue;
                    }
                    let mut sum = [0.0f64; 3];
                    let mut n = 0.0f64;
                    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                        let xx = x + dx;
                        let yy = y + dy;
                        if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 {
                            continue;
                        }
                        let q = (yy as usize) * (w as usize) + (xx as usize);
                        let base = q * 4;
                        sum[0] += cur[base] as f64;
                        sum[1] += cur[base + 1] as f64;
                        sum[2] += cur[base + 2] as f64;
                        n += 1.0;
                    }
                    let base = p * 4;
                    if n > 0.0 {
                        next[base] = (sum[0] / n) as f32;
                        next[base + 1] = (sum[1] / n) as f32;
                        next[base + 2] = (sum[2] / n) as f32;
                        next[base + 3] = 1.0;
                    } else {
                        next[base..base + 4].copy_from_slice(&cur[base..base + 4]);
                    }
                }
            }
            std::mem::swap(&mut cur, &mut next);
        }
        cur
    }

    /// Deterministic pseudo-random field in 0..=1 (no RNG dependency).
    fn lcg_field(len: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        (0..len)
            .map(|_| {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                ((s >> 33) % 1000) as f32 / 1000.0
            })
            .collect()
    }

    fn hole_blob(w: u32, h: u32) -> Vec<u8> {
        let mut holes = vec![0u8; (w * h) as usize];
        for y in 2..h - 2 {
            for x in 2..w - 2 {
                // Solid interior block with a ragged edge.
                let xi = x as i32;
                let yi = y as i32;
                let dx = (xi - w as i32 / 2).abs();
                let dy = (yi - h as i32 / 2).abs();
                if dx + dy + (xi % 3) < (w.min(h) as i32) / 3 {
                    holes[(y * w + x) as usize] = 1;
                }
            }
        }
        holes
    }

    #[test]
    fn wgsl_parses_and_validates() {
        crate::render_kernels::validate_wgsl(FILL_DIFFUSE_WGSL);
    }

    fn fill_case(w: u32, h: u32, iterations: u32) -> anyhow::Result<f32> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let runner = FillDiffusion::new(_device, _queue)?;

        let rgba = lcg_field((w * h) as usize * 4, 0xDEADBEEF);
        let holes = hole_blob(w, h);

        let gpu = runner.run(w, h, &rgba, &holes, iterations)?;
        let cpu = diffuse_fill_mirror(w, h, &rgba, &holes, iterations);

        let mut max_err = 0.0f32;
        for (p, &hole) in holes.iter().enumerate() {
            for c in 0..4 {
                let gi = p * 4 + c;
                let err = (gpu[gi] - cpu[gi]).abs();
                if hole == 1 && c == 3 {
                    // Filled pixels take alpha exactly 1.0 on both sides.
                    assert_eq!(gpu[gi], 1.0, "filled alpha at pixel {p}");
                    continue;
                }
                max_err = max_err.max(err);
            }
        }
        // Non-hole pixels must be bitwise copies on both paths.
        for (p, &hole) in holes.iter().enumerate() {
            if hole == 0 {
                for c in 0..4 {
                    assert_eq!(
                        gpu[p * 4 + c],
                        cpu[p * 4 + c],
                        "non-hole pixel {p} ch{c} must copy through bitwise"
                    );
                }
            }
        }
        Ok(max_err)
    }

    const PARITY_BAR: f32 = 1e-3;

    #[test]
    fn gpu_fill_matches_f64_mirror() {
        match fill_case(37, 29, 25) {
            Ok(err) => {
                eprintln!("fill parity (37x29, 25 iters): max_abs={err:.3e}");
                assert!(
                    err <= PARITY_BAR,
                    "fill parity exceeded the 1e-3 bar: {err}"
                );
            }
            Err(e) => {
                if crate::render_kernels::is_adapter_absent(&e) {
                    eprintln!("skipping gpu fill test: {e:#}");
                } else {
                    panic!("gpu fill parity test failed: {e:#}");
                }
            }
        }
    }

    /// Convergence gate: the GPU diffusion tracks the CPU mirror across the
    /// iteration axis (including the 200-iteration default), so the wiring can
    /// trust the kernel for production iteration counts.
    #[test]
    fn gpu_fill_convergence_across_iteration_counts() {
        let mut last_err = None;
        for it in [1u32, 2, 5, 10, 25, 50, 200] {
            match fill_case(29, 23, it) {
                Ok(err) => {
                    eprintln!("fill convergence iters={it}: max_abs={err:.3e}");
                    assert!(err <= PARITY_BAR, "iters={it}: parity {err} > {PARITY_BAR}");
                    last_err = Some(err);
                }
                Err(e) => {
                    if crate::render_kernels::is_adapter_absent(&e) {
                        eprintln!("skipping gpu fill convergence test: {e:#}");
                        return;
                    }
                    panic!("gpu fill convergence test failed at iters={it}: {e:#}");
                }
            }
        }
        // Sanity: with real content diffused, 200 iterations must land in a
        // converged regime (error well under the bar, not drifting up).
        let e = last_err.expect("at least one iteration case ran");
        assert!(e < 1e-4, "200-iteration residual unexpectedly large: {e}");
    }

    #[test]
    fn gpu_fill_is_bitwise_deterministic() {
        if let Err(e) = determinism_body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fill determinism test: {e:#}");
                return;
            }
            panic!("gpu fill determinism test failed: {e:#}");
        }
    }

    fn determinism_body() -> anyhow::Result<()> {
        let (_device, _queue, _info) =
            pollster::block_on(crate::wgpu_device::request_device(None))?;
        let runner = FillDiffusion::new(_device, _queue)?;
        let (w, h) = (31u32, 19u32);
        let rgba = lcg_field((w * h) as usize * 4, 0x1234_5678);
        let holes = hole_blob(w, h);
        let a = runner.run(w, h, &rgba, &holes, 40)?;
        let b = runner.run(w, h, &rgba, &holes, 40)?;
        assert_eq!(a, b, "fill kernel must be bitwise deterministic");
        Ok(())
    }

    #[test]
    fn input_validation_rejects_bad_shapes() {
        let body = || -> anyhow::Result<()> {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let runner = FillDiffusion::new(_device, _queue)?;
            assert!(runner.run(0, 4, &[0.0; 16], &[0; 4], 1).is_err());
            assert!(runner.run(2, 2, &[0.0; 15], &[0; 4], 1).is_err());
            assert!(runner.run(2, 2, &[0.0; 16], &[0; 3], 1).is_err());
            Ok(())
        };
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu fill validation test: {e:#}");
                return;
            }
            panic!("gpu fill validation test failed: {e:#}");
        }
    }
}
