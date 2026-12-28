// Multi-resolution fusion kernels (3-band Gaussian pyramid).
//
// CPU reference: `aurastitch-core/src/blend/fusion_multires.rs`
// (`FusionMultiResBlender::blend_tile` — the operator spec AND the production
// CPU implementation). This module ports that operator op-for-op; it is NOT
// the seam-multiband operator of `blend_multiband.wgsl` (different taps, no
// per-level renormalization, fixed 3 bands, modified coarsest band).
//
// Storage layout: tightly packed `array<f32>` with manual RGB interleaving
// (p*3 + c) so buffers are byte-compatible with the CPU's `Vec<f32>` planes
// (NEVER `array<vec3<f32>>`: its storage stride is 16).
//
// Precision contract (ADR-0026/0027 style, pinned 2026-11-02): the CPU
// operator accumulates in f64 inside every pass/pixel-sum and stores f32 at
// each boundary (after each separable pass's tmp, after each pyramid level,
// after the alpha normalization, after the collapse adds). WGSL has no f64,
// so the kernels accumulate in f32 with IDENTICAL operand pairs, tap order,
// skip conditions, and storage boundaries: the vertical reduce/expand pass
// stores an f32 tmp that the horizontal pass reads back (the two separable
// passes are NOT fused — reassociating a convolution changes the rounding
// structure), while the laplacian subtract is fused into the expand's
// horizontal kernel and the level adds are fused into the cross-image
// kernels (both are exact reorders of per-pixel operations). Kernel-level
// golden bar: <= 1e-3 linear vs an f64-accumulate/f32-store-per-pass CPU
// mirror of the exact semantics (measured ~1e-6); end-to-end bar <= 1 u8
// code GPU-vs-CPU fusion render, pinned in
// `aurastitch-core/tests/gpu_parity.rs`.
//
// Determinism: every kernel is a pure per-pixel function; the cross-image
// reductions (fusion_alpha / fusion_coarse / fusion_band1 /
// fusion_finish) run inside one invocation in fixed ascending image order —
// no atomics, no cross-thread reduction, dispatch grids fixed per tile.

// One shared uniform struct for every kernel (padded to uniform alignment);
// the params arena holds one 256-byte slot per dispatch with dynamic offset
// bindings. The first ten fields are layout-identical to
// `blend_multiband.wgsl`'s Params: the feather-soften entry points are
// REUSED from that module (see `soften_x_scalar`/`soften_y_scalar` there),
// and those kernels read dst_w/dst_h/n_images/stride_scalar/radius from
// these same offsets. `gamma`/`s` extend the struct (offsets 40/44) and are
// read only by `fusion_coarse`.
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
    // Feather-soften radius, consumed by the reused blend-module soften
    // entry points only; every fusion kernel ignores it.
    radius: u32,
    // Level-2 mean amplification gamma (f32 mirror of core's
    // FUSION_MULTIGRES_GAMMA2 = 1.313) and weight-excursion factor s
    // (f32 mirror of FUSION_MULTIGRES_S2 = 0.347). The gpu module documents
    // the MUST-STAY-IN-SYNC note; the end-to-end gpu_parity gate catches
    // drift.
    gamma: f32,
    s: f32,
};

@group(0) @binding(0) var<uniform> params: Params;

// Pinned kernel taps (Gaussian sigma = 1.2, radius
// ceil(3*sigma) = 4 -> 9 normalized taps). The literals are the exact f32
// values of `fusion_multires.rs::gauss_taps()` and the phase-split
// renormalization in `FusionMultiResBlender::blend_tile` (even phase =
// offsets {-4,-2,0,2,4} renormalized; odd phase = {-3,-1,1,3}
// renormalized), embedded verbatim so a change on either side trips the
// kernel goldens. Module-scope `var<private>` (not `const`): the kernels
// index the arrays with loop variables and naga rejects dynamic indexing of
// const values (IndexMustBeConstant).
var<private> REDUCE_TAPS: array<f32, 9> = array<f32, 9>(
    0.0012853811, 0.014608608, 0.082907185, 0.23495369, 0.33249027,
    0.23495369, 0.082907185, 0.014608608, 0.0012853811,
);
// Even-phase expand taps, applied at source offsets {-2,-1,0,1,2} of the
// phase's base row/column (out row/col even).
var<private> EVEN_TAPS: array<f32, 5> = array<f32, 5>(
    0.0025662694, 0.16552457, 0.6638183, 0.16552457, 0.0025662694,
);
// Odd-phase expand taps, applied at source offsets {-1,0,1,2} (out
// row/col odd).
var<private> ODD_TAPS: array<f32, 4> = array<f32, 4>(
    0.029268458, 0.47073153, 0.47073153, 0.029268458,
);

