//! Response curve commands: HDR curve estimation from brackets, storing
//! curve assets, per-image / per-lens-group curve selection, and output
//! color profile selection.

use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::ipc;
use crate::paths;
use crate::services::session::{with_session_edit_response, ProjectStateResponse};
use crate::AppState;

#[derive(Debug, Serialize)]
pub(crate) struct ResponseCurveEstimateResponse {
    bracket_id: String,
    image_ids: Vec<u32>,
    estimate: aurastitch_core::hdr::ResponseCurveEstimateV1,
}

pub(crate) fn parse_response_curve_selection(
    selection_mode: &str,
    asset_id: Option<String>,
) -> Result<aurastitch_core::hdr::ResponseCurveSelectionV1, String> {
    match selection_mode.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(aurastitch_core::hdr::ResponseCurveSelectionV1::Auto),
        "linear" => Ok(aurastitch_core::hdr::ResponseCurveSelectionV1::Linear),
        "explicit" => {
            let asset_id = asset_id
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty())
                .ok_or_else(|| "explicit response-curve selection requires asset_id".to_string())?;
            Ok(aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit { asset_id })
        }
        other => Err(format!("unknown response curve selection: {other}")),
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_estimate_response_curve(
    state: tauri::State<'_, AppState>,
    bracket_id: String,
) -> Result<ResponseCurveEstimateResponse, String> {
    let (project_path, project) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let project_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (project_path, session.project.clone())
    };
    let project_dir = project_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let bracket_id_for_task = bracket_id.clone();
    let image_ids: Vec<u32> = project
        .images
        .iter()
        .filter(|image| image.bracket_id.as_deref() == Some(bracket_id.as_str()))
        .map(|image| image.id)
        .collect();
    // The EMoR estimate decodes the bracket's images and runs the joint
    // fit — long CPU/IO work on spawn_blocking.
    let estimate = tauri::async_runtime::spawn_blocking(move || {
        project
            .estimate_response_curve_for_bracket_id(
                &project_dir,
                &bracket_id_for_task,
                Some(&format!("bracket://{}", bracket_id_for_task)),
                env!("CARGO_PKG_VERSION"),
            )
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("response curve estimate task failed: {e}"))??;
    Ok(ResponseCurveEstimateResponse {
        bracket_id,
        image_ids,
        estimate,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_store_response_curve_asset(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    asset: aurastitch_core::hdr::ResponseCurveAssetV1,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_store_response_curve_asset",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        let mut asset = asset;
        asset.refresh_content_hash();
        asset.validate_basic().map_err(|e| e.to_string())?;

        let mut replaced_ids = Vec::new();
        session.project.response_curves.retain(|curve| {
            let replace_same_id = curve.id == asset.id;
            let replace_same_camera = asset.camera_model_key.is_some()
                && curve.camera_model_key == asset.camera_model_key;
            if replace_same_id || replace_same_camera {
                replaced_ids.push(curve.id.clone());
                false
            } else {
                true
            }
        });
        session.project.response_curves.push(asset.clone());

        for selection in session.project.lens_group_response_curves.values_mut() {
            if let aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit { asset_id } = selection
            {
                if replaced_ids.iter().any(|old_id| old_id == asset_id) {
                    *asset_id = asset.id.clone();
                }
            }
        }
        for selection in session.project.image_response_curves.values_mut() {
            if let aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit { asset_id } = selection
            {
                if replaced_ids.iter().any(|old_id| old_id == asset_id) {
                    *asset_id = asset.id.clone();
                }
            }
        }

        session.project.normalize_for_save();
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_image_response_curve(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    selection_mode: String,
    asset_id: Option<String>,
) -> Result<ProjectStateResponse, String> {
    let selection = parse_response_curve_selection(&selection_mode, asset_id)?;
    with_session_edit_response(&state, |session| {
        if (image_id as usize) >= session.project.images.len() {
            return Err(format!("invalid image_id: {image_id}"));
        }
        if let Some(asset_id) = selection.explicit_asset_id() {
            if session.project.response_curve_by_id(asset_id).is_none() {
                return Err(format!("unknown response curve asset: {asset_id}"));
            }
        }
        match selection {
            aurastitch_core::hdr::ResponseCurveSelectionV1::Auto => {
                session.project.image_response_curves.remove(&image_id);
            }
            other => {
                session
                    .project
                    .image_response_curves
                    .insert(image_id, other);
            }
        }
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_lens_group_response_curve(
    state: tauri::State<'_, AppState>,
    lens_group_id: String,
    selection_mode: String,
    asset_id: Option<String>,
) -> Result<ProjectStateResponse, String> {
    let selection = parse_response_curve_selection(&selection_mode, asset_id)?;
    let lens_group_id = lens_group_id.trim().to_string();
    if lens_group_id.is_empty() {
        return Err("lens_group_id must be non-empty".to_string());
    }
    with_session_edit_response(&state, |session| {
        let has_group = session
            .project
            .images
            .iter()
            .any(|image| image.lens_group_id.as_deref() == Some(lens_group_id.as_str()));
        if !has_group {
            return Err(format!("unknown lens_group_id: {lens_group_id}"));
        }
        if let Some(asset_id) = selection.explicit_asset_id() {
            if session.project.response_curve_by_id(asset_id).is_none() {
                return Err(format!("unknown response curve asset: {asset_id}"));
            }
        }
        match selection {
            aurastitch_core::hdr::ResponseCurveSelectionV1::Auto => {
                session
                    .project
                    .lens_group_response_curves
                    .remove(lens_group_id.as_str());
            }
            other => {
                session
                    .project
                    .lens_group_response_curves
                    .insert(lens_group_id.clone(), other);
            }
        }
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_output_color_profiles(
    state: tauri::State<'_, AppState>,
    ldr_profile: Option<String>,
    hdr_profile: Option<String>,
) -> Result<ProjectStateResponse, String> {
    let normalize = |value: Option<String>| {
        value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let ldr_profile = normalize(ldr_profile);
    let hdr_profile = normalize(hdr_profile);

    with_session_edit_response(&state, |session| {
        session.project.output.ldr_profile = ldr_profile.clone();
        session.project.output.hdr_profile = hdr_profile.clone();
        session
            .project
            .validate_basic()
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

/// "Blend planes" output toggle:
/// persists `output.blend_planes` on the project. The Create flow honors the
/// flag when writing the main output; DNG output is rejected by project
/// validation (and again at create time).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_output_blend_planes(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.output.blend_planes = enabled;
        // The two plane flags name the SAME `<stem>_exposure_<n>.tif` files in
        // two formats — one wins. Turning the HDR flag on retires the LDR one.
        if enabled {
            session.project.output.hdr_blend_planes = false;
        }
        session
            .project
            .validate_basic()
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

/// "HDR blend planes":
/// persists `output.hdr_blend_planes` — the Create flow then renders each
/// exposure group's composite in scene-linear f32 and writes the same
/// `<stem>_exposure_<n>.tif` names as 32-bit-float radiance TIFFs. Mutually
/// exclusive with the LDR flag (same files, one format; the LDR flag is
/// retired when this one turns on).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_output_hdr_blend_planes(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.output.hdr_blend_planes = enabled;
        if enabled {
            session.project.output.blend_planes = false;
        }
        session
            .project
            .validate_basic()
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

/// "Merge the blend planes using:":
/// persists `photometric.hdr_merge_using`. `None` (the serialized-skip
/// default) keeps the HDR planes as output-only artifacts; a mode activates
/// the blend-then-merge main-output consumption. Project validation rejects
/// the mode without `output.hdr_blend_planes` or alongside a bracket
/// pre-merge (`hdr_workflow != none`).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_photometric_hdr_merge_using(
    state: tauri::State<'_, AppState>,
    mode: Option<String>,
) -> Result<ProjectStateResponse, String> {
    let parsed = match mode.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        None => None,
        Some("true_hdr") => Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr),
        Some("exposure_fusion") => Some(aurastitch_core::hdr::HdrMergeUsing::ExposureFusion),
        Some(other) => {
            return Err(format!(
                "unknown hdr_merge_using mode '{other}' (expected true_hdr or exposure_fusion)"
            ))
        }
    };
    with_session_edit_response(&state, |session| {
        session.project.photometric.hdr_merge_using = parsed;
        session
            .project
            .validate_basic()
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}
