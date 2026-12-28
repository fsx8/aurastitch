use crate::localwarp::{mesh::MeshWarp, LocalWarpSet};

#[derive(Debug, Clone)]
pub struct MeshFitParams {
    pub iterations: u32,
    pub step: f32,
    pub lambda_smooth: f32,
    pub lambda_mag: f32,
    pub max_disp_px: f32,
    pub conf_min: f32,
}

impl Default for MeshFitParams {
    fn default() -> Self {
        Self {
            iterations: 60,
            step: 0.08,
            lambda_smooth: 0.35,
            lambda_mag: 0.02,
            max_disp_px: 64.0,
            conf_min: 0.25,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FlowPair {
    pub i: usize,
    pub j: usize,
    pub flow: crate::flow::FlowField,
}

fn scale_from_flow_to_out(flow_w: u32, flow_h: u32, out_w: u32, out_h: u32) -> (f32, f32) {
    let sx = if flow_w > 1 && out_w > 1 {
        (out_w as f32 - 1.0) / (flow_w as f32 - 1.0)
    } else {
        1.0
    };
    let sy = if flow_h > 1 && out_h > 1 {
        (out_h as f32 - 1.0) / (flow_h as f32 - 1.0)
    } else {
        1.0
    };
    (sx, sy)
}

fn bilinear_vertex_weights(
    nx: u32,
    ny: u32,
    out_w: u32,
    out_h: u32,
    x: f32,
    y: f32,
) -> [(u32, u32, f32); 4] {
    let u = if out_w <= 1 {
        0.0
    } else {
        (x / (out_w as f32 - 1.0)).clamp(0.0, 1.0)
    };
    let v = if out_h <= 1 {
        0.0
    } else {
        (y / (out_h as f32 - 1.0)).clamp(0.0, 1.0)
    };
    // Degenerate axes (nx or ny == 1) are constant: gx/gy stay 0 and x1/y1
    // collapse onto x0/y0. The old `.max(2)` scaling indexed a nonexistent
    // second column/row (for the last row: past the vertex buffer — a panic).
    let gx = if nx <= 1 {
        0.0
    } else {
        (u * (nx as f32 - 1.0)).clamp(0.0, nx as f32 - 1.0)
    };
    let gy = if ny <= 1 {
        0.0
    } else {
        (v * (ny as f32 - 1.0)).clamp(0.0, ny as f32 - 1.0)
    };

    let x0 = gx.floor() as u32;
    let y0 = gy.floor() as u32;
    let x1 = (x0 + 1).min(nx.saturating_sub(1));
    let y1 = (y0 + 1).min(ny.saturating_sub(1));
    let tx = (gx - x0 as f32).clamp(0.0, 1.0);
    let ty = (gy - y0 as f32).clamp(0.0, 1.0);

    [
        (x0, y0, (1.0 - tx) * (1.0 - ty)),
        (x1, y0, tx * (1.0 - ty)),
        (x0, y1, (1.0 - tx) * ty),
        (x1, y1, tx * ty),
    ]
}

fn laplacian_smooth(mesh: &mut MeshWarp, amount: f32) {
    let amount = amount.clamp(0.0, 1.0);
    if amount <= 0.0 || mesh.nx == 0 || mesh.ny == 0 {
        return;
    }
    let nx = mesh.nx as i32;
    let ny = mesh.ny as i32;
    let mut next = mesh.disp.clone();
    for y in 0..ny {
        for x in 0..nx {
            let mut sum = [0.0f32; 2];
            let mut n = 0.0f32;
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let xx = x + dx;
                let yy = y + dy;
                if xx < 0 || yy < 0 || xx >= nx || yy >= ny {
                    continue;
                }
                let v = (yy as usize) * (nx as usize) + (xx as usize);
                sum[0] += mesh.disp[v * 2];
                sum[1] += mesh.disp[v * 2 + 1];
                n += 1.0;
            }
            if n <= 0.0 {
                continue;
            }
            let v0 = (y as usize) * (nx as usize) + (x as usize);
            let base = v0 * 2;
            let avg0 = sum[0] / n;
            let avg1 = sum[1] / n;
            next[base] = mesh.disp[base] * (1.0 - amount) + avg0 * amount;
            next[base + 1] = mesh.disp[base + 1] * (1.0 - amount) + avg1 * amount;
        }
    }
    mesh.disp = next;
}

/// Fit per-image mesh warps from pairwise pano-space flow fields.
///
/// This uses a deterministic, CPU-only iterative relaxation (gradient descent + Laplacian smoothing).
/// It is designed to be stable and regression-friendly rather than the globally optimal solver.
pub fn fit_mesh_warps_from_flows_with_report(
    n_images: usize,
    out_w: u32,
    out_h: u32,
    mesh_nx: u32,
    mesh_ny: u32,
    pairs: &[FlowPair],
    params: &MeshFitParams,
) -> (LocalWarpSet, Vec<f64>) {
    let mesh_nx = mesh_nx.max(1);
    let mesh_ny = mesh_ny.max(1);
    let mut meshes: Vec<MeshWarp> = (0..n_images as u32)
        .map(|id| MeshWarp::zero(id, out_w, out_h, mesh_nx, mesh_ny))
        .collect();

    // Reference image anchored at 0 to avoid global drift. Choose 0 for determinism.
    let ref_id: u32 = 0;

    let step = params.step.max(0.0);
    let lambda_smooth = params.lambda_smooth.max(0.0);
    let lambda_mag = params.lambda_mag.max(0.0);

    for _ in 0..params.iterations {
        for FlowPair { i, j, flow } in pairs {
            if (*i as u32) == ref_id && (*j as u32) == ref_id {
                continue;
            }
            let (sx, sy) = scale_from_flow_to_out(flow.w, flow.h, out_w, out_h);
            for y in 0..flow.h {
                for x in 0..flow.w {
                    let p = flow.idx(x, y);
                    let c = flow.conf[p];
                    if !c.is_finite() || c < params.conf_min {
                        continue;
                    }
                    let fx = flow.dx[p] * sx;
                    let fy = flow.dy[p] * sy;

                    let px = (x as f32) * sx;
                    let py = (y as f32) * sy;
                    let wv_i = bilinear_vertex_weights(mesh_nx, mesh_ny, out_w, out_h, px, py);
                    let wv_j = wv_i;

                    let disp_i = meshes[*i].disp_at(px as f64, py as f64);
                    let disp_j = meshes[*j].disp_at(px as f64, py as f64);
                    let ex = (disp_i.0 as f32) - (disp_j.0 as f32) - fx;
                    let ey = (disp_i.1 as f32) - (disp_j.1 as f32) - fy;

                    // SGD-style updates: push i/j toward satisfying disp_i - disp_j = flow.
                    let w = (c * c).clamp(0.0, 1.0);
                    let alpha = step * w;
                    if alpha <= 0.0 {
                        continue;
                    }

                    if (*i as u32) != ref_id {
                        for (vx, vy, ww) in wv_i {
                            let dx = (-alpha * ww) * ex;
                            let dy = (-alpha * ww) * ey;
                            meshes[*i].add_to_vertex(vx, vy, dx, dy);
                        }
                    }
                    if (*j as u32) != ref_id {
                        for (vx, vy, ww) in wv_j {
                            let dx = (alpha * ww) * ex;
                            let dy = (alpha * ww) * ey;
                            meshes[*j].add_to_vertex(vx, vy, dx, dy);
                        }
                    }
                }
            }
        }

        // Smoothness + magnitude damping (skip reference image).
        for (id, mesh) in meshes.iter_mut().enumerate() {
            if (id as u32) == ref_id {
                mesh.disp.fill(0.0);
                continue;
            }
            if lambda_smooth > 0.0 {
                laplacian_smooth(mesh, (step * lambda_smooth).clamp(0.0, 1.0));
            }
            if lambda_mag > 0.0 {
                let damp = (1.0 - step * lambda_mag).clamp(0.0, 1.0);
                for v in mesh.disp.iter_mut() {
                    *v *= damp;
                }
            }
            mesh.clamp_magnitude(params.max_disp_px);
        }
    }

    let retained = meshes
        .iter_mut()
        .map(|mesh| mesh.bound_deformation(super::MAX_DISPLACEMENT_GRADIENT))
        .collect();
    (LocalWarpSet::new(meshes), retained)
}

pub fn fit_mesh_warps_from_flows(
    n_images: usize,
    out_w: u32,
    out_h: u32,
    mesh_nx: u32,
    mesh_ny: u32,
    pairs: &[FlowPair],
    params: &MeshFitParams,
) -> LocalWarpSet {
    fit_mesh_warps_from_flows_with_report(n_images, out_w, out_h, mesh_nx, mesh_ny, pairs, params).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_recovers_constant_translation() {
        // 2 images, known flow i->j = (5, 0). Expect disp_i - disp_j ~= flow with ref image 0.
        let w = 8;
        let h = 4;
        let dx = vec![5.0f32; (w * h) as usize];
        let dy = vec![0.0f32; (w * h) as usize];
        let conf = vec![1.0f32; (w * h) as usize];
        // Only provide flow for pair (0,1).
        let flow = crate::flow::FlowField { w, h, dx, dy, conf };
        let pairs = vec![FlowPair { i: 0, j: 1, flow }];
        let params = MeshFitParams {
            iterations: 80,
            ..Default::default()
        };
        let out = fit_mesh_warps_from_flows(2, 80, 40, 2, 2, &pairs, &params);
        let m0 = out.get(0).unwrap();
        let m1 = out.get(1).unwrap();
        let (a0x, a0y) = m0.disp_at(40.0, 20.0);
        let (a1x, a1y) = m1.disp_at(40.0, 20.0);
        assert!((a0x - 0.0).abs() < 1e-3);
        assert!((a0y - 0.0).abs() < 1e-3);
        // With reference anchored at 0, image 1 should move opposite the flow.
        assert!((a1x - (-50.0)).abs() < 10.0, "disp1x={a1x}");
        assert!(a1y.abs() < 1e-3);
    }
}