// True reflection (scipy correlate1d mode="reflect"; the edge pixel is not
// repeated): index -1 reads 1, index n reads n-2. Iterates the fold for
// kernel-sized excursions and degenerate 1-px dimensions. CPU:
// `fusion_multires.rs::reflect` — this is NOT the multiband kernels'
// clamped edges; the difference is load-bearing.
fn reflect_idx(i: i32, n: u32) -> u32 {
    let ni = i32(n);
    if (ni == 1) {
        return 0u;
    }
    var j = i;
    loop {
        if (j < 0) {
            j = -j;
        } else if (j >= ni) {
            j = 2 * ni - 2 - j;
        } else {
            break;
        }
    }
    return u32(j);
}

// ---------------------------------------------------------------------------
// Pinned reduce: separable 9-tap Gaussian with true reflection padding,
// vertical pass at full resolution first (f32 tmp store), then horizontal
// pass sampled at even source rows/columns into (ceil(w/2), ceil(h/2)).
// DC-preserving. CPU: fusion_multires.rs::reduce_rgb / reduce_scalar.
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> src_buf: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn fusion_reduce_v_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.src_w;
    let h = params.src_h;
    if (gcoord.x >= w || gcoord.y >= h) {
        return;
    }
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    for (var t = 0; t < 9; t = t + 1) {
        let sy = reflect_idx(i32(gcoord.y) + t - 4, h);
        let si = (sy * w + gcoord.x) * 3u;
        let wgt = REDUCE_TAPS[t];
        acc = acc + vec3<f32>(src_buf[si], src_buf[si + 1u], src_buf[si + 2u]) * wgt;
    }
    let di = (gcoord.y * w + gcoord.x) * 3u;
    dst_buf[di] = acc.x;
    dst_buf[di + 1u] = acc.y;
    dst_buf[di + 2u] = acc.z;
}

@compute @workgroup_size(16, 16)
fn fusion_reduce_v_scalar(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.src_w;
    let h = params.src_h;
    if (gcoord.x >= w || gcoord.y >= h) {
        return;
    }
    var acc = 0.0;
    for (var t = 0; t < 9; t = t + 1) {
        let sy = reflect_idx(i32(gcoord.y) + t - 4, h);
        acc = acc + src_buf[sy * w + gcoord.x] * REDUCE_TAPS[t];
    }
    dst_buf[gcoord.y * w + gcoord.x] = acc;
}

// Horizontal pass: src is the vertical tmp (src_w x src_h dense), dst is the
// subsampled level (dst_w = ceil(src_w/2), dst_h = ceil(src_h/2)), rows read
// at even source rows.
@compute @workgroup_size(16, 16)
fn fusion_reduce_h_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let sw = params.src_w;
    let dw = params.dst_w;
    let dh = params.dst_h;
    if (gcoord.x >= dw || gcoord.y >= dh) {
        return;
    }
    let sy = gcoord.y * 2u;
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    for (var t = 0; t < 9; t = t + 1) {
        let sx = reflect_idx(i32(gcoord.x) * 2 + t - 4, sw);
        let si = (sy * sw + sx) * 3u;
        let wgt = REDUCE_TAPS[t];
        acc = acc + vec3<f32>(src_buf[si], src_buf[si + 1u], src_buf[si + 2u]) * wgt;
    }
    let di = (gcoord.y * dw + gcoord.x) * 3u;
    dst_buf[di] = acc.x;
    dst_buf[di + 1u] = acc.y;
    dst_buf[di + 2u] = acc.z;
}

