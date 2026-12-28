const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

// Source-alpha-coverage threshold (MUST-STAY-IN-SYNC with
// aurastitch_core::sample::ALPHA_MIN_COVERAGE = 1/255): source alpha at or
// below this coverage fraction means "not a sample" — the kernel clamps it to
// 0 so the tile weight goes exactly 0 and the CPU side skips the pixel
// entirely (garbage RGB under transparency must never become plate content).
// The hardware filters the alpha channel of the Rgba8Unorm(Srgb) source
// texture linearly (k/255), matching the CPU `*_rgba` samplers.
const ALPHA_MIN_COVERAGE: f32 = 1.0 / 255.0;

struct Params {
    out_w: u32,
    out_h: u32,
    tile_x0: u32,
    tile_y0: u32,
    tile_w: u32,
    tile_h: u32,
    img_w: u32,
    img_h: u32,
    mask_w: u32,
    mask_h: u32,
    fx: f32,
    fy: f32,
    cx: f32,
    cy: f32,
    k1: f32,
    k2: f32,
    k3: f32,
    p1: f32,
    p2: f32,
    use_feather: u32,
    gain_rgba: vec4<f32>,
    white_rgba: vec4<f32>,
    r0: vec4<f32>,
    r1: vec4<f32>,
    r2: vec4<f32>,
    v_b1: f32,
    v_b2: f32,
    v_b3: f32,
    v_rmax: f32,
    v_strength: f32,
    v_terms: u32,
    // Input lens model dispatch (ADR-0022/0023): 0 = pinhole+radtan (legacy),
    // 1 = equidistant fisheye. Mirrors the PE GLSL `u_lens_model` uniform.
    lens_model: u32,
    // Fisheye only: max angle from the optical axis that lands inside the
    // image circle (radians, `FisheyeCircleParams::theta_max_rad`); unused by
    // model 0 (the backend persists fx/fy = f_eq, so no circle-format data is
    // needed in the sample direction).
    fov_theta_max: f32,
    // Fisheye only: fisheye-factor morph t ∈ [-1, 1]
    // (`FisheyeCircleParams::fisheye_factor`; 0 = pure equidistant, +1 =
    // rectilinear, -1 = orthographic). Mirrors the CPU
    // `FisheyeCircleParams::angle_to_normalized_radius`.
    fisheye_factor: f32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@group(0) @binding(2) var mask_tex: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> out_rgba: array<vec4<f32>>;
@group(0) @binding(4) var<uniform> params: Params;

fn world_dir_spherical(out_x: u32, out_y: u32) -> vec3<f32> {
    let w_denom = f32(max(params.out_w, 2u) - 1u);
    let h_denom = f32(max(params.out_h, 2u) - 1u);
    let u = f32(out_x) / w_denom;
    let v = f32(out_y) / h_denom;
    let lon = (u - 0.5) * TAU;
    let lat = (0.5 - v) * PI;
    let slon = sin(lon);
    let clon = cos(lon);
    let slat = sin(lat);
    let clat = cos(lat);
    // +Z forward, +X right, +Y up
    return normalize(vec3(clat * slon, slat, clat * clon));
}

fn mul_r_cw(v: vec3<f32>) -> vec3<f32> {
    return vec3(dot(params.r0.xyz, v), dot(params.r1.xyz, v), dot(params.r2.xyz, v));
}

fn distort_radtan(x: f32, y: f32) -> vec2<f32> {
    let r2 = x * x + y * y;
    let r4 = r2 * r2;
    let r6 = r4 * r2;
    let radial = 1.0 + params.k1 * r2 + params.k2 * r4 + params.k3 * r6;
    let x_tan = 2.0 * params.p1 * x * y + params.p2 * (r2 + 2.0 * x * x);
    let y_tan = params.p1 * (r2 + 2.0 * y * y) + 2.0 * params.p2 * x * y;
    return vec2(x * radial + x_tan, y * radial + y_tan);
}

// Radtan valid-domain guard — the exact mirror of the CPU contract in
// `lens::model` (crates/aurastitch-core/src/lens/model.rs):
//
// Convention: t = r² is the UNDISTORTED planar radius squared and
// D(t) = 1 + k1·t + k2·t² + k3·t³. The pure radial map r_d(r) = r·D(r²) has
// 2×2 Jacobian determinant det = D·(d r_d/dr), so it stays locally invertible
// and orientation-preserving exactly while BOTH factors are positive:
//   1. D > 0        — no flip through the origin (D < 0 mirrors the sample),
//   2. d r_d/dr > 0, i.e. 1 + 3k1·t + 5k2·t² + 7k3·t³ > 0 — strict
//      monotonicity; past its root (the fold peak, e.g. r ≈ 1.054 ≈ 46.6°
//      for k1 = −0.3) far off-axis bearings land back INSIDE the frame and
//      beyond the D-root (≈ 61.3°) they mirror to the opposite side.
// The full radial+tangential Jacobian is symmetric,
//   J = [[D + 2x²D' + 2p1·y + 6p2·x,  2xy·D' + 2p1·x + 2p2·y],
//        [2xy·D' + 2p1·x + 2p2·y,    D + 2y²D' + 6p1·y + 2p2·x]]
// (D' = k1 + 2k2·t + 3k3·t²); requiring positive definite (det > eps,
// J11 > 0, J22 > 0) makes it a P-matrix, so by Gale–Nikaido the restriction
// to the convex domain disk is globally injective — a purely tangential
// fold cannot hide behind a radius bound.
// Practical frame: the distorted landing must stay inside the
// principal-point-centered corner disk (cx/fx)² + (cy/fy)² times
// (1 + 0.02)². The pixel rectangle inscribes that disk, so the guard NEVER
// rejects a sample that would land inside the frame (legitimate calibrated
// FOV is preserved); it only refuses extrapolated bearings whose distorted
// radius exceeds any real pixel. Rejected samples write zero coverage,
// exactly like the CPU path returning None (`project_world_dir_to_pixel`
// propagates it). `frame_limit_r2` passes that disk for the pinhole branch;
// the fisheye branch passes a +∞ limit — its coverage contract is the image
// circle θ ≤ θ_max on the angle-domain radius, checked before this guard.
fn radtan_sample_in_domain(x: f32, y: f32, xd: f32, yd: f32, frame_limit_r2: f32) -> bool {
    let r2 = x * x + y * y;
    let r4 = r2 * r2;
    let d = 1.0 + params.k1 * r2 + params.k2 * r4 + params.k3 * r4 * r2;
    let dmono = 1.0 + 3.0 * params.k1 * r2 + 5.0 * params.k2 * r4 + 7.0 * params.k3 * r4 * r2;
    if !(d > 1e-12 && dmono > 1e-12) {
        return false;
    }
    let dprime = params.k1 + 2.0 * params.k2 * r2 + 3.0 * params.k3 * r4;
    let j11 = d + 2.0 * x * x * dprime + 2.0 * params.p1 * y + 6.0 * params.p2 * x;
    let j12 = 2.0 * x * y * dprime + 2.0 * params.p1 * x + 2.0 * params.p2 * y;
    let j22 = d + 2.0 * y * y * dprime + 6.0 * params.p1 * y + 2.0 * params.p2 * x;
    let det = j11 * j22 - j12 * j12;
    if !(det > 1e-12 && j11 > 0.0 && j22 > 0.0) {
        return false;
    }
    return (xd * xd + yd * yd) <= frame_limit_r2;
}

fn fisheye_theta_to_radius(theta: f32) -> f32 {
    let t = params.fisheye_factor;
    if abs(t) <= 1e-10 {
        return theta;
    }
    let x = theta * t;
    if abs(x) >= 1.5707963267948966 {
        // Outside the factor's injective domain (tan/sin saturation) — the
        // caller culls the pixel exactly like an angle past the circle.
        return -1.0;
    }
    if t > 0.0 {
        return tan(x) / t;
    }
    return sin(x) / t;
}

fn vignetting_correction(sx: f32, sy: f32) -> f32 {
    if params.v_terms == 0u {
        return 1.0;
    }
    let dx = sx - params.cx;
    let dy = sy - params.cy;
    let r = sqrt(dx * dx + dy * dy) / max(params.v_rmax, 1e-6);
    let rr = clamp(r, 0.0, 1.5);
    let r2 = rr * rr;
    let r4 = r2 * r2;
    let r6 = r4 * r2;
    var log_v = params.v_b1 * r2 + params.v_b2 * r4;
    if params.v_terms >= 3u {
        log_v += params.v_b3 * r6;
    }
    // Clamp matches the CPU reference (`VignettingParams::v`), which bounds
    // exp() to [1e-3, 1e3] so extreme b-terms cannot explode the divisor.
    let v_raw = clamp(exp(log_v), 1e-3, 1e3);
    // Apply strength: 1.0 + (v_raw - 1.0) * strength
    return 1.0 + (v_raw - 1.0) * params.v_strength;
}

fn feather_weight(sx: f32, sy: f32) -> f32 {
    let iw = f32(max(params.img_w, 2u) - 1u);
    let ih = f32(max(params.img_h, 2u) - 1u);
    let dx = max(0.0, min(sx, iw - sx));
    let dy = max(0.0, min(sy, ih - sy));
    let d = min(dx, dy);
    let edge = max(1.0, min(32.0, f32(max(min(params.img_w, params.img_h), 2u) - 1u) * 0.5));
    return clamp(d / edge, 0.0, 1.0);
}

fn sample_mask_nearest(sx: f32, sy: f32) -> f32 {
    let mw_u = max(params.mask_w, 1u);
    let mh_u = max(params.mask_h, 1u);
    if mw_u == 1u && mh_u == 1u {
        let m = textureLoad(mask_tex, vec2<i32>(0, 0), 0);
        return clamp(m.x, 0.0, 1.0);
    }

    let iw = f32(max(params.img_w, 2u) - 1u);
    let ih = f32(max(params.img_h, 2u) - 1u);
    let mw = f32(max(params.mask_w, 2u) - 1u);
    let mh = f32(max(params.mask_h, 2u) - 1u);
    let mx = (sx / iw) * mw;
    let my = (sy / ih) * mh;
    let xi = i32(clamp(round(mx), 0.0, mw));
    let yi = i32(clamp(round(my), 0.0, mh));

    let m = textureLoad(mask_tex, vec2<i32>(xi, yi), 0);
    return clamp(m.x, 0.0, 1.0);
}

// Mirrors `apply_gain` in `photometric/clip.rs`: a sample near the clip level
// moves from its gain toward the panorama's white.
const FADE_SLOPE: f32 = 2.0;

fn keep_clipped_white(source: vec3<f32>, corrected: vec3<f32>) -> vec3<f32> {
    let white = params.white_rgba.xyz;
    let level = min(min(source.x, source.y), source.z);
    if (level <= (FADE_SLOPE - 1.0) / FADE_SLOPE || min(min(white.x, white.y), white.z) <= 0.0) {
        return corrected;
    }
    // A sample that vignetting correction lifts above white comes back down to
    // it (`limit_lift`).
    let excesses = corrected / max(source * params.gain_rgba.xyz, white);
    let excess = max(max(excesses.x, excesses.y), excesses.z);
    var scaled = corrected;
    if (excess > 1.0) {
        let from_level = (FADE_SLOPE - 1.0) / (FADE_SLOPE - 1.0 / excess);
        if (from_level < 1.0) {
            scaled = corrected / (1.0 + (excess - 1.0) * smoothstep(from_level, 1.0, level));
        }
    }
    let lifted = source * white;
    let ratios = scaled / lifted;
    let ratio = min(min(ratios.x, ratios.y), ratios.z);
    if (ratio >= 1.0) {
        return scaled;
    }
    let start = (FADE_SLOPE - 1.0) / (FADE_SLOPE - ratio);
    // Rounding, for a ratio just below one.
    if (start >= 1.0) {
        return scaled;
    }
    return scaled + max(lifted - scaled, vec3(0.0)) * smoothstep(start, 1.0, level);
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= params.tile_w || gid.y >= params.tile_h {
        return;
    }
    let out_x = params.tile_x0 + gid.x;
    let out_y = params.tile_y0 + gid.y;
    if out_x >= params.out_w || out_y >= params.out_h {
        return;
    }

    let wdir = world_dir_spherical(out_x, out_y);
    let v = mul_r_cw(wdir);
    // Behind-camera cull runs BEFORE the lens dispatch for every model —
    // exactly the CPU render boundary (`project_world_dir_to_pixel` culls
    // v.z <= 1e-9, then dispatches on the lens kind) and the PE GLSL port
    // (ADR-0023). >180° fisheye sources project legally past z = 0; this
    // wrapper cull, not the lens model, bounds the render path.
    if v.z <= 1e-9 {
        out_rgba[gid.y * params.tile_w + gid.x] = vec4(0.0);
        return;
    }

    let iw = f32(max(params.img_w, 2u) - 1u);
    let ih = f32(max(params.img_h, 2u) - 1u);

    // Camera bearings arrive in the solver world frame (y-up); the lens
    // models work in image pixels (y down), so the camera y is negated at
    // this boundary — matching the CPU reference (`project_world_dir_to_pixel`).
    // Skipping the flip mirrors the output.
    var sx: f32;
    var sy: f32;
    var covered = true;
    if params.lens_model == 1u {
        // Fisheye input lens (`project_bearing_to_pixel_fisheye`,
        // lens/model.rs, ADR-0022): normalize the bearing, θ = acos(dz), cull
        // θ > θ_max + 1e-9 (the image-circle coverage boundary, same +1e-9
        // tolerance as Rust), the normalized pixel radius r = θ for the
        // default equidistant factor or the fisheye-factor morph
        // r = tan(θ·t)/t / sin(θ·t)/t otherwise (injected domain culled),
        // the SAME radtan polynomial composed on that normalized radius
        // (OpenCV fisheye style — k/p act on a different radius domain than
        // in pinhole mode) after the shared radtan fold guard (no practical
        // frame disk here — the image circle is this model's coverage
        // contract), then scale/offset.
        let cv = vec3(v.x, -v.y, v.z);
        let bn = length(cv);
        if bn > 0.0 {
            let dn = cv / bn;
            let theta = acos(clamp(dn.z, -1.0, 1.0));
            let r = fisheye_theta_to_radius(theta);
            if theta <= params.fov_theta_max + 1e-9 && r >= 0.0 {
                let s = length(dn.xy);
                let xy = select(
                    vec2(0.0, 0.0),
                    vec2(r * dn.x / s, r * dn.y / s),
                    s > 1e-12,
                );
                let d = distort_radtan(xy.x, xy.y);
                if radtan_sample_in_domain(xy.x, xy.y, d.x, d.y, 1e30) {
                    sx = params.cx + params.fx * d.x;
                    sy = params.cy + params.fy * d.y;
                } else {
                    covered = false;
                }
            } else {
                covered = false;
            }
        } else {
            covered = false;
        }
    } else {
        // Legacy pinhole+radtan branch. The radtan valid-domain guard runs
        // here with the practical frame disk ((cx/fx)² + (cy/fy)² ×
        // (1+0.02)²): folded/mirrored far-off-axis samples write zero
        // coverage instead of ghost content, mirroring the CPU reference
        // exactly (see `radtan_sample_in_domain` above).
        let x = v.x / v.z;
        let y = -v.y / v.z;
        let d = distort_radtan(x, y);
        let frame_limit_r2 =
            ((params.cx / params.fx) * (params.cx / params.fx)
                + (params.cy / params.fy) * (params.cy / params.fy))
                * 1.02 * 1.02;
        if radtan_sample_in_domain(x, y, d.x, d.y, frame_limit_r2) {
            sx = params.cx + params.fx * d.x;
            sy = params.cy + params.fy * d.y;
        } else {
            covered = false;
        }
    }

    if !covered || sx < 0.0 || sy < 0.0 || sx > iw || sy > ih {
        out_rgba[gid.y * params.tile_w + gid.x] = vec4(0.0);
        return;
    }

    // Center sampling (ADR-0026 residual removed 2026-10-13): the CPU
    // reference sampler (`render::warp::sample_bilinear_rgba8`) places texel
    // centers at INTEGER coordinates (texel i centered at i, bounds
    // sx ∈ [0, dim−1]), and WebGPU linear filtering maps a normalized uv to
    // texel space as uv·dim − 0.5 — so sampling at texel-center coordinate sx
    // requires uv = (sx + 0.5)/dim. The previous endpoint-normalized
    // `sx/(dim−1)` sat up to ½ texel off this convention toward the frame
    // edges (the documented ≤2-byte end-to-end residual). `iw`/`ih`
    // ((dim−1) space) stay in use for the bounds cull, feather and mask
    // mapping, which are all defined on that grid.
    let uv = vec2(
        (sx + 0.5) / f32(max(params.img_w, 1u)),
        (sy + 0.5) / f32(max(params.img_h, 1u)),
    );
    let c = textureSampleLevel(src_tex, src_samp, uv, 0.0);
    let mask_w = sample_mask_nearest(sx, sy);
    let fw = select(1.0, feather_weight(sx, sy), params.use_feather != 0u);
    // Source alpha is coverage. Clamp the sampled source alpha to 0 at
    // or below ALPHA_MIN_COVERAGE (see the const above), then fold it into
    // the tile weight so the CPU side's `weight × alpha` semantics arrive
    // pre-folded; the tile RGB stays the STRAIGHT source color (the CPU
    // stores straight plates and multiplies the weight once). Opaque sources
    // sample alpha 1.0 exactly, so the fold is exact and the tiles are
    // byte-identical to the previous kernel.
    let src_cov = select(0.0, c.w, c.w > ALPHA_MIN_COVERAGE);
    let a = clamp(mask_w * fw, 0.0, 1.0) * src_cov;
    let v_corr = max(vignetting_correction(sx, sy), 1e-6);
    let rgb = keep_clipped_white(c.xyz, (c.xyz * params.gain_rgba.xyz) / v_corr);
    // Zero-coverage tiles are fully zero (RGB included): a == 0 means "no
    // sample" — the consuming loop skips the pixel, and the tile must not
    // carry garbage RGB under the zero weight (mirrors the CPU warp loops,
    // which store nothing for alpha-0 pixels).
    let out = select(vec4(rgb, a), vec4(0.0), a == 0.0);
    out_rgba[gid.y * params.tile_w + gid.x] = out;
}
