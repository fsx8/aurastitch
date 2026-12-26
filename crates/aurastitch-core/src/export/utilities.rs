use image::DynamicImage;
use serde::{Deserialize, Serialize};

/// Parameters for extracting a rectilinear view from an equirectangular panorama.
///
/// Yaw/pitch/roll conventions intentionally match `aurastitch_core::panorama::EditorState`:
/// we rotate view rays by `rotation_matrix_from_yaw_pitch_roll_deg(...).transpose()`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct RectilinearViewExtractParamsV1 {
    pub version: u32,
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    #[serde(default)]
    pub roll_deg: f64,
    pub hfov_deg: f64,
    pub out_w: u32,
    pub out_h: u32,
}

impl Default for RectilinearViewExtractParamsV1 {
    fn default() -> Self {
        Self {
            version: 1,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            hfov_deg: 90.0,
            out_w: 1024,
            out_h: 768,
        }
    }
}

impl RectilinearViewExtractParamsV1 {
    pub fn clamp_sane(&mut self) {
        if !self.yaw_deg.is_finite() {
            self.yaw_deg = 0.0;
        }
        if !self.pitch_deg.is_finite() {
            self.pitch_deg = 0.0;
        }
        if !self.roll_deg.is_finite() {
            self.roll_deg = 0.0;
        }
        if !self.hfov_deg.is_finite() {
            self.hfov_deg = 90.0;
        }
        self.hfov_deg = self.hfov_deg.clamp(1.0, 179.0);
        self.out_w = self.out_w.max(1);
        self.out_h = self.out_h.max(1);
    }

    pub fn load_json(path: &std::path::Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)?;
        let v: serde_json::Value = serde_json::from_slice(&bytes)?;
        let ver = v.get("version").and_then(|x| x.as_u64()).unwrap_or(1);
        if ver != 1 {
            anyhow::bail!("unsupported extract-view params version {ver}");
        }
        let mut p: Self = serde_json::from_value(v)?;
        p.clamp_sane();
        Ok(p)
    }

    pub fn save_json(&self, path: &std::path::Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self)?;
        std::fs::write(path, bytes)?;
        Ok(())
    }
}

fn wrap01_inclusive(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    if (0.0..=1.0).contains(&x) {
        x.clamp(0.0, 1.0)
    } else {
        let mut v = x - x.floor();
        if v < 0.0 {
            v += 1.0;
        }
        v
    }
}

