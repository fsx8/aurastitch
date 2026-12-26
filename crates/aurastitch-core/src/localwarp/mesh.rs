use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshWarp {
    pub image_id: u32,
    pub out_w: u32,
    pub out_h: u32,
    pub nx: u32,
    pub ny: u32,
    /// Interleaved (dx, dy) per vertex, length = nx*ny*2.
    pub disp: Vec<f32>,
}

impl MeshWarp {
    pub fn zero(image_id: u32, out_w: u32, out_h: u32, nx: u32, ny: u32) -> Self {
        let nv = (nx.max(1) as usize) * (ny.max(1) as usize);
        Self {
            image_id,
            out_w,
            out_h,
            nx: nx.max(1),
            ny: ny.max(1),
            disp: vec![0.0; nv * 2],
        }
    }

    fn clamp_out(&self, x: f64, y: f64) -> (f64, f64) {
        let w = self.out_w.max(1) as f64;
        let h = self.out_h.max(1) as f64;
        (
            x.clamp(0.0, (w - 1.0).max(0.0)),
            y.clamp(0.0, (h - 1.0).max(0.0)),
        )
    }

    fn vertex_index(&self, ix: u32, iy: u32) -> usize {
        (iy as usize) * (self.nx as usize) + (ix as usize)
    }

    fn vertex_disp(&self, ix: u32, iy: u32) -> (f32, f32) {
        let v = self.vertex_index(ix, iy);
        let base = v * 2;
        (self.disp[base], self.disp[base + 1])
    }

    fn grid_uv(&self, x: f64, y: f64) -> (f64, f64) {
        let (x, y) = self.clamp_out(x, y);
        let u = if self.out_w <= 1 {
            0.0
        } else {
            x / ((self.out_w - 1) as f64)
        };
        let v = if self.out_h <= 1 {
            0.0
        } else {
            y / ((self.out_h - 1) as f64)
        };
        // A degenerate axis (nx or ny == 1) is CONSTANT: gx/gy stay 0 so the
        // interpolation below reads only column/row 0. The old `.max(2)`
        // scaling let gx reach 1.0 and indexed a nonexistent second column
        // (for the last row: past the displacement buffer — a panic).
        let gx = if self.nx <= 1 {
            0.0
        } else {
            let n = self.nx as f64;
            (u * (n - 1.0)).clamp(0.0, n - 1.0)
        };
        let gy = if self.ny <= 1 {
            0.0
        } else {
            let n = self.ny as f64;
            (v * (n - 1.0)).clamp(0.0, n - 1.0)
        };
        (gx, gy)
    }

    pub fn disp_at(&self, x: f64, y: f64) -> (f64, f64) {
        if self.nx == 0 || self.ny == 0 {
            return (0.0, 0.0);
        }
        if self.nx == 1 && self.ny == 1 {
            let (dx, dy) = self.vertex_disp(0, 0);
            return (dx as f64, dy as f64);
        }
        let (gx, gy) = self.grid_uv(x, y);
        let x0 = gx.floor() as u32;
        let y0 = gy.floor() as u32;
        let x1 = (x0 + 1).min(self.nx.saturating_sub(1));
        let y1 = (y0 + 1).min(self.ny.saturating_sub(1));
        let tx = (gx - (x0 as f64)).clamp(0.0, 1.0);
        let ty = (gy - (y0 as f64)).clamp(0.0, 1.0);

        let (dx00, dy00) = self.vertex_disp(x0, y0);
        let (dx10, dy10) = self.vertex_disp(x1, y0);
        let (dx01, dy01) = self.vertex_disp(x0, y1);
        let (dx11, dy11) = self.vertex_disp(x1, y1);

        let lerp = |a: f64, b: f64, t: f64| a * (1.0 - t) + b * t;
        let dx0 = lerp(dx00 as f64, dx10 as f64, tx);
        let dx1 = lerp(dx01 as f64, dx11 as f64, tx);
        let dy0 = lerp(dy00 as f64, dy10 as f64, tx);
        let dy1 = lerp(dy01 as f64, dy11 as f64, tx);
        (lerp(dx0, dx1, ty), lerp(dy0, dy1, ty))
    }

