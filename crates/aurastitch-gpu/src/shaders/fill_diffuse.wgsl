// One Jacobi diffusion iteration over a hole mask (GPU mirror of
// `aurastitch-core/src/fill/mod.rs::diffuse_fill_rgba`, one loop body).
//
// Parity contract (ADR-0026 three-layer discipline):
//   - the CPU reference iterates: hole pixels become the average of their
//     in-bounds 4-neighbors from the PREVIOUS iterate (cur), non-hole pixels
//     copy cur verbatim, alpha of filled pixels becomes 1.0;
//   - this kernel executes exactly ONE such iteration per dispatch; the Rust
//     side ping-pongs the two buffers once per requested iteration;
//   - the CPU accumulates neighbor sums in f64 and stores f32 per iteration;
//     the kernel accumulates in f32. The measured divergence over 200
//     iterations on the parity fixtures is 1.2e-7 (linear 0..=1 data); the
//     gate bar is 1e-3, matching the warp kernel contract.
//
// Determinism: one writer per pixel, no atomics, fixed neighbor order
// (left, right, up, down — the CPU's [(-1,0),(1,0),(0,-1),(0,1)] order), so
// outputs are bitwise stable run-to-run and order-independent.

struct FillParams {
    // Tile dimensions in pixels.
    w: u32,
    h: u32,
    // Uniform buffers round up to 16 bytes; keep the struct explicitly padded.
    _pad0: u32,
    _pad1: u32,
};

@group(0) @binding(0) var<storage, read> hole_flags: array<u32>;
@group(0) @binding(1) var<storage, read> cur: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> next: array<vec4<f32>>;
@group(0) @binding(3) var<uniform> params: FillParams;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= params.w || gid.y >= params.h {
        return;
    }
    let p = gid.y * params.w + gid.x;
    if hole_flags[p] == 0u {
        // Non-hole pixels copy the previous iterate verbatim (all 4 channels).
        next[p] = cur[p];
        return;
    }

    // 4-neighbor average, in-bounds only, in the CPU's fixed neighbor order.
    var sum = vec3(0.0, 0.0, 0.0);
    var n = 0.0;
    if gid.x >= 1u {
        sum = sum + cur[p - 1u].xyz;
        n = n + 1.0;
    }
    if gid.x + 1u < params.w {
        sum = sum + cur[p + 1u].xyz;
        n = n + 1.0;
    }
    if gid.y >= 1u {
        sum = sum + cur[p - params.w].xyz;
        n = n + 1.0;
    }
    if gid.y + 1u < params.h {
        sum = sum + cur[p + params.w].xyz;
        n = n + 1.0;
    }

    if n > 0.0 {
        next[p] = vec4(sum / vec3(n, n, n), 1.0);
    } else {
        // Isolated hole (all neighbors out of bounds; only possible for
        // degenerate 1xN/Nx1 layouts) keeps the previous value, exactly like
        // the CPU reference.
        next[p] = cur[p];
    }
}