fn bilinear_sample_rgba_wrap_x(img: &image::RgbaImage, x: f64, y: f64) -> [u8; 4] {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w <= 0 || h <= 0 {
        return [0, 0, 0, 255];
    }

    let xf = if x.is_finite() { x } else { 0.0 };
    let yf = if y.is_finite() { y } else { 0.0 };

    let y_clamped = yf.clamp(0.0, (h - 1) as f64);
    let x_wrapped = {
        // Keep x in [0, w) for consistent wrap behavior.
        let ww = w as f64;
        let mut v = xf % ww;
        if v < 0.0 {
            v += ww;
        }
        // If x lands on the upper edge due to numeric error, pull it in.
        v.min((w - 1) as f64)
    };

    let x0 = x_wrapped.floor() as i32;
    let y0 = y_clamped.floor() as i32;
    let x1 = (x0 + 1) % w;
    let y1 = (y0 + 1).min(h - 1);
    let tx = (x_wrapped - x0 as f64).clamp(0.0, 1.0);
    let ty = (y_clamped - y0 as f64).clamp(0.0, 1.0);

    let p00 = img.get_pixel(x0 as u32, y0 as u32).0;
    let p10 = img.get_pixel(x1 as u32, y0 as u32).0;
    let p01 = img.get_pixel(x0 as u32, y1 as u32).0;
    let p11 = img.get_pixel(x1 as u32, y1 as u32).0;

    let lerp = |a: f64, b: f64, t: f64| a * (1.0 - t) + b * t;
    let mut out = [0u8; 4];
    for c in 0..4 {
        let a = lerp(p00[c] as f64, p10[c] as f64, tx);
        let b = lerp(p01[c] as f64, p11[c] as f64, tx);
        out[c] = lerp(a, b, ty).round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn rectilinear_view_ray(
    out_w: u32,
    out_h: u32,
    x: u32,
    y: u32,
    hfov_deg: f64,
) -> nalgebra::Vector3<f64> {
    // Match `render::warp` rectilinear math.
    let w = (out_w.max(2) - 1) as f64;
    let h = (out_h.max(2) - 1) as f64;
    let u = (x as f64 / w).clamp(0.0, 1.0);
    let v = (y as f64 / h).clamp(0.0, 1.0);
    let nx = (u - 0.5) * 2.0;
    let ny = (0.5 - v) * 2.0;

    let hfov = hfov_deg
        .to_radians()
        .clamp(1e-6, std::f64::consts::PI - 1e-6);
    let tan_half_h = (hfov * 0.5).tan();
    let aspect = (out_h.max(1) as f64) / (out_w.max(1) as f64);
    let tan_half_v = tan_half_h * aspect;

    nalgebra::Vector3::new(nx * tan_half_h, ny * tan_half_v, 1.0)
}

/// Extract a rectilinear view from an equirectangular (spherical) panorama.
///
/// The input is interpreted as an equirectangular map with:
/// - X axis: longitude in [-180, +180] degrees
/// - Y axis: latitude in [+90, -90] degrees
///
/// Output is RGBA8 and deterministic.
pub fn extract_rectilinear_view_from_equirect(
    equirect: &DynamicImage,
    mut params: RectilinearViewExtractParamsV1,
) -> Result<DynamicImage, crate::Error> {
    if params.version != 1 {
        return Err(crate::Error::InvalidLensConfig {
            message: format!("unsupported extract-view params version {}", params.version),
        });
    }
    params.clamp_sane();

    let src = equirect.to_rgba8();
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return Err(crate::Error::InvalidLensConfig {
            message: "invalid equirectangular image dimensions".to_string(),
        });
    }

    let r = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        params.yaw_deg,
        params.pitch_deg,
        params.roll_deg,
    );
    let rot_view_to_world = r.transpose();

    let mut out = image::RgbaImage::new(params.out_w, params.out_h);
    let w_denom = (sw.max(2) - 1) as f64;
    let h_denom = (sh.max(2) - 1) as f64;

    for y in 0..params.out_h {
        for x in 0..params.out_w {
            let v_view = rectilinear_view_ray(params.out_w, params.out_h, x, y, params.hfov_deg);
            let wdir = (rot_view_to_world * v_view).normalize();

            let lon = wdir.x.atan2(wdir.z);
            let lat = (wdir.y / wdir.norm()).clamp(-1.0, 1.0).asin();
            let u = wrap01_inclusive(lon / std::f64::consts::TAU + 0.5);
            let v = (0.5 - (lat / std::f64::consts::PI)).clamp(0.0, 1.0);

            let sx = u * w_denom;
            let sy = v * h_denom;
            let p = bilinear_sample_rgba_wrap_x(&src, sx, sy);
            out.put_pixel(x, y, image::Rgba(p));
        }
    }

    Ok(DynamicImage::ImageRgba8(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_equirect(w: u32, h: u32) -> DynamicImage {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                // Encode pixel coords into color for exact sampling at integer coords.
                img.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        (x as u8).wrapping_mul(10),
                        (y as u8).wrapping_mul(20),
                        7,
                        255,
                    ]),
                );
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    #[test]
    fn extract_center_pixel_matches_lon0_lat0() {
        let eq = make_test_equirect(9, 5);
        let out = extract_rectilinear_view_from_equirect(
            &eq,
            RectilinearViewExtractParamsV1 {
                version: 1,
                yaw_deg: 0.0,
                pitch_deg: 0.0,
                roll_deg: 0.0,
                hfov_deg: 90.0,
                out_w: 3,
                out_h: 3,
            },
        )
        .unwrap()
        .to_rgba8();

        // Center of view looks at +Z -> lon=0, lat=0 -> u=0.5, v=0.5.
        // For 9x5 equirect: x = 4, y = 2.
        assert_eq!(out.get_pixel(1, 1).0, [40, 40, 7, 255]);
    }

    #[test]
    fn extract_yaw_changes_center_sample() {
        let eq = make_test_equirect(9, 5);

        // Yaw=+90 follows editor convention (rot^T), which looks toward -X.
        // -X corresponds to lon=-90deg -> u=0.25 -> x=2.
        let out = extract_rectilinear_view_from_equirect(
            &eq,
            RectilinearViewExtractParamsV1 {
                version: 1,
                yaw_deg: 90.0,
                pitch_deg: 0.0,
                roll_deg: 0.0,
                hfov_deg: 90.0,
                out_w: 3,
                out_h: 3,
            },
        )
        .unwrap()
        .to_rgba8();

        assert_eq!(out.get_pixel(1, 1).0, [20, 40, 7, 255]);
    }

    #[test]
    fn extract_fov_affects_left_right_rays() {
        let eq = make_test_equirect(9, 5);
        let out = extract_rectilinear_view_from_equirect(
            &eq,
            RectilinearViewExtractParamsV1 {
                version: 1,
                yaw_deg: 0.0,
                pitch_deg: 0.0,
                roll_deg: 0.0,
                hfov_deg: 90.0,
                out_w: 3,
                out_h: 3,
            },
        )
        .unwrap()
        .to_rgba8();

        // Left edge ray at hfov=90 is lon=-45deg -> u=0.375 -> x=3.
        assert_eq!(out.get_pixel(0, 1).0, [30, 40, 7, 255]);
        // Right edge ray is lon=+45deg -> u=0.625 -> x=5.
        assert_eq!(out.get_pixel(2, 1).0, [50, 40, 7, 255]);
    }

    #[test]
    fn extract_pitch_affects_top_bottom_rays() {
        let eq = make_test_equirect(9, 5);
        let out = extract_rectilinear_view_from_equirect(
            &eq,
            RectilinearViewExtractParamsV1 {
                version: 1,
                yaw_deg: 0.0,
                pitch_deg: 0.0,
                roll_deg: 0.0,
                hfov_deg: 90.0,
                out_w: 3,
                out_h: 3,
            },
        )
        .unwrap()
        .to_rgba8();

        // Top center ray at hfov=90, square output -> lat=+45deg -> v=0.25 -> y=1.
        assert_eq!(out.get_pixel(1, 0).0, [40, 20, 7, 255]);
        // Bottom center ray -> lat=-45deg -> v=0.75 -> y=3.
        assert_eq!(out.get_pixel(1, 2).0, [40, 60, 7, 255]);
    }
}