@compute @workgroup_size(16, 16)
fn fusion_reduce_h_scalar(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let sw = params.src_w;
    let dw = params.dst_w;
    let dh = params.dst_h;
    if (gcoord.x >= dw || gcoord.y >= dh) {
        return;
    }
    let sy = gcoord.y * 2u;
    var acc = 0.0;
    for (var t = 0; t < 9; t = t + 1) {
        let sx = reflect_idx(i32(gcoord.x) * 2 + t - 4, sw);
        acc = acc + src_buf[sy * sw + sx] * REDUCE_TAPS[t];
    }
    dst_buf[gcoord.y * dw + gcoord.x] = acc;
}

// ---------------------------------------------------------------------------
// Pinned expand: phase-split taps from the same kernel (even out rows/cols
// take the 5 even taps at source offsets {-2,-1,0,1,2} of base = i/2,
// odd take the 4 odd taps at offsets {-1,0,1,2} of base = i/2).
// Out-of-range taps are DROPPED (not reflected, not clamped) — CPU:
// fusion_multires.rs::expand_rgb.
// Vertical pass: (sw x sh) -> tmp (sw x dh), dh = 2*sh max.
// ---------------------------------------------------------------------------

@compute @workgroup_size(16, 16)
fn fusion_expand_v_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let sw = params.src_w;
    let sh = params.src_h;
    let dh = params.dst_h;
    if (gcoord.x >= sw || gcoord.y >= dh) {
        return;
    }
    let i = i32(gcoord.y / 2u);
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    if (gcoord.y % 2u == 0u) {
        let base = i - 2;
        for (var k = 0; k < 5; k = k + 1) {
            let s = base + k;
            if (s >= 0 && u32(s) < sh) {
                let si = (u32(s) * sw + gcoord.x) * 3u;
                let wgt = EVEN_TAPS[k];
                acc = acc + vec3<f32>(src_buf[si], src_buf[si + 1u], src_buf[si + 2u]) * wgt;
            }
        }
    } else {
        let base = i - 1;
        for (var k = 0; k < 4; k = k + 1) {
            let s = base + k;
            if (s >= 0 && u32(s) < sh) {
                let si = (u32(s) * sw + gcoord.x) * 3u;
                let wgt = ODD_TAPS[k];
                acc = acc + vec3<f32>(src_buf[si], src_buf[si + 1u], src_buf[si + 2u]) * wgt;
            }
        }
    }
    let di = (gcoord.y * sw + gcoord.x) * 3u;
    dst_buf[di] = acc.x;
    dst_buf[di + 1u] = acc.y;
    dst_buf[di + 2u] = acc.z;
}

// Horizontal pass: tmp (sw x dh) -> out (dw x dh), columns read at even
// source columns. Plain variant (used for the up(m2)/up(b1) upchain).
@compute @workgroup_size(16, 16)
fn fusion_expand_h_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let sw = params.src_w;
    let dw = params.dst_w;
    let dh = params.dst_h;
    if (gcoord.x >= dw || gcoord.y >= dh) {
        return;
    }
    let j = i32(gcoord.x / 2u);
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    if (gcoord.x % 2u == 0u) {
        let base = j - 2;
        for (var k = 0; k < 5; k = k + 1) {
            let s = base + k;
            if (s >= 0 && u32(s) < sw) {
                let si = (gcoord.y * sw + u32(s)) * 3u;
                let wgt = EVEN_TAPS[k];
                acc = acc + vec3<f32>(src_buf[si], src_buf[si + 1u], src_buf[si + 2u]) * wgt;
            }
        }
    } else {
        let base = j - 1;
        for (var k = 0; k < 4; k = k + 1) {
            let s = base + k;
            if (s >= 0 && u32(s) < sw) {
                let si = (gcoord.y * sw + u32(s)) * 3u;
                let wgt = ODD_TAPS[k];
                acc = acc + vec3<f32>(src_buf[si], src_buf[si + 1u], src_buf[si + 2u]) * wgt;
            }
        }
    }
    let di = (gcoord.y * dw + gcoord.x) * 3u;
    dst_buf[di] = acc.x;
    dst_buf[di + 1u] = acc.y;
    dst_buf[di + 2u] = acc.z;
}

