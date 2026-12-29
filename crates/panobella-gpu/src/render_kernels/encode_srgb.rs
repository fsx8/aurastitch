//! Inverse-threshold-table u8 encode: CPU table builder + GPU probe runner.
//!
//! This is the v2 resolution of the ADR-0029 "encode is a standalone port
//! non-goal" note. The first implementation attempt (a Dekker double-single
//! `powf(1/2.4)` chain, the PE renderer's `shaders.ts` technique) was
//! measured exhaustively against the CPU encoder over the whole f32 [0,1]
//! domain and flipped 6 bytes in 1,065,353,216 inputs on Apple silicon —
//! every one traceable to the CPU libm powf itself deviating from
//! correctly-rounded by ~0.5 ulp (e.g. x = 0.23264079), which no GPU-side
//! computation can replicate portably. The byte map, however, is a MONOTONE
//! STEP FUNCTION of the input, so the GPU evaluates it exactly with an
//! inverse threshold table built on the CPU from (mirrors of) the real
//! encoder — no transcendental, no SFU, no contraction surface; comparisons
//! on exact f32 values are exact on every adapter.
//!
//! * Table construction: for each dither phase p (0..64) and byte level k
//!   (1..=255), `t[p][k]` = the smallest f32 x whose CPU encode + quantize
//!   yields >= k, found by bisecting the f32 bit range against the mirrored
//!   CPU encoder. The Off (round-to-nearest) arm gets its own 255-entry row.
//!   Construction asserts, per entry, `f(t) >= k > f(predecessor(t))` and
//!   row monotonicity.
//! * Parity bound: BYTE-EXACT vs the CPU encoder for every f32 input, given
//!   the CPU byte map is monotone — asserted around every threshold at build
//!   time, cross-checked against the real (non-mirrored) core encoders by
//!   `crates/panobella-core/tests/gpu_encode_sweep.rs`, and verified
//!   exhaustively over the f32 [0,1] domain by the ignored sweep there
//!   (`-- --ignored`).
//! * Scope: ViewTransform::None + BT.709 output primaries, one
//!   OutputEncoding per table set (sRGB or Linear — the encoding is baked
//!   into the thresholds). Floyd–Steinberg stays CPU (see
//!   `render_kernels/mod.rs`).
//! * Determinism: table lookups + comparisons only — bitwise stable
//!   run-to-run and adapter-independent by construction.

use std::sync::OnceLock;
use wgpu::util::DeviceExt as _;

const ENCODE_TABLES_COMMON_WGSL: &str = include_str!("../shaders/encode_tables_common.wgsl");
const ENCODE_PROBE_WGSL: &str = include_str!("../shaders/encode_srgb_probe.wgsl");

/// Full concatenated probe shader source (shared encode functions + probe
/// entry point) — used by the naga validation gate and the runner.
pub fn probe_shader_source() -> String {
    format!("{ENCODE_TABLES_COMMON_WGSL}{ENCODE_PROBE_WGSL}")
}

/// `ColorPolicy::OutputEncoding::SRGB`.
pub const ENCODING_SRGB: u32 = 0;
/// `ColorPolicy::OutputEncoding::Linear`.
pub const ENCODING_LINEAR: u32 = 1;

/// Threshold row for the Off arm (k = 1..=255 at index k-1) plus the 64
/// Bayer phases; the layout mirrors `encode_tables_common.wgsl`.
pub const TABLE_LEN: usize = 255 + 64 * 255;

// ---- CPU encoder mirrors ----------------------------------------------------
//
// Verbatim op-for-op mirrors of the production CPU encoders
// (`panobella-core/src/color/transfer.rs::linear_f32_to_srgb_u8`,
// `color/policy.rs::encode_linear_rgb_to_u8/_f32`, `dither.rs`). These run
// in production: the threshold tables are BUILT from them at init. The core
// sweep gate cross-checks every built threshold against the real functions,
// so mirror drift cannot fake a pass.
pub mod cpu_mirror {
    /// `policy::encode_linear_rgb_to_f32`, sRGB arm.
    pub fn encode_srgb_f32(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    }

    /// `policy::encode_linear_rgb_to_f32`, Linear arm (passthrough).
    pub fn encode_linear_f32(x: f32) -> f32 {
        x
    }

