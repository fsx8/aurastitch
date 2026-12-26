// Multiband (Laplacian pyramid) blend kernels.
//
// CPU reference: `aurastitch-core/src/blend/pyramid.rs` + `blend/multiband.rs`.
// All storage arrays are tightly packed `array<f32>` with manual RGB
// interleaving (p*3 + c) so the buffer layout is byte-compatible with the
// CPU's `Vec<f32>` tiles (NEVER `array<vec3<f32>>`: its storage stride is 16).
//
// Precision contract (documented ADR note, 2026-10-13): the CPU accumulates
// convolutions and the cross-image blend in f64 and rounds each stored pyramid
// level to f32. WGSL has no f64, so the kernels accumulate in f32 with the
// SAME tap order as the CPU. Products are identical operand pairs; the
// residual is f32 summation rounding (~1e-6 relative over the fixed 25-tap
// kernels, measured end-to-end in the golden gates). The kernel-level golden
// bar is 1e-3 linear, the same bar as the warp kernels (ADR-0026/0027).
//
// Determinism: every kernel is a pure per-pixel function; the cross-image
// reduction runs inside a single invocation in fixed ascending image order —
// no atomics, no cross-thread reduction, dispatch grids are fixed per tile.

// One shared uniform struct for every kernel (padded to uniform alignment).
// A per-tile "params arena" buffer holds one 256-byte slot per dispatch;
// bindings use dynamic offsets. `stride_rgb`/`stride_scalar` are the
// per-image slice strides (in f32 elements) of the packed multi-image
// buffers; per-image slice BINDING offsets are pre-padded to 256 bytes
// (WebGPU storage-offset alignment) in `blend.rs`.
struct Params {
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    px: u32,
    n_images: u32,
    has_scores: u32,
    stride_rgb: u32,
    stride_scalar: u32,
    // Feather-soften extension (wave 2). The pyramid kernels above ignore
    // this field; `blend_tile_prepared` sets it per dispatch.
    radius: u32,
};

@group(0) @binding(0) var<uniform> params: Params;

// The fixed 5x5 Gaussian, byte-identical to `blend::pyramid::GAUSSIAN_5X5`.
// Module-scope `var<private>` (not `const`): the kernels index it with loop
// variables, and WGSL const values live in the value address space where
// dynamic indexing is invalid (naga: IndexMustBeConstant). A private var is
// memory-backed, so `GAUSSIAN_5X5[ky][kx]` is legal.
var<private> GAUSSIAN_5X5: array<array<f32, 5>, 5> = array<array<f32, 5>, 5>(
    array<f32, 5>(0.003765, 0.015019, 0.023792, 0.015019, 0.003765),
    array<f32, 5>(0.015019, 0.059912, 0.094907, 0.059912, 0.015019),
    array<f32, 5>(0.023792, 0.094907, 0.150342, 0.094907, 0.023792),
    array<f32, 5>(0.015019, 0.059912, 0.094907, 0.059912, 0.015019),
    array<f32, 5>(0.003765, 0.015019, 0.023792, 0.015019, 0.003765),
);

fn clamp_i(v: i32, lo: i32, hi: i32) -> i32 {
    return min(max(v, lo), hi);
}

// ---------------------------------------------------------------------------
// Gaussian downsample (stride-2 sampling at even coords, clamped edges).
// CPU: blend::pyramid::gaussian_downsample_rgb / _scalar.
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> src_buf: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn gauss_down_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let dst_w = params.dst_w;
    let dst_h = params.dst_h;
    let gid = gcoord.xy;
    if (gid.x >= dst_w || gid.y >= dst_h) {
        return;
    }
    let src_w = params.src_w;
    let src_h = params.src_h;
    let cx = gid.x * 2u;
    let cy = gid.y * 2u;
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    for (var ky = 0; ky < 5; ky = ky + 1) {
        for (var kx = 0; kx < 5; kx = kx + 1) {
            let sx = clamp_i(i32(cx) + (kx - 2), 0, i32(src_w) - 1);
            let sy = clamp_i(i32(cy) + (ky - 2), 0, i32(src_h) - 1);
            let wgt = GAUSSIAN_5X5[ky][kx];
            let si = (u32(sy) * src_w + u32(sx)) * 3u;
            acc = acc + vec3<f32>(src_buf[si], src_buf[si + 1u], src_buf[si + 2u]) * wgt;
        }
    }
    let di = (gid.y * dst_w + gid.x) * 3u;
    dst_buf[di] = acc.x;
    dst_buf[di + 1u] = acc.y;
    dst_buf[di + 2u] = acc.z;
}

