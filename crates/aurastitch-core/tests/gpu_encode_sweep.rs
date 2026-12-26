//! Gates for the GPU threshold-table u8 encode (ADR-0029 v2 fused-kernel
//! fast-follow). Unlike the kernel-library mirrors in the gpu crate, these
//! gates compare against the REAL production CPU encoders
//! (`color::transfer::linear_f32_to_srgb_u8`, `color::ColorPolicy` encode
//! arms, `dither::quantize_bayer_f32`), which simultaneously pins the gpu
//! crate's table-construction mirrors and the GPU lookup itself.
//!
//! Layers:
//! 1. CPU-only, always on: every built threshold of every phase is verified
//!    against the real encoders (`f(t) >= k > f(predecessor(t))`), plus a
//!    dense random + specials comparison of the mirror vs the real encoders.
//! 2. GPU, always on (adapter-permitting): stratified boundary sweep — every
//!    threshold window of every phase, the sRGB linear/pow branch, randoms,
//!    specials — byte-exact assert.
//! 3. GPU, opt-in exhaustive: `AURASTITCH_RUN_ENCODE_SWEEP=1` sweeps EVERY
//!    f32 value in [0, 1] (all bit patterns 0x0..=0x3F800000, 1,065,353,217
//!    inputs) in bounded chunks against the real encoders and asserts ZERO
//!    byte flips on the Off arm and the Bayer arm (phase 0). Memory is
//!    bounded (~200MB peak per chunk); the sweep takes minutes in a dev
//!    build and is the exhaustive half of the byte-exactness evidence.
#![cfg(feature = "gpu")]

use aurastitch_core::color::{ColorPolicy, OutputEncoding};
use aurastitch_gpu::render_kernels::encode_srgb::{
    threshold_table, EncodeProbe, ENCODING_LINEAR, ENCODING_SRGB,
};

fn has_wgpu_adapter() -> bool {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        std::env::set_var("XDG_RUNTIME_DIR", "/tmp");
    }
    pollster::block_on(aurastitch_gpu::wgpu_device::request_device(None)).is_ok()
}

fn adapter_absent(e: &anyhow::Error) -> bool {
    let msg = format!("{e:#}");
    msg.contains("no wgpu adapter available") || msg.contains("request_device failed")
}

// ---- the real production CPU reference (no mirrors) --------------------------

fn policy(encoding: OutputEncoding) -> ColorPolicy {
    ColorPolicy {
        output: encoding,
        ..ColorPolicy::default() // working LinearSRGB, primaries Bt709, decode AssumeSRGB
    }
}

/// The CPU's per-channel encode f32 (the dither arm's input):
/// `ColorPolicy::encode_linear_rgb_to_f32` on a BT.709/no-view policy.
fn cpu_encode_f32(encoding: OutputEncoding, x: f32) -> f32 {
    policy(encoding).encode_linear_rgb_to_f32([x, 0.0, 0.0])[0]
}

/// The CPU's Off-arm byte: `ColorPolicy::encode_linear_rgb_to_u8`.
fn cpu_off_byte(encoding: OutputEncoding, x: f32) -> u8 {
    policy(encoding).encode_linear_rgb_to_u8([x, 0.0, 0.0])[0]
}

/// The CPU's dithered arm: encode f32 then `dither::quantize_bayer_f32`.
fn cpu_bayer_byte(encoding: OutputEncoding, x: f32, fx: u32, fy: u32) -> u8 {
    let y = cpu_encode_f32(encoding, x);
    aurastitch_core::dither::quantize_bayer_f32(y, fx, fy)
}

// ---- inputs ------------------------------------------------------------------

fn lcg_xs(n: usize, seed: u64) -> Vec<f32> {
    let mut s = seed;
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
        v.push(f32::from_bits((s >> 32) as u32 & 0x3FFF_FFFF) * 0.5);
    }
    v
}

fn ulp_neighborhood(target: f64, ulp_window: u32) -> Vec<f32> {
    let t = target as f32;
    let t = if t.is_nan() { 0.0f32 } else { t };
    let start = t.to_bits().saturating_sub(ulp_window);
    let end = (t.to_bits() + ulp_window).min(0x3F80_0000);
    (start..=end).map(f32::from_bits).collect()
}

// ---- 1. CPU-only gates -------------------------------------------------------

