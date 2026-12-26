//! Deterministic pano-space stack utilities for analysis.
//!
//! Historical note: introduced during Phase H.

use std::collections::BTreeMap;

use image::DynamicImage;

use crate::{
    photometric::exposure::ImageGain,
    render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output_with_editor_f64, MaskImage,
    },
    types::CameraPose,
    Error,
};

#[derive(Debug, Clone)]
pub struct LumaStack {
    pub w: u32,
    pub h: u32,
    /// Per image luma plane, length = w*h.
    pub luma: Vec<Vec<f32>>,
    /// Per image visibility mask, length = w*h (0/1).
    pub vis: Vec<Vec<u8>>,
}

fn gain_or_1(gains: &[ImageGain], idx: usize) -> [f32; 3] {
    gains
        .get(idx)
        .filter(|g| g.enabled)
        .map(|g| g.gain_rgb)
        .unwrap_or([1.0, 1.0, 1.0])
}

fn sample_linear_rgb(img: &image::RgbaImage, x: f64, y: f64) -> [f32; 3] {
    let w = img.width() as f64;
    let h = img.height() as f64;
    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
        return [0.0, 0.0, 0.0];
    }
    let x0 = x.floor();
    let y0 = y.floor();
    let x1 = (x0 + 1.0).min(w - 1.0);
    let y1 = (y0 + 1.0).min(h - 1.0);
    let tx = (x - x0) as f32;
    let ty = (y - y0) as f32;

    let p00 = img.get_pixel(x0 as u32, y0 as u32).0;
    let p10 = img.get_pixel(x1 as u32, y0 as u32).0;
    let p01 = img.get_pixel(x0 as u32, y1 as u32).0;
    let p11 = img.get_pixel(x1 as u32, y1 as u32).0;

    let srgb_u8_to_linear = |v: u8| {
        let s = (v as f32) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;

    let mut out = [0.0f32; 3];
    for c in 0..3 {
        let a00 = srgb_u8_to_linear(p00[c]);
        let a10 = srgb_u8_to_linear(p10[c]);
        let a01 = srgb_u8_to_linear(p01[c]);
        let a11 = srgb_u8_to_linear(p11[c]);
        let a0 = lerp(a00, a10, tx);
        let a1 = lerp(a01, a11, tx);
        out[c] = lerp(a0, a1, ty);
    }
    out
}

fn luma(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn mask_value_or_1(
    masks: &BTreeMap<u32, MaskImage>,
    idx: usize,
    img_w: u32,
    img_h: u32,
    x: f64,
    y: f64,
) -> Result<f64, Error> {
    if let Some(mask) = masks.get(&(idx as u32)) {
        if mask.width != img_w || mask.height != img_h {
            return Err(Error::InvalidControlPoints {
                message: format!(
                    "mask for image {idx} has wrong dimensions: {}x{} expected {img_w}x{img_h}",
                    mask.width, mask.height
                ),
            });
        }
        Ok(mask.sample_nearest(x, y))
    } else {
        Ok(1.0)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_luma_stack(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    res: f32,
) -> Result<LumaStack, Error> {
    let n = images.len().min(cameras.len());
    let (out_w, out_h) = editor.output_size();
    let w = ((out_w as f32) * res.clamp(0.01, 1.0)).round().max(1.0) as u32;
    let h = ((out_h as f32) * res.clamp(0.01, 1.0)).round().max(1.0) as u32;
    let len = (w as usize) * (h as usize);

    let rgba: Vec<image::RgbaImage> = images.iter().take(n).map(|i| i.to_rgba8()).collect();
    let dims: Vec<(u32, u32)> = rgba.iter().map(|img| img.dimensions()).collect();
    let rots: Vec<nalgebra::Matrix3<f64>> =
        cameras.iter().take(n).map(camera_rotation_matrix).collect();
    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();
    let has_localwarp = localwarp.is_some_and(|lw| !lw.is_empty());

    let mut luma_planes: Vec<Vec<f32>> = (0..n).map(|_| vec![0.0f32; len]).collect();
    let mut vis_planes: Vec<Vec<u8>> = (0..n).map(|_| vec![0u8; len]).collect();

    for y in 0..h {
        for x in 0..w {
            let ox = if w <= 1 || out_w <= 1 {
                0.0
            } else {
                (x as f64) * (out_w as f64 - 1.0) / (w as f64 - 1.0)
            };
            let oy = if h <= 1 || out_h <= 1 {
                0.0
            } else {
                (y as f64) * (out_h as f64 - 1.0) / (h as f64 - 1.0)
            };
            let p = (y as usize) * (w as usize) + (x as usize);
            for i in 0..n {
                let (dx, dy) = if has_localwarp {
                    localwarp
                        .and_then(|lw| lw.get(i as u32))
                        .map(|m| m.disp_at(ox, oy))
                        .unwrap_or((0.0, 0.0))
                } else {
                    (0.0, 0.0)
                };
                let wdir =
                    world_direction_for_output_with_editor_f64(editor, &rot_inv, ox + dx, oy + dy);
                let (img_w, img_h) = dims[i];
                let Some((sx, sy)) =
                    project_world_dir_to_pixel(&rots[i], &cameras[i], img_w, img_h, wdir, "z")
                else {
                    continue;
                };
                let fw = feather_weight(img_w, img_h, sx, sy);
                if fw <= 0.0 {
                    continue;
                }
                let mv = mask_value_or_1(masks, i, img_w, img_h, sx, sy)?;
                if mv <= 1e-6 {
                    continue;
                }
                let mut rgb = sample_linear_rgb(&rgba[i], sx, sy);
                let g = gain_or_1(gains, i);
                rgb[0] *= g[0];
                rgb[1] *= g[1];
                rgb[2] *= g[2];
                luma_planes[i][p] = luma(rgb);
                vis_planes[i][p] = 1;
            }
        }
    }

    Ok(LumaStack {
        w,
        h,
        luma: luma_planes,
        vis: vis_planes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam_identity(focal: f64) -> crate::types::CameraPose {
        crate::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }
    #[test]
    fn render_luma_stack_marks_visibility_and_orders_luma() {
        let img0 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            8,
            image::Rgba([0, 0, 0, 255]),
        ));
        let img1 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            8,
            image::Rgba([255, 255, 255, 255]),
        ));
        let images = vec![img0, img1];
        let cameras = vec![cam_identity(5.0), cam_identity(5.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            projection: crate::types::Projection::Spherical,
            ..Default::default()
        };
        let masks = BTreeMap::new();
        let gains = vec![ImageGain::default(); 2];

        let s = render_luma_stack(&images, &cameras, &editor, &masks, &gains, None, 0.5).unwrap();
        assert_eq!(s.luma.len(), 2);
        assert_eq!(s.vis.len(), 2);
        let p = (s.h as usize / 2) * (s.w as usize) + (s.w as usize / 2);
        assert_eq!(s.vis[0][p], 1);
        assert_eq!(s.vis[1][p], 1);
        assert!(
            s.luma[0][p] < s.luma[1][p],
            "l0={} l1={}",
            s.luma[0][p],
            s.luma[1][p]
        );
    }
}