    /// `transfer::linear_f32_to_srgb_u8`.
    pub fn off_byte_srgb(x: f32) -> u8 {
        let x = x.clamp(0.0, 1.0);
        let y = if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        };
        (y * 255.0).round().clamp(0.0, 255.0) as u8
    }

    /// `policy::encode_linear_rgb_to_u8`, Linear arm.
    pub fn off_byte_linear(x: f32) -> u8 {
        (x.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8
    }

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

    fn bayer_threshold(fx: u32, fy: u32) -> f32 {
        (f32::from(BAYER_8X8[(fy & 7) as usize][(fx & 7) as usize]) + 0.5) / 64.0
    }

    /// The composed dithered arm: `encode_linear_rgb_to_f32` then
    /// `dither::quantize_bayer_f32` at full-output phase `(fx, fy)`.
    pub fn bayer_byte(encoding: u32, x: f32, fx: u32, fy: u32) -> u8 {
        let y = match encoding {
            super::ENCODING_SRGB => encode_srgb_f32(x),
            _ => encode_linear_f32(x),
        };
        let level = y.clamp(0.0, 1.0) * 255.0 + bayer_threshold(fx, fy);
        level.floor().clamp(0.0, 255.0) as u8
    }

    /// The Off (round-to-nearest) arm for one encoding.
    pub fn off_byte(encoding: u32, x: f32) -> u8 {
        match encoding {
            super::ENCODING_SRGB => off_byte_srgb(x),
            _ => off_byte_linear(x),
        }
    }
}

// ---- table construction -----------------------------------------------------

/// Smallest f32 x (bit pattern searched over the non-negative [0, 1] range)
/// with `f(x) >= k`, by bisection on the bit pattern (bit order equals value
/// order for non-negative floats).
fn threshold_where_at_least(k: u8, f: &dyn Fn(f32) -> u8) -> f32 {
    let mut lo = 0u32; // f(0) = 0 < k (k >= 1)
    let mut hi = 0x3F80_0000u32; // f(1) = 255 >= k
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if f(f32::from_bits(mid)) >= k {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    f32::from_bits(hi)
}

/// Build one encoding's threshold table and verify it entry-by-entry.
pub fn build_threshold_table(encoding: u32) -> anyhow::Result<Box<[f32]>> {
    anyhow::ensure!(
        encoding == ENCODING_SRGB || encoding == ENCODING_LINEAR,
        "invalid encoding discriminant"
    );
    let mut t = vec![0f32; TABLE_LEN].into_boxed_slice();
    // Off arm: byte = round-to-nearest encode.
    for k in 1u8..=255 {
        t[usize::from(k) - 1] = threshold_where_at_least(k, &|x| cpu_mirror::off_byte(encoding, x));
    }
    // Bayer arm: 64 phases, byte = bayer-quantized encode.
    for p in 0u32..64 {
        let (fx, fy) = (p & 7, p >> 3);
        for k in 1u8..=255 {
            t[255 + (p as usize) * 255 + usize::from(k) - 1] =
                threshold_where_at_least(k, &|x| cpu_mirror::bayer_byte(encoding, x, fx, fy));
        }
    }
    // Verify every entry against the mirror: f(t) >= k > f(predecessor(t)),
    // and row monotonicity (required by the shader's bisection).
    let check = |x: f32, f: &dyn Fn(f32) -> u8| -> (u8, u8) {
        let prev = f32::from_bits(x.to_bits().saturating_sub(1));
        (f(prev), f(x))
    };
    for k in 1u8..=255 {
        let idx = usize::from(k) - 1;
        let x = t[idx];
        let (below, at) = check(x, &|x| cpu_mirror::off_byte(encoding, x));
        anyhow::ensure!(
            u32::from(below) < u32::from(k) && u32::from(at) >= u32::from(k),
            "off-arm threshold k={k} not verified: f({x:e}) = {at}"
        );
        if k < 255 {
            anyhow::ensure!(x <= t[idx + 1], "off-arm thresholds not monotone at k={k}");
        }
    }
    for p in 0u32..64 {
        let (fx, fy) = (p & 7, p >> 3);
        for k in 1u8..=255 {
            let idx = 255 + (p as usize) * 255 + usize::from(k) - 1;
            let x = t[idx];
            let (below, at) = check(x, &|x| cpu_mirror::bayer_byte(encoding, x, fx, fy));
            anyhow::ensure!(
                u32::from(below) < u32::from(k) && u32::from(at) >= u32::from(k),
                "bayer threshold p={p} k={k} not verified: f({x:e}) = {at}"
            );
            if k < 255 {
                anyhow::ensure!(
                    x <= t[idx + 1],
                    "bayer thresholds not monotone at p={p} k={k}"
                );
            }
        }
    }
    Ok(t)
}

/// One encoding's threshold table (Off row + 64 Bayer rows).
type ThresholdTable = Box<[f32]>;

/// Process-lifetime cache of both encodings' tables (2 x 66 KB). Building
/// takes ~0.5M mirrored-encoder evaluations once per process; the tables are
/// pure functions of the CPU encoder, so they are constant for the process.
fn cached_tables() -> &'static (ThresholdTable, ThresholdTable) {
    static TABLES: OnceLock<(ThresholdTable, ThresholdTable)> = OnceLock::new();
    TABLES.get_or_init(|| {
        (
            build_threshold_table(ENCODING_SRGB).expect("srgb encode table"),
            build_threshold_table(ENCODING_LINEAR).expect("linear encode table"),
        )
    })
}

