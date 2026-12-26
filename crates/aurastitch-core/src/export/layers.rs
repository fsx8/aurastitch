use std::collections::BTreeMap;

use image::DynamicImage;

use crate::{
    photometric::exposure::ImageGain,
    render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output, world_direction_for_output_f64,
        world_direction_for_output_with_editor, world_direction_for_output_with_editor_f64,
        MaskImage,
    },
    types::CameraPose,
    Error,
};

fn gain_or_1(gains: &[ImageGain], idx: usize) -> [f32; 3] {
    gains
        .get(idx)
        .filter(|g| g.enabled)
        .map(|g| g.gain_rgb)
        .unwrap_or([1.0, 1.0, 1.0])
}

fn mask_value_or_1(
    masks: &BTreeMap<u32, MaskImage>,
    idx: usize,
    img_w: u32,
    img_h: u32,
    x: f64,
    y: f64,
) -> Result<f64, Error> {
    let Some(m) = masks.get(&(idx as u32)) else {
        return Ok(1.0);
    };
    if m.width != img_w || m.height != img_h {
        return Err(Error::InvalidControlPoints {
            message: format!(
                "mask size mismatch for image {idx}: mask {}x{} image {img_w}x{img_h}",
                m.width, m.height
            ),
        });
    }
    Ok(m.sample_nearest(x, y))
}