// Horizontal expand fused with the laplacian subtract: dst = a - expand(src).
// Exact reorder (the CPU's expand_h f64-accumulate/f32-store followed by one
// f32 subtract per channel — same operand pairs, one store boundary less).
// Bindings: 1 = a (the plate to subtract from), 2 = the vertical-expand tmp,
// 3 = dst (the laplacian band).
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> sub_a_buf: array<f32>;
@group(0) @binding(2) var<storage, read> sub_src_buf: array<f32>;
@group(0) @binding(3) var<storage, read_write> sub_dst_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn fusion_expand_sub_rgb(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let sw = params.src_w;
    let dw = params.dst_w;
    let dh = params.dst_h;
    if (gcoord.x >= dw || gcoord.y >= dh) {
        return;
    }
    let j = i32(gcoord.x / 2u);
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    if (gcoord.x % 2u == 0u) {
        let base = j - 2;
        for (var k = 0; k < 5; k = k + 1) {
            let s = base + k;
            if (s >= 0 && u32(s) < sw) {
                let si = (gcoord.y * sw + u32(s)) * 3u;
                let wgt = EVEN_TAPS[k];
                acc = acc + vec3<f32>(sub_src_buf[si], sub_src_buf[si + 1u], sub_src_buf[si + 2u]) * wgt;
            }
        }
    } else {
        let base = j - 1;
        for (var k = 0; k < 4; k = k + 1) {
            let s = base + k;
            if (s >= 0 && u32(s) < sw) {
                let si = (gcoord.y * sw + u32(s)) * 3u;
                let wgt = ODD_TAPS[k];
                acc = acc + vec3<f32>(sub_src_buf[si], sub_src_buf[si + 1u], sub_src_buf[si + 2u]) * wgt;
            }
        }
    }
    let di = (gcoord.y * dw + gcoord.x) * 3u;
    sub_dst_buf[di] = sub_a_buf[di] - acc.x;
    sub_dst_buf[di + 1u] = sub_a_buf[di + 1u] - acc.y;
    sub_dst_buf[di + 2u] = sub_a_buf[di + 2u] - acc.z;
}

// ---------------------------------------------------------------------------
// fusion_alpha: cross-image per-pixel alpha/membership/coverage at level 0.
// One invocation reads all n images' (softened weight, score) for one pixel
// and computes, in fixed ascending image order:
//   w_eff = max(w, 0) * (has_scores ? max(s, 0) : 1);  w_eff <= 0 skipped;
//   alpha normalized to sum 1 where total > 0 (no renormalization elsewhere
//   — coverage fades are the operator's boundary semantics);
//   mask_i = (alpha_i > 0); coverage = (total > 0).
// The pyramid reduce is linear, so these level-0 planes feed the pinned
// reduce directly. CPU: the alpha loop in FusionMultiResBlender::blend_tile.
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> alpha_w_buf: array<f32>;
@group(0) @binding(2) var<storage, read> alpha_s_buf: array<f32>;
@group(0) @binding(3) var<storage, read_write> alpha_out_buf: array<f32>;
@group(0) @binding(4) var<storage, read_write> mask_out_buf: array<f32>;
@group(0) @binding(5) var<storage, read_write> coverage_out_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn fusion_alpha(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    if (gcoord.x >= w || gcoord.y >= h) {
        return;
    }
    let p = gcoord.y * w + gcoord.x;
    var total = 0.0;
    for (var i = 0u; i < params.n_images; i = i + 1u) {
        let wi = i * params.stride_scalar + p;
        var wv = max(alpha_w_buf[wi], 0.0);
        if (params.has_scores == 1u) {
            wv = wv * max(alpha_s_buf[wi], 0.0);
        }
        if (wv <= 0.0) {
            continue;
        }
        alpha_out_buf[wi] = wv;
        total = total + wv;
    }
    if (total > 0.0) {
        let inv = 1.0 / total;
        for (var i = 0u; i < params.n_images; i = i + 1u) {
            let wi = i * params.stride_scalar + p;
            let a = alpha_out_buf[wi];
            if (a <= 0.0) {
                continue;
            }
            alpha_out_buf[wi] = a * inv;
            mask_out_buf[wi] = 1.0;
        }
        coverage_out_buf[p] = 1.0;
    }
}