/// The cached threshold table for one encoding (see [`ENCODING_SRGB`] /
/// [`ENCODING_LINEAR`]). Exposed so the wiring can upload the exact bytes the
/// GPU kernels consume and so the core-side gates can cross-check the tables
/// against the real (non-mirrored) encoders.
pub fn threshold_table(encoding: u32) -> anyhow::Result<&'static [f32]> {
    match encoding {
        ENCODING_SRGB => Ok(&cached_tables().0),
        ENCODING_LINEAR => Ok(&cached_tables().1),
        _ => anyhow::bail!("invalid encoding discriminant"),
    }
}

// ---- GPU probe runner --------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct ProbeParams {
    pixel_count: u32,
    dispatch_stride: u32,
    bayer_phase: u32,
    _pad0: u32,
}

unsafe impl bytemuck::Zeroable for ProbeParams {}
unsafe impl bytemuck::Pod for ProbeParams {}

/// Encode probe runner: dispatches the production encode (threshold lookup)
/// over an input array. `words[i] = off_arm_byte | bayer_arm_byte << 8`, the
/// bayer arm at the runner's configured phase.
pub struct EncodeProbe {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
    thresholds_buf: wgpu::Buffer,
    bayer_phase: u32,
}

impl EncodeProbe {
    /// Build a probe for one encoding + bayer phase (0..64). Uploads the
    /// encoding's threshold table.
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        encoding: u32,
        bayer_phase: u32,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            encoding == ENCODING_SRGB || encoding == ENCODING_LINEAR,
            "invalid encoding discriminant"
        );
        anyhow::ensure!(bayer_phase < 64, "bayer phase must be in 0..64");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("encode_srgb_probe_wgsl"),
            source: wgpu::ShaderSource::Wgsl(probe_shader_source().into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("encode_probe_bgl"),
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
                // Shared with the fused kernel's contract: binding 4 is the
                // threshold table (see encode_tables_common.wgsl).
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
            label: Some("encode_probe_pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("encode_probe_pipeline"),
            layout: Some(&pl),
            module: &shader,
            entry_point: Some("probe_main"),
            compilation_options: Default::default(),
            cache: None,
        });

        let thresholds_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("encode_thresholds_buf"),
            contents: bytemuck::cast_slice(threshold_table(encoding)?),
            usage: wgpu::BufferUsages::STORAGE,
        });

        Ok(Self {
            device,
            queue,
            pipeline,
            bgl,
            thresholds_buf,
            bayer_phase,
        })
    }

    /// Encode a flat array of linear-light x inputs; returns one packed word
    /// per input: low byte = Off arm, next byte = OrderedBayer8 arm at the
    /// configured phase.
    pub fn encode(&self, xs: &[f32]) -> anyhow::Result<Vec<u32>> {
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension;
        self.encode_with_dispatch(xs, max_wg)
    }

    /// [`Self::encode`] with an overridable per-dimension workgroup cap so
    /// the gates can force the multi-row dispatch swizzle.
    fn encode_with_dispatch(&self, xs: &[f32], max_wg: u32) -> anyhow::Result<Vec<u32>> {
        anyhow::ensure!(!xs.is_empty(), "encode probe input must be non-empty");
        anyhow::ensure!(max_wg > 0, "workgroup cap must be positive");
        anyhow::ensure!(
            xs.len() <= u32::MAX as usize,
            "encode probe input exceeds u32 pixel indexing"
        );

        const WG: u32 = 64;
        let n = xs.len() as u32;
        let total_wgs = n.div_ceil(WG);
        let cols = total_wgs.min(max_wg);
        let rows = total_wgs.div_ceil(max_wg);
        let stride = cols * WG;

        let in_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("encode_probe_in_buf"),
                contents: bytemuck::cast_slice(xs),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let words_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("encode_probe_words_buf"),
            size: (xs.len() * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("encode_probe_params_buf"),
                contents: bytemuck::bytes_of(&ProbeParams {
                    pixel_count: n,
                    dispatch_stride: stride,
                    bayer_phase: self.bayer_phase,
                    _pad0: 0,
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("encode_probe_bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: in_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: words_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.thresholds_buf.as_entire_binding(),
                },
            ],
        });

        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("encode_probe_readback"),
            size: (xs.len() * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("encode_probe_encoder"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("encode_probe_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(cols, rows, 1);
        }
        enc.copy_buffer_to_buffer(&words_buf, 0, &readback, 0, (xs.len() * 4) as u64);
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
        anyhow::ensure!(
            out.len() == xs.len(),
            "encode probe readback length mismatch"
        );
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::cpu_mirror::{bayer_byte as cpu_bayer_byte, off_byte as cpu_off_byte};
    use super::*;

    fn lcg_xs(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            // Non-negative f32 in [0, 2) scaled into [0, 1).
            v.push(f32::from_bits((s >> 32) as u32 & 0x3FFF_FFFF) * 0.5);
        }
        v
    }

    /// Every f32 within `ulp_window` ulps (bit steps) of `target`, clamped to
    /// the non-negative [0, 1] bit range.
    fn ulp_neighborhood(target: f64, ulp_window: u32) -> Vec<f32> {
        let t = target as f32;
        let t = if t.is_nan() { 0.0f32 } else { t };
        let start = t.to_bits().saturating_sub(ulp_window);
        let end = (t.to_bits() + ulp_window).min(0x3F80_0000);
        (start..=end).map(f32::from_bits).collect()
    }

    /// Boundary windows around every threshold of every phase, plus the sRGB
    /// linear/pow branch neighborhood, plus specials. This is the
    /// anti-vacuous set: an encode flip can only live where the byte map
    /// steps, and every step is probed exhaustively for every phase.
    fn stratified_inputs() -> Vec<f32> {
        let mut xs = Vec::new();
        xs.extend(ulp_neighborhood(0.003_130_8, 4096));
        xs.extend([
            0.0f32,
            -0.0,
            f32::from_bits(1),
            1e-39,
            0.5,
            1.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ]);
        // The 65 threshold rows' own entries +/- 8 ulps: every level boundary
        // of the Off arm and of phase 0 (the other 63 phases share these x
        // neighborhoods to within the bayer threshold's x-shift, and each
        // phase's exact windows are swept per-phase by the caller).
        let tables = cached_tables();
        for table in [&tables.0, &tables.1] {
            for &x in table.iter() {
                xs.extend(ulp_neighborhood(f64::from(x), 8));
            }
        }
        xs
    }

    fn compare(xs: &[f32], words: &[u32], encoding: u32, phase: u32, ctx: &str) {
        assert_eq!(words.len(), xs.len(), "{ctx}: length mismatch");
        let (fx, fy) = (phase & 7, phase >> 3);
        for (i, &x) in xs.iter().enumerate() {
            let w = words[i];
            let gpu_off = (w & 0xFF) as u8;
            let gpu_bayer = ((w >> 8) & 0xFF) as u8;
            assert_eq!(
                gpu_off,
                cpu_off_byte(encoding, x),
                "{ctx}: Off-arm byte mismatch at i={i} x={x:e}"
            );
            assert_eq!(
                gpu_bayer,
                cpu_bayer_byte(encoding, x, fx, fy),
                "{ctx}: Bayer-arm byte mismatch at i={i} x={x:e} phase={phase}"
            );
        }
    }

    fn run_compare(body: impl FnOnce() -> anyhow::Result<()>) {
        if let Err(e) = body() {
            if crate::render_kernels::is_adapter_absent(&e) {
                eprintln!("skipping gpu encode test: {e:#}");
                return;
            }
            panic!("gpu encode test failed: {e:#}");
        }
    }

    #[test]
    fn wgsl_parses_and_validates() {
        crate::render_kernels::validate_wgsl(&probe_shader_source());
    }

    #[test]
    fn table_build_verifies_thresholds_and_monotonicity() {
        // Independent of any adapter: the builder's own per-entry asserts run
        // for both encodings (inside build_threshold_table).
        let srgb = build_threshold_table(ENCODING_SRGB).unwrap();
        let linear = build_threshold_table(ENCODING_LINEAR).unwrap();
        assert_eq!(srgb.len(), TABLE_LEN);
        assert_eq!(linear.len(), TABLE_LEN);
        // Spot semantics: byte 0 must need a strictly positive x; byte 255
        // must arrive at or before 1.0.
        assert!(srgb[0] > 0.0 && srgb[254] <= 1.0);
        assert!(linear[0] > 0.0 && linear[254] <= 1.0);
    }

    #[test]
    fn encode_matches_cpu_stratified_boundaries_and_specials() {
        run_compare(|| {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            for (encoding, name) in [(ENCODING_SRGB, "srgb"), (ENCODING_LINEAR, "linear")] {
                let probe = EncodeProbe::new(_device.clone(), _queue.clone(), encoding, 0)?;
                let xs = stratified_inputs();
                let words = probe.encode(&xs)?;
                compare(&xs, &words, encoding, 0, name);
            }
            Ok(())
        });
    }

    #[test]
    fn encode_matches_cpu_all_phases_on_threshold_windows() {
        // Sweep every bayer phase over ITS OWN threshold windows: an encode
        // flip can only live within a few ulps of a step, and every step of
        // every phase is probed.
        run_compare(|| {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let table = cached_tables().0.clone();
            for phase in 0u32..64 {
                let mut xs = Vec::new();
                for k in 1u8..=255u8 {
                    let x = table[255 + (phase as usize) * 255 + usize::from(k) - 1];
                    xs.extend(ulp_neighborhood(f64::from(x), 8));
                }
                let probe =
                    EncodeProbe::new(_device.clone(), _queue.clone(), ENCODING_SRGB, phase)?;
                let words = probe.encode(&xs)?;
                compare(&xs, &words, ENCODING_SRGB, phase, "phase-windows");
            }
            Ok(())
        });
    }

    #[test]
    fn encode_matches_cpu_random_sample_all_encodings() {
        run_compare(|| {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            for (encoding, name) in [(ENCODING_SRGB, "srgb"), (ENCODING_LINEAR, "linear")] {
                for phase in [0u32, 17, 33, 61] {
                    let probe = EncodeProbe::new(_device.clone(), _queue.clone(), encoding, phase)?;
                    let xs = lcg_xs(250_000, 0x5EED_5EED + u64::from(phase));
                    let words = probe.encode(&xs)?;
                    compare(&xs, &words, encoding, phase, name);
                }
            }
            Ok(())
        });
    }

    #[test]
    fn encode_is_bitwise_deterministic() {
        run_compare(|| {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let probe = EncodeProbe::new(_device, _queue, ENCODING_SRGB, 9)?;
            let xs = lcg_xs(4096, 42);
            let a = probe.encode(&xs)?;
            let b = probe.encode(&xs)?;
            assert_eq!(a, b, "encode bytes must be bitwise stable");
            Ok(())
        });
    }

    #[test]
    fn encode_dispatch_swizzle_covers_multi_row_dispatch() {
        run_compare(|| {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            let probe = EncodeProbe::new(_device, _queue, ENCODING_SRGB, 3)?;
            let xs = stratified_inputs();
            // One workgroup per dimension: every lane lands on its own
            // gid.y row through the p = gid.y * dispatch_stride + gid.x
            // swizzle.
            let words = probe.encode_with_dispatch(&xs, 1)?;
            compare(&xs, &words, ENCODING_SRGB, 3, "swizzled");
            Ok(())
        });
    }

    #[test]
    fn encode_rejects_bad_inputs() {
        run_compare(|| {
            let (_device, _queue, _info) =
                pollster::block_on(crate::wgpu_device::request_device(None))?;
            assert!(EncodeProbe::new(_device.clone(), _queue.clone(), 9, 0).is_err());
            assert!(EncodeProbe::new(_device.clone(), _queue.clone(), ENCODING_SRGB, 64).is_err());
            let probe = EncodeProbe::new(_device, _queue, ENCODING_SRGB, 0)?;
            assert!(probe.encode(&[]).is_err(), "empty input");
            Ok(())
        });
    }
}
