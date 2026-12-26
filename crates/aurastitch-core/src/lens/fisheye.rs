use image::DynamicImage;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum LensModel {
    Rectilinear,
    FisheyeEquidistant,
}

/// Fisheye image format.
///
/// - Circular: image circle fits within the frame (radius based on min(w,h)).
/// - Fullframe: image circle reaches the corners (radius based on diagonal).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum FisheyeFormat {
    Circular,
    Fullframe,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct FisheyeEquidistantParams {
    /// Approximate diagonal field-of-view of the source image (degrees).
    pub fov_diag_deg: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct RectilinearParams {
    /// Desired horizontal field-of-view for the rectilinear output (degrees).
    pub fov_horiz_deg: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct LensConfig {
    pub model: LensModel,
    #[serde(default)]
    pub fisheye: Option<FisheyeEquidistantParams>,
    #[serde(default)]
    pub rectilinear: Option<RectilinearParams>,
}

fn bilinear_sample_rgba(img: &image::RgbaImage, x: f64, y: f64) -> [u8; 4] {
    let w = img.width() as i32;
    let h = img.height() as i32;

    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = x0 + 1;
    let y1 = y0 + 1;

    let tx = (x - (x0 as f64)).clamp(0.0, 1.0);
    let ty = (y - (y0 as f64)).clamp(0.0, 1.0);

    let get = |xi: i32, yi: i32| -> [u8; 4] {
        if xi < 0 || yi < 0 || xi >= w || yi >= h {
            // Outside the source is NOT content: transparent (alpha 0), not
            // opaque black. The lead — opaque black outside the
            // circle was previously blended as content by every render path
            // (source alpha was ignored); with the alpha-coverage
            // semantics a transparent defish pixel is a non-sample and the
            // renderer excludes it (other images / holes fill in instead of
            // black wedges).
            [0, 0, 0, 0]
        } else {
            img.get_pixel(xi as u32, yi as u32).0
        }
    };

    let p00 = get(x0, y0);
    let p10 = get(x1, y0);
    let p01 = get(x0, y1);
    let p11 = get(x1, y1);

    let lerp = |a: f64, b: f64, t: f64| a * (1.0 - t) + b * t;
    let mut out = [0u8; 4];
    for c in 0..4 {
        let a = lerp(p00[c] as f64, p10[c] as f64, tx);
        let b = lerp(p01[c] as f64, p11[c] as f64, tx);
        out[c] = lerp(a, b, ty).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Undistort a fisheye (equidistant) image into a rectilinear/pinhole view.
///
/// This is a heuristic tool to make fisheye/ultra-wide inputs usable when explicit lens
/// calibration is unavailable. It is deterministic and unit-testable, but not a substitute for a
/// calibrated lens model.
///
/// Historical note: introduced during Phase C.
pub fn undistort_fisheye_equidistant_to_rectilinear(
    src: &DynamicImage,
    fisheye: FisheyeEquidistantParams,
    dst: RectilinearParams,
    out_w: u32,
    out_h: u32,
) -> Result<DynamicImage, crate::Error> {
    undistort_fisheye_equidistant_to_rectilinear_with_format(
        src,
        fisheye,
        dst,
        out_w,
        out_h,
        FisheyeFormat::Circular,
    )
}

/// Undistort a fisheye (equidistant) image into a rectilinear/pinhole view.
///
/// This variant allows selecting circular vs fullframe fisheye input behavior.
pub fn undistort_fisheye_equidistant_to_rectilinear_with_format(
    src: &DynamicImage,
    fisheye: FisheyeEquidistantParams,
    dst: RectilinearParams,
    out_w: u32,
    out_h: u32,
    format: FisheyeFormat,
) -> Result<DynamicImage, crate::Error> {
    let src = src.to_rgba8();
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 || out_w == 0 || out_h == 0 {
        return Err(crate::Error::InvalidLensConfig {
            message: "invalid image dimensions".to_string(),
        });
    }

    let fov_diag_rad = fisheye.fov_diag_deg.clamp(1.0, 179.0).to_radians();
    let r_max = match format {
        FisheyeFormat::Circular => (sw.min(sh) as f64) * 0.5,
        FisheyeFormat::Fullframe => {
            let rx = (sw as f64) * 0.5;
            let ry = (sh as f64) * 0.5;
            (rx * rx + ry * ry).sqrt()
        }
    }
    .max(1e-9);
    let f_fish = r_max / (fov_diag_rad * 0.5);

    let fov_h_rad = dst.fov_horiz_deg.clamp(1.0, 179.0).to_radians();
    let cx_out = (out_w as f64 - 1.0) * 0.5;
    let cy_out = (out_h as f64 - 1.0) * 0.5;
    let fx = (out_w as f64 * 0.5) / (fov_h_rad * 0.5).tan();
    let fy = fx;

    let cx_src = (sw as f64 - 1.0) * 0.5;
    let cy_src = (sh as f64 - 1.0) * 0.5;

    let mut out = image::RgbaImage::new(out_w, out_h);

    for y in 0..out_h {
        for x in 0..out_w {
            let xn = (x as f64 - cx_out) / fx;
            let yn = (y as f64 - cy_out) / fy;
            let mut dir = [xn, yn, 1.0f64];
            let norm = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
            dir[0] /= norm;
            dir[1] /= norm;
            dir[2] /= norm;

            let theta = dir[2].clamp(-1.0, 1.0).acos();
            let phi = dir[1].atan2(dir[0]);

            let r = f_fish * theta;
            let sx = cx_src + r * phi.cos();
            let sy = cy_src + r * phi.sin();

            let p = bilinear_sample_rgba(&src, sx, sy);
            out.put_pixel(x, y, image::Rgba(p));
        }
    }

    Ok(DynamicImage::ImageRgba8(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undistort_keeps_center_pixel_color() {
        let mut src = image::RgbaImage::new(5, 5);
        src.put_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let src = DynamicImage::ImageRgba8(src);

        let out = undistort_fisheye_equidistant_to_rectilinear(
            &src,
            FisheyeEquidistantParams {
                fov_diag_deg: 160.0,
            },
            RectilinearParams {
                fov_horiz_deg: 90.0,
            },
            5,
            5,
        )
        .unwrap()
        .to_rgba8();

        let center = out.get_pixel(2, 2).0;
        assert_eq!(center, [255, 0, 0, 255]);
    }

    #[test]
    fn fullframe_uses_larger_radius_than_circular() {
        // Use a non-square image to ensure the radius differs.
        let mut src = image::RgbaImage::from_pixel(8, 4, image::Rgba([0, 0, 0, 255]));
        // Mark the far-right column so only a large radius can see it.
        src.put_pixel(7, 1, image::Rgba([0, 255, 0, 255]));
        src.put_pixel(7, 2, image::Rgba([0, 255, 0, 255]));
        let src = DynamicImage::ImageRgba8(src);

        let common = (
            // Pick a moderate fisheye FOV so fullframe reaches the sides while
            // circular remains more conservative.
            FisheyeEquidistantParams {
                fov_diag_deg: 120.0,
            },
            RectilinearParams {
                fov_horiz_deg: 120.0,
            },
        );
        let circ = undistort_fisheye_equidistant_to_rectilinear_with_format(
            &src,
            common.0,
            common.1,
            8,
            4,
            FisheyeFormat::Circular,
        )
        .unwrap()
        .to_rgba8();
        let full = undistort_fisheye_equidistant_to_rectilinear_with_format(
            &src,
            common.0,
            common.1,
            8,
            4,
            FisheyeFormat::Fullframe,
        )
        .unwrap()
        .to_rgba8();

        // Right edge center-ish output pixel: fullframe should be able to sample
        // from the marked right column, circular should not.
        let c = circ.get_pixel(7, 2).0;
        let f = full.get_pixel(7, 2).0;
        assert_eq!(c[1], 0, "circular green={:?}", c);
        assert!(f[1] > 0, "fullframe green={:?}", f);
    }

    #[test]
    fn bilinear_sample_returns_transparent_outside() {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]));
        // Outside the source is a non-sample (alpha 0), never opaque
        // black content.
        assert_eq!(bilinear_sample_rgba(&img, -1.0, 0.0), [0, 0, 0, 0]);
        assert_eq!(bilinear_sample_rgba(&img, 0.0, -1.0), [0, 0, 0, 0]);
        assert_eq!(bilinear_sample_rgba(&img, 2.0, 0.0), [0, 0, 0, 0]);
        assert_eq!(bilinear_sample_rgba(&img, 0.0, 2.0), [0, 0, 0, 0]);
        // In-bounds opaque content keeps alpha 255.
        assert_eq!(bilinear_sample_rgba(&img, 0.0, 0.0), [10, 20, 30, 255]);
    }

    /// Defish output outside the source circle is transparent, so the
    /// alpha-coverage render paths exclude it instead of blending black
    /// wedges; the interior of an opaque source stays opaque.
    #[test]
    fn defish_outside_circle_is_transparent() {
        // 9x9 opaque red source; a wide rectilinear output whose corners map
        // outside the source frame.
        let src = image::RgbaImage::from_pixel(9, 9, image::Rgba([255, 0, 0, 255]));
        let src = DynamicImage::ImageRgba8(src);
        let out = undistort_fisheye_equidistant_to_rectilinear(
            &src,
            FisheyeEquidistantParams {
                fov_diag_deg: 100.0,
            },
            RectilinearParams {
                fov_horiz_deg: 150.0,
            },
            15,
            9,
        )
        .unwrap()
        .to_rgba8();

        let mut transparent = 0usize;
        let mut opaque = 0usize;
        for p in out.pixels() {
            if p.0[3] == 0 {
                // Fully-outside samples carry the zero-fill (no garbage RGB).
                assert_eq!(p.0[0], 0, "transparent pixel must carry zero-fill RGB");
                assert_eq!(p.0[1], 0);
                assert_eq!(p.0[2], 0);
                transparent += 1;
            } else {
                // Frame-boundary pixels may sample a partially transparent
                // bilinear support (straight-alpha edge behavior); the
                // interior of an opaque source stays fully opaque.
                opaque += 1;
            }
        }
        assert!(transparent > 0, "expected some out-of-circle pixels");
        assert!(opaque > 0, "expected some in-circle pixels");
        assert!(
            out.pixels().any(|p| p.0[3] == 255),
            "the interior of an opaque source stays opaque"
        );
    }
}
