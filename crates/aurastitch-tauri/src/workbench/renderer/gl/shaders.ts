/**
 * GLSL sources for the live panorama renderer.
 *
 * The fragment ray generator is the GLSL port of
 * `world_dir_for_base_output_f64_with_settings_and_offsets`
 * (`crates/aurastitch-core/src/render/warp.rs:155-333`) — all 13 projections,
 * compression, view offsets — followed by the view-local transform and the
 * global rotation (both applied as their transpose, engine convention), then
 * the per-image inverse map of `project_world_dir_to_pixel` +
 * `lens::project_bearing_to_pixel` (`warp.rs:748-806`, `lens/model.rs`) with
 * the engine's exact culls (behind camera z ≤ 1e-9 before the lens dispatch
 * for every model, image-bounds, finite discs via bounds, the ADR-0022
 * equidistant image-circle cull θ > fov/2 when `u_lens_model == 1`, and the
 * radtan valid-domain fold guard — `radtanSampleInDomain` below, the
 * mirror of `lens::model` + the GPU kernel) —
 * including the ADR-0011 camera-y negation at that boundary (solver world is
 * y-up; image pixels are y-down). Coverage parity is frame-fixture gated.
 *
 * f32-vs-f64: rotations/projections carry ~1e-6 relative error (sub-0.01 px
 * at 2048 px); distortion terms are evaluated in the same direction and order
 * as Rust.
 */

export const FULLSCREEN_VERTEX = `#version 300 es
precision highp float;
out vec2 v_uv;
void main() {
  // Fullscreen triangle strip quad in clip space; uv in [0,1], y flipped so
  // uv (0,0) is the top-left of the canvas (image space).
  vec2 pos = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
  v_uv = vec2(pos.x, 1.0 - pos.y);
  gl_Position = vec4(pos * 2.0 - 1.0, 0.0, 1.0);
}
`;

/**
 * Per-image sample pass. One source texture bound at a time (multi-pass
 * design); uniforms carry projection/view/lens state and the
 * per-image camera.
 */