// ---------------------------------------------------------------------------
// fusion_coarse: the level-2 modification, membership-mass
// form. Per coarse pixel, in fixed ascending image order:
//   S2 = sum alpha_i^2 ;  K = sum mu_i^2 (candidate-membership mass);
//   K <= 0 -> leave m2 = 0 (dst pre-cleared);
//   mean = sum mu_i^2 * G_i ;  exc = sum (alpha_i^2 - S2*mu_i^2/K) * G_i ;
//   m2 = gamma * S2 * (1/K) * mean + s * exc   (per channel).
// gamma/s arrive via uniforms from the gpu module's f32 mirrors of core's
// FUSION_MULTIGRES_GAMMA2 / FUSION_MULTIGRES_S2. CPU: the level-2 loop in
// fusion_multires.rs (~lines 569-600).
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> coarse_a2_buf: array<f32>;
@group(0) @binding(2) var<storage, read> coarse_mu2_buf: array<f32>;
@group(0) @binding(3) var<storage, read> coarse_g2_buf: array<f32>;
@group(0) @binding(4) var<storage, read_write> coarse_m2_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn fusion_coarse(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    if (gcoord.x >= w || gcoord.y >= h) {
        return;
    }
    let p = gcoord.y * w + gcoord.x;
    var s_mass = 0.0;
    var k_mass = 0.0;
    for (var i = 0u; i < params.n_images; i = i + 1u) {
        let wi = i * params.stride_scalar + p;
        s_mass = s_mass + coarse_a2_buf[wi];
        k_mass = k_mass + coarse_mu2_buf[wi];
    }
    if (k_mass <= 0.0) {
        return;
    }
    let inv_k = 1.0 / k_mass;
    var mean = vec3<f32>(0.0, 0.0, 0.0);
    var exc = vec3<f32>(0.0, 0.0, 0.0);
    for (var i = 0u; i < params.n_images; i = i + 1u) {
        let wi = i * params.stride_scalar + p;
        let a2 = coarse_a2_buf[wi];
        let mu2 = coarse_mu2_buf[wi];
        let center = s_mass * mu2 * inv_k;
        let bi = i * params.stride_rgb + p * 3u;
        let plate = vec3<f32>(
            coarse_g2_buf[bi],
            coarse_g2_buf[bi + 1u],
            coarse_g2_buf[bi + 2u],
        );
        mean = mean + plate * mu2;
        exc = exc + plate * (a2 - center);
    }
    let di = p * 3u;
    coarse_m2_buf[di] = params.gamma * s_mass * inv_k * mean.x + params.s * exc.x;
    coarse_m2_buf[di + 1u] = params.gamma * s_mass * inv_k * mean.y + params.s * exc.y;
    coarse_m2_buf[di + 2u] = params.gamma * s_mass * inv_k * mean.z + params.s * exc.z;
}

// ---------------------------------------------------------------------------
// fusion_band1: level-1 band + upchain add (exact fusion of expand's
// output add into the cross-image sum): b1 = sum_i alpha_i^1 * L_i^1
// (alpha <= 0 skipped, ascending image order) + up(m2). CPU: the b1 loop in
// fusion_multires.rs.
// ---------------------------------------------------------------------------

