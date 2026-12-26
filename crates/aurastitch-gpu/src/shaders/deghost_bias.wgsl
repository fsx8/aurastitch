// Deghost bias consensus kernels (ADR-0029 wave-2 residual).
//
// CPU mirror: `crates/aurastitch-core/src/deghost/mod.rs` — the post-gather
// stages of the ghost-bias computation, `finish_deghost_bias` (original
// inline numbering in `compute_deghost_bias`): per-pixel median + deviation
// consensus (:412-438), Sobel texture gate on the median signal (:441-452,
// `sobel_grad_mag` :234-259), threshold normalization (:454-458) and the
// separable box blur (`box_blur_1ch` :261-302). The projection/gather stage
// (:351-405) deliberately stays on the CPU (f64 projection surface; see the
// runner's module docs / wiring ticket).
//
// Parity contract (see render_kernels/deghost_bias.rs gates): selection
// outputs (median, ghost_raw, preferred) are exact element selections over
// the uploaded f32 values and are bitwise-equal to the CPU; float outputs
// (dev, ghost) are <= 1e-3 linear vs the f64 mirror (measured ~1e-6; the
// only rounding deltas are f32-vs-f64 `abs`/subtraction and the box-blur
// accumulator, which the CPU runs in f64).
//
// Tie handling mirrors the CPU exactly: `total_order_key` is the WGSL
// equivalent of `f32::total_cmp` (monotone map of the IEEE-754 bit pattern
// onto u32: non-negative bits unchanged, negative bits flipped except the
// sign), the median is the upper median `sorted[count/2]`, and the
// preferred label is the strict-minimum deviation scan in ascending image
// order — first minimum wins, i.e. ties resolve to the lowest image index
// exactly like the CPU's stable `sort_by` on (index, deviation) pairs.

struct DeghostParams {
    gw: u32,
    gh: u32,
    // Image-plane count; host-capped at MAX_DEGHOST_PLANES (32).
    n: u32,
    // May be 0 ("no extra minimum", CPU ADR-0033 semantics): the cull check
    // below is floored at 1 view, so a zero-visibility pixel keeps the skip
    // state instead of reaching the sort.
    min_views: u32,
    // Pre-`max()`ed on the host: dev_max.max(1e-6), texture_grad_min.max(0.0),
    // threshold.max(1e-6) — exactly the CPU's per-use clamps.
    dev_max_eff: f32,
    grad_min_eff: f32,
    thr_eff: f32,
    // Box blur radius; host-capped at MAX_DEGHOST_BLUR_RADIUS (64).
    radius: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    _pad3: u32,
};

@group(0) @binding(0) var<storage, read> lumas: array<f32>;
// 0/1 visibility flags, u32 planes (converted from the CPU's u8 on upload).
@group(0) @binding(1) var<storage, read> vis: array<u32>;
@group(0) @binding(2) var<storage, read_write> median: array<f32>;
// u16::MAX sentinel as u32 (0xFFFFFFFF) for "fewer than min_views".
@group(0) @binding(3) var<storage, read_write> preferred: array<u32>;
@group(0) @binding(4) var<storage, read_write> dev: array<f32>;
@group(0) @binding(5) var<storage, read_write> ghost_raw: array<f32>;
@group(0) @binding(6) var<storage, read_write> ghost_tmp: array<f32>;
@group(0) @binding(7) var<storage, read_write> ghost: array<f32>;
@group(0) @binding(8) var<uniform> params: DeghostParams;

/// Monotone total-order key for f32, equivalent to Rust's `f32::total_cmp`:
/// non-negative bit patterns stay, negative ones are flipped below the sign
/// bit, yielding -NaN < -inf < .. < -0 < +0 < .. < +inf < +NaN.
fn total_order_key(v: f32) -> u32 {
    let b = bitcast<u32>(v);
    return select(b, b ^ 0x7FFFFFFFu, (b & 0x80000000u) != 0u);
}

