use std::collections::BTreeMap;

use image::DynamicImage;
use serde::{Deserialize, Serialize};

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
pub struct FlowParams {
    pub max_mag_px: i32,
    pub sample_step: u32,
    pub patch_radius: u32,
    pub conf_min: f32,
    pub texture_grad_min: f32,
}

impl Default for FlowParams {
    fn default() -> Self {
        Self {
            max_mag_px: 12,
            sample_step: 4,
            patch_radius: 2,
            conf_min: 0.2,
            texture_grad_min: 0.02,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowField {
    pub w: u32,
    pub h: u32,
    pub dx: Vec<f32>,
    pub dy: Vec<f32>,
    pub conf: Vec<f32>,
}

impl FlowField {
    pub fn idx(&self, x: u32, y: u32) -> usize {
        (y as usize) * (self.w as usize) + (x as usize)
    }

    pub fn validate_basic(&self) -> bool {
        let len = (self.w as usize).saturating_mul(self.h as usize);
        self.dx.len() == len && self.dy.len() == len && self.conf.len() == len
    }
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

fn sobel_grad_mag(img: &[f32], w: u32, h: u32) -> Vec<f32> {
    if w == 0 || h == 0 || img.len() != (w as usize) * (h as usize) {
        return Vec::new();
    }
    let mut out = vec![0.0f32; img.len()];
    let w_us = w as usize;
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let get = |xx: i32, yy: i32| -> f32 {
                let cx = xx.clamp(0, w as i32 - 1) as usize;
                let cy = yy.clamp(0, h as i32 - 1) as usize;
                img[cy * w_us + cx]
            };
            let gx = -get(x - 1, y - 1) + get(x + 1, y - 1) - 2.0 * get(x - 1, y)
                + 2.0 * get(x + 1, y)
                - get(x - 1, y + 1)
                + get(x + 1, y + 1);
            let gy = -get(x - 1, y - 1) - 2.0 * get(x, y - 1) - get(x + 1, y - 1)
                + get(x - 1, y + 1)
                + 2.0 * get(x, y + 1)
                + get(x + 1, y + 1);
            out[(y as usize) * w_us + (x as usize)] = (gx * gx + gy * gy).sqrt();
        }
    }
    out
}

pub fn compute_flow_from_luma(
    flow_w: u32,
    flow_h: u32,
    li: &[f32],
    lj: &[f32],
    overlap_mask_ij: &[u8],
    params: &FlowParams,
) -> FlowField {
    let len = (flow_w as usize) * (flow_h as usize);
    let mut dx = vec![0.0f32; len];
    let mut dy = vec![0.0f32; len];
    let mut conf = vec![0.0f32; len];
    if flow_w == 0
        || flow_h == 0
        || li.len() != len
        || lj.len() != len
        || overlap_mask_ij.len() != len
    {
        return FlowField {
            w: flow_w,
            h: flow_h,
            dx,
            dy,
            conf,
        };
    }

    let grad_i = sobel_grad_mag(li, flow_w, flow_h);

    let step = params.sample_step.max(1) as i32;
    let r = params.patch_radius as i32;
    let max_mag = params.max_mag_px.max(0);
    let w_i32 = flow_w as i32;
    let h_i32 = flow_h as i32;

    for y0 in (0..h_i32).step_by(step as usize) {
        for x0 in (0..w_i32).step_by(step as usize) {
            let p0 = (y0 as usize) * (flow_w as usize) + (x0 as usize);
            if overlap_mask_ij[p0] == 0 {
                continue;
            }
            if grad_i[p0] < params.texture_grad_min.max(0.0) {
                continue;
            }

            let mut best = (0i32, 0i32);
            let mut best_err = f64::INFINITY;
            let mut second_err = f64::INFINITY;

            for ddy in -max_mag..=max_mag {
                for ddx in -max_mag..=max_mag {
                    let mut sum = 0.0f64;
                    let mut n = 0u32;
                    for py in -r..=r {
                        for px in -r..=r {
                            let ax = x0 + px;
                            let ay = y0 + py;
                            let bx = ax + ddx;
                            let by = ay + ddy;
                            if ax < 0
                                || ay < 0
                                || bx < 0
                                || by < 0
                                || ax >= w_i32
                                || ay >= h_i32
                                || bx >= w_i32
                                || by >= h_i32
                            {
                                continue;
                            }
                            let ap = (ay as usize) * (flow_w as usize) + (ax as usize);
                            let bp = (by as usize) * (flow_w as usize) + (bx as usize);
                            if overlap_mask_ij[ap] == 0 || overlap_mask_ij[bp] == 0 {
                                continue;
                            }
                            let d = (li[ap] - lj[bp]) as f64;
                            sum += d * d;
                            n += 1;
                        }
                    }
                    if n < 5 {
                        continue;
                    }
                    let err = sum / (n as f64);
                    if err < best_err {
                        second_err = best_err;
                        best_err = err;
                        best = (ddx, ddy);
                    } else if err < second_err {
                        second_err = err;
                    }
                }
            }

            if !best_err.is_finite() {
                continue;
            }
            let c = if second_err.is_finite() && second_err > 1e-12 {
                ((second_err - best_err) / second_err).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            if c < params.conf_min.max(0.0) {
                continue;
            }

            let x1 = (x0 + step).min(w_i32);
            let y1 = (y0 + step).min(h_i32);
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let p = (yy as usize) * (flow_w as usize) + (xx as usize);
                    if overlap_mask_ij[p] == 0 {
                        continue;
                    }
                    dx[p] = best.0 as f32;
                    dy[p] = best.1 as f32;
                    conf[p] = c;
                }
            }
        }
    }

    FlowField {
        w: flow_w,
        h: flow_h,
        dx,
        dy,
        conf,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_pairwise_flow_pano_space(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    i: usize,
    j: usize,
    flow_w: u32,
    flow_h: u32,
    overlap_mask_ij: &[u8],
    params: &FlowParams,
) -> Result<FlowField, Error> {
    let n = images.len().min(cameras.len());
    if i >= n || j >= n {
        return Err(Error::InvalidControlPoints {
            message: format!("flow pair out of range: {i},{j} for n={n}"),
        });
    }
    let len = (flow_w as usize) * (flow_h as usize);
    if overlap_mask_ij.len() != len {
        return Err(Error::InvalidControlPoints {
            message: format!(
                "overlap mask size mismatch: got {} expected {}",
                overlap_mask_ij.len(),
                len
            ),
        });
    }
    let (out_w, out_h) = editor.output_size();

    let rgba_i = images[i].to_rgba8();
    let rgba_j = images[j].to_rgba8();
    let (iw, ih) = rgba_i.dimensions();
    let (jw, jh) = rgba_j.dimensions();
    let rot_i = camera_rotation_matrix(&cameras[i]);
    let rot_j = camera_rotation_matrix(&cameras[j]);
    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();

    let has_localwarp = localwarp.is_some_and(|lw| !lw.is_empty());

    let mut li = vec![0.0f32; len];
    let mut lj = vec![0.0f32; len];
    let mut valid = vec![0u8; len];
    for y in 0..flow_h {
        for x in 0..flow_w {
            let ox = if flow_w <= 1 || out_w <= 1 {
                0.0
            } else {
                (x as f64) * (out_w as f64 - 1.0) / (flow_w as f64 - 1.0)
            };
            let oy = if flow_h <= 1 || out_h <= 1 {
                0.0
            } else {
                (y as f64) * (out_h as f64 - 1.0) / (flow_h as f64 - 1.0)
            };
            let p = (y as usize) * (flow_w as usize) + (x as usize);

            let wdir_i = if has_localwarp {
                let (dx, dy) = localwarp
                    .and_then(|lw| lw.get(i as u32))
                    .map(|m| m.disp_at(ox, oy))
                    .unwrap_or((0.0, 0.0));
                world_direction_for_output_with_editor_f64(editor, &rot_inv, ox + dx, oy + dy)
            } else {
                world_direction_for_output_with_editor_f64(editor, &rot_inv, ox, oy)
            };
            if let Some((sx, sy)) =
                project_world_dir_to_pixel(&rot_i, &cameras[i], iw, ih, wdir_i, "z")
            {
                let fw = feather_weight(iw, ih, sx, sy);
                if fw > 0.0 && mask_value_or_1(masks, i, iw, ih, sx, sy)? > 1e-6 {
                    let mut rgb = sample_linear_rgb(&rgba_i, sx, sy);
                    let g = gain_or_1(gains, i);
                    rgb[0] *= g[0];
                    rgb[1] *= g[1];
                    rgb[2] *= g[2];
                    li[p] = luma(rgb);
                    valid[p] |= 0b01;
                }
            }

            let wdir_j = if has_localwarp {
                let (dx, dy) = localwarp
                    .and_then(|lw| lw.get(j as u32))
                    .map(|m| m.disp_at(ox, oy))
                    .unwrap_or((0.0, 0.0));
                world_direction_for_output_with_editor_f64(editor, &rot_inv, ox + dx, oy + dy)
            } else {
                world_direction_for_output_with_editor_f64(editor, &rot_inv, ox, oy)
            };
            if let Some((sx, sy)) =
                project_world_dir_to_pixel(&rot_j, &cameras[j], jw, jh, wdir_j, "z")
            {
                let fw = feather_weight(jw, jh, sx, sy);
                if fw > 0.0 && mask_value_or_1(masks, j, jw, jh, sx, sy)? > 1e-6 {
                    let mut rgb = sample_linear_rgb(&rgba_j, sx, sy);
                    let g = gain_or_1(gains, j);
                    rgb[0] *= g[0];
                    rgb[1] *= g[1];
                    rgb[2] *= g[2];
                    lj[p] = luma(rgb);
                    valid[p] |= 0b10;
                }
            }
        }
    }
    let mut mask = vec![0u8; len];
    for p in 0..len {
        mask[p] = if overlap_mask_ij[p] != 0 && valid[p] == 0b11 {
            1
        } else {
            0
        };
    }
    Ok(compute_flow_from_luma(
        flow_w, flow_h, &li, &lj, &mask, params,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_translation_on_synthetic_shift() {
        let w = 64u32;
        let h = 32u32;
        let mut li = vec![0.0f32; (w * h) as usize];
        let mut lj = vec![0.0f32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let p = (y as usize) * (w as usize) + (x as usize);
                // Deterministic "textured" pattern with low periodicity.
                let mut v = x.wrapping_mul(2654435761) ^ y.wrapping_mul(1597334677);
                v ^= v >> 16;
                v = v.wrapping_mul(2246822519);
                v ^= v >> 13;
                let r = (v & 0xFFFF) as f32 / 65535.0;
                li[p] = r;
            }
        }
        // lj is li shifted right by 3px: li(x,y) == lj(x+3,y) in the interior.
        for y in 0..h {
            for x in 0..w {
                let p = (y as usize) * (w as usize) + (x as usize);
                let sx = (x as i32 - 3).clamp(0, w as i32 - 1) as u32;
                let q = (y as usize) * (w as usize) + (sx as usize);
                lj[p] = li[q];
            }
        }
        // Avoid boundary effects by masking out edges.
        let mut mask = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in 10..(w - 10) {
                mask[(y as usize) * (w as usize) + (x as usize)] = 1;
            }
        }
        let params = FlowParams {
            max_mag_px: 6,
            sample_step: 4,
            patch_radius: 2,
            texture_grad_min: 0.0,
            conf_min: 0.0,
        };
        let flow = compute_flow_from_luma(w, h, &li, &lj, &mask, &params);
        let mid = flow.idx(w / 2, h / 2);
        assert!((flow.dx[mid] - 3.0).abs() <= 1.5, "dx={}", flow.dx[mid]);
    }

    #[test]
    fn flow_field_validate_basic_rejects_wrong_lengths() {
        let f = FlowField {
            w: 4,
            h: 3,
            dx: vec![0.0; 12],
            dy: vec![0.0; 11],
            conf: vec![0.0; 12],
        };
        assert!(!f.validate_basic());
    }
}