@compute @workgroup_size(16, 16)
fn gauss_down_scalar(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let dst_w = params.dst_w;
    let dst_h = params.dst_h;
    let gid = gcoord.xy;
    if (gid.x >= dst_w || gid.y >= dst_h) {
        return;
    }
    let src_w = params.src_w;
    let src_h = params.src_h;
    let cx = gid.x * 2u;
    let cy = gid.y * 2u;
    var acc = 0.0;
    for (var ky = 0; ky < 5; ky = ky + 1) {
        for (var kx = 0; kx < 5; kx = kx + 1) {
            let sx = clamp_i(i32(cx) + (kx - 2), 0, i32(src_w) - 1);
            let sy = clamp_i(i32(cy) + (ky - 2), 0, i32(src_h) - 1);
            acc = acc + src_buf[u32(sy) * src_w + u32(sx)] * GAUSSIAN_5X5[ky][kx];
        }
    }
    dst_buf[gid.y * dst_w + gid.x] = acc;
}

// ---------------------------------------------------------------------------
// Bilinear upsample to an exact target size (stride-2-consistent mapping
// fx = x*0.5 clamped, the exact grid inverse of the div_ceil(2) decimation;
// f32 lerp). CPU: blend::pyramid::pyr_up stage 1 (must stay in sync — the
// previous align-corners fx = x*(sw-1)/max(dw-1,1) drifted up to half a
// coarse texel at the far edge and depended on the target size).
// ---------------------------------------------------------------------------

@compute @workgroup_size(16, 16)
fn bilinear_up_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let dst_w = params.dst_w;
    let dst_h = params.dst_h;
    let gid = gcoord.xy;
    if (gid.x >= dst_w || gid.y >= dst_h) {
        return;
    }
    let fx = f32(gid.x) * 0.5;
    let fy = f32(gid.y) * 0.5;
    let x0 = i32(floor(fx));
    let y0 = i32(floor(fy));
    let x1 = min(x0 + 1, i32(params.src_w) - 1);
    let y1 = min(y0 + 1, i32(params.src_h) - 1);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let ux0 = max(x0, 0);
    let uy0 = max(y0, 0);
    let ux1 = max(x1, 0);
    let uy1 = max(y1, 0);
    let src_w = params.src_w;
    for (var c = 0u; c < 3u; c = c + 1u) {
        let p00 = src_buf[(u32(uy0) * src_w + u32(ux0)) * 3u + c];
        let p10 = src_buf[(u32(uy0) * src_w + u32(ux1)) * 3u + c];
        let p01 = src_buf[(u32(uy1) * src_w + u32(ux0)) * 3u + c];
        let p11 = src_buf[(u32(uy1) * src_w + u32(ux1)) * 3u + c];
        let a0 = p00 * (1.0 - tx) + p10 * tx;
        let a1 = p01 * (1.0 - tx) + p11 * tx;
        dst_buf[(gid.y * dst_w + gid.x) * 3u + c] = a0 * (1.0 - ty) + a1 * ty;
    }
}

