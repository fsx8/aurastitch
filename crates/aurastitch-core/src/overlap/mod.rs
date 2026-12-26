use std::collections::BTreeMap;

use image::DynamicImage;

use crate::{
    render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output_with_editor_f64, MaskImage,
    },
    types::CameraPose,
    Error,
};

#[derive(Debug, Clone)]
pub struct OverlapPair {
    pub i: usize,
    pub j: usize,
    pub overlap_fraction: f32,
    /// Mask in pano space at overlap resolution: 1 where both i and j are visible.
    pub mask_ij: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct OverlapGraph {
    pub w: u32,
    pub h: u32,
    pub pairs: Vec<OverlapPair>,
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
pub fn compute_overlap_graph(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    overlap_res: f32,
    min_overlap_fraction: f32,
    max_pairs: usize,
) -> Result<OverlapGraph, Error> {
    let n = images.len().min(cameras.len());
    if n == 0 {
        return Ok(OverlapGraph {
            w: 0,
            h: 0,
            pairs: Vec::new(),
        });
    }
    let (out_w, out_h) = editor.output_size();
    let w = ((out_w as f32) * overlap_res.clamp(0.01, 1.0))
        .round()
        .max(1.0) as u32;
    let h = ((out_h as f32) * overlap_res.clamp(0.01, 1.0))
        .round()
        .max(1.0) as u32;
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

    let mut vis: Vec<Vec<u8>> = (0..n).map(|_| vec![0u8; len]).collect();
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
                vis[i][p] = 1;
            }
        }
    }

    let mut pairs = Vec::new();
    let min_overlap_fraction = min_overlap_fraction.clamp(0.0, 1.0);
    for i in 0..n {
        for j in (i + 1)..n {
            let mut both = 0u32;
            let mut any = 0u32;
            let mut mask_ij = vec![0u8; len];
            for p in 0..len {
                let vi = vis[i][p];
                let vj = vis[j][p];
                if vi != 0 || vj != 0 {
                    any += 1;
                }
                if vi != 0 && vj != 0 {
                    both += 1;
                    mask_ij[p] = 1;
                }
            }
            let frac = if any > 0 {
                (both as f32) / (any as f32)
            } else {
                0.0
            };
            if frac >= min_overlap_fraction {
                pairs.push(OverlapPair {
                    i,
                    j,
                    overlap_fraction: frac,
                    mask_ij,
                });
            }
        }
    }
    pairs.sort_by(|a, b| b.overlap_fraction.total_cmp(&a.overlap_fraction));
    if pairs.len() > max_pairs {
        pairs.truncate(max_pairs);
    }

    Ok(OverlapGraph { w, h, pairs })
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
    fn overlap_graph_is_symmetric_in_pair_list() {
        let img0 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            8,
            image::Rgba([255, 0, 0, 255]),
        ));
        let img1 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            8,
            image::Rgba([0, 255, 0, 255]),
        ));
        let images = vec![img0, img1];
        let cameras = vec![cam_identity(30.0), cam_identity(30.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let g = compute_overlap_graph(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            None,
            0.5,
            0.0,
            100,
        )
        .unwrap();
        assert_eq!(g.pairs.len(), 1);
        assert_eq!(g.pairs[0].i, 0);
        assert_eq!(g.pairs[0].j, 1);
        assert!(g.pairs[0].overlap_fraction >= 0.0);
        assert_eq!(g.pairs[0].mask_ij.len(), (g.w * g.h) as usize);
    }
}
