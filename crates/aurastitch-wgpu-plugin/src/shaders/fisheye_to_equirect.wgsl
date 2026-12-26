const PI: f32 = 3.14159265359;

struct Params {
    // Approximate diagonal FOV of the fisheye source (degrees).
    fov_diag_deg: f32,
    // Padding for std140-like rules.
    _pad0: vec3<f32>,
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@group(0) @binding(2) var dst_tex: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(3) var<uniform> params: Params;

fn dir_from_equirect(uv: vec2<f32>) -> vec3<f32> {
    let theta = (uv.x - 0.5) * 2.0 * PI;
    let phi = (uv.y - 0.5) * PI;
    return normalize(vec3(
        cos(phi) * sin(theta),
        sin(phi),
        cos(phi) * cos(theta)
    ));
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = textureDimensions(dst_tex);
    if gid.x >= dims.x || gid.y >= dims.y {
        return;
    }
    let uv = (vec2<f32>(gid.xy) + vec2(0.5)) / vec2<f32>(dims);
    let dir = dir_from_equirect(uv);

    // Equidistant fisheye mapping.
    let src_dims = textureDimensions(src_tex);
    let src_w = f32(src_dims.x);
    let src_h = f32(src_dims.y);
    let cx = (src_w - 1.0) * 0.5;
    let cy = (src_h - 1.0) * 0.5;
    let r_max = min(src_w, src_h) * 0.5;

    let fov_diag_rad = radians(clamp(params.fov_diag_deg, 1.0, 179.0));
    let f = r_max / (fov_diag_rad * 0.5);

    let theta = acos(clamp(dir.z, -1.0, 1.0));
    let phi = atan2(dir.y, dir.x);
    let r = f * theta;
    let sx = (cx + r * cos(phi)) / src_w;
    let sy = (cy + r * sin(phi)) / src_h;

    let c = textureSampleLevel(src_tex, src_samp, vec2(sx, sy), 0.0);
    textureStore(dst_tex, vec2<i32>(gid.xy), c);
}