// ---------------------------------------------------------------------------
// 5x5 Gaussian blur fused with laplacian subtract: dst = a - blur5(b).
// CPU: blend::pyramid::pyr_up stage 2 + build_laplacian_pyramid_rgb.
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> sub_a_buf: array<f32>;
@group(0) @binding(2) var<storage, read> sub_b_buf: array<f32>;
@group(0) @binding(3) var<storage, read_write> sub_dst_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn blur5_sub_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    let gid = gcoord.xy;
    if (gid.x >= w || gid.y >= h) {
        return;
    }
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    for (var ky = 0; ky < 5; ky = ky + 1) {
        for (var kx = 0; kx < 5; kx = kx + 1) {
            let sx = clamp_i(i32(gid.x) + (kx - 2), 0, i32(w) - 1);
            let sy = clamp_i(i32(gid.y) + (ky - 2), 0, i32(h) - 1);
            let wgt = GAUSSIAN_5X5[ky][kx];
            let si = (u32(sy) * w + u32(sx)) * 3u;
            acc = acc + vec3<f32>(sub_b_buf[si], sub_b_buf[si + 1u], sub_b_buf[si + 2u]) * wgt;
        }
    }
    let di = (gid.y * w + gid.x) * 3u;
    sub_dst_buf[di] = sub_a_buf[di] - acc.x;
    sub_dst_buf[di + 1u] = sub_a_buf[di + 1u] - acc.y;
    sub_dst_buf[di + 2u] = sub_a_buf[di + 2u] - acc.z;
}

// ---------------------------------------------------------------------------
// 5x5 Gaussian blur fused with reconstruction add: dst += blur5(up).
// CPU: blend::pyramid::pyr_up stage 2 + the reconstruction loop in
// blend::multiband (recon = lap + up(recon)).
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read_write> add_dst_buf: array<f32>;
@group(0) @binding(2) var<storage, read> add_up_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn blur5_add_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    let gid = gcoord.xy;
    if (gid.x >= w || gid.y >= h) {
        return;
    }
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    for (var ky = 0; ky < 5; ky = ky + 1) {
        for (var kx = 0; kx < 5; kx = kx + 1) {
            let sx = clamp_i(i32(gid.x) + (kx - 2), 0, i32(w) - 1);
            let sy = clamp_i(i32(gid.y) + (ky - 2), 0, i32(h) - 1);
            let wgt = GAUSSIAN_5X5[ky][kx];
            let si = (u32(sy) * w + u32(sx)) * 3u;
            acc = acc + vec3<f32>(add_up_buf[si], add_up_buf[si + 1u], add_up_buf[si + 2u]) * wgt;
        }
    }
    let di = (gid.y * w + gid.x) * 3u;
    add_dst_buf[di] = add_dst_buf[di] + acc.x;
    add_dst_buf[di + 1u] = add_dst_buf[di + 1u] + acc.y;
    add_dst_buf[di + 2u] = add_dst_buf[di + 2u] + acc.z;
}

// ---------------------------------------------------------------------------
// Per-level weighted blend across images (fixed ascending image order inside
// one invocation; f32 accumulation — see the precision contract above).
// CPU: the per-level loop in blend::multiband::blend_tile.
// wv = max(w, 0) * (scores ? max(s, 0) : 1); wv <= 0 skipped;
// normalized when wsum > 1e-12, otherwise 0.
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> lap_buf: array<f32>;
@group(0) @binding(2) var<storage, read> w_buf: array<f32>;
@group(0) @binding(3) var<storage, read> s_buf: array<f32>;
@group(0) @binding(4) var<storage, read_write> blend_out_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn blend_level(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    let gid = gcoord.xy;
    if (gid.x >= w || gid.y >= h) {
        return;
    }
    let p = gid.y * w + gid.x;
    var acc_w = 0.0;
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    for (var i = 0u; i < params.n_images; i = i + 1u) {
        let wi = i * params.stride_scalar + p;
        var wv = max(w_buf[wi], 0.0);
        if (params.has_scores == 1u) {
            wv = wv * max(s_buf[wi], 0.0);
        }
        if (wv <= 0.0) {
            continue;
        }
        acc_w = acc_w + wv;
        let bi = i * params.stride_rgb + p * 3u;
        acc = acc + vec3<f32>(lap_buf[bi], lap_buf[bi + 1u], lap_buf[bi + 2u]) * wv;
    }
    let di = p * 3u;
    if (acc_w > 1e-12) {
        blend_out_buf[di] = acc.x / acc_w;
        blend_out_buf[di + 1u] = acc.y / acc_w;
        blend_out_buf[di + 2u] = acc.z / acc_w;
    }
}

