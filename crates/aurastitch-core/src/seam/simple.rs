use std::collections::BTreeMap;

use crate::{
    parallax::{axis_for_output_pixel, estimate_depth_hint_axis_map, PlaneAxis},
    photometric::exposure::ImageGain,
    render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output_with_editor, world_direction_for_output_with_editor_f64,
        MaskImage,
    },
    seam::{
        cost::{
            compute_sobel_grad_mag_with_decode, luma_linear, sample_bilinear_f32,
            sample_bilinear_linear_rgba_with_decode,
        },
        label::{
            majority_filter, reassign_small_regions, MORPHOLOGICAL_KERNEL_SIZE,
            SMALL_REGION_THRESHOLD,
        },
        SeamContext, SeamFinder, SeamMap,
    },
    Error,
};

#[derive(Debug, Default)]
pub struct SimpleSeamFinder;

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

fn gain_or_1(gains: &[ImageGain], idx: usize) -> [f32; 3] {
    gains
        .get(idx)
        .filter(|g| g.enabled)
        .map(|g| g.gain_rgb)
        .unwrap_or([1.0, 1.0, 1.0])
}

impl SeamFinder for SimpleSeamFinder {
    fn compute_seam(&self, ctx: &SeamContext) -> Result<SeamMap, Error> {
        let n = ctx.images.len().min(ctx.cameras.len());
        let (out_w, out_h) = ctx.editor.output_size();
        if n == 0 || out_w == 0 || out_h == 0 {
            return Ok(SeamMap::LabelMap {
                width: out_w,
                height: out_h,
                labels: Vec::new(),
            });
        }

        let rgba: Vec<image::RgbaImage> = ctx.images.iter().take(n).map(|i| i.to_rgba8()).collect();
        let dims: Vec<(u32, u32)> = rgba.iter().map(|img| img.dimensions()).collect();
        let rots: Vec<nalgebra::Matrix3<f64>> = ctx
            .cameras
            .iter()
            .take(n)
            .map(camera_rotation_matrix)
            .collect();
        let grads: Vec<Vec<f32>> = rgba
            .iter()
            .map(|img| compute_sobel_grad_mag_with_decode(img, ctx.input_decode))
            .collect();
        let mut labels = vec![u16::MAX; (out_w as usize) * (out_h as usize)];

        let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
            ctx.editor.global_yaw_deg,
            ctx.editor.global_pitch_deg,
            ctx.editor.global_roll_deg,
        )
        .transpose();
        let has_localwarp = ctx.localwarp.is_some_and(|lw| !lw.is_empty());

        // Back-compat: seam selection historically assumed "z" even when viewpoint correction
        // was enabled. Only switch to plane-aware axis selection when parallax guidance is
        // explicitly enabled.
        let default_axis = ctx
            .parallax
            .filter(|p| p.enabled())
            .map(|_| PlaneAxis::from_axis_str(ctx.viewpoint_plane_axis))
            .unwrap_or(PlaneAxis::Z);

        let depth_hints = ctx
            .parallax
            .filter(|p| p.enabled() && p.mode_is_auto() && p.depth_hints.enabled)
            .and_then(|p| {
                estimate_depth_hint_axis_map(
                    ctx.images,
                    ctx.cameras,
                    ctx.editor,
                    ctx.masks,
                    ctx.gains,
                    &p.depth_hints,
                    ctx.input_decode,
                )
            });