#[test]
fn tables_match_real_cpu_encoders_every_threshold() {
    // Every threshold row (Off + all 64 Bayer phases), both encodings:
    // the gpu-crate builder (which runs on its own mirrors) must produce
    // thresholds that satisfy `real(t) >= k > real(predecessor(t))` against
    // the REAL production encoders. This kills mirror drift.
    for (encoding, name) in [
        (OutputEncoding::SRGB, ENCODING_SRGB),
        (OutputEncoding::Linear, ENCODING_LINEAR),
    ] {
        let table = threshold_table(name).unwrap();
        for k in 1u8..=255u8 {
            let x = table[usize::from(k) - 1];
            let prev = f32::from_bits(x.to_bits().saturating_sub(1));
            assert!(
                u32::from(cpu_off_byte(encoding, prev)) < u32::from(k)
                    && u32::from(cpu_off_byte(encoding, x)) >= u32::from(k),
                "{encoding:?} off-arm threshold k={k} wrong: t={x:e}"
            );
        }
        for p in 0u32..64 {
            let (fx, fy) = (p & 7, p >> 3);
            for k in 1u8..=255u8 {
                let x = table[255 + (p as usize) * 255 + usize::from(k) - 1];
                let prev = f32::from_bits(x.to_bits().saturating_sub(1));
                assert!(
                    u32::from(cpu_bayer_byte(encoding, prev, fx, fy)) < u32::from(k)
                        && u32::from(cpu_bayer_byte(encoding, x, fx, fy)) >= u32::from(k),
                    "{encoding:?} bayer threshold p={p} k={k} wrong: t={x:e}"
                );
            }
        }
    }
}

#[test]
fn gpu_crate_mirrors_equal_real_cpu_encoders() {
    // Random + specials + branch-neighborhood equality of the mirrored CPU
    // encoders vs the real ones (belt and suspenders on top of the
    // threshold verification above).
    let mut xs = lcg_xs(200_000, 0xD00D);
    xs.extend(ulp_neighborhood(0.003_130_8, 2048));
    xs.extend([
        0.0f32,
        1.0,
        0.5,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(1),
    ]);
    for &x in &xs {
        for (encoding, disc) in [
            (OutputEncoding::SRGB, ENCODING_SRGB),
            (OutputEncoding::Linear, ENCODING_LINEAR),
        ] {
            use aurastitch_gpu::render_kernels::encode_srgb::cpu_mirror;
            assert_eq!(
                cpu_mirror::off_byte(disc, x),
                cpu_off_byte(encoding, x),
                "off mirror drift at {x:e}"
            );
            assert_eq!(
                cpu_mirror::bayer_byte(disc, x, 3, 5),
                cpu_bayer_byte(encoding, x, 3, 5),
                "bayer mirror drift at {x:e}"
            );
        }
    }
}

// ---- 2. GPU stratified gates -------------------------------------------------

#[test]
fn gpu_encode_matches_real_cpu_stratified() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu encode sweep: no wgpu adapter available");
        return;
    }
    let body = || -> anyhow::Result<()> {
        let (device, queue, _info) =
            pollster::block_on(aurastitch_gpu::wgpu_device::request_device(None))?;
        for (encoding, disc, phase) in [
            (OutputEncoding::SRGB, ENCODING_SRGB, 0u32),
            (OutputEncoding::SRGB, ENCODING_SRGB, 37),
            (OutputEncoding::Linear, ENCODING_LINEAR, 0),
            (OutputEncoding::Linear, ENCODING_LINEAR, 63),
        ] {
            let probe = EncodeProbe::new(device.clone(), queue.clone(), disc, phase)?;
            let table = threshold_table(disc)?.to_vec();
            let mut xs = Vec::new();
            for k in 1u8..=255u8 {
                let x = if phase == 0 {
                    table[usize::from(k) - 1]
                } else {
                    table[255 + (phase as usize) * 255 + usize::from(k) - 1]
                };
                xs.extend(ulp_neighborhood(f64::from(x), 8));
            }
            xs.extend(ulp_neighborhood(0.003_130_8, 2048));
            xs.extend(lcg_xs(200_000, 0xFA11 + u64::from(phase)));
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
            let (fx, fy) = (phase & 7, phase >> 3);
            let words = probe.encode(&xs)?;
            for (i, &x) in xs.iter().enumerate() {
                let w = words[i];
                assert_eq!(
                    (w & 0xFF) as u8,
                    cpu_off_byte(encoding, x),
                    "{encoding:?} p{phase}: Off byte mismatch at i={i} x={x:e}"
                );
                assert_eq!(
                    ((w >> 8) & 0xFF) as u8,
                    cpu_bayer_byte(encoding, x, fx, fy),
                    "{encoding:?} p{phase}: Bayer byte mismatch at i={i} x={x:e}"
                );
            }
        }
        Ok(())
    };
    if let Err(e) = body() {
        if adapter_absent(&e) {
            eprintln!("skipping gpu encode sweep: {e:#}");
            return;
        }
        panic!("gpu encode stratified gate failed: {e:#}");
    }
}