// ---------------------------------------------------------------------------
// NOTE: there is NO fusion-score kernel here. `aurastitch_core::blend::score`
// is the single fusion-score implementation (the default fusion recipe's
// sRGB-encoded-luma Gaussian + 9x9 blurred contrast needs a cross-tile blur
// that has no f64-free kernel equivalent worth maintaining); the render
// computes the score tiles on the CPU and uploads them — the pyramid blend
// itself is a domain-agnostic weighted average that consumes whatever
// scores it receives (`has_scores`).
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Feather-weight softening (wave 2). CPU reference:
// `aurastitch-core/src/blend/mod.rs::soften_weights` — separable box blur,
// clamped edges, horizontal pass then vertical pass, taps in ascending
// offset order. The CPU accumulates in f64 (and the intermediate plane is
// f64); these kernels mirror tap order in f32 (documented ~1e-7 relative
// residual, measured in the gates).
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> sw_src_buf: array<f32>;
@group(0) @binding(2) var<storage, read_write> sw_dst_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn soften_x_scalar(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    if (gcoord.x >= w || gcoord.y >= h || gcoord.z >= params.n_images) {
        return;
    }
    let r = i32(params.radius);
    let window = f32(2u * params.radius + 1u);
    var acc = 0.0;
    for (var dx = -r; dx <= r; dx = dx + 1) {
        let sx = clamp_i(i32(gcoord.x) + dx, 0, i32(w) - 1);
        acc = acc + sw_src_buf[gcoord.z * params.stride_scalar
            + gcoord.y * w + u32(sx)];
    }
    sw_dst_buf[gcoord.z * params.stride_scalar + (gcoord.y * w + gcoord.x)] = acc / window;
}

@compute @workgroup_size(16, 16)
fn soften_y_scalar(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    if (gcoord.x >= w || gcoord.y >= h || gcoord.z >= params.n_images) {
        return;
    }
    let r = i32(params.radius);
    let window = f32(2u * params.radius + 1u);
    var acc = 0.0;
    for (var dy = -r; dy <= r; dy = dy + 1) {
        let sy = clamp_i(i32(gcoord.y) + dy, 0, i32(h) - 1);
        acc = acc + sw_src_buf[gcoord.z * params.stride_scalar
            + u32(sy) * w + gcoord.x];
    }
    sw_dst_buf[gcoord.z * params.stride_scalar + (gcoord.y * w + gcoord.x)] = acc / window;
}

// ---------------------------------------------------------------------------
// Validity clip for the softened weights (coverage convention). CPU
// reference: `aurastitch-core/src/blend/mod.rs::softened_weights` — the
// softened weight skirt is clipped by the per-image "sample present" mask so
// the spread never lands on pixels holding no sample (black bleed): weight 0
// where the mask is 0, weight kept VERBATIM anywhere else (any nonzero u8
// validity — including soft 1..254 values — clips nothing on the CPU, so the
// kernel must not scale the weight by the validity value). The driver
// dispatches this only for feather_radius > 0 with uploaded validity planes
// (radius 0 is the CPU identity: raw weights are already 0 at unsampled
// pixels). Bindings: 1 = validity planes (f32, the same per-image padded
// stride_scalar layout), 2 = the softened weight planes (masked in place).
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> validity_buf: array<f32>;
@group(0) @binding(2) var<storage, read_write> validity_w_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn apply_validity_scalar(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    if (gcoord.x >= w || gcoord.y >= h || gcoord.z >= params.n_images) {
        return;
    }
    let idx = gcoord.z * params.stride_scalar + (gcoord.y * w + gcoord.x);
    // Zero iff validity == 0, exact comparison: a tiny-but-nonzero normalized
    // entry (u8 1 -> 1/255) is a valid sample on the CPU and clips nothing.
    if (validity_buf[idx] == 0.0) {
        validity_w_buf[idx] = 0.0;
    }
}
