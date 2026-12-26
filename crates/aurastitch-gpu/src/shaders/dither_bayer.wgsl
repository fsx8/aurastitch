// Ordered-Bayer 8x8 quantization (GPU mirror of
// `aurastitch-core/src/dither.rs::quantize_bayer_f32` /
// `quantize_rgb_f32_tile` mode `OrderedBayer8`).
//
// Parity contract: the CPU quantizer is pure f32 arithmetic
// (`clamp(v,0,1)*255 + (B+0.5)/64`, floor, clamp to 0..=255) with the phase
// keyed on FULL-OUTPUT pixel coordinates (tile origin + in-tile offset), so
// the kernel is expected to be BYTE-EXACT against the CPU for finite inputs
// — both sides are IEEE f32 with the identical op order and no transcendentals.
// The gate asserts exact u8 equality.
//
// Determinism: pure per-pixel function of (input, x, y); one writer per
// output element; no atomics. Floyd–Steinberg deliberately stays on the CPU
// (sequential serpentine error diffusion — see render_kernels/mod.rs).

struct DitherParams {
    // Tile dimensions in pixels.
    w: u32,
    h: u32,
    // Tile origin in FULL-OUTPUT pixel coordinates (Bayer phase key).
    x0: u32,
    y0: u32,
};

@group(0) @binding(0) var<storage, read> rgb_f32: array<f32>;
// Packed RGB: r | (g << 8) | (b << 16).
@group(0) @binding(1) var<storage, read_write> rgb8_packed: array<u32>;
@group(0) @binding(2) var<uniform> params: DitherParams;

// The canonical table lives INSIDE the function as a `var`: naga rejects
// dynamic indexing of module-scope `const` arrays (IndexMustBeConstant), and
// a local array materializes once and indexes fine.
fn quantize_bayer(v: f32, x: u32, y: u32) -> u32 {
    var bayer = array<u32, 64>(
        0, 32, 8, 40, 2, 34, 10, 42,
        48, 16, 56, 24, 50, 18, 58, 26,
        12, 44, 4, 36, 14, 46, 6, 38,
        60, 28, 52, 20, 62, 30, 54, 22,
        3, 35, 11, 43, 1, 33, 9, 41,
        51, 19, 59, 27, 49, 17, 57, 25,
        15, 47, 7, 39, 13, 45, 5, 37,
        63, 31, 55, 23, 61, 29, 53, 21,
    );
    let b = bayer[((y & 7u) * 8u + (x & 7u))];
    // Identical expression and f32 op order as the CPU reference
    // (`quantize_bayer_f32`): threshold (B + 0.5) / 64.
    let threshold = (f32(b) + 0.5) / 64.0;
    let level = clamp(v, 0.0, 1.0) * 255.0 + threshold;
    let q = floor(level);
    let clamped = clamp(q, 0.0, 255.0);
    return u32(clamped);
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= params.w || gid.y >= params.h {
        return;
    }
    let p = gid.y * params.w + gid.x;
    let b = p * 3u;
    let fx = params.x0 + gid.x;
    let fy = params.y0 + gid.y;
    let r = quantize_bayer(rgb_f32[b], fx, fy);
    let g = quantize_bayer(rgb_f32[b + 1u], fx, fy);
    let bl = quantize_bayer(rgb_f32[b + 2u], fx, fy);
    rgb8_packed[p] = r | (g << 8u) | (bl << 16u);
}