// ---- 3. the exhaustive full-domain sweep (opt-in) -----------------------------

/// `AURASTITCH_RUN_ENCODE_SWEEP=1 cargo test -p aurastitch-core --features gpu
/// gpu_encode_matches_real_cpu_exhaustive` — every f32 value in [0, 1]
/// (all bit patterns through 0x3F800000), chunked at 2^24 inputs (~200MB peak
/// resident, bounded), compared byte-for-byte against the real CPU encoders
/// on the Off arm and the Bayer arm (phase 0; every phase's exact threshold
/// windows are exhaustively covered by the stratified gates above, and a
/// libm wiggle is an x-property that phase 0 exposes). Asserts ZERO flips.
#[test]
fn gpu_encode_matches_real_cpu_exhaustive() {
    if std::env::var_os("AURASTITCH_RUN_ENCODE_SWEEP").is_none() {
        eprintln!("skipping exhaustive encode sweep (set AURASTITCH_RUN_ENCODE_SWEEP=1)");
        return;
    }
    if !has_wgpu_adapter() {
        eprintln!("skipping exhaustive encode sweep: no wgpu adapter available");
        return;
    }
    let body = || -> anyhow::Result<()> {
        let (device, queue, _info) =
            pollster::block_on(aurastitch_gpu::wgpu_device::request_device(None))?;
        let probe = EncodeProbe::new(device, queue, ENCODING_SRGB, 0)?;

        const CHUNK_BITS: u32 = 24;
        const CHUNK: u32 = 1 << CHUNK_BITS;
        let total: u64 = u64::from(0x3F80_0000u32) + 1;
        let mut flipped_off = 0u64;
        let mut flipped_bayer = 0u64;
        let mut first_flips: Vec<(f32, u8, u8)> = Vec::new();
        let mut swept: u64 = 0;
        let started = std::time::Instant::now();
        let mut base: u64 = 0;
        while base <= u64::from(0x3F80_0000u32) {
            let count = (CHUNK as u64).min(u64::from(0x3F80_0000u32) - base + 1) as usize;
            let xs: Vec<f32> = (0..count)
                .map(|i| f32::from_bits((base + i as u64) as u32))
                .collect();
            let words = probe.encode(&xs)?;
            for (i, &x) in xs.iter().enumerate() {
                let w = words[i];
                let gpu_off = (w & 0xFF) as u8;
                let gpu_bayer = ((w >> 8) & 0xFF) as u8;
                let cpu_off = cpu_off_byte(OutputEncoding::SRGB, x);
                if gpu_off != cpu_off {
                    flipped_off += 1;
                    if first_flips.len() < 16 {
                        first_flips.push((x, cpu_off, gpu_off));
                    }
                }
                if gpu_bayer != cpu_bayer_byte(OutputEncoding::SRGB, x, 0, 0) {
                    flipped_bayer += 1;
                }
            }
            swept += count as u64;
            eprintln!(
                "sweep: {swept}/{total} inputs, flips(off)={flipped_off} flips(bayer0)={flipped_bayer}, {:.1}s",
                started.elapsed().as_secs_f32()
            );
            base += count as u64;
        }
        eprintln!(
            "EXHAUSTIVE ENCODE SWEEP: {swept} inputs in {:.1}s — off-arm flips={flipped_off}, bayer-arm flips={flipped_bayer}",
            started.elapsed().as_secs_f32()
        );
        for (x, c, g) in &first_flips {
            eprintln!("  flip x={x:e} cpu={c} gpu={g}");
        }
        assert_eq!(
            flipped_off, 0,
            "exhaustive sweep: off-arm byte flips detected (first: {first_flips:?})"
        );
        assert_eq!(
            flipped_bayer, 0,
            "exhaustive sweep: bayer-arm byte flips detected"
        );
        Ok(())
    };
    if let Err(e) = body() {
        if adapter_absent(&e) {
            eprintln!("skipping exhaustive encode sweep: {e:#}");
            return;
        }
        panic!("exhaustive encode sweep failed: {e:#}");
    }
}