    pub fn add_to_vertex(&mut self, ix: u32, iy: u32, dx: f32, dy: f32) {
        let v = self.vertex_index(ix, iy);
        let base = v * 2;
        self.disp[base] += dx;
        self.disp[base + 1] += dy;
    }

    /// Maximum Frobenius norm of the displacement gradient at cell corners.
    /// Bilinear gradients interpolate between these corners, so this bounds the
    /// gradient throughout each cell. A value below one guarantees that the
    /// identity-plus-displacement map has positive Jacobian and bounded strain.
    pub fn max_displacement_gradient(&self) -> Option<f64> {
        let expected = (self.nx as usize)
            .checked_mul(self.ny as usize)?
            .checked_mul(2)?;
        if self.nx == 0
            || self.ny == 0
            || self.disp.len() != expected
            || self.disp.iter().any(|v| !v.is_finite())
        {
            return None;
        }
        let x_cells = if self.out_w > 1 {
            self.nx.saturating_sub(1)
        } else {
            0
        };
        let y_cells = if self.out_h > 1 {
            self.ny.saturating_sub(1)
        } else {
            0
        };
        let sx = x_cells as f64 / self.out_w.saturating_sub(1).max(1) as f64;
        let sy = y_cells as f64 / self.out_h.saturating_sub(1).max(1) as f64;
        let mut max_norm = 0.0_f64;
        for y in 0..y_cells.max(1) {
            for x in 0..x_cells.max(1) {
                let x1 = if x_cells > 0 { x + 1 } else { x };
                let y1 = if y_cells > 0 { y + 1 } else { y };
                let v = |xx, yy| {
                    let (a, b) = self.vertex_disp(xx, yy);
                    (a as f64, b as f64)
                };
                let (a, b, c, d) = (v(x, y), v(x1, y), v(x, y1), v(x1, y1));
                for (left, right) in [(a, b), (c, d)] {
                    for (top, bottom) in [(a, c), (b, d)] {
                        let norm = (((right.0 - left.0) * sx).powi(2)
                            + ((right.1 - left.1) * sx).powi(2)
                            + ((bottom.0 - top.0) * sy).powi(2)
                            + ((bottom.1 - top.1) * sy).powi(2))
                        .sqrt();
                        max_norm = max_norm.max(norm);
                    }
                }
            }
        }
        Some(max_norm)
    }

