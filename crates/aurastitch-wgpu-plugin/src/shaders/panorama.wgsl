const PI: f32 = 3.14159265359;

struct CameraUniforms {
    rotation: mat3x3<f32>,
    // Kept for ABI stability; not required by this shader.
    focal_length: f32,
    // Vertical FOV in radians.
    fov: f32,
}

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var<uniform> camera: CameraUniforms;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 6>(
        vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0),
        vec2(-1.0, 1.0), vec2(1.0, -1.0), vec2(1.0, 1.0)
    );
    var uvs = array<vec2<f32>, 6>(
        vec2(0.0, 1.0), vec2(1.0, 1.0), vec2(0.0, 0.0),
        vec2(0.0, 0.0), vec2(1.0, 1.0), vec2(1.0, 0.0)
    );

    var out: VertexOutput;
    out.position = vec4(positions[idx], 0.0, 1.0);
    out.uv = uvs[idx];
    return out;
}

fn dir_to_equirect_uv(dir: vec3<f32>) -> vec2<f32> {
    // dir is assumed normalized.
    let u = atan2(dir.x, dir.z) / (2.0 * PI) + 0.5;
    let v = asin(clamp(dir.y, -1.0, 1.0)) / PI + 0.5;
    return vec2(u, v);
}

@fragment
fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    // Perspective ray through the viewport pixel.
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let t = tan(camera.fov * 0.5);
    let dir_cam = normalize(vec3(ndc.x * t, ndc.y * t, 1.0));
    let dir_world = camera.rotation * dir_cam;

    let pano_uv = dir_to_equirect_uv(dir_world);
    return textureSample(source_texture, source_sampler, pano_uv);
}