        for y in 0..out_h {
            for x in 0..out_w {
                let mut best_cost = f32::INFINITY;
                let mut best_label = u16::MAX;

                for i in 0..n {
                    let plane_axis = axis_for_output_pixel(
                        ctx.parallax,
                        default_axis,
                        x,
                        y,
                        out_w,
                        out_h,
                        depth_hints.as_ref(),
                    );
                    let wdir = if has_localwarp {
                        let (dx, dy) = ctx
                            .localwarp
                            .and_then(|lw| lw.get(i as u32))
                            .map(|m| m.disp_at(x as f64, y as f64))
                            .unwrap_or((0.0, 0.0));
                        world_direction_for_output_with_editor_f64(
                            ctx.editor,
                            &rot_inv,
                            (x as f64) + dx,
                            (y as f64) + dy,
                        )
                    } else {
                        world_direction_for_output_with_editor(ctx.editor, &rot_inv, x, y)
                    };
                    let (img_w, img_h) = dims[i];
                    let Some((sx, sy)) = project_world_dir_to_pixel(
                        &rots[i],
                        &ctx.cameras[i],
                        img_w,
                        img_h,
                        wdir,
                        plane_axis.as_str(),
                    ) else {
                        continue;
                    };
                    let vis = feather_weight(img_w, img_h, sx, sy);
                    if vis <= 0.0 {
                        continue;
                    }
                    let mv = mask_value_or_1(ctx.masks, i, img_w, img_h, sx, sy)?;
                    if mv <= 1e-6 {
                        continue; // hard exclude
                    }

                    let grad = sample_bilinear_f32(&grads[i], img_w, img_h, sx, sy);
                    // A transparent source sample is not a sample — the
                    // image cannot own the pixel (the render would exclude it
                    // as a non-sample), so it is skipped like a hard-masked
                    // one instead of winning on garbage-RGB costs.
                    let (mut rgb, src_alpha) =
                        sample_bilinear_linear_rgba_with_decode(&rgba[i], sx, sy, ctx.input_decode);
                    if !crate::sample::alpha_is_coverage(src_alpha) {
                        continue;
                    }
                    let g = gain_or_1(ctx.gains, i);
                    rgb[0] *= g[0];
                    rgb[1] *= g[1];
                    rgb[2] *= g[2];
                    let lum0 = luma_linear(rgb);

                    // Color difference to 4-connected pano neighbors, sampled through the same image.
                    let mut diff_sum = 0.0f32;
                    let mut diff_n = 0u32;
                    for (nx, ny) in [
                        (x.wrapping_sub(1), y),
                        (x + 1, y),
                        (x, y.wrapping_sub(1)),
                        (x, y + 1),
                    ] {
                        if nx >= out_w || ny >= out_h {
                            continue;
                        }
                        let wdir_n = if has_localwarp {
                            let (dx, dy) = ctx
                                .localwarp
                                .and_then(|lw| lw.get(i as u32))
                                .map(|m| m.disp_at(nx as f64, ny as f64))
                                .unwrap_or((0.0, 0.0));
                            world_direction_for_output_with_editor_f64(
                                ctx.editor,
                                &rot_inv,
                                (nx as f64) + dx,
                                (ny as f64) + dy,
                            )
                        } else {
                            world_direction_for_output_with_editor(ctx.editor, &rot_inv, nx, ny)
                        };
                        let Some((sx2, sy2)) = project_world_dir_to_pixel(
                            &rots[i],
                            &ctx.cameras[i],
                            img_w,
                            img_h,
                            wdir_n,
                            axis_for_output_pixel(
                                ctx.parallax,
                                default_axis,
                                nx,
                                ny,
                                out_w,
                                out_h,
                                depth_hints.as_ref(),
                            )
                            .as_str(),
                        ) else {
                            continue;
                        };
                        let vis2 = feather_weight(img_w, img_h, sx2, sy2);
                        if vis2 <= 0.0 {
                            continue;
                        }
                        let mv2 = mask_value_or_1(ctx.masks, i, img_w, img_h, sx2, sy2)?;
                        if mv2 <= 1e-6 {
                            continue;
                        }

                        let (mut rgb2, src_alpha2) = sample_bilinear_linear_rgba_with_decode(
                            &rgba[i],
                            sx2,
                            sy2,
                            ctx.input_decode,
                        );
                        // A transparent neighbor sample is not a sample —
                        // exclude it from the difference statistic instead of
                        // letting garbage RGB drive the cost.
                        if !crate::sample::alpha_is_coverage(src_alpha2) {
                            continue;
                        }
                        rgb2[0] *= g[0];
                        rgb2[1] *= g[1];
                        rgb2[2] *= g[2];
                        let lum1 = luma_linear(rgb2);
                        diff_sum += (lum0 - lum1).abs();
                        diff_n += 1;
                    }
                    let neighbor_diff = if diff_n > 0 {
                        diff_sum / (diff_n as f32)
                    } else {
                        0.0
                    };

                    // Baseline deterministic cost: gradient + neighbor diff penalty.
                    let mut cost = grad + 0.5 * neighbor_diff;
                    if let Some(deghost) = ctx.deghost {
                        cost += deghost.bias_cost(i, x, y);
                    }
                    if cost < best_cost || (cost == best_cost && (i as u16) < best_label) {
                        best_cost = cost;
                        best_label = i as u16;
                    }
                }

                labels[(y as usize) * (out_w as usize) + (x as usize)] = best_label;
            }
        }

        // Cleanup: connected component reassignment + majority filter.
        // The simple finder ignores seam constraints by design (seam-editing
        // E1: constraints require the optimum seam mode), so pins stay None.
        reassign_small_regions(&mut labels, out_w, out_h, SMALL_REGION_THRESHOLD, None);
        majority_filter(&mut labels, out_w, out_h, MORPHOLOGICAL_KERNEL_SIZE, None);

        Ok(SeamMap::LabelMap {
            width: out_w,
            height: out_h,
            labels,
        })
    }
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
    fn masks_force_label_selection() {
        let w = 32;
        let h = 16;
        let img0 = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([255, 0, 0, 255]),
        ));
        let img1 = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([0, 255, 0, 255]),
        ));
        let images = vec![img0, img1];
        let cameras = vec![cam_identity(50.0), cam_identity(50.0)];

        // Exclude image 0 everywhere.
        let mut masks = BTreeMap::new();
        masks.insert(
            0u32,
            MaskImage::new(w, h, [255, 0, 0].repeat((w * h) as usize)).unwrap(),
        );

        let gains = vec![ImageGain::default(); 2];
        let editor = crate::panorama::EditorState {
            global_yaw_deg: 0.0,
            global_pitch_deg: 0.0,
            global_roll_deg: 0.0,
            projection: crate::types::Projection::Spherical,
            projection_settings: Default::default(),
            crop_rect: None,
            view_offset_u: 0.0,
            view_offset_v: 0.0,
            output_width: 64,
            output_height: 32,
            rectilinear_hfov_deg: Some(90.0),
        };
        let ctx = SeamContext {
            images: &images,
            cameras: &cameras,
            editor: &editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &masks,
            gains: &gains,
            priorities: None,
            seam_params: None,
            localwarp: None,
            deghost: None,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            constraints: None,
        };
        let seam = SimpleSeamFinder.compute_seam(&ctx).unwrap();
        assert_eq!(
            seam.label_at(editor.output_width / 2, editor.output_height / 2),
            1
        );
        assert_eq!(
            seam.label_at(editor.output_width / 2 + 3, editor.output_height / 2),
            1
        );
    }
}
