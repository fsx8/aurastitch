//! Non-destructive patch commands: add/update/reorder/remove patches, the
//! annotation document, patch mask painting and previews, the nadir patch
//! helper, and the vignetting curve preview.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::ipc;
use crate::services::preview::{encode_png, encode_preview_frame_bytes, get_cached_artifacts};
use crate::services::session::{
    apply_edit, maybe_autosave, session_response, with_session_edit_response, ProjectStateResponse,
};
use crate::AppState;

fn bracket_old_to_merged_index_map(
    project: &aurastitch_project::AuraProjectV1,
) -> BTreeMap<u32, u32> {
    let mut groups: std::collections::BTreeMap<String, Vec<usize>> =
        std::collections::BTreeMap::new();
    let mut no_bracket: Vec<Vec<usize>> = Vec::new();
    for (idx, img) in project.images.iter().enumerate() {
        if let Some(bid) = img.bracket_id.as_ref() {
            groups.entry(bid.clone()).or_default().push(idx);
        } else {
            no_bracket.push(vec![idx]);
        }
    }
    let mut result: Vec<Vec<usize>> = groups.into_values().collect();
    for g in &mut result {
        g.sort();
    }
    result.extend(no_bracket);
    result.sort_by_key(|g| g[0]);

    let mut map = BTreeMap::new();
    for (merged_idx, group) in result.iter().enumerate() {
        for &old_idx in group {
            map.insert(old_idx as u32, merged_idx as u32);
        }
    }
    map
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_reorder_patches(
    state: tauri::State<'_, AppState>,
    new_ids: Vec<String>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let mut patch_map: BTreeMap<String, aurastitch_core::patch::Patch> = session
            .project
            .patches
            .drain(..)
            .map(|p| (p.id.clone(), p))
            .collect();

        let mut new_patches = Vec::with_capacity(new_ids.len());
        for (idx, id) in new_ids.into_iter().enumerate() {
            if let Some(mut patch) = patch_map.remove(&id) {
                patch.priority = idx as i32;
                new_patches.push(patch);
            }
        }
        // Add back any patches not mentioned in new_ids (shouldn't happen if UI is correct).
        for (_id, patch) in patch_map {
            new_patches.push(patch);
        }
        session.project.patches = new_patches;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_add_patch(
    state: tauri::State<'_, AppState>,
    patch: aurastitch_core::patch::Patch,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        validate_project_patch(&session.project, &patch)?;
        session.project.patches.push(patch);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_update_patch(
    state: tauri::State<'_, AppState>,
    patch: aurastitch_core::patch::Patch,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        validate_project_patch(&session.project, &patch)?;
        if let Some(p) = session
            .project
            .patches
            .iter_mut()
            .find(|p| p.id == patch.id)
        {
            *p = patch;
            session.dirty = true;
            Ok(())
        } else {
            Err(format!("patch not found: {}", patch.id))
        }
    })
}

fn validate_project_patch(
    project: &aurastitch_project::AuraProjectV1,
    patch: &aurastitch_core::patch::Patch,
) -> Result<(), String> {
    if patch.id.trim().is_empty() {
        return Err("patch id is required".to_string());
    }
    if patch.name.trim().is_empty() {
        return Err("patch name is required".to_string());
    }
    if patch.region.is_empty() {
        return Err("patch region must be non-empty".to_string());
    }
    if !patch.opacity.is_finite() || !(0.0..=1.0).contains(&patch.opacity) {
        return Err("patch opacity must be between 0 and 1".to_string());
    }
    if !patch.feather.is_finite() || patch.feather < 0.0 {
        return Err("patch feather must be non-negative".to_string());
    }

    match &patch.source {
        aurastitch_core::patch::PatchSource::Image { image_id, .. } => {
            if !project.images.iter().any(|image| image.id == *image_id) {
                return Err(format!("patch source image not found: {image_id}"));
            }
        }
        aurastitch_core::patch::PatchSource::Clone {
            source_yaw_deg,
            source_pitch_deg,
            ..
        } => {
            if !source_yaw_deg.is_finite() || !source_pitch_deg.is_finite() {
                return Err("patch clone source coordinates must be finite".to_string());
            }
        }
        aurastitch_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            encoding,
            scale_num,
            scale_den,
            ..
        } => {
            if rgb_path.as_os_str().is_empty() {
                return Err("patch external layer path is required".to_string());
            }
            if encoding != "srgb" && encoding != "linear" {
                return Err("patch external layer encoding must be srgb or linear".to_string());
            }
            if *scale_num == 0 || *scale_den == 0 {
                return Err("patch external layer scale must be non-zero".to_string());
            }
        }
    }

    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_remove_patch(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    patch_id: String,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_remove_patch",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    if !session.project.patches.iter().any(|p| p.id == patch_id) {
        drop(session);
        return session_response(&state);
    }
    apply_edit(&mut session, |session| {
        session.project.patches.retain(|p| p.id != patch_id);
        session.dirty = true;
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_annotations(
    state: tauri::State<'_, AppState>,
    annotations: aurastitch_project::annotations::AnnotationDocumentV1,
) -> Result<ProjectStateResponse, String> {
    annotations
        .validate_basic()
        .map_err(|e| format!("invalid annotations: {e}"))?;
    with_session_edit_response(&state, |session| {
        session.project.editor_ui.annotations = annotations;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_patch_draw_brush(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    patch_id: String,
    cx: u32,
    cy: u32,
    radius: u32,
    value: u8,
    hardness: f64,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_patch_draw_brush",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        if let Some(patch) = session
            .project
            .patches
            .iter_mut()
            .find(|p| p.id == patch_id)
        {
            let mask = patch.mask.get_or_insert_with(|| {
                aurastitch_core::render::MaskImage::new_empty(
                    patch.region.width,
                    patch.region.height,
                )
            });
            // For patches, we use channel 0 (Red) as the mask.
            mask.draw_brush(cx, cy, radius, 0, value, hardness);
            session.dirty = true;
            Ok(())
        } else {
            Err(format!("patch not found: {patch_id}"))
        }
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_patch_get_mask_preview(
    state: tauri::State<'_, AppState>,
    patch_id: String,
    opacity: f64,
) -> Result<tauri::ipc::Response, String> {
    let (project_path, project, mut patch) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let project_path = session
            .project_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled.json"));
        let project = session.project.clone();
        let patch = project
            .patches
            .iter()
            .find(|p| p.id == patch_id)
            .cloned()
            .ok_or_else(|| format!("patch not found: {patch_id}"))?;
        (project_path, project, patch)
    };

    // The whole render half (final-artifacts compute on a cache miss,
    // quality render of the patch region, PNG encode) is long CPU work under
    // the shared pipeline mutex — spawn_blocking + UI-path try_lock.
    let pipeline = state.pipeline.clone();
    let artifact_cache = state.artifact_cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let artifacts = get_cached_artifacts(&pipeline, &artifact_cache, &project_path, &project)?;

        // Remap the patch's image source indices the same way HDR bracket merging would.
        let old_to_merged = bracket_old_to_merged_index_map(&project);
        if let aurastitch_core::patch::PatchSource::Image { image_id, .. } = &mut patch.source {
            if let Some(new_id) = old_to_merged.get(image_id).copied() {
                *image_id = new_id;
            } else {
                patch.enabled = false;
            }
        }

        // Create a mini-editor state for the patch region.
        let mut editor = artifacts.project.editor.clone();
        editor.crop_rect = Some(patch.region);

        let (_out_w, _out_h) = editor.output_size();
        let mut output = aurastitch_core::render::InMemoryTiledOutput::default();

        let color_policy = aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            {
                let ldr_req = artifacts.project.output.requested_ldr_profile();
                aurastitch_core::color::resolve_output_profile(
                    &ldr_req,
                    "png",
                    aurastitch_core::color::OutputPixelKind::Ldr,
                )
                .resolved
            }
            .as_str(),
            artifacts.project.output.input_assume.as_str(),
        );

        let (blend, multiband_levels) = match artifacts.project.photometric.blend.as_str() {
            "feather" | "linear" => (
                aurastitch_core::final_render_quality::BlendMode::Feather,
                None,
            ),
            "gradient" => (
                aurastitch_core::final_render_quality::BlendMode::GradientSeam,
                None,
            ),
            _ => (
                aurastitch_core::final_render_quality::BlendMode::Multiband,
                artifacts.project.photometric.multiband_levels,
            ),
        };

        let params = aurastitch_core::final_render_quality::QualityRenderParams {
            render_threads: aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            editor: editor.clone(),
            masks: artifacts.masks.clone(),
            mask_behavior: match artifacts.project.photometric.mask_behavior.as_str() {
                "seam_only" => aurastitch_core::final_render_quality::MaskBehavior::SeamOnly,
                _ => aurastitch_core::final_render_quality::MaskBehavior::Transparent,
            },
            tile_size: 256,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: match artifacts.project.photometric.seam.as_str() {
                "off" => aurastitch_core::final_render_quality::SeamEnable::Off,
                _ => aurastitch_core::final_render_quality::SeamEnable::On,
            },
            seam_mode: match artifacts.project.photometric.seam_mode.as_str() {
                "graphcut" => aurastitch_core::final_render_quality::SeamMode::GraphCut,
                _ => aurastitch_core::final_render_quality::SeamMode::Simple,
            },
            seam_align: artifacts.project.photometric.seam_align,
            seam_level: artifacts.project.photometric.seam_level,
            seam_params: aurastitch_core::seam::SeamParams {
                priority_weight: artifacts.project.photometric.seam_priority_weight,
                smoothness_weight: artifacts.project.photometric.seam_smoothness_weight,
                levels: artifacts.project.photometric.seam_levels,
                mincut_band: artifacts.project.photometric.seam_mincut_band,
                precision_log2: artifacts.project.photometric.seam_precision,
                init: artifacts.project.photometric.seam_init,
                mask_seam_only: artifacts.project.photometric.mask_behavior == "seam_only",
            },
            priorities: Some(
                artifacts
                    .project
                    .images
                    .iter()
                    .map(|i| i.priority)
                    .collect(),
            ),
            // per-image Blend Priority: only the crossfade
            // (seam finding off) consults it.
            blend_priorities: Some(
                artifacts
                    .project
                    .images
                    .iter()
                    .map(|i| i.blend_priority)
                    .collect::<Vec<_>>(),
            ),
            blend,
            multiband_levels,
            feather_radius: artifacts.project.photometric.feather_radius,
            // ADR-0012: match the main render's blend decision (auto fusion on
            // high-DR inputs), or patch pixels would tone-mismatch the panorama
            // around them.
            exposure_fusion: aurastitch_core::photometric::high_dr::exposure_fusion_effective(
                artifacts.project.photometric.exposure_fusion,
                artifacts.project.photometric.exposure_fusion_auto,
                &artifacts.images,
            ),
            // same project-bound fusion params as the main render
            // (pipeline pattern), or patch pixels would diverge from it.
            exposure_fusion_sigma: artifacts.project.photometric.exposure_fusion_sigma,
            exposure_fusion_algorithm: artifacts.project.photometric.exposure_fusion_algorithm,
            exposure_fusion_single: artifacts.project.fusion_single_effective(),
            zero_overlap: artifacts.project.photometric.zero_overlap,
            color_policy,
            view_transform: aurastitch_core::color::ViewTransform::None,
            localwarp: artifacts.localwarp.clone(),
            hole_fill: aurastitch_core::fill::HoleFillParams {
                mode: match artifacts.project.photometric.hole_fill.as_str() {
                    "diffuse" => aurastitch_core::fill::HoleFillMode::Diffuse,
                    _ => aurastitch_core::fill::HoleFillMode::Off,
                },
                iterations: artifacts.project.photometric.hole_fill_iterations,
                max_area: artifacts.project.photometric.hole_fill_max_area,
            },
            vignetting: artifacts.vignetting.clone(),
            viewpoint_plane_axis: artifacts
                .project
                .optimize
                .as_ref()
                .map(|o| o.viewpoint_plane_axis.clone())
                .unwrap_or_else(|| "z".to_string()),
            parallax: artifacts.project.parallax.clone(),
            // Important: we include the current patch in the render parameters so it's applied on top of the panorama.
            patches: vec![patch.clone()],
            tonemap: match artifacts.project.photometric.hdr_workflow {
                aurastitch_core::hdr::HdrWorkflow::MergeToHdr => {
                    Some(artifacts.project.photometric.tonemap.sanitized())
                }
                aurastitch_core::hdr::HdrWorkflow::ExposureFusion
                | aurastitch_core::hdr::HdrWorkflow::None => None,
            },
            tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
            dither: aurastitch_core::dither::DitherMode::Off,
        };

        // Render ONLY the patch region.
        aurastitch_core::final_render_quality::render_quality_to_output_filtered(
            &artifacts.images,
            &artifacts.cameras,
            &editor,
            &artifacts.masks,
            &params,
            &mut output,
            Some(&artifacts.exposure),
            artifacts.seam.as_ref(),
            artifacts.vignetting.as_ref(),
            &|_x, _y, _tw, _th| true,
        )
        .map_err(|e| e.to_string())?;

        let base_img = output.into_image_rgba8().map_err(|e| e.to_string())?;

        let mask = patch.mask.clone().unwrap_or_else(|| {
            aurastitch_core::render::MaskImage::new_empty(patch.region.width, patch.region.height)
        });

        // For patches, we use channel 0 (Red) as mask overlay.
        let overlay_rgba = mask.overlay_rgba(opacity);
        let mut overlay_img = image::RgbaImage::new(mask.width, mask.height);
        for (i, p) in overlay_img.pixels_mut().enumerate() {
            let si = i * 4;
            *p = image::Rgba([
                overlay_rgba[si],
                overlay_rgba[si + 1],
                overlay_rgba[si + 2],
                overlay_rgba[si + 3],
            ]);
        }

        let base_png = encode_png(&image::DynamicImage::ImageRgba8(base_img))?;
        let overlay_png = encode_png(&image::DynamicImage::ImageRgba8(overlay_img))?;

        // Binary IPC envelope: [meta JSON][base PNG][overlay PNG].
        Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
            &serde_json::json!({
                "width": patch.region.width,
                "height": patch.region.height,
            }),
            &[&base_png, &overlay_png],
        )?))
    })
    .await
    .map_err(|e| format!("patch mask preview task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_add_nadir_patch(
    state: tauri::State<'_, AppState>,
    size: u32,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let (pw, ph) = session.project.editor.base_size();
        let patch = aurastitch_core::three60::create_nadir_patch(pw, ph, size);
        session.project.patches.push(patch);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn vignetting_get_preview(
    state: tauri::State<'_, AppState>,
    lens_group_id: String,
) -> Result<tauri::ipc::Response, String> {
    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    let g = session
        .project
        .lens_groups
        .iter()
        .find(|g| g.id == lens_group_id)
        .ok_or_else(|| format!("lens group not found: {lens_group_id}"))?;

    let params = g.vignetting.unwrap_or_default();
    let img = aurastitch_core::photometric::vignetting::render_vignetting_curve_preview(&params);
    let dyn_img = image::DynamicImage::ImageRgba8(img);
    // Pure-image command — the raw PNG bytes are the whole
    // response (the JS invoke resolves to an ArrayBuffer).
    let png = encode_png(&dyn_img)?;
    Ok(tauri::ipc::Response::new(png))
}
