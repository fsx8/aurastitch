@group(0) @binding(0) var image_a: texture_2d<f32>;
@group(0) @binding(1) var image_b: texture_2d<f32>;
@group(0) @binding(2) var mask: texture_2d<f32>;
@group(0) @binding(3) var output: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(16, 16)
fn blend_images(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = textureDimensions(output);
    if gid.x >= dims.x || gid.y >= dims.y {
        return;
    }

    let uv = vec2<i32>(gid.xy);
    let a = textureLoad(image_a, uv, 0);
    let b = textureLoad(image_b, uv, 0);
    let m = textureLoad(mask, uv, 0).r;
    let result = mix(a, b, m);
    textureStore(output, uv, result);
}

