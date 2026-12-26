// Inverse-threshold-table u8 encode — the GPU half of the byte-exact encode
// for the fused tonemap+dither+encode kernel (ADR-0029 v2 fast-follow).
//
// WHY A TABLE (design note, 2026-10-14). The kernel library originally
// declared the u8 encode (view transform + sRGB OETF + byte round) a
// standalone non-goal because "byte-identical encode requires
// correctly-rounded powf(1/2.4) at quantization boundaries, which GPU SFU
// math cannot guarantee". The v2 wave first built a double-single (Dekker)
// powf chain (the PE renderer's shaders.ts technique) and measured it
// exhaustively against the CPU encoder over the whole f32 [0,1] domain:
// 6 byte flips in 1,065,353,216 inputs on Apple silicon — each traceable to
// the CPU libm powf itself deviating from correctly-rounded by ~0.5 ulp
// (e.g. x = 0.23264079: true x^(1/2.4) = 0.5446520150, libm returns
// 0.5446519852), which NO GPU-side computation can replicate portably.
//
// The encode is instead evaluated as what it is on the byte level: a MONOTONE
// STEP FUNCTION of the input. For each dither phase p (the 8x8 Bayer tile
// index) and each byte level k, the CPU records
//
//   t[p][k] = the smallest f32 x whose CPU encode + quantize yields >= k
//
// by bisecting the f32 bit range against the REAL CPU encoder. The GPU then
// reproduces the byte with a fixed-depth binary search over the thresholds —
// no transcendental, no SFU, no fma-contraction surface: comparisons on
// exact f32 values are exact on every adapter. Given the CPU byte map is
// monotone (asserted at build time around every threshold and verified
// exhaustively by the sweep gate in aurastitch-core), the lookup returns the
// CPU byte for EVERY input, by construction.
//
// This file holds FUNCTIONS plus the threshold binding only; each consumer
// shader concatenates it with its own bindings/entry points and gates on
// naga validation of the concatenated source (see render_kernels/encode_srgb.rs
// and render_kernels/fused_pixel.rs).
//
// Contract: ViewTransform::None + BT.709 output primaries (the primaries
// matrix is f64 CPU math; other view transforms are separate chains). The
// uploaded thresholds are for ONE OutputEncoding (sRGB or Linear) — the
// encoding is baked into the table, not a shader parameter.
// Floyd–Steinberg stays CPU (serial; see render_kernels/mod.rs).

// Threshold table layout (one encoding):
//   [0 .. 255)                 Off arm: t[k] for k = 1..=255 at index k-1
//   [255 .. 255 + 64*255)      OrderedBayer8 arm: phase
//                              p = (fy & 7) * 8 + (fx & 7), t[p][k] at
//                              index 255 + p*255 + (k-1)
const ENC_OFF_BASE = 0u;
const ENC_BAYER_BASE = 255u;
const ENC_LEVELS = 255u;

@group(0) @binding(4) var<storage, read> enc_thresholds: array<f32>;

// The byte for input x on the threshold row starting at `base`: the largest
// k in 0..=255 with thresholds[base + k - 1] <= x (0 when none). The
// threshold row is nondecreasing, so bisection is exact. The interval starts
// at [0, 256) (level 256 = "above every threshold" does not exist as an
// answer) and strictly halves, so the loop is hard-bounded at 8 iterations.
fn enc_lookup(base: u32, x: f32) -> u32 {
    var lo = 0u;
    var hi = 256u;
    loop {
        if (hi - lo <= 1u) {
            break;
        }
        let mid = lo + (hi - lo) / 2u;
        if (enc_thresholds[base + mid - 1u] <= x) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    return lo;
}

// The full per-channel byte encode of the u8 output path.
//
// dither_mode: 0 = Off (the CPU's round-to-nearest `linear_f32_to_srgb_u8` /
// policy linear-u8 arm), 1 = OrderedBayer8 (`encode` then
// `dither::quantize_bayer_f32` with the phase keyed on FULL-OUTPUT pixel
// coordinates). NaN maps to 0, matching Rust's saturating float->int cast of
// the NaN chain; +/-inf clamp like the CPU's input clamp.
fn encode_channel_byte(x_in: f32, dither_mode: u32, fx: u32, fy: u32) -> u32 {
    if (x_in != x_in) {
        return 0u;
    }
    let x = clamp(x_in, 0.0, 1.0);
    if (dither_mode == 1u) {
        let p = (fy & 7u) * 8u + (fx & 7u);
        return enc_lookup(ENC_BAYER_BASE + p * ENC_LEVELS, x);
    }
    return enc_lookup(ENC_OFF_BASE, x);
}