/// Stage 1: per-pixel median + deviation consensus over the n luminance
/// planes (CPU: deghost/mod.rs:412-438). Buffers are pre-zeroed and
/// `preferred` pre-filled with 0xFFFFFFFF, which is exactly the CPU's
/// "fewer than min_views" skip state; the early return below leaves those
/// pre-fills in place, byte-identical to the CPU reference.
@compute @workgroup_size(16, 16)
fn median_deviate(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.gw || gid.y >= params.gh) {
        return;
    }
    let p = gid.y * params.gw + gid.x;
    let plane = params.gw * params.gh;

    var vals: array<f32, 32>;
    var count: u32 = 0u;
    for (var i: u32 = 0u; i < params.n; i++) {
        if (vis[i * plane + p] != 0u) {
            vals[count] = lumas[i * plane + p];
            count = count + 1u;
        }
    }
    // Cull check floored at 1 view (CPU: `values.len() < min_views.max(1)`).
    // With min_views = 0 a zero-visibility pixel still has no consensus to
    // form, so it keeps the pre-fill skip state (all-zero maps + 0xFFFFFFFF
    // preferred) instead of indexing the empty sort (ADR-0033).
    if (count < max(params.min_views, 1u)) {
        return;
    }

    // Insertion sort ascending under the total order (mirrors
    // `sort_by(f32::total_cmp)`); equal keys never shift.
    for (var a: u32 = 1u; a < count; a++) {
        let key = vals[a];
        let key_ord = total_order_key(key);
        var b: u32 = a;
        loop {
            if (b == 0u) {
                break;
            }
            if (total_order_key(vals[b - 1u]) <= key_ord) {
                break;
            }
            vals[b] = vals[b - 1u];
            b = b - 1u;
        }
        vals[b] = key;
    }
    let med = vals[count / 2u];
    median[p] = med;

    // Deviations: unclamped values feed ghost_raw (CPU keeps a separate
    // unclamped list), clamped values land in the per-image dev planes.
    var devs: array<f32, 32>;
    var dc: u32 = 0u;
    var best_i: u32 = 0xFFFFFFFFu;
    var best_ord: u32 = 0xFFFFFFFFu;
    for (var i: u32 = 0u; i < params.n; i++) {
        if (vis[i * plane + p] == 0u) {
            continue;
        }
        let d = abs(lumas[i * plane + p] - med);
        dev[i * plane + p] = clamp(d, 0.0, params.dev_max_eff);
        devs[dc] = d;
        dc = dc + 1u;
        // Strict `<` with an ascending scan keeps the FIRST minimum, i.e.
        // ties resolve to the lowest image index (stable-sort semantics).
        let dk = total_order_key(d);
        if (best_i == 0xFFFFFFFFu || dk < best_ord) {
            best_ord = dk;
            best_i = i;
        }
    }
    preferred[p] = best_i;

    for (var a: u32 = 1u; a < dc; a++) {
        let key = devs[a];
        let key_ord = total_order_key(key);
        var b: u32 = a;
        loop {
            if (b == 0u) {
                break;
            }
            if (total_order_key(devs[b - 1u]) <= key_ord) {
                break;
            }
            devs[b] = devs[b - 1u];
            b = b - 1u;
        }
        devs[b] = key;
    }
    let k = min((dc * 3u) / 4u, dc - 1u);
    ghost_raw[p] = devs[k];
}

fn median_at(xx: i32, yy: i32) -> f32 {
    let cx = clamp(xx, 0, i32(params.gw) - 1);
    let cy = clamp(yy, 0, i32(params.gh) - 1);
    return median[u32(cy) * params.gw + u32(cx)];
}

/// Stage 2: Sobel magnitude on the median map (clamp-to-edge) gating the
/// ghost and deviation maps to zero in flat regions (CPU: :441-452).
@compute @workgroup_size(16, 16)
fn texture_gate(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.gw || gid.y >= params.gh) {
        return;
    }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let p = gid.y * params.gw + gid.x;
    if (preferred[p] == 0xFFFFFFFFu) {
        return;
    }

    let gx = -median_at(x - 1, y - 1) + median_at(x + 1, y - 1)
        - 2.0 * median_at(x - 1, y) + 2.0 * median_at(x + 1, y)
        - median_at(x - 1, y + 1) + median_at(x + 1, y + 1);
    let gy = -median_at(x - 1, y - 1) - 2.0 * median_at(x, y - 1)
        - median_at(x + 1, y - 1) + median_at(x - 1, y + 1)
        + 2.0 * median_at(x, y + 1) + median_at(x + 1, y + 1);
    let grad = sqrt(gx * gx + gy * gy);
    if (grad < params.grad_min_eff) {
        ghost_raw[p] = 0.0;
        for (var i: u32 = 0u; i < params.n; i++) {
            dev[i * (params.gw * params.gh) + p] = 0.0;
        }
    }
}

/// Stage 3a: horizontal box blur pass. The CPU normalizes ghost_raw into
/// ghost once (clamp(raw/thr)) and blurs that array; this pass normalizes
/// per tap instead, producing the identical f32 operand per tap while fusing
/// the normalization step. The accumulator is f32 (CPU: f64) — the only
/// rounding delta, measured ~1e-7 at the default radius.
@compute @workgroup_size(16, 16)
fn blur_h(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.gw || gid.y >= params.gh) {
        return;
    }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let row = u32(y) * params.gw;
    var sum: f32 = 0.0;
    var cnt: f32 = 0.0;
    let r = i32(params.radius);
    for (var dx = -r; dx <= r; dx++) {
        let xx = clamp(x + dx, 0, i32(params.gw) - 1);
        let raw = ghost_raw[row + u32(xx)];
        sum = sum + clamp(raw / params.thr_eff, 0.0, 1.0);
        cnt = cnt + 1.0;
    }
    ghost_tmp[row + gid.x] = sum / cnt;
}

/// Stage 3b: vertical box blur pass + final clamp (CPU: the vertical loop of
/// box_blur_1ch followed by the closing clamp loop).
@compute @workgroup_size(16, 16)
fn blur_v(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.gw || gid.y >= params.gh) {
        return;
    }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let p = gid.y * params.gw + gid.x;
    var sum: f32 = 0.0;
    var cnt: f32 = 0.0;
    let r = i32(params.radius);
    for (var dy = -r; dy <= r; dy++) {
        let yy = clamp(y + dy, 0, i32(params.gh) - 1);
        sum = sum + ghost_tmp[u32(yy) * params.gw + u32(x)];
        cnt = cnt + 1.0;
    }
    ghost[p] = clamp(sum / cnt, 0.0, 1.0);
}
