//! Image quality heuristics for alignment.
//!
//! This module provides deterministic, lightweight blur/texture indicators
//! that can be used to guide matching and produce actionable diagnostics.

use image::GrayImage;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionBlurAxis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct ImageQualityMetrics {
    /// Mean absolute gradient magnitude (0..~510), computed on a simple central-difference.
    pub grad_mean: u16,
    /// Mean absolute Laplacian response (0..~1020), a crude sharpness proxy.
    pub lap_mean: u16,
    /// Gradient anisotropy (0..1000). Higher suggests directional blur.
    pub anisotropy_permille: u16,

    /// Heuristic flags.
    pub likely_low_texture: bool,
    pub likely_blur: bool,
    pub likely_motion_blur: bool,
    #[serde(default)]
    pub motion_blur_axis: Option<MotionBlurAxis>,
}

impl ImageQualityMetrics {
    pub fn is_low_quality_for_matching(&self) -> bool {
        self.likely_low_texture || self.likely_blur
    }
}

pub fn compute_image_quality_metrics(gray: &GrayImage) -> ImageQualityMetrics {
    let w = gray.width();
    let h = gray.height();
    if w < 3 || h < 3 {
        return ImageQualityMetrics {
            grad_mean: 0,
            lap_mean: 0,
            anisotropy_permille: 0,
            likely_low_texture: true,
            likely_blur: true,
            likely_motion_blur: false,
            motion_blur_axis: None,
        };
    }

    let mut sum_dx: u64 = 0;
    let mut sum_dy: u64 = 0;
    let mut sum_grad: u64 = 0;
    let mut sum_lap: u64 = 0;

    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let c = gray.get_pixel(x, y).0[0] as i32;
            let l = gray.get_pixel(x - 1, y).0[0] as i32;
            let r = gray.get_pixel(x + 1, y).0[0] as i32;
            let u = gray.get_pixel(x, y - 1).0[0] as i32;
            let d = gray.get_pixel(x, y + 1).0[0] as i32;

            let dx = (r - l).unsigned_abs() as u64;
            let dy = (d - u).unsigned_abs() as u64;
            sum_dx += dx;
            sum_dy += dy;
            sum_grad += dx + dy;

            let lap = (4 * c - l - r - u - d).unsigned_abs() as u64;
            sum_lap += lap;
        }
    }

    let n = ((w - 2) as u64) * ((h - 2) as u64);
    let grad_mean = sum_grad.checked_div(n).map_or(0, |v| v as u16);
    let lap_mean = sum_lap.checked_div(n).map_or(0, |v| v as u16);

    let total = sum_dx + sum_dy;
    let diff = sum_dx.abs_diff(sum_dy);
    let anis = (diff * 1000)
        .checked_div(total)
        .map_or(0, |v| v.min(1000) as u16);

    // Conservative heuristics; prioritize high-confidence signals.
    let likely_low_texture = grad_mean < 8;
    let likely_blur = lap_mean < 6;
    let likely_motion_blur = !likely_low_texture && likely_blur && anis > 650;
    let motion_blur_axis = if likely_motion_blur {
        if sum_dx < sum_dy {
            Some(MotionBlurAxis::Horizontal)
        } else {
            Some(MotionBlurAxis::Vertical)
        }
    } else {
        None
    };

    ImageQualityMetrics {
        grad_mean,
        lap_mean,
        anisotropy_permille: anis,
        likely_low_texture,
        likely_blur,
        likely_motion_blur,
        motion_blur_axis,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_gray(w: u32, h: u32, v: u8) -> GrayImage {
        GrayImage::from_fn(w, h, |_x, _y| image::Luma([v]))
    }

    #[test]
    fn flat_image_is_low_texture_and_blurry() {
        let img = flat_gray(64, 64, 128);
        let q = compute_image_quality_metrics(&img);
        assert!(q.likely_low_texture);
        assert!(q.likely_blur);
        assert!(!q.likely_motion_blur);
    }

    #[test]
    fn checker_has_more_texture_than_flat() {
        let img = GrayImage::from_fn(64, 64, |x, y| {
            let v = if ((x / 4) + (y / 4)) % 2 == 0 { 0 } else { 255 };
            image::Luma([v])
        });
        let q = compute_image_quality_metrics(&img);
        assert!(q.grad_mean > 0);
        assert!(!q.likely_low_texture);
    }
}
