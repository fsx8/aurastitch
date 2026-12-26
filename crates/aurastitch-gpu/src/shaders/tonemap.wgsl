// Per-pixel tonemap (GPU mirror of
// `aurastitch-core/src/hdr.rs::apply_tonemap_to_pixel_with_mode`, hdr.rs:1087,
// with `apply_exposure_scale_to_pixel` hdr.rs:1047, `hable_curve` hdr.rs:1060
// and `tonemap_operator_curve` hdr.rs:1076).
//
// Pipeline order is mirrored exactly: exposure scale (exp2) → operator
// compression curve → contrast S-curve → saturation around luma → gamma.
// The `|c − 1| < 1e-6` skip branches and the [0,1] clamps before every pow are
// mirrored so pow never sees a negative base (WGSL pow is exp2(y·log2(x))).
//
// Parity contract (ADR-0026 discipline): ≤1e-3 linear vs an f64 CPU mirror.
// Both sides are f32 pipelines; the residual is pow/exp2 implementation noise
// (libm vs GPU SFU) and is measured in the gates; the 1e-3 bar matches the
// warp kernel.
//
// Determinism: pure per-pixel function, one writer per output element, no
// atomics — bitwise stable run-to-run on a given adapter. The buffer index is
// a 2D dispatch swizzle (p = gid.y * dispatch_stride + gid.x) purely so a
// single dispatch never exceeds the per-dimension workgroup limit; the index
// mapping is fixed at dispatch time, so it does not affect determinism.
//
// NOTE for the wiring: the CPU call site applies `ToneMapParams::sanitized()`
// per call; the Rust-side params here must be built from ALREADY-sanitized
// values (sanitize once at ingestion/call site, hdr.rs:638).

// ToneMapOperator discriminants (hdr.rs:566): 0 Classic, 1 ExtendedReinhard,
// 2 FilmicHable.
const OP_CLASSIC: u32 = 0u;
const OP_EXTENDED_REINHARD: u32 = 1u;
const OP_FILMIC_HABLE: u32 = 2u;
// ToneMapApplicationMode (hdr.rs:714): 0 Full, 1 ExposureOnly.
const MODE_EXPOSURE_ONLY: u32 = 1u;

struct TonemapParams {
    exposure: f32,
    contrast: f32,
    saturation: f32,
    gamma: f32,
    white_point: f32,
    // `operator` is a reserved WGSL word; the field mirrors
    // TonemapParamsGpu::operator in the same byte slot.
    tm_operator: u32,
    mode: u32,
    // Pixel count of the tile (buffers are linear RGBA, row-major).
    pixel_count: u32,
    // Dispatch swizzle stride in PIXELS between global_invocation_id.y rows
    // (= dispatched workgroup columns * workgroup size); filled by the Rust
    // side, callers of the raw uniform layout never set it.
    dispatch_stride: u32,
    // Explicit padding to a 16-byte multiple, matching the FillParams
    // convention (uniform buffers round up anyway).
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0) var<storage, read> in_rgba: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> out_rgba: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> params: TonemapParams;

fn hable_curve(v: f32) -> f32 {
    // Published constants (shoulder A=0.15, linear B=0.50, angle C=0.10,
    // toe D=0.20, toe numerator E=0.02, toe denominator F=0.30, white 11.2),
    // identical to hdr.rs:1060.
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

@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    // 2D swizzle: global_invocation_id.x spans cols*64 contiguous lanes per
    // row of workgroups, so p walks the linear pixel index without gaps.
    let p = gid.y * params.dispatch_stride + gid.x;
    if p >= params.pixel_count {
        return;
    }

    var rgb = in_rgba[p].xyz;
    // 1. Exposure (EV stops → 2^e). CPU: `2.0f32.powf(exposure_ev)`.
    let exposure_scale = exp2(params.exposure);
    rgb = rgb * vec3(exposure_scale, exposure_scale, exposure_scale);
    if params.mode == MODE_EXPOSURE_ONLY {
        out_rgba[p] = vec4(rgb, in_rgba[p].w);
        return;
    }

    // 2. Compression operator per channel (unclamped above 1.0 by design;
    //    the finishing stages clamp).
    rgb = vec3(
        tonemap_operator_curve(rgb.r),
        tonemap_operator_curve(rgb.g),
        tonemap_operator_curve(rgb.b),
    );

    // 3. Contrast S-curve around 0.5.
    rgb = vec3(
        apply_contrast(rgb.r, params.contrast),
        apply_contrast(rgb.g, params.contrast),
        apply_contrast(rgb.b, params.contrast),
    );

    // 4. Saturation around Rec.709 luma (CPU op order:
    //    ch = luma + saturation * (ch - luma)).
    let luma = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
    let sat = params.saturation;
    rgb = vec3(
        luma + sat * (rgb.r - luma),
        luma + sat * (rgb.g - luma),
        luma + sat * (rgb.b - luma),
    );

    // 5. Gamma (2.2 = identity in this implementation).
    rgb = vec3(apply_gamma(rgb.r), apply_gamma(rgb.g), apply_gamma(rgb.b));

    out_rgba[p] = vec4(rgb, in_rgba[p].w);
}