export const SAMPLE_FRAGMENT = `#version 300 es
precision highp float;
precision highp int;

in vec2 v_uv;
out vec4 out_color_weight; // premultiplied rgb*w, a=w (blended) or rgb, a=1 (warped)

uniform int u_projection;        // ProjectionId ordinal
uniform vec2 u_base_size;        // base output pixels (W-1/H-1 in math)
uniform vec2 u_view_offset;      // editor.view_offset_u/v
uniform float u_rect_hfov_rad;   // rectilinear hfov, radians
uniform vec4 u_compression;      // equirect/cylindrical/mercator/vedutismo (0..1)
uniform vec2 u_view_center;      // base uv at the middle of the stage (fit + pan)
uniform vec2 u_view_scale;       // size of the base canvas in stage uv (fit * zoom)
uniform float u_view_repeats;    // 1 = wrapping projections repeat beside the canvas
uniform mat3 u_view_rot;         // view-local rotation (yaw/pitch/roll), applied transposed
uniform mat3 u_global_rot;       // global rotation, applied transposed
uniform mat3 u_cam_rot;          // world-from-camera rotation (row-major), applied transposed
uniform vec3 u_cam_translation;  // viewpoint translation
uniform float u_viewpoint;       // 1 = viewpoint correction on (ray/plane, warp.rs:756-786)
uniform int u_plane_axis;        // 0=x 1=y 2=z
uniform vec2 u_img_size;         // source image pixels
uniform vec3 u_lens;             // fx, fy, cx
uniform vec3 u_lens2;            // cy, k1, k2
uniform vec3 u_lens3;            // k3, p1, p2
uniform int u_has_lens;          // 1 = lens model, 0 = pinhole (focal in u_lens.x, principal center)
uniform int u_lens_model;        // 0 = pinhole+radtan (legacy), 1 = equidistant fisheye (ADR-0022)
uniform float u_fov_theta_max;   // fisheye: max angle from the optical axis (radians = fov/2,
                                 // FisheyeCircleParams::theta_max_rad); unused
                                 // by model 0
uniform float u_gain_r;          // per-image solved gain (linear light)
uniform float u_gain_g;
uniform float u_gain_b;
uniform vec3 u_white;             // what clipped white becomes (photometric/clip.rs)
uniform float u_mode;            // 0 = warped (opaque), 1 = blended (weighted)
uniform float u_exposure_scale;  // view exposure (warped applies it here; the
                                 // blended path applies it in the display pass)
uniform sampler2D u_texture;
uniform float u_lod_bias;

// ---- double-single (emulated f64) helpers --------------------------------
// Dekker/Knuth error-free transforms; fma provides the exact two-product. Used
// by the ray-gen chains whose f32 cancellation the GL-parity fixtures caught
// (vedutismo's -s*d + sqrt(disc) near the disc edge; stereographic's hemisphere
// crossing; strong-radtan's radial polynomial).
vec2 dsTwoSum(float a, float b) {
  float s = a + b;
  float bb = s - a;
  return vec2(s, (a - (s - bb)) + (b - bb));
}
vec2 dsQuick(float a, float b) { // requires |a| >= |b|
  float s = a + b;
  return vec2(s, b - (s - a));
}
vec2 dsAdd(vec2 a, vec2 b) {
  vec2 s = dsTwoSum(a.x, b.x);
  s.y += a.y + b.y;
  return dsQuick(s.x, s.y);
}
vec2 dsMul(vec2 a, vec2 b) {
  // Dekker split (2^13+1) — GLSL ES 3.00 has no fma, so the two-product
  // error term comes from the 12/12-bit mantissa split instead.
  const float SPLIT = 8193.0;
  float p = a.x * b.x;
  float ca = SPLIT * a.x;
  float ha = ca - (ca - a.x);
  float la = a.x - ha;
  float cb = SPLIT * b.x;
  float hb = cb - (cb - b.x);
  float lb = b.x - hb;
  float e = ((ha * hb - p) + ha * lb + la * hb) + la * lb;
  e += a.x * b.y + a.y * b.x;
  return dsQuick(p, e);
}
// a / b; requires b.x > 0 (all DS divisions here divide by positive sums).
vec2 dsDiv(vec2 a, vec2 b) {
  float q1 = a.x / b.x;
  vec2 qb = dsMul(b, vec2(q1, 0.0));
  vec2 r = dsAdd(a, vec2(-qb.x, -qb.y));
  float q2 = (r.x + r.y) / b.x;
  return dsQuick(q1, q2);
}
// sqrt of a non-negative float, result as a DS pair (Newton correction).
vec2 dsSqrt(float a) {
  float s = sqrt(a);
  vec2 p = dsMul(vec2(s, 0.0), vec2(s, 0.0));
  vec2 r = dsAdd(vec2(a, 0.0), vec2(-p.x, -p.y));
  float e = (r.x + r.y) / (2.0 * s);
  return dsQuick(s, e);
}

// 1 for the projections whose left and right canvas edges meet.
float projectionWraps() {
  if (u_projection == 0 || u_projection == 1 || u_projection == 2 ||
      u_projection == 3 || u_projection == 4 || u_projection == 5 ||
      u_projection == 9 || u_projection == 10) return 1.0;
  return 0.0;
}

vec3 worldDirForBaseOutput(vec2 px) {
  float w = max(u_base_size.x, 2.0) - 1.0;
  float h = max(u_base_size.y, 2.0) - 1.0;
  float u0 = clamp(px.x / w, 0.0, 1.0);
  float v0 = clamp(px.y / h, 0.0, 1.0);

  // apply_view_offsets_forward_uv
  float wraps = projectionWraps();
  float uOff = u_view_offset.x;
  float vOff = u_view_offset.y;
  // Wrap semantics must match Rust wrap01_inclusive (warp.rs) exactly:
  // values in [0,1] pass through UNCHANGED (so the last canvas column keeps
  // u = 1.0 — a plain fract() maps it to 0.0 and renders the OPPOSITE edge
  // direction there; the vedutismo 1px-column diffs — 178/359 diff
  // pixels at u0 == 1.0), anything outside [0,1] takes its fractional part
  // (floor-based, so an exact integer ≥ 2 wraps to 0.0 like Rust's
  // fract01). Non-finite offsets zero out like the Rust guard.
  if (!(uOff == uOff) || uOff > 1.0e30 || uOff < -1.0e30) uOff = 0.0;
  if (!(vOff == vOff) || vOff > 1.0e30 || vOff < -1.0e30) vOff = 0.0;
  float wrappedU = u0 + uOff;
  float uFrac = wrappedU - floor(wrappedU);
  float u = wraps > 0.5
    ? ((wrappedU >= 0.0 && wrappedU <= 1.0) ? wrappedU : uFrac)
    : clamp(wrappedU, 0.0, 1.0);
  float v = clamp(v0 + vOff, 0.0, 1.0);

  float xEff = u * w;
  float yEff = v * h;
  float t = (0.5 - v) * 2.0;
  float tau = 6.283185307179586;
  float halfPi = 1.5707963267948966;
  float aspect = max(u_base_size.y, 1.0) / max(u_base_size.x, 1.0);

  if (u_projection == 0) { // spherical
    float lon = (u - 0.5) * tau;
    float p = 1.0 + 3.0 * clamp(u_compression.x, 0.0, 1.0);
    float tn = (t < 0.0 ? -1.0 : 1.0) * pow(abs(t), p);
    float lat = tn * halfPi;
    float slon = sin(lon), clon = cos(lon);
    float slat = sin(lat), clat = cos(lat);
    return vec3(clat * slon, slat, clat * clon);
  } else if (u_projection == 1) { // cylindrical
    float lon = (u - 0.5) * tau;
    float p = 1.0 + 3.0 * clamp(u_compression.y, 0.0, 1.0);
    float tn = (t < 0.0 ? -1.0 : 1.0) * pow(abs(t), p);
    float yMax = (max(u_base_size.y, 1.0) / max(u_base_size.x, 1.0)) * 3.141592653589793;
    return vec3(sin(lon), tn * yMax, cos(lon));
  } else if (u_projection == 2) { // mercator
    float lon = (u - 0.5) * tau;
    float p = 1.0 + 3.0 * clamp(u_compression.z, 0.0, 1.0);
    float tn = (t < 0.0 ? -1.0 : 1.0) * pow(abs(t), p);
    float yMax = (max(u_base_size.y, 1.0) / max(u_base_size.x, 1.0)) * 3.141592653589793;
    float lat = 2.0 * atan(exp(tn * yMax)) - halfPi;
    float slon = sin(lon), clon = cos(lon);
    float slat = sin(lat), clat = cos(lat);
    return vec3(clat * slon, slat, clat * clon);
  } else if (u_projection == 3 || u_projection == 4 || u_projection == 5) {
    // transverse: inner spherical/cylindrical/mercator at (xEff, yEff), no offsets,
    // then R_x90^T * d.
    mat3 r = mat3(1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0); // column-major of ROW [[1,0,0],[0,0,-1],[0,1,0]]
    vec2 px = vec2(xEff, yEff);
    float wI = w, hI = h;
    float uI = clamp(px.x / wI, 0.0, 1.0);
    float vI = clamp(px.y / hI, 0.0, 1.0);
    float tI = (0.5 - vI) * 2.0;
    float lon = (uI - 0.5) * tau;
    vec3 d;
    if (u_projection == 3) {
      float p = 1.0 + 3.0 * clamp(u_compression.x, 0.0, 1.0);
      float tn = (tI < 0.0 ? -1.0 : 1.0) * pow(abs(tI), p);
      float lat = tn * halfPi;
      float slat = sin(lat), clat = cos(lat);
      d = vec3(clat * sin(lon), slat, clat * cos(lon));
    } else if (u_projection == 4) {
      float p = 1.0 + 3.0 * clamp(u_compression.y, 0.0, 1.0);
      float tn = (tI < 0.0 ? -1.0 : 1.0) * pow(abs(tI), p);
      float yMax = aspect * 3.141592653589793;
      d = vec3(sin(lon), tn * yMax, cos(lon));
    } else {
      float p = 1.0 + 3.0 * clamp(u_compression.z, 0.0, 1.0);
      float tn = (tI < 0.0 ? -1.0 : 1.0) * pow(abs(tI), p);
      float yMax = aspect * 3.141592653589793;
      float lat = 2.0 * atan(exp(tn * yMax)) - halfPi;
      float slat = sin(lat), clat = cos(lat);
      d = vec3(clat * sin(lon), slat, clat * cos(lon));
    }
    return transpose(r) * d;
  } else if (u_projection == 6) { // rectilinear
    float tanHalfH = tan(u_rect_hfov_rad * 0.5);
    float tanHalfV = tanHalfH * aspect;
    float nx = (u - 0.5) * 2.0;
    float ny = (0.5 - v) * 2.0;
    return vec3(nx * tanHalfH, ny * tanHalfV, 1.0);
  } else if (u_projection == 7 || u_projection == 8) { // fisheyes
    float cx = (max(u_base_size.x, 1.0) - 1.0) * 0.5;
    float cy = (max(u_base_size.y, 1.0) - 1.0) * 0.5;
    float dx = xEff - cx;
    float dy = yEff - cy;
    float rPx = u_projection == 7
      ? max((min(u_base_size.x, u_base_size.y) - 1.0) * 0.5, 1e-9)
      : max(length(vec2((u_base_size.x - 1.0), (u_base_size.y - 1.0))) * 0.5, 1e-9);
    float x = dx / rPx;
    float y = -dy / rPx;
    float r = length(vec2(x, y));
    if (r <= 1e-12) return vec3(0.0, 0.0, 1.0);
    float theta = r * halfPi;
    float st = sin(theta), ct = cos(theta);
    return vec3(st * (x / r), st * (y / r), ct);
  } else if (u_projection == 11 || u_projection == 12) { // stereographic / down
    // DS: the (1 - s2)/(1 + s2) z-component crosses 0 at the hemisphere
    // boundary (downstream z <= 1e-9 cull) — same flip mechanics as the
    // vedutismo edge.
    float nx = (u - 0.5) * 2.0;
    float ny = (0.5 - v) * 2.0;
    float x = nx;
    float y = ny * aspect;
    vec2 s2 = dsAdd(dsMul(vec2(x, 0.0), vec2(x, 0.0)), dsMul(vec2(y, 0.0), vec2(y, 0.0)));
    vec2 denom = dsAdd(vec2(1.0, 0.0), s2);
    vec3 d = vec3(
      dsDiv(vec2(2.0 * x, 0.0), denom).x,
      dsDiv(vec2(2.0 * y, 0.0), denom).x,
      dsDiv(dsAdd(vec2(1.0, 0.0), vec2(-s2.x, -s2.y)), denom).x
    );
    if (u_projection == 12) {
      mat3 r = mat3(1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0); // ROW [[1,0,0],[0,0,-1],[0,1,0]]
      return r * d;
    }
    return d;
  } else { // 9/10 vedutismo (+ transverse)
    // Double-single chain: near the disc edge z -> 0 and the f32 evaluation
    // of (-s*d + sqrt(disc)) cancels catastrophically (the f32 disc carries
    // ~1e-7 absolute error where the DS pair is exact to ~1e-15, tilting
    // bearings enough that the lens mapping shifts multiple source pixels
    // at the frame edge — the measured 1px coverage/edge diffs). The
    // END-TO-END z error stays bounded by f32 input quantization of
    // px/w (~1e-4 at the edge) — the DS chain removes the cancellation
    // term, not the input quantization floor, which is why strongk1 cases
    // still carry measured per-case parity ceilings.
    float nx = (u - 0.5) * 2.0;
    float ny = (0.5 - v) * 2.0;
    float x = nx;
    float y = ny * aspect;
    float d = 4.0 * clamp(u_compression.w, 0.0, 1.0);
    vec2 s = dsAdd(dsMul(vec2(x, 0.0), vec2(x, 0.0)), dsMul(vec2(y, 0.0), vec2(y, 0.0)));
    vec2 dd = vec2(d, 0.0);
    vec2 disc = dsMul(s, dsAdd(vec2(1.0, 0.0), vec2(-dsMul(dd, dd).x, -dsMul(dd, dd).y)));
    disc = dsAdd(vec2(1.0, 0.0), disc);
    vec2 sqrtDisc = (disc.x > 0.0) ? dsSqrt(disc.x) : vec2(0.0, 0.0);
    vec2 z = dsDiv(dsAdd(dsMul(s, vec2(-d, 0.0)), sqrtDisc), dsAdd(s, vec2(1.0, 0.0)));
    float denom = max(1e-12, dsAdd(dd, z).x);
    vec3 vecr = vec3(x * denom, y * denom, z.x);
    if (u_projection == 10) {
      mat3 r = mat3(1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0); // ROW [[1,0,0],[0,0,-1],[0,1,0]]
      return transpose(r) * vecr;
    }
    return vecr;
  }
}

// distort_radtan (lens/model.rs:228-236), same op order as Rust. The radial
// polynomial runs in double-single: under strong distortion it approaches the
// fold (radial -> 0) where f32 evaluation noise maps to multi-texel source
// shifts (strongk1 edge diffs).
vec2 distortRadtan(vec2 xy) {
  vec2 r2 = dsAdd(dsMul(vec2(xy.x, 0.0), vec2(xy.x, 0.0)), dsMul(vec2(xy.y, 0.0), vec2(xy.y, 0.0)));
  vec2 r4 = dsMul(r2, r2);
  vec2 r6 = dsMul(r4, r2);
  vec2 radial = dsAdd(
    dsAdd(vec2(1.0, 0.0), dsMul(vec2(u_lens2.y, 0.0), r2)),
    dsAdd(dsMul(vec2(u_lens2.z, 0.0), r4), dsMul(vec2(u_lens3.x, 0.0), r6))
  );
  float r2f = r2.x;
  float xTan = 2.0 * u_lens3.y * xy.x * xy.y + u_lens3.z * (r2f + 2.0 * xy.x * xy.x);
  float yTan = u_lens3.y * (r2f + 2.0 * xy.y * xy.y) + 2.0 * u_lens3.z * xy.x * xy.y;
  return vec2(dsMul(vec2(xy.x, 0.0), radial).x + xTan, dsMul(vec2(xy.y, 0.0), radial).x + yTan);
}

// Radtan valid-domain guard — the mirror of the CPU contract in
// lens::model and the GPU kernel's radtan_sample_in_domain (warp_sample.wgsl):
//
// With t = r² the UNDISTORTED planar radius squared and D(t) = 1 + k1·t +
// k2·t² + k3·t³, the pure radial map r·D(r²) stays locally invertible and
// orientation-preserving exactly while BOTH Jacobian factors are positive:
// D > 0 (no flip through the origin) and d(r·D)/dr = 1 + 3k1·t + 5k2·t² +
// 7k3·t³ > 0 (strict monotonicity — past its root, e.g. r ≈ 1.054 ≈ 46.6°
// off-axis for k1 = −0.3, far off-axis bearings fold back INTO the frame and
// beyond the D-root they mirror to the opposite side). The full
// radial+tangential 2×2 Jacobian (symmetric, D' = k1 + 2k2·t + 3k3·t²):
//   J11 = D + 2x²D' + 2p1·y + 6p2·x
//   J12 = 2xy·D' + 2p1·x + 2p2·y
//   J22 = D + 2y²D' + 6p1·y + 2p2·x
// must stay positive definite (det > eps, J11 > 0, J22 > 0 — a symmetric
// P-matrix makes the map globally injective on the convex disk, so a purely
// tangential fold cannot hide behind a radius bound). frameLimitR2 adds the
// practical frame bound: the distorted landing must stay inside the
// principal-point-centered corner disk (cx/fx)² + (cy/fy)² times
// (1 + 0.02)² — the pixel rectangle inscribes that disk, so legitimate
// calibrated FOV is never rejected. Rejected samples write zero coverage,
// exactly where the engine returns None (project_bearing_to_pixel_radtan).
// The fisheye branch passes a +∞ limit: its coverage contract is the image
// circle θ ≤ fov/2 on the angle-domain radius, checked before this guard.
bool radtanSampleInDomain(vec2 xy, vec2 distorted, float frameLimitR2) {
  float r2 = xy.x * xy.x + xy.y * xy.y;
  float r4 = r2 * r2;
  float d = 1.0 + u_lens2.y * r2 + u_lens2.z * r4 + u_lens3.x * r4 * r2;
  float dmono = 1.0 + 3.0 * u_lens2.y * r2 + 5.0 * u_lens2.z * r4 + 7.0 * u_lens3.x * r4 * r2;
  if (!(d > 1e-12 && dmono > 1e-12)) return false;
  float dprime = u_lens2.y + 2.0 * u_lens2.z * r2 + 3.0 * u_lens3.x * r4;
  float j11 = d + 2.0 * xy.x * xy.x * dprime + 2.0 * u_lens3.y * xy.y + 6.0 * u_lens3.z * xy.x;
  float j12 = 2.0 * xy.x * xy.y * dprime + 2.0 * u_lens3.y * xy.x + 2.0 * u_lens3.z * xy.y;
  float j22 = d + 2.0 * xy.y * xy.y * dprime + 6.0 * u_lens3.y * xy.y + 2.0 * u_lens3.z * xy.x;
  float det = j11 * j22 - j12 * j12;
  if (!(det > 1e-12 && j11 > 0.0 && j22 > 0.0)) return false;
  return distorted.x * distorted.x + distorted.y * distorted.y <= frameLimitR2;
}

// Standard piecewise sRGB encode (the display pass's encode; shared so the
// warped path — which writes straight to the canvas without a display pass —
// produces the same display-referred output as the engine preview).
vec3 linearToSrgb(vec3 c) {
  vec3 lo = c * 12.92;
  vec3 hi = 1.055 * pow(max(c, vec3(1e-5)), vec3(1.0 / 2.4)) - 0.055;
  return mix(lo, hi, step(vec3(0.0031308), c));
}

// Mirrors apply_gain in photometric/clip.rs: a sample near the clip level
// moves from its gain toward the panorama's white. The textures are always
// 8-bit, so they clip whatever the source format is.
const float FADE_SLOPE = 2.0;
vec3 applyGain(vec3 source, vec3 gain) {
  vec3 scaled = source * gain;
  float level = min(min(source.r, source.g), source.b);
  if (level <= (FADE_SLOPE - 1.0) / FADE_SLOPE || min(min(u_white.r, u_white.g), u_white.b) <= 0.0) {
    return scaled;
  }
  vec3 lifted = source * u_white;
  vec3 ratios = scaled / lifted;
  float ratio = min(min(ratios.r, ratios.g), ratios.b);
  if (ratio >= 1.0) return scaled;
  float start = (FADE_SLOPE - 1.0) / (FADE_SLOPE - ratio);
  if (start >= 1.0) return scaled;  // rounding, for a ratio just below one
  return scaled + max(lifted - scaled, vec3(0.0)) * smoothstep(start, 1.0, level);
}

void main() {
  // Stage uv -> base uv (ViewModel.stageToBaseUv).
  vec2 base = (v_uv - 0.5) / max(u_view_scale, vec2(1e-6)) + u_view_center;
  // Nothing lies above, below or, without a repeat, beside the canvas.
  bool onCanvas = base.y >= 0.0 && base.y <= 1.0;
  if (base.x < 0.0 || base.x > 1.0) {
    if (projectionWraps() * u_view_repeats > 0.5) base.x -= floor(base.x);
    else onCanvas = false;
  }
  // v_uv is (canvasPx + 0.5) / size (texel centers); the engine ray grid is
  // the INTEGER pixel coordinate (world_dir_for_base_output_* divides by
  // size - 1 over px = 0..W-1), so convert back before evaluating the ray —
  // a constant half-pixel warp offset otherwise (found by the GL-parity
  // fixtures as ~1-row coverage flips at footprint edges).
  vec2 basePx = base * u_base_size - 0.5;

  vec3 ray = worldDirForBaseOutput(basePx);
  // View-local rotation then global rotation, both transposed (engine
  // convention); the composite acts in the same direction as the CPU path:
  // world = G^T * V^T * ray = (V * G)^T * ray.
  vec3 world = u_global_rot * (u_view_rot * ray);
  // Camera bearing: R^T * world (column-major matrices: v * M == M^T * v).
  vec3 bearing = u_cam_rot * world;

  float weight = 0.0;
  vec3 color = vec3(0.0);
  bool ok = onCanvas;
  vec3 v = bearing;
  if (!ok) {
    // Outside the canvas: no coverage.
  } else if (u_viewpoint > 0.5) {
    // Viewpoint correction: intersect with the flat plane (plane axis), then
    // subtract translation (warp.rs:756-786).
    float axisVal = u_plane_axis == 0 ? world.x : (u_plane_axis == 1 ? world.y : world.z);
    if (abs(axisVal) < 1e-6) ok = false;
    else {
      float lambda = 1.0 / axisVal;
      if (lambda <= 0.0) ok = false;
      else {
        vec3 pWorld = world * lambda;
        vec3 d = pWorld - u_cam_translation;
        v = u_cam_rot * d;
        if (v.z <= 1e-9) ok = false;
      }
    }
  } else if (v.z <= 1e-9) {
    ok = false;
  }

  // Camera frame here is y-up (solver world, ADR-0011); the lens model and
  // the pinhole formula work in image pixels (y down), so camera y is
  // negated at this boundary — matching the engine's project_world_dir_to_pixel
  // and the TS mirror (lens.ts) and the GPU kernel (warp_sample.wgsl).
  // Skipping the flip renders the panorama vertically mirrored (the
  // 2026-10-10 gl-parity 41/41 red: the ADR-0011 flip landed in lens.ts +
  // the wgsl but missed this shader).
  vec3 cv = vec3(v.x, -v.y, v.z);

  vec2 spx = vec2(0.0);
  if (ok) {
    if (u_has_lens == 1) {
      if (!(u_lens.x > 0.0 && u_lens.y > 0.0)) ok = false;
      else if (u_lens_model == 1) {
        // Equidistant-fisheye input lens (project_bearing_to_pixel_fisheye,
        // lens/model.rs, ADR-0022): normalize the bearing, θ = acos(dz), cull
        // θ > fov/2 (the image-circle coverage boundary — same +1e-9
        // tolerance as Rust), normalized radius (θ·dx/s, θ·dy/s), the SAME
        // radtan polynomial composed on the ANGLE-domain radius (the shared
        // distortRadtan above, identical coefficients), then scale/offset.
        // The mapping itself is defined past z = 0 (a >180° lens sees there);
        // the wrapper's z ≤ 1e-9 cull above already ran for every model,
        // exactly like warp.rs culls before the lens dispatch.
        float bn = length(cv);
        vec3 d = cv / bn;
        float theta = acos(clamp(d.z, -1.0, 1.0));
        if (!(bn > 0.0) || theta > u_fov_theta_max + 1e-9) {
          ok = false;
        } else {
          float s = length(d.xy);
          vec2 xy = (s <= 1e-12) ? vec2(0.0) : vec2(theta * d.x / s, theta * d.y / s);
          vec2 distorted = distortRadtan(xy);
          // Fold guard, no practical frame disk (+∞): the image circle
          // θ ≤ fov/2 above is this model's coverage contract.
          if (!radtanSampleInDomain(xy, distorted, 1.0e30)) {
            ok = false;
          } else {
            spx = vec2(u_lens.z + u_lens.x * distorted.x, u_lens2.x + u_lens.y * distorted.y);
          }
        }
      } else {
        vec2 xy = cv.xy / cv.z;
        vec2 distorted = distortRadtan(xy);
        // Fold guard with the practical frame disk (corner radius ×
        // (1+0.02)², exact mirror of the GPU kernel and lens::model).
        float frameLimitR2 = ((u_lens.z / u_lens.x) * (u_lens.z / u_lens.x)
          + (u_lens2.x / u_lens.y) * (u_lens2.x / u_lens.y)) * 1.02 * 1.02;
        if (!radtanSampleInDomain(xy, distorted, frameLimitR2)) {
          ok = false;
        } else {
          spx = vec2(u_lens.z + u_lens.x * distorted.x, u_lens2.x + u_lens.y * distorted.y);
        }
      }
    } else {
      float f = u_lens.x;
      if (!(f > 0.0)) ok = false;
      else {
        vec2 c = (u_img_size - 1.0) * 0.5;
        spx = vec2(c.x + f * (cv.x / cv.z), c.y + f * (cv.y / cv.z));
      }
    }
  }
  if (ok && (spx.x < 0.0 || spx.y < 0.0 || spx.x > u_img_size.x - 1.0 || spx.y > u_img_size.y - 1.0)) {
    ok = false;
  }

  if (ok) {
    // Engine sampling convention (warp.rs sample_bilinear_rgba8): px is a
    // texel INDEX at integer values (x0 = floor(x)), i.e. the bilinear phase
    // spans texel centers from px=0 to px=W-1. GPU bilinear reads texel
    // centers at (i+0.5)/W, so the engine's px maps to (px + 0.5) / size —
    // a half-texel phase shift that is invisible on smooth gradients but
    // full-amplitude at sharp edges (found by the GL-parity fixtures).
    color = texture(u_texture, (spx + 0.5) / u_img_size, u_lod_bias).rgb;
    color = applyGain(color, vec3(u_gain_r, u_gain_g, u_gain_b));
    if (u_mode > 0.5) {
      // Preview blend weight: distance-to-edge feather (warp.rs:836-848).
      float dxr = min(spx.x, u_img_size.x - 1.0 - spx.x);
      float dyr = min(spx.y, u_img_size.y - 1.0 - spx.y);
      float d = min(max(dxr, 0.0), max(dyr, 0.0));
      float edge = max(1.0, min(32.0, (min(u_img_size.x, u_img_size.y) - 1.0) * 0.5));
      weight = clamp(d / edge, 0.0, 1.0);
      out_color_weight = vec4(color * weight, weight);
    } else {
      // Warped writes straight to the canvas (no display pass): apply the
      // view exposure here (the blended path applies it in its display pass)
      // and encode to sRGB so the output matches the engine preview's
      // display-referred encoding.
      out_color_weight = vec4(linearToSrgb(clamp(color * u_exposure_scale, 0.0, 1.0)), 1.0);
    }
  } else {
    out_color_weight = vec4(0.0);
    if (u_mode <= 0.5) discard;
  }
}
`;