#[allow(clippy::too_many_arguments)]
pub fn render_warped_layer_linear_rgba(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    input_decode: crate::color::InputDecodePolicy,
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    plane_axis: &str,
    image_idx: usize,
    out_w: u32,
    out_h: u32,
) -> Result<Vec<f32>, Error> {
    let n = images.len().min(cameras.len());
    if image_idx >= n {
        return Err(Error::InvalidControlPoints {
            message: "layer image_idx out of range".to_string(),
        });
    }
    if out_w == 0 || out_h == 0 {
        return Err(Error::InvalidControlPoints {
            message: "output size must be non-zero".to_string(),
        });
    }

    let rgba: Vec<image::RgbaImage> = images.iter().take(n).map(|i| i.to_rgba8()).collect();
    let rots: Vec<nalgebra::Matrix3<f64>> =
        cameras.iter().take(n).map(camera_rotation_matrix).collect();
    let dims: Vec<(u32, u32)> = rgba.iter().map(|img| img.dimensions()).collect();

    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();
    let legacy_view = editor.global_yaw_deg == 0.0
        && editor.global_pitch_deg == 0.0
        && editor.global_roll_deg == 0.0
        && editor.crop_rect.is_none()
        && editor.projection != crate::types::Projection::Rectilinear;
    let has_localwarp = localwarp.is_some_and(|lw| !lw.is_empty());

    let (img_w, img_h) = dims[image_idx];
    let g = gain_or_1(gains, image_idx);

    let mut out = vec![0.0f32; (out_w as usize) * (out_h as usize) * 4];
    for y in 0..out_h {
        for x in 0..out_w {
            let wdir = if has_localwarp {
                let (dx, dy) = localwarp
                    .and_then(|lw| lw.get(image_idx as u32))
                    .map(|m| m.disp_at(x as f64, y as f64))
                    .unwrap_or((0.0, 0.0));
                let xf = (x as f64) + dx;
                let yf = (y as f64) + dy;
                if legacy_view {
                    world_direction_for_output_f64(editor.projection, out_w, out_h, xf, yf)
                } else {
                    world_direction_for_output_with_editor_f64(editor, &rot_inv, xf, yf)
                }
            } else if legacy_view {
                world_direction_for_output(editor.projection, out_w, out_h, x, y)
            } else {
                world_direction_for_output_with_editor(editor, &rot_inv, x, y)
            };

            let Some((sx, sy)) = project_world_dir_to_pixel(
                &rots[image_idx],
                &cameras[image_idx],
                img_w,
                img_h,
                wdir,
                plane_axis,
            ) else {
                continue;
            };

            let mv = mask_value_or_1(masks, image_idx, img_w, img_h, sx, sy)?;
            if mv <= 1e-6 {
                continue;
            }

            let mut a = feather_weight(img_w, img_h, sx, sy) * mv;
            if a <= 1e-6 {
                continue;
            }
            a = a.clamp(0.0, 1.0);

            // The layer carries the source's own alpha as coverage —
            // transparent source pixels export as transparent (never opaque
            // black), partial alpha scales the layer alpha exactly once.
            let (mut rgb, src_alpha) = crate::seam::cost::sample_bilinear_linear_rgba_with_decode(
                &rgba[image_idx],
                sx,
                sy,
                input_decode,
            );
            if !crate::sample::alpha_is_coverage(src_alpha) {
                continue;
            }
            a *= f64::from(src_alpha);
            rgb[0] *= g[0];
            rgb[1] *= g[1];
            rgb[2] *= g[2];
            let off = ((y as usize) * (out_w as usize) + (x as usize)) * 4;
            out[off] = rgb[0];
            out[off + 1] = rgb[1];
            out[off + 2] = rgb[2];
            out[off + 3] = a as f32;
        }
    }

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub fn render_patch_layer_linear_rgba(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    color_policy: crate::color::ColorPolicy,
    vignetting: Option<&crate::photometric::vignetting::VignettingResult>,
    gains: &[ImageGain],
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    patch: &crate::patch::Patch,
    plane_axis: &str,
    out_w: u32,
    out_h: u32,
) -> Result<Vec<f32>, Error> {
    let rgba_images: Vec<image::RgbaImage> = images.iter().map(|i| i.to_rgba8()).collect();
    let mut out = vec![0.0f32; (out_w as usize) * (out_h as usize) * 4];

    let tmp_patches = [patch.clone()];
    let external_layers =
        crate::patch::preload_external_layers_for_patches(&tmp_patches).map_err(|e| {
            Error::InvalidControlPoints {
                message: format!("patch preload failed: {e}"),
            }
        })?;
    let external_layers_ref = (!external_layers.is_empty()).then_some(&external_layers);

    let patch_sources: Vec<crate::sample::SampleImage> = rgba_images
        .iter()
        .map(crate::sample::SampleImage::from)
        .collect();
    let ctx = crate::patch::PatchContext {
        images: &patch_sources,
        cameras,
        localwarp,
        editor,
        color_policy,
        vignetting,
        gains,
        plane_axis,
        external_layers: external_layers_ref,
    };

    crate::patch::apply_patches_to_tile(&ctx, &tmp_patches, 0, 0, out_w, out_h, &mut out).map_err(
        |e| Error::InvalidControlPoints {
            message: e.to_string(),
        },
    )?;

    // `apply_patches_to_tile` composites with the straight-alpha over
    // operator: over this function's zeroed destination
    // (a_dst = 0, c_dst = 0) the buffer already holds STRAIGHT colors —
    // a_out = w and c_out = c_src, no premultiplied residue — so the old
    // post-hoc `rgb / alpha` un-premultiply is gone (it would now corrupt
    // the straight colors at feathered edges).

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub fn render_warped_layer_rgba8(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    input_decode: crate::color::InputDecodePolicy,
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    plane_axis: &str,
    image_idx: usize,
    out_w: u32,
    out_h: u32,
) -> Result<Vec<u8>, Error> {
    let lin = render_warped_layer_linear_rgba(
        images,
        cameras,
        editor,
        masks,
        gains,
        input_decode,
        localwarp,
        plane_axis,
        image_idx,
        out_w,
        out_h,
    )?;
    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    for p in 0..(out_w as usize) * (out_h as usize) {
        let si = p * 4;
        let di = p * 4;
        let rgb = [lin[si], lin[si + 1], lin[si + 2]];
        let enc = crate::color::ColorPolicy::default().encode_linear_rgb_to_u8(rgb);
        out[di] = enc[0];
        out[di + 1] = enc[1];
        out[di + 2] = enc[2];
        out[di + 3] = (lin[si + 3].clamp(0.0, 1.0) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::InMemoryTiledOutput;

    #[test]
    fn layer_render_has_nonzero_alpha_for_visible_pixels() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([200, 10, 10, 255]),
        ));
        let images = vec![img];
        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 40.0,
            lens: Some(
                crate::lens::LensParams::from_image_size_default(32, 16).with_focal_px(40.0),
            ),
            ca: None,
            translation: None,
        };
        let cameras = vec![cam];
        let editor = crate::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            ..Default::default()
        };
        let out = render_warped_layer_rgba8(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &[ImageGain::default()],
            crate::color::InputDecodePolicy::AssumeSRGB,
            None,
            "z",
            0,
            64,
            32,
        )
        .unwrap();
        assert_eq!(out.len(), 64 * 32 * 4);
        assert!(out.iter().skip(3).step_by(4).any(|a| *a > 0));
    }

    #[test]
    fn layer_linear_alpha_bounds() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([200, 10, 10, 255]),
        ));
        let images = vec![img];
        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 40.0,
            lens: Some(
                crate::lens::LensParams::from_image_size_default(32, 16).with_focal_px(40.0),
            ),
            ca: None,
            translation: None,
        };
        let cameras = vec![cam];
        let editor = crate::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            ..Default::default()
        };
        let lin = render_warped_layer_linear_rgba(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &[ImageGain::default()],
            crate::color::InputDecodePolicy::AssumeSRGB,
            None,
            "z",
            0,
            64,
            32,
        )
        .unwrap();
        assert_eq!(lin.len(), 64 * 32 * 4);
        assert!(lin
            .iter()
            .skip(3)
            .step_by(4)
            .all(|a| *a >= 0.0 && *a <= 1.0));
    }

    #[test]
    fn feather_recomposite_matches_final_render_for_two_identical_views() {
        let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([255, 0, 0, 255]),
        ));
        let green = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([0, 255, 0, 255]),
        ));
        let images = vec![red, green];
        let cameras = vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 40.0,
                lens: Some(
                    crate::lens::LensParams::from_image_size_default(32, 16).with_focal_px(40.0),
                ),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 40.0,
                lens: Some(
                    crate::lens::LensParams::from_image_size_default(32, 16).with_focal_px(40.0),
                ),
                ca: None,
                translation: None,
            },
        ];
        let editor = crate::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            ..Default::default()
        };
        let policy = crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb");
        let params = crate::final_render_quality::QualityRenderParams {
            render_threads:
                crate::final_render_quality::QualityRenderParams::default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: editor.clone(),
            masks: BTreeMap::new(),
            mask_behavior: crate::final_render_quality::MaskBehavior::Transparent,
            tile_size: 64,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: crate::final_render_quality::SeamEnable::Off,
            seam_mode: crate::final_render_quality::SeamMode::Simple,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: crate::final_render_quality::BlendMode::Feather,
            multiband_levels: None,
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: policy,
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        };
        let exp = crate::photometric::exposure::ExposureResult {
            gains: vec![ImageGain::default(), ImageGain::default()],
            warnings: Vec::new(),
            edges_used: Vec::new(),
        };

        let mut out = InMemoryTiledOutput::default();
        crate::final_render_quality::render_quality_to_output(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &params,
            &mut out,
            Some(&exp),
            None,
            None,
        )
        .unwrap();
        let img = out.into_image_rgba8().unwrap();
        let cx = img.width() / 2;
        let cy = img.height() / 2;
        let out_px = img.get_pixel(cx, cy).0;

        let l0 = render_warped_layer_linear_rgba(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &exp.gains,
            policy.input_decode,
            None,
            "z",
            0,
            img.width(),
            img.height(),
        )
        .unwrap();
        let l1 = render_warped_layer_linear_rgba(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &exp.gains,
            policy.input_decode,
            None,
            "z",
            1,
            img.width(),
            img.height(),
        )
        .unwrap();

        let p = (cy as usize) * (img.width() as usize) + (cx as usize);
        let i = p * 4;
        let a0 = l0[i + 3] as f32;
        let a1 = l1[i + 3] as f32;
        assert!(a0 > 0.0 && a1 > 0.0);
        let denom = (a0 + a1).max(1e-6);
        let rgb = [
            (l0[i] * a0 + l1[i] * a1) / denom,
            (l0[i + 1] * a0 + l1[i + 1] * a1) / denom,
            (l0[i + 2] * a0 + l1[i + 2] * a1) / denom,
        ];
        let enc = policy.encode_linear_rgb_to_u8(rgb);
        assert!((enc[0] as i32 - out_px[0] as i32).abs() <= 1);
        assert!((enc[1] as i32 - out_px[1] as i32).abs() <= 1);
    }
}
