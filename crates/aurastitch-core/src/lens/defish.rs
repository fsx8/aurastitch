use image::DynamicImage;

use crate::lens::{project_bearing_to_pixel, LensParams, RectilinearParams};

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
            [0, 0, 0, 255]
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

fn rectilinear_view_ray(
    out_w: u32,
    out_h: u32,
    x: u32,
    y: u32,
    hfov_deg: f64,
) -> nalgebra::Vector3<f64> {
    // Match the y-down camera conventions used by LensParams and the existing fisheye defish tool.
    let hfov = hfov_deg
        .to_radians()
        .clamp(1e-6, std::f64::consts::PI - 1e-6);
    let cx = (out_w.max(1) as f64 - 1.0) * 0.5;
    let cy = (out_h.max(1) as f64 - 1.0) * 0.5;
    let fx = (out_w.max(1) as f64 * 0.5) / (hfov * 0.5).tan();
    let fy = fx;

    let xn = (x as f64 - cx) / fx;
    let yn = (y as f64 - cy) / fy;
    nalgebra::Vector3::new(xn, yn, 1.0)
}

/// Undistort a pinhole+radtan lens image into a rectilinear view.
///
/// This is used by the defish utility when a lens profile or project lens group is
/// available. It is deterministic.
pub fn undistort_lens_radtan_to_rectilinear(
    src: &DynamicImage,
    lens: LensParams,
    dst: RectilinearParams,
    out_w: u32,
    out_h: u32,
) -> Result<DynamicImage, crate::Error> {
    let src = src.to_rgba8();
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 || out_w == 0 || out_h == 0 {
        return Err(crate::Error::InvalidLensConfig {
            message: "invalid image dimensions".to_string(),
        });
    }
    if !(lens.fx.is_finite() && lens.fy.is_finite() && lens.fx > 0.0 && lens.fy > 0.0) {
        return Err(crate::Error::InvalidLensConfig {
            message: "invalid lens focal length (fx/fy)".to_string(),
        });
    }
    if !(lens.cx.is_finite()
        && lens.cy.is_finite()
        && lens.k1.is_finite()
        && lens.k2.is_finite()
        && lens.k3.is_finite()
        && lens.p1.is_finite()
        && lens.p2.is_finite())
    {
        return Err(crate::Error::InvalidLensConfig {
            message: "invalid lens parameters (non-finite)".to_string(),
        });
    }

    let mut out = image::RgbaImage::new(out_w, out_h);
    for y in 0..out_h {
        for x in 0..out_w {
            let v = rectilinear_view_ray(out_w, out_h, x, y, dst.fov_horiz_deg);
            let b = if v.norm_squared() > 0.0 {
                v.normalize()
            } else {
                nalgebra::Vector3::new(0.0, 0.0, 1.0)
            };
            if let Some((sx, sy)) = project_bearing_to_pixel(&lens, b) {
                let p = bilinear_sample_rgba(&src, sx, sy);
                out.put_pixel(x, y, image::Rgba(p));
            } else {
                out.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
    }
    Ok(DynamicImage::ImageRgba8(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_image(w: u32, h: u32) -> DynamicImage {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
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
    fn radtan_defish_is_identity_when_hfov_matches_focal() {
        let src = make_test_image(5, 5);
        let w = 5u32;
        let h = 5u32;

        // Choose an HFOV and compute a matching focal so rectilinear rays map back to source
        // pixels exactly (with zero distortion).
        let hfov = 90.0f64;
        let fx = (w as f64 * 0.5) / (hfov.to_radians() * 0.5).tan();
        let lens = LensParams {
            fx,
            fy: fx,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };

        let out = undistort_lens_radtan_to_rectilinear(
            &src,
            lens,
            RectilinearParams {
                fov_horiz_deg: hfov,
            },
            w,
            h,
        )
        .unwrap()
        .to_rgba8();

        assert_eq!(out.dimensions(), (w, h));
        assert_eq!(out, src.to_rgba8());
    }
}