    /// Attenuate deformation around its mean translation to cap local strain.
    /// Returns the retained deformation fraction (zero for invalid data).
    pub fn bound_deformation(&mut self, max_gradient: f64) -> f64 {
        let Some(gradient) = self.max_displacement_gradient() else {
            self.disp.fill(0.0);
            return 0.0;
        };
        if !max_gradient.is_finite() || max_gradient <= 0.0 || max_gradient >= 1.0 {
            self.disp.fill(0.0);
            return 0.0;
        }
        if gradient <= max_gradient {
            return 1.0;
        }
        // Leave a small margin for rounding the scaled vertices back to f32.
        let scale = max_gradient * 0.999 / gradient;
        let n = (self.disp.len() / 2) as f64;
        let mean_x = self
            .disp
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| v[0] as f64)
            .sum::<f64>()
            / n;
        let mean_y = self
            .disp
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| v[1] as f64)
            .sum::<f64>()
            / n;
        for v in self.disp.as_chunks_mut::<2>().0 {
            v[0] = (mean_x + (v[0] as f64 - mean_x) * scale) as f32;
            v[1] = (mean_y + (v[1] as f64 - mean_y) * scale) as f32;
        }
        // Extreme f32 cancellation can defeat the margin; fail closed.
        if self
            .max_displacement_gradient()
            .is_none_or(|g| g > max_gradient)
        {
            self.disp.fill(0.0);
            return 0.0;
        }
        scale
    }

    pub fn clamp_magnitude(&mut self, max_mag_px: f32) {
        if !max_mag_px.is_finite() || max_mag_px <= 0.0 {
            return;
        }
        let max_sq = max_mag_px * max_mag_px;
        for v in self.disp.as_chunks_mut::<2>().0 {
            let dx = v[0];
            let dy = v[1];
            let m2 = dx * dx + dy * dy;
            if m2 > max_sq {
                let m = m2.sqrt().max(1e-12);
                let s = max_mag_px / m;
                v[0] = dx * s;
                v[1] = dy * s;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_mesh_is_damped_to_positive_bounded_jacobian() {
        let mut m = MeshWarp::zero(0, 11, 11, 2, 2);
        // Right vertices cross the left vertices; add a uniform translation.
        m.disp = vec![4.0, 3.0, -16.0, 3.0, 4.0, 3.0, -16.0, 3.0];
        assert!(m.max_displacement_gradient().unwrap() > 1.0);
        let retained = m.bound_deformation(crate::localwarp::MAX_DISPLACEMENT_GRADIENT);
        assert!(retained > 0.0 && retained < 1.0);
        assert!(m.max_displacement_gradient().unwrap() <= 0.5);
        assert!((m.disp_at(5.0, 5.0).0 + 6.0).abs() < 1e-5);
        // Jacobian xx is 1 - 0.5; yy is 1.0.
        assert!(1.0 + (m.disp[2] - m.disp[0]) as f64 / 10.0 >= 0.5);
    }

    #[test]
    fn gradient_checks_degenerate_axes_and_nonfinite_data() {
        let mut m = MeshWarp::zero(0, 10, 11, 1, 2);
        m.disp = vec![0.0, 0.0, 0.0, -20.0];
        assert_eq!(m.max_displacement_gradient(), Some(2.0));
        assert!(m.bound_deformation(0.5) < 1.0);
        assert!(m.max_displacement_gradient().unwrap() <= 0.5);
        m.disp[0] = f32::NAN;
        assert_eq!(m.max_displacement_gradient(), None);
        assert_eq!(m.bound_deformation(0.5), 0.0);
        assert!(m.disp.iter().all(|v| *v == 0.0));
        let mut constant = MeshWarp::zero(0, 1, 1, 2, 2);
        constant.disp = vec![5.0, 7.0, 100.0, 1.0, -100.0, 2.0, 0.0, 3.0];
        assert_eq!(constant.max_displacement_gradient(), Some(0.0));
    }

    #[test]
    fn translation_is_not_attenuated() {
        let mut m = MeshWarp::zero(0, 11, 11, 2, 2);
        m.disp = vec![40.0, -20.0, 40.0, -20.0, 40.0, -20.0, 40.0, -20.0];
        assert_eq!(m.bound_deformation(0.5), 1.0);
        assert_eq!(m.disp_at(5.0, 5.0), (40.0, -20.0));
    }

    #[test]
    fn meshwarp_bilinear_interpolates() {
        let mut m = MeshWarp::zero(0, 100, 50, 2, 2);
        // Top-left = (0,0), top-right=(10,0), bottom-left=(0,20), bottom-right=(10,20).
        m.disp = vec![0.0, 0.0, 10.0, 0.0, 0.0, 20.0, 10.0, 20.0];
        let (dx, dy) = m.disp_at((m.out_w as f64 - 1.0) * 0.5, (m.out_h as f64 - 1.0) * 0.5);
        // Center should be average.
        assert!((dx - 5.0).abs() < 1e-6, "{dx}");
        assert!((dy - 10.0).abs() < 1e-6, "{dy}");
    }

    #[test]
    fn clamp_magnitude_limits_vertices() {
        let mut m = MeshWarp::zero(0, 10, 10, 1, 1);
        m.disp[0] = 100.0;
        m.disp[1] = 0.0;
        m.clamp_magnitude(3.0);
        assert!((m.disp[0] - 3.0).abs() < 1e-6);
    }
}