/** Normalize/display pass: divide the accumulated buffer by Σw, apply the
 * view exposure (linear light, pre-encode), sRGB-encode to the canvas. In
 * seams mode with a fresh SeamMap label map (§5.2 read), output-space label
 * boundaries draw as seam lines; without a map the
 * footprint-boundary fallback lines come from the SVG overlay layer. */
export const DISPLAY_FRAGMENT = `#version 300 es
precision highp float;

in vec2 v_uv;
out vec4 out_color;

uniform sampler2D u_accum;
uniform float u_exposure_scale;
uniform highp usampler2D u_seam_map; // R32UI output-space labels
uniform vec2 u_seam_size;            // label map texel size
uniform vec4 u_seam_window;          // stage uv -> label map uv: xy scale, zw offset
uniform float u_has_seam;            // 1 = seams mode with a fresh label map

vec3 linearToSrgb(vec3 c) {
  vec3 lo = c * 12.92;
  vec3 hi = 1.055 * pow(max(c, vec3(1e-5)), vec3(1.0 / 2.4)) - 0.055;
  return mix(lo, hi, step(vec3(0.0031308), c));
}

void main() {
  // The accumulation target was rendered in framebuffer coordinates (y-up:
  // row 0 = bottom), while v_uv is top-left origin — read it flipped, or the
  // displayed blend is vertically mirrored (found by the GL-parity
  // fixtures; the warped path writes the canvas directly and is unaffected).
  vec4 acc = texture(u_accum, vec2(v_uv.x, 1.0 - v_uv.y));
  if (acc.a <= 1e-6) {
    out_color = vec4(0.0);
    return;
  }
  vec3 linear = acc.rgb / acc.a;
  linear *= u_exposure_scale;

  if (u_has_seam > 0.5) {
    vec2 seamUv = v_uv * u_seam_window.xy + u_seam_window.zw;
    bool onMap = all(greaterThanEqual(seamUv, vec2(0.0))) && all(lessThan(seamUv, vec2(1.0)));
    ivec2 px = ivec2(clamp(seamUv, vec2(0.0), vec2(1.0) - vec2(1e-6)) * u_seam_size);
    uint label = texelFetch(u_seam_map, px, 0).r;
    ivec2 size = ivec2(u_seam_size);
    bool boundary = false;
    for (int i = 0; i < 4; i++) {
      ivec2 n = px + (i == 0 ? ivec2(-1, 0) : i == 1 ? ivec2(1, 0) : i == 2 ? ivec2(0, -1) : ivec2(0, 1));
      if (n.x < 0 || n.y < 0 || n.x >= size.x || n.y >= size.y) continue;
      if (texelFetch(u_seam_map, n, 0).r != label) {
        boundary = true;
        break;
      }
    }
    if (boundary && onMap) {
      linear = mix(linear, vec3(0.92, 0.16, 0.10), 0.9);
    }
  }

  out_color = vec4(linearToSrgb(clamp(linear, 0.0, 1.0)), 1.0);
}
`;
