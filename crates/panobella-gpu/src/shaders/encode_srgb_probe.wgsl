// Encode probe kernel: applies the shared threshold-table encode
// (encode_tables_common.wgsl, concatenated in front of this file by the Rust
// runner) to a flat array of x inputs. This is the validation harness for the
// byte-exactness contract — the probe runs the SAME table lookup the fused
// tonemap+dither+encode kernel runs, one channel per input, so the
// exhaustive sweep over the f32 [0,1] domain gates the production encode
// path directly.
//
// Per input i the probe writes word0 = off-arm byte | bayer-arm byte << 8,
// where the bayer arm uses the phase selected by the uniform
// (`bayer_phase` in 0..64; the host sweeps all 64 phases over the boundary
// windows).

struct ProbeParams {
    pixel_count: u32,
    dispatch_stride: u32,
    bayer_phase: u32,
    _pad0: u32,
};

@group(0) @binding(0) var<storage, read> probe_x: array<f32>;
@group(0) @binding(1) var<storage, read_write> probe_words: array<u32>;
@group(0) @binding(2) var<uniform> probe_params: ProbeParams;

@compute @workgroup_size(64, 1, 1)
fn probe_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.y * probe_params.dispatch_stride + gid.x;
    if (i >= probe_params.pixel_count) {
        return;
    }
    let x = probe_x[i];
    let b_off = encode_channel_byte(x, 0u, 0u, 0u);
    let b_bayer = encode_channel_byte(x, 1u, probe_params.bayer_phase & 7u, probe_params.bayer_phase >> 3u);
    probe_words[i] = b_off | (b_bayer << 8u);
}
