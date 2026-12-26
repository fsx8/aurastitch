// Fused per-tile pixel-stage kernel (ADR-0029 v2 fast-follow): tonemap →
// encode → ordered-Bayer dither → packed RGBA8, one dispatch per work tile's
// crop window, plus the alpha byte from the coverage mask.
//
// Mirrors the u8 crop-out loop at
// `aurastitch-core/src/final_render_quality/output.rs` (the `tonemapped_rgba` /
// `dither_tile_f32` path): each output pixel reads the blended work-tile
// RGBA at the cropped position, applies the same optional tonemap chain as
// `tonemap.wgsl` (copied verbatim below, `mode` renamed `tm_mode`), encodes
// through the threshold tables (encode_tables_common.wgsl, concatenated in
// front of this file), quantizes with the full-output-coordinate Bayer phase
// exactly like `dither_bayer.wgsl`, and writes the packed RGBA8 word the CPU
// otherwise assembles per pixel.
//
// Byte contracts:
// * encode + dither: BYTE-EXACT vs the CPU by construction (monotone
//   threshold tables built from the CPU encoder; see
//   render_kernels/encode_srgb.rs and the exhaustive sweep gate in core).
// * tonemap: the same arithmetic as the separable `tonemap.wgsl` kernel
//   (measured ~3e-7 vs the f32 CPU chain, ≤1e-3 vs the f64 mirror — the
//   documented stage bound), so the fused end-to-end bytes sit inside the
//   existing ±1 combined u8 bound.
//
// The fill stage stays a separate kernel (it runs pre-crop on the whole work
// tile); Floyd–Steinberg stays CPU (serial error diffusion). When the tile's
// encode configuration is not table-supported (view transform, output
// primaries) or the dither is FloydSteinberg, the wiring falls back to the
// separable stages + the CPU crop-out loop, byte-identically.

struct FusedParams {
    // Tonemap parameters (already sanitized on the CPU, like the CPU call
    // site; see tonemap.wgsl's note).
    exposure: f32,
    contrast: f32,
    saturation: f32,
    gamma: f32,
    white_point: f32,
    tm_operator: u32,
    tm_mode: u32,
    // 0 = skip the tonemap stage entirely (encode/quantize only).
    tm_enabled: u32,
    // 0 = Off (round-to-nearest byte encode), 1 = OrderedBayer8.
    dither_mode: u32,
    // Work-tile geometry (pixels): the blended RGBA + coverage stride.
    work_w: u32,
    // Crop window inside the work tile.
    crop_x0: u32,
    crop_y0: u32,
    // Output tile dimensions (pixels).
    out_w: u32,
    out_h: u32,
    // Tile origin in FULL-OUTPUT pixel coordinates (Bayer phase key).
    full_x0: u32,
    full_y0: u32,
    pixel_count: u32,
    dispatch_stride: u32,
    _pad0: u32,
    _pad1: u32,
};

@group(0) @binding(0) var<storage, read> in_rgba: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read> coverage: array<u32>;
// Packed RGBA8: r | (g << 8) | (b << 16) | (a << 24).
@group(0) @binding(2) var<storage, read_write> out_packed: array<u32>;
@group(0) @binding(3) var<uniform> params: FusedParams;

// ---- tonemap (verbatim from tonemap.wgsl; `params.mode` -> `params.tm_mode`)

const OP_CLASSIC: u32 = 0u;
const OP_EXTENDED_REINHARD: u32 = 1u;
const OP_FILMIC_HABLE: u32 = 2u;
const MODE_EXPOSURE_ONLY: u32 = 1u;

fn hable_curve(v: f32) -> f32 {
    let a = 0.15;
    let b = 0.50;
    let c = 0.10;
    let d = 0.20;
    let e = 0.02;
    let f = 0.30;
    return ((v * (a * v + c * b) + d * e) / (v * (a * v + b) + d * f)) - e / f;
}

fn tonemap_operator_curve(v: f32) -> f32 {
    let x = max(v, 0.0);
    if params.tm_operator == OP_CLASSIC {
        return x / (1.0 + x);
    }
    if params.tm_operator == OP_EXTENDED_REINHARD {
        return x * (1.0 + x / (params.white_point * params.white_point)) / (1.0 + x);
    }
    if params.tm_operator == OP_FILMIC_HABLE {
        return hable_curve(x) / hable_curve(11.2);
    }
    return x;
}

fn apply_contrast(v: f32, c: f32) -> f32 {
    if abs(c - 1.0) < 1e-6 {
        return v;
    }
    let vc = clamp(v, 0.0, 1.0);
    if vc < 0.5 {
        return 0.5 * pow(2.0 * vc, c);
    }
    return 1.0 - 0.5 * pow(2.0 * (1.0 - vc), c);
}

fn apply_gamma(v: f32) -> f32 {
    if abs(params.gamma - 2.2) <= 1e-6 {
        return v;
    }
    let inv = 1.0 / (params.gamma / 2.2);
    return pow(clamp(v, 0.0, 1.0), inv);
}

fn tonemap_rgb(rgb: vec3<f32>) -> vec3<f32> {
    // 1. Exposure (EV stops → 2^e). CPU: `2.0f32.powf(exposure_ev)`.
    let exposure_scale = exp2(params.exposure);
    var c = rgb * vec3(exposure_scale, exposure_scale, exposure_scale);
    if params.tm_mode == MODE_EXPOSURE_ONLY {
        return c;
    }
    // 2. Compression operator per channel.
    c = vec3(
        tonemap_operator_curve(c.r),
        tonemap_operator_curve(c.g),
        tonemap_operator_curve(c.b),
    );
    // 3. Contrast S-curve around 0.5.
    c = vec3(
        apply_contrast(c.r, params.contrast),
        apply_contrast(c.g, params.contrast),
        apply_contrast(c.b, params.contrast),
    );
    // 4. Saturation around Rec.709 luma.
    let luma = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    let sat = params.saturation;
    c = vec3(
        luma + sat * (c.r - luma),
        luma + sat * (c.g - luma),
        luma + sat * (c.b - luma),
    );
    // 5. Gamma (2.2 = identity in this implementation).
    return vec3(apply_gamma(c.r), apply_gamma(c.g), apply_gamma(c.b));
}

// ---- fused entry ------------------------------------------------------------

@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    // 2D swizzle (same shape as the tonemap kernel): p walks the linear
    // output-tile pixel index without gaps.
    let p = gid.y * params.dispatch_stride + gid.x;
    if p >= params.pixel_count {
        return;
    }
    let col = p % params.out_w;
    let row = p / params.out_w;
    let sp = (params.crop_y0 + row) * params.work_w + (params.crop_x0 + col);

    var rgb = in_rgba[sp].xyz;
    if params.tm_enabled != 0u {
        rgb = tonemap_rgb(rgb);
    }

    let fx = params.full_x0 + col;
    let fy = params.full_y0 + row;
    let r = encode_channel_byte(rgb.r, params.dither_mode, fx, fy);
    let g = encode_channel_byte(rgb.g, params.dither_mode, fx, fy);
    let b = encode_channel_byte(rgb.b, params.dither_mode, fx, fy);
    // Transparent where no source contributes (the CPU loop's coverage
    // alpha; the fill stage promotes covered holes before this point).
    let a = select(0u, 255u, coverage[sp] != 0u);
    out_packed[p] = r | (g << 8u) | (b << 16u) | (a << 24u);
}
