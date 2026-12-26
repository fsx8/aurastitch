//! Which stages of a render can run on the GPU, and their start-up.

use crate::types::CameraPose;

// The GPU texture sampler interpolates RGB independently of alpha. Sources
// with any transparent pixel must use the CPU's alpha-weighted interpolation.
pub(super) fn has_nonopaque_pixels(image: &image::DynamicImage) -> bool {
    // Inspect borrowed buffers; an eligibility check must not allocate a
    // second full-resolution copy before GPU upload.
    match image {
        image::DynamicImage::ImageRgba8(p) => p.pixels().any(|p| p[3] != u8::MAX),
        image::DynamicImage::ImageLumaA8(p) => p.pixels().any(|p| p[1] != u8::MAX),
        image::DynamicImage::ImageRgba16(p) => p.pixels().any(|p| p[3] != u16::MAX),
        image::DynamicImage::ImageLumaA16(p) => p.pixels().any(|p| p[1] != u16::MAX),
        image::DynamicImage::ImageRgba32F(p) => p.pixels().any(|p| p[3] != 1.0),
        _ => false,
    }
}

// Callers are in `#[cfg(feature = "gpu")]` blocks; unused in the default build.
#[allow(dead_code)]
pub(super) fn calculate_v_rmax(cam: &CameraPose, img_w: u32, img_h: u32) -> f32 {
    let (wf, hf) = (img_w as f64, img_h as f64);
    let (cx, cy) = cam
        .lens
        .as_ref()
        .map(|p| (p.cx, p.cy))
        .unwrap_or(((wf - 1.0) * 0.5, (hf - 1.0) * 0.5));
    let r_max = ((cx.max(wf - 1.0 - cx)).powi(2) + (cy.max(hf - 1.0 - cy)).powi(2)).sqrt();
    r_max.max(1e-9) as f32
}

#[cfg(feature = "gpu")]
pub(super) fn camera_lens_to_gpu(
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
) -> Option<aurastitch_gpu::warp::LensRadtanParamsF32> {
    if let Some(p) = cam.lens.as_ref() {
        let fx = p.fx as f32;
        let fy = p.fy as f32;
        if !(fx.is_finite() && fy.is_finite() && fx > 0.0 && fy > 0.0) {
            return None;
        }
        // Both input lens models are kernel-native (ADR-0022/0023): the
        // fisheye branch mirrors `project_bearing_to_pixel_fisheye` (image
        // circle cull at `fov_theta_max`), the legacy branch is the unchanged
        // pinhole+radtan path. A future model without a kernel port must
        // return None here so the whole-render CPU fallback stays the
        // correctness contract (never a silently wrong sampling).
        let (lens_model, fov_theta_max) = match p.kind {
            crate::lens::LensModelKind::PinholeRadtan => {
                (aurastitch_gpu::warp::LENS_MODEL_PINHOLE_RADTAN, 0.0)
            }
            crate::lens::LensModelKind::FisheyeEquidistant => (
                aurastitch_gpu::warp::LENS_MODEL_FISHEYE_EQUIDISTANT,
                p.fisheye.theta_max_rad() as f32,
            ),
        };
        return Some(aurastitch_gpu::warp::LensRadtanParamsF32 {
            fx,
            fy,
            cx: p.cx as f32,
            cy: p.cy as f32,
            k1: p.k1 as f32,
            k2: p.k2 as f32,
            k3: p.k3 as f32,
            p1: p.p1 as f32,
            p2: p.p2 as f32,
            lens_model,
            fov_theta_max,
            fisheye_factor: p.fisheye.fisheye_factor as f32,
        });
    }

    let f = cam.focal_length_px as f32;
    if !(f.is_finite() && f > 0.0) {
        return None;
    }
    let cx = (img_w.max(2) as f32 - 1.0) * 0.5;
    let cy = (img_h.max(2) as f32 - 1.0) * 0.5;
    Some(aurastitch_gpu::warp::LensRadtanParamsF32 {
        fx: f,
        fy: f,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        lens_model: aurastitch_gpu::warp::LENS_MODEL_PINHOLE_RADTAN,
        fov_theta_max: 0.0,
        fisheye_factor: 0.0,
    })
}