@group(0) @binding(1) var<storage, read> band_a1_buf: array<f32>;
@group(0) @binding(2) var<storage, read> band_l1_buf: array<f32>;
@group(0) @binding(3) var<storage, read> band_up_m2_buf: array<f32>;
@group(0) @binding(4) var<storage, read_write> band_b1_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn fusion_band1(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    if (gcoord.x >= w || gcoord.y >= h) {
        return;
    }
    let p = gcoord.y * w + gcoord.x;
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    for (var i = 0u; i < params.n_images; i = i + 1u) {
        let a1 = band_a1_buf[i * params.stride_scalar + p];
        if (a1 <= 0.0) {
            continue;
        }
        let bi = i * params.stride_rgb + p * 3u;
        acc = acc + vec3<f32>(band_l1_buf[bi], band_l1_buf[bi + 1u], band_l1_buf[bi + 2u]) * a1;
    }
    let di = p * 3u;
    acc = acc + vec3<f32>(
        band_up_m2_buf[di],
        band_up_m2_buf[di + 1u],
        band_up_m2_buf[di + 2u],
    );
    band_b1_buf[di] = acc.x;
    band_b1_buf[di + 1u] = acc.y;
    band_b1_buf[di + 2u] = acc.z;
}

// ---------------------------------------------------------------------------
// fusion_finish: level-0 collapse + clamp: out = sum_i alpha_i^0 * L_i^0
// (alpha <= 0 skipped) + up(b1), clamped to [0, MAX_CODE] per channel where
// coverage > 0; coverage <= 0 -> exact 0 (hole semantics — the pyramid's
// coarse bleed is masked off). CPU: the final loop in fusion_multires.rs.
// ---------------------------------------------------------------------------

// What the 0.925 output gain turns into 1 (DEFAULT_FUSION_MAX_CODE).
const MAX_CODE: f32 = 1.0 / 0.925;

@group(0) @binding(1) var<storage, read> fin_a0_buf: array<f32>;
@group(0) @binding(2) var<storage, read> fin_l0_buf: array<f32>;
@group(0) @binding(3) var<storage, read> fin_up_b1_buf: array<f32>;
@group(0) @binding(4) var<storage, read> fin_coverage_buf: array<f32>;
@group(0) @binding(5) var<storage, read_write> fin_out_buf: array<f32>;

@compute @workgroup_size(16, 16)
fn fusion_finish(@builtin(global_invocation_id) gcoord: vec3<u32>) {
    let w = params.dst_w;
    let h = params.dst_h;
    if (gcoord.x >= w || gcoord.y >= h) {
        return;
    }
    let p = gcoord.y * w + gcoord.x;
    var acc = vec3<f32>(0.0, 0.0, 0.0);
    for (var i = 0u; i < params.n_images; i = i + 1u) {
        let a0 = fin_a0_buf[i * params.stride_scalar + p];
        if (a0 <= 0.0) {
            continue;
        }
        let bi = i * params.stride_rgb + p * 3u;
        acc = acc + vec3<f32>(fin_l0_buf[bi], fin_l0_buf[bi + 1u], fin_l0_buf[bi + 2u]) * a0;
    }
    let di = p * 3u;
    acc = acc + vec3<f32>(
        fin_up_b1_buf[di],
        fin_up_b1_buf[di + 1u],
        fin_up_b1_buf[di + 2u],
    );
    if (fin_coverage_buf[p] <= 0.0) {
        fin_out_buf[di] = 0.0;
        fin_out_buf[di + 1u] = 0.0;
        fin_out_buf[di + 2u] = 0.0;
        return;
    }
    fin_out_buf[di] = clamp(acc.x, 0.0, MAX_CODE);
    fin_out_buf[di + 1u] = clamp(acc.y, 0.0, MAX_CODE);
    fin_out_buf[di + 2u] = clamp(acc.z, 0.0, MAX_CODE);
}

// ---------------------------------------------------------------------------
// NOTE: the feather-weight softening kernels are NOT duplicated here — the
// host module creates the `blend_multiband` shader module alongside this one
// and dispatches its `soften_x_scalar`/`soften_y_scalar` entry points through
// a fusion-owned bind-group layout (uniform + read + read_write, same
// binding numbering). The Params struct prefix above is layout-identical to
// blend_multiband's so those kernels read the correct fields.
// ---------------------------------------------------------------------------
