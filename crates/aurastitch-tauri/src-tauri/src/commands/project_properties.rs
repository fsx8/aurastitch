//! Project property setters: per-image flags and overrides, stitch mode and
//! planar settings, photometric/color/optimize/parallax settings, rig and
//! stereo configuration, and control-point assistant options/exclusions.

use std::path::{Path, PathBuf};

use crate::ipc;
use crate::paths;
use crate::services::diag::diag_string;
use crate::services::project::{
    alignment_cfg_from_project, build_exclusion_rects_map, load_global_camera_sensor_db,
    parse_stitch_mode, project_enabled_only_with_mapping,
};
use crate::services::session::{
    apply_edit, maybe_autosave, session_response, with_session_edit_response, ProjectStateResponse,
};
use crate::AppState;

/// Include photos or leave them out. Either answers the question an unplaced
/// photo asks, so its reason goes.
fn include_images(
    project: &mut aurastitch_project::AuraProjectV1,
    ids: &std::collections::BTreeSet<u32>,
    enabled: bool,
) {
    for image in project.images.iter_mut().filter(|i| ids.contains(&i.id)) {
        image.enabled = enabled;
        image.unplaced = None;
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_image_enabled(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        if image_id as usize >= session.project.images.len() {
            return Err(format!("image_id out of range: {image_id}"));
        }
        include_images(&mut session.project, &[image_id].into(), enabled);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_image_viewpoint_correction(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let Some(img) = session.project.images.get_mut(image_id as usize) else {
            return Err(format!("image_id out of range: {image_id}"));
        };
        img.viewpoint_correction = enabled;
        session.dirty = true;
        Ok(())
    })
}

/// Batch variant of `project_set_image_viewpoint_correction`: one IPC round
/// trip and ONE undo entry for a multi-image selection (the per-image loop
/// produced 30 undo steps for 30 images).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_images_viewpoint_correction(
    state: tauri::State<'_, AppState>,
    image_ids: Vec<u32>,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        for id in &image_ids {
            let Some(img) = session.project.images.get_mut(*id as usize) else {
                return Err(format!("image_id out of range: {id}"));
            };
            img.viewpoint_correction = enabled;
        }
        session.dirty = true;
        Ok(())
    })
}

/// Batch include/exclude (Images menu: "Include Only Selected",
/// "Include All But Selected"): one IPC round trip and one undo entry PER
/// call — the frontend issues two calls (two undo entries; the documented
/// interim shape, see the panel's comment) for
/// whole selection. Ids outside the current image range are ignored so the
/// menu command can act on a stale selection safely.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_images_enabled(
    state: tauri::State<'_, AppState>,
    image_ids: Vec<u32>,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    let ids: std::collections::BTreeSet<u32> = image_ids.into_iter().collect();
    with_session_edit_response(&state, |session| {
        include_images(&mut session.project, &ids, enabled);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_add_straighten_constraint(
    state: tauri::State<'_, AppState>,
    constraint: aurastitch_core::types::StraightenConstraint,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let mut constraints = session
            .project
            .straighten_constraints
            .clone()
            .unwrap_or_default();
        constraints.push(constraint);
        session.project.straighten_constraints = Some(constraints);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_clear_straighten_constraints(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_clear_straighten_constraints",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        session.project.straighten_constraints = None;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_image_groups(
    state: tauri::State<'_, AppState>,
    image_ids: Vec<u32>,
    exposure_group: Option<String>,
    wb_group: Option<String>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        for id in image_ids {
            if let Some(img) = session.project.images.get_mut(id as usize) {
                if let Some(ref g) = exposure_group {
                    img.exposure_group_id = if g.is_empty() { None } else { Some(g.clone()) };
                }
                if let Some(ref g) = wb_group {
                    img.wb_group_id = if g.is_empty() { None } else { Some(g.clone()) };
                }
            }
        }
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_image_wb_offsets(
    state: tauri::State<'_, AppState>,
    image_ids: Vec<u32>,
    kelvin_offset: i32,
    tint_offset: f32,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        for id in image_ids {
            if let Some(img) = session.project.images.get_mut(id as usize) {
                img.wb_kelvin_offset = kelvin_offset;
                img.wb_tint_offset = tint_offset;
            }
        }
        session.dirty = true;
        Ok(())
    })
}

/// Manual per-image pose edit (ADR-0006).
///
/// Converts the given Euler degrees into a rotation matrix and writes it into
/// `project.camera_solution.poses[image_id].rotation`, leaving focal length,
/// lens, CA, and translation untouched. Components left as `None` keep their
/// current (decomposed) value. No schema change, no inputs-fingerprint
/// change: the pipeline's existing skip path renders the edited pose without
/// re-solving, and later align/optimize runs seed from the edited poses
/// (`compute_observations_graph`). Callers surface the documented deviation:
/// with non-empty `fixed_images` the pipeline bypasses the stored solution,
/// so edits take effect at the next optimize.
pub(crate) fn set_image_pose_in_project(
    project: &mut aurastitch_project::AuraProjectV1,
    image_id: u32,
    yaw_deg: Option<f64>,
    pitch_deg: Option<f64>,
    roll_deg: Option<f64>,
) -> Result<(), String> {
    for (name, value) in [
        ("yaw_deg", yaw_deg),
        ("pitch_deg", pitch_deg),
        ("roll_deg", roll_deg),
    ] {
        if value.is_some_and(|v| !v.is_finite()) {
            return Err(format!("{name} must be finite"));
        }
    }
    let solution = project
        .camera_solution
        .as_mut()
        .ok_or_else(|| "No camera solution: run Align before editing image poses".to_string())?;
    let pose = solution
        .poses
        .get_mut(&image_id)
        .ok_or_else(|| format!("No solved pose for image {image_id}: run Align first"))?;

    // Decompose the stored matrix, replace the requested channels, recompose.
    // Recomposition reproduces the stored matrix exactly (to f64 rounding) when
    // no channel changes, including at gimbal lock.
    let (cur_yaw, cur_pitch, cur_roll) =
        aurastitch_core::euler::yaw_pitch_roll_deg_from_rotation_matrix(&pose.rotation);
    let yaw = yaw_deg.unwrap_or(cur_yaw);
    let pitch = pitch_deg.unwrap_or(cur_pitch);
    let roll = roll_deg.unwrap_or(cur_roll);
    pose.rotation =
        aurastitch_core::euler::rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_image_pose(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    yaw_deg: Option<f64>,
    pitch_deg: Option<f64>,
    roll_deg: Option<f64>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        set_image_pose_in_project(&mut session.project, image_id, yaw_deg, pitch_deg, roll_deg)?;
        session.dirty = true;
        Ok(())
    })
}

/// Photometric-field mutation helper shared by `project_set_image_photometric`.
/// `None` leaves a field unchanged. The exposure offset is stored
/// as a uniform per-image `exposure_gain_rgb` (gain = 2^stops), the EV column
/// maps to `exposure_value`, WB offsets extend the
/// `project_set_image_wb_offsets` path, the camera-curve selection extends
/// the `image_response_curves` assignment path, and `blend_priority` is the
/// per-image Blend Priority: a relative
/// crossfade share weight (neutral 100) consulted only while seam
/// finding is off — accepted range 0..=10000 keeps the share factor
/// (priority/100) finite and bounded.
// Shared command payload; keeping the independent optional fields preserves IPC compatibility.
#[allow(clippy::too_many_arguments)]
pub(crate) fn set_image_photometric_in_project(
    project: &mut aurastitch_project::AuraProjectV1,
    image_ids: &[u32],
    exposure_offset_stops: Option<f32>,
    exposure_value: Option<f32>,
    kelvin_offset: Option<i32>,
    tint_offset: Option<f32>,
    response_curve: Option<aurastitch_core::hdr::ResponseCurveSelectionV1>,
    blend_priority: Option<u32>,
) -> Result<(), String> {
    if let Some(v) = exposure_offset_stops {
        if !v.is_finite() || v.abs() > 20.0 {
            return Err(format!(
                "exposure_offset_stops must be finite within +-20: {v}"
            ));
        }
    }
    if let Some(v) = exposure_value {
        if !v.is_finite() || v.abs() > 20.0 {
            return Err(format!("exposure_value must be finite within +-20: {v}"));
        }
    }
    if let Some(tint) = tint_offset {
        if !tint.is_finite() || tint.abs() > 100.0 {
            return Err(format!("tint_offset must be finite within +-100: {tint}"));
        }
    }
    if let Some(priority) = blend_priority {
        if priority > 10000 {
            return Err(format!(
                "blend_priority must be within 0..=10000 (neutral 100): {priority}"
            ));
        }
    }
    if let Some(selection) = response_curve.as_ref() {
        if let Some(asset_id) = selection.explicit_asset_id() {
            if project.response_curve_by_id(asset_id).is_none() {
                return Err(format!("unknown response curve asset: {asset_id}"));
            }
        }
    }
    for &image_id in image_ids {
        let Some(img) = project.images.get_mut(image_id as usize) else {
            return Err(format!("image_id out of range: {image_id}"));
        };
        if let Some(stops) = exposure_offset_stops {
            let gain = 2.0f32.powf(stops);
            img.exposure_gain_rgb = Some([gain, gain, gain]);
        }
        if let Some(ev) = exposure_value {
            img.exposure_value = Some(ev);
        }
        if let Some(kelvin) = kelvin_offset {
            img.wb_kelvin_offset = kelvin;
        }
        if let Some(tint) = tint_offset {
            img.wb_tint_offset = tint;
        }
        if let Some(priority) = blend_priority {
            img.blend_priority = priority;
        }
    }
    if let Some(selection) = &response_curve {
        for &image_id in image_ids {
            if (image_id as usize) >= project.images.len() {
                continue; // already reported above
            }
            match selection {
                aurastitch_core::hdr::ResponseCurveSelectionV1::Auto => {
                    project.image_response_curves.remove(&image_id);
                }
                other => {
                    project
                        .image_response_curves
                        .insert(image_id, other.clone());
                }
            }
        }
    }
    Ok(())
}

/// Gives the exposure of the photos back to the automatic matching.
fn clear_exposure_offset_in_project(
    project: &mut aurastitch_project::AuraProjectV1,
    image_ids: &[u32],
) -> Result<(), String> {
    for &image_id in image_ids {
        let img = project
            .images
            .get_mut(image_id as usize)
            .ok_or_else(|| format!("image_id out of range: {image_id}"))?;
        img.exposure_gain_rgb = None;
    }
    Ok(())
}

/// Single per-image photometric edit command backing the Image Parameters
/// columns: exposure offset, EV, white-balance offsets, the
/// camera-curve assignment, and the Blend Priority. `None` arguments leave the
/// field unchanged; `response_curve_mode` "auto" clears the per-image override
/// (falls back to the global camera curve), "linear"/"explicit" assign it.
/// `exposure_automatic` takes a stored exposure offset away.
#[allow(clippy::too_many_arguments)] // one nullable argument per editable column
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_image_photometric(
    state: tauri::State<'_, AppState>,
    image_ids: Vec<u32>,
    exposure_offset_stops: Option<f32>,
    exposure_value: Option<f32>,
    kelvin_offset: Option<i32>,
    tint_offset: Option<f32>,
    response_curve_mode: Option<String>,
    response_curve_asset_id: Option<String>,
    blend_priority: Option<u32>,
    exposure_automatic: Option<bool>,
) -> Result<ProjectStateResponse, String> {
    let response_curve = match response_curve_mode.as_deref() {
        None => None,
        Some(mode) => Some(super::response_curve::parse_response_curve_selection(
            mode,
            response_curve_asset_id,
        )?),
    };
    with_session_edit_response(&state, |session| {
        if exposure_automatic == Some(true) {
            clear_exposure_offset_in_project(&mut session.project, &image_ids)?;
        }
        set_image_photometric_in_project(
            &mut session.project,
            &image_ids,
            exposure_offset_stops,
            exposure_value,
            kelvin_offset,
            tint_offset,
            response_curve,
            blend_priority,
        )?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_image_camera_override(
    state: tauri::State<'_, AppState>,
    image_ids: Vec<u32>,
    override_value: Option<aurastitch_project::CameraMetadataOverrideV1>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let normalized = override_value.filter(|value| !value.is_empty());
        for id in &image_ids {
            let Some(img) = session.project.images.get_mut(*id as usize) else {
                return Err(format!("image_id out of range: {id}"));
            };
            img.camera_metadata_override = normalized.clone();
        }
        aurastitch_project::resolve_project_camera_metadata(
            &mut session.project,
            &load_global_camera_sensor_db()?,
            Some(&image_ids),
            aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
        )
        .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_lens_group_camera_override(
    state: tauri::State<'_, AppState>,
    lens_group_id: String,
    override_value: Option<aurastitch_project::CameraMetadataOverrideV1>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let normalized = override_value.filter(|value| !value.is_empty());
        if lens_group_id.trim().is_empty() {
            return Err("lens_group_id must be non-empty".to_string());
        }
        match normalized {
            Some(value) => {
                session
                    .project
                    .lens_group_camera_overrides
                    .insert(lens_group_id.clone(), value);
            }
            None => {
                session
                    .project
                    .lens_group_camera_overrides
                    .remove(&lens_group_id);
            }
        }
        aurastitch_project::resolve_project_camera_metadata(
            &mut session.project,
            &load_global_camera_sensor_db()?,
            None,
            aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
        )
        .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_reapply_camera_metadata(
    state: tauri::State<'_, AppState>,
    image_ids: Option<Vec<u32>>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        aurastitch_project::resolve_project_camera_metadata(
            &mut session.project,
            &load_global_camera_sensor_db()?,
            image_ids.as_deref(),
            aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
        )
        .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_metadata_placement_project_enabled(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.metadata_placement.enabled = enabled;
        session.dirty = true;
        Ok(())
    })
}

/// ADR-0017 auto-level opt-out ("level horizon"): toggles
/// `metadata_placement.auto_level`. The field is part of the camera-solution
/// inputs fingerprint, so flipping it invalidates any stored solution and the
/// next align/render re-solves — exactly the documented semantics of the
/// surrounding placement switches.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_metadata_placement_auto_level(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.metadata_placement.auto_level = enabled;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_metadata_placement_level_from_lines(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.metadata_placement.level_from_lines = enabled;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_metadata_placement_already_positioned_mode(
    state: tauri::State<'_, AppState>,
    mode: aurastitch_project::MetadataPlacementModeV1,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.metadata_placement.already_positioned_mode = mode;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_metadata_placement_image_enabled(
    state: tauri::State<'_, AppState>,
    image_ids: Vec<u32>,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        for image_id in image_ids {
            let entry = session
                .project
                .metadata_placement
                .images
                .entry(image_id)
                .or_default();
            entry.enabled = enabled;
        }
        session.dirty = true;
        Ok(())
    })
}

/// Metadata panel: the output-metadata switches —
/// whether GPS / orientation data is embedded into exports, and the output
/// resolution in ppi. `null` clears a field back to the default (`None`) so
/// the panel can send the full triple each time. Export application of the
/// two flags is additive: `None` keeps the historical embed-when-present
/// behavior (byte-identical outputs for existing projects).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn metadata_set_output(
    state: tauri::State<'_, AppState>,
    use_source_gps: Option<bool>,
    use_source_orientation: Option<bool>,
    resolution_ppi: Option<f32>,
) -> Result<ProjectStateResponse, String> {
    if let Some(ppi) = resolution_ppi {
        if !ppi.is_finite() || ppi <= 0.0 {
            return Err("resolution_ppi must be finite and > 0".to_string());
        }
    }
    with_session_edit_response(&state, |session| {
        session.project.metadata.use_source_gps = use_source_gps;
        session.project.metadata.use_source_orientation = use_source_orientation;
        session.project.metadata.resolution_ppi = resolution_ppi;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_auto_detect_brackets(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    // Acquire the pipeline with try_lock BEFORE taking the session lock.
    // Two fixes in one: a UI-path command no longer parks on a job-held
    // pipeline mutex, and the old session->pipeline acquisition order (which
    // inverted the job's pipeline->session order at align completion) is gone.
    // auto-detect uses project metadata only; no disk I/O beyond what the
    // project already holds, so the hold is brief.
    let pipeline = state
        .pipeline
        .try_lock()
        .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;

    apply_edit(&mut session, |session| {
        let _ = pipeline
            .auto_detect_brackets(&mut session.project)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_control_point_assistant(
    state: tauri::State<'_, AppState>,
    exclude_from_mask_red: Option<bool>,
    mask_red_threshold: Option<u8>,
    missing_pairs_cap: Option<u32>,
    sensitivity_preset: Option<String>,
    generator_plugin: Option<String>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        if let Some(v) = exclude_from_mask_red {
            session
                .project
                .control_point_assistant
                .exclude_from_mask_red = v;
        }
        if let Some(v) = mask_red_threshold {
            session.project.control_point_assistant.mask_red_threshold = v;
        }
        if let Some(v) = missing_pairs_cap {
            session.project.control_point_assistant.missing_pairs_cap = v.max(1);
        }
        if let Some(v) = sensitivity_preset {
            session.project.control_point_assistant.sensitivity_preset = v;
        }
        if let Some(v) = generator_plugin {
            let trimmed = v.trim();
            session.project.control_point_assistant.generator_plugin = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
        }
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_cp_exclusion_rects(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    rects: Vec<aurastitch_project::ExclusionRectV1>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        if (image_id as usize) >= session.project.images.len() {
            return Err(format!("invalid image_id: {image_id}"));
        }

        let mut cleaned: Vec<aurastitch_project::ExclusionRectV1> = Vec::new();
        let mut used: std::collections::BTreeSet<(u32, u32, u32, u32)> =
            std::collections::BTreeSet::new();
        for r in rects {
            if r.w == 0 || r.h == 0 {
                continue;
            }
            let _ =
                r.x.checked_add(r.w)
                    .ok_or_else(|| "exclusion rect x+w overflows u32".to_string())?;
            let _ =
                r.y.checked_add(r.h)
                    .ok_or_else(|| "exclusion rect y+h overflows u32".to_string())?;
            if used.insert((r.x, r.y, r.w, r.h)) {
                cleaned.push(r);
            }
        }
        cleaned.sort_by_key(|a| (a.x, a.y, a.w, a.h));

        if cleaned.is_empty() {
            session
                .project
                .control_point_assistant
                .exclusion_rects
                .remove(&image_id);
        } else {
            session
                .project
                .control_point_assistant
                .exclusion_rects
                .insert(image_id, cleaned);
        }

        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_clear_cp_exclusion_rects(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_clear_cp_exclusion_rects",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        if (image_id as usize) >= session.project.images.len() {
            return Err(format!("invalid image_id: {image_id}"));
        }
        session
            .project
            .control_point_assistant
            .exclusion_rects
            .remove(&image_id);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_remove_cp_exclusion_rect(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    idx: u32,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_remove_cp_exclusion_rect",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        if (image_id as usize) >= session.project.images.len() {
            return Err(format!("invalid image_id: {image_id}"));
        }
        let Some(v) = session
            .project
            .control_point_assistant
            .exclusion_rects
            .get_mut(&image_id)
        else {
            return Ok(());
        };
        let i = idx as usize;
        if i < v.len() {
            v.remove(i);
        }
        if v.is_empty() {
            session
                .project
                .control_point_assistant
                .exclusion_rects
                .remove(&image_id);
        }
        session.dirty = true;
        Ok(())
    })
}

#[derive(Debug, Clone, serde::Deserialize)]
pub(crate) struct CpPairArg {
    i: u32,
    j: u32,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn cp_assistant_analyze(
    state: tauri::State<'_, AppState>,
    cap: Option<u32>,
) -> Result<aurastitch_core::alignment::assistant::ControlPointAssistantReportV1, String> {
    let (project_path, project) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (proj_path, session.project.clone())
    };

    let (enabled, old_to_new, new_to_old) = project_enabled_only_with_mapping(&project);
    let enabled_image_count = enabled.images.len();
    // Image loading + full feature detection/matching are long CPU/IO
    // work — run the heavy half on spawn_blocking.
    let (report_raw, _cap_for_report) = {
        let cap_cfg = cap
            .or(Some(enabled.control_point_assistant.missing_pairs_cap))
            .unwrap_or(200)
            .max(1);
        let cap_out = cap;
        let report = tauri::async_runtime::spawn_blocking(move || {
            let project_dir = project_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let (images, masks, _sensor_clip_levels) =
                aurastitch_pipeline::load_images_and_masks(&project_dir, &enabled)
                    .map_err(|e| diag_string("cp_assistant_analyze.load_images_and_masks", e))?;

            let mut cfg = alignment_cfg_from_project(&enabled, false);
            // the missing-pairs report is capped at 200
            // overlapping pairs. 200 is also the desktop fallback when the
            // project predates the assistant settings (the schema default
            // applies on top of this only for freshly created projects
            // without the field).
            cfg.assistant.missing_pairs_cap = cap_cfg;

            let rects = build_exclusion_rects_map(&enabled);
            let pipe = aurastitch_core::alignment::AlignmentPipeline::new(cfg);
            let res = pipe
                .align_images_with_masks(&images, None, Some(&masks), Some(&rects))
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(res.report.control_point_assistant)
        })
        .await
        .map_err(|e| format!("cp assistant analyze task failed: {e}"))??;
        (report, cap_out)
    };
    let mut report = report_raw.unwrap_or(
        aurastitch_core::alignment::assistant::ControlPointAssistantReportV1 {
            version: 1,
            total_pairs_considered: 0,
            missing_pairs_cap: 0,
            missing_pairs: Vec::new(),
        },
    );

    // Map indices back to the original project image ids.
    for mp in &mut report.missing_pairs {
        let i_new = mp.image_i as usize;
        let j_new = mp.image_j as usize;
        if let (Some(&i_old), Some(&j_old)) = (new_to_old.get(i_new), new_to_old.get(j_new)) {
            mp.image_i = i_old;
            mp.image_j = j_old;
        }
    }
    // Also restore the original cap value if caller didn't override.
    if cap.is_none() {
        report.missing_pairs_cap = project.control_point_assistant.missing_pairs_cap;
    }

    // Retain a bit of mapping context in logs for diagnostics.
    tracing::debug!(
        "cp_assistant_analyze: enabled_images={} mapping_size={}",
        enabled_image_count,
        old_to_new.len()
    );

    Ok(report)
}

fn cp_key_v1(i: u32, j: u32, pi: [f64; 2], pj: [f64; 2]) -> (u32, u32, i32, i32, i32, i32) {
    if i <= j {
        (
            i,
            j,
            pi[0].round() as i32,
            pi[1].round() as i32,
            pj[0].round() as i32,
            pj[1].round() as i32,
        )
    } else {
        (
            j,
            i,
            pj[0].round() as i32,
            pj[1].round() as i32,
            pi[0].round() as i32,
            pi[1].round() as i32,
        )
    }
}

fn unique_id_deterministic(base: &str, used: &std::collections::BTreeSet<String>) -> String {
    if !used.contains(base) {
        return base.to_string();
    }
    let mut n = 2u32;
    loop {
        let cand = format!("{base}_{n}");
        if !used.contains(&cand) {
            return cand;
        }
        n = n.saturating_add(1);
    }
}

/// `cp_assistant_regenerate` — run the configured control-point generator
/// (plugin when `control_point_assistant.generator_plugin` is set, the
/// built-in deterministic matcher otherwise) and append the generated points
/// for the requested pairs to the session project (deduped, deterministic,
/// one undoable edit). An EMPTY `pairs` list means "all overlapping pairs"
/// (Generate ▸ All Overlapping Images); explicit pairs (Generate ▸ in
/// Selected Images) are matched into the enabled-only index space first.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn cp_assistant_regenerate(
    state: tauri::State<'_, AppState>,
    pairs: Vec<CpPairArg>,
) -> Result<ProjectStateResponse, String> {
    let (project_path, project) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (proj_path, session.project.clone())
    };
    let (enabled, old_to_new, new_to_old) = project_enabled_only_with_mapping(&project);

    // Map requested pairs into the enabled-only index space. An EMPTY request
    // means "all overlapping pairs": the alignment/plugin generator decides
    // which pairs produce points (Generate ▸ All Overlapping
    // Images previously derived its pair list from the match-failure report,
    // so on any project with a healthy match graph it silently generated
    // nothing).
    let mut selected_new: std::collections::BTreeSet<(u32, u32)> =
        std::collections::BTreeSet::new();
    for p in &pairs {
        let Some(&ni) = old_to_new.get(&p.i) else {
            continue;
        };
        let Some(&nj) = old_to_new.get(&p.j) else {
            continue;
        };
        let a = ni.min(nj);
        let b = ni.max(nj);
        if a != b {
            selected_new.insert((a, b));
        }
    }

    let select_all = pairs.is_empty();
    if !select_all && selected_new.is_empty() {
        return Err("no selected pairs are available (check enabled images)".to_string());
    }
    let selected_new_for_gen = selected_new.clone();

    // The generation half (image loading + full matching, or the plugin
    // generator under the shared pipeline mutex) runs on spawn_blocking. The
    // plugin path acquires the pipeline with the UI-path try_lock policy.
    let pipeline = state.pipeline.clone();
    let new_pairs: Vec<(u32, u32, [f64; 2], [f64; 2])> =
        tauri::async_runtime::spawn_blocking(move || {
            let project_dir = project_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let (images, masks, _sensor_clip_levels) =
                aurastitch_pipeline::load_images_and_masks(&project_dir, &enabled).map_err(
                    |e| diag_string("cp_assistant_regenerate.load_images_and_masks", e),
                )?;

            let pair_selected = |key: (u32, u32)| {
                select_all || selected_new_for_gen.contains(&key)
            };

            // Collect new control point pairs for selected pairs (in original
            // project image id space).
            let mut new_pairs: Vec<(u32, u32, [f64; 2], [f64; 2])> = Vec::new();
            if let Some(plugin_id) = enabled.control_point_assistant.generator_plugin.as_deref() {
                // Empty request = all overlapping pairs (the plugin's own scope).
                let requested_pairs: Vec<(u32, u32)> =
                    selected_new_for_gen.iter().copied().collect();
                let mut pipeline = pipeline
                    .try_lock()
                    .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
                let out = pipeline
                    .generate_control_points_with_plugin(
                        &project_path,
                        &enabled,
                        plugin_id,
                        &requested_pairs,
                    )
                    .map_err(|e| e.to_string())?;
                match out.control_points {
                    aurastitch_core::control_points::ControlPoints::V1(v1) => {
                        for cp in v1.points {
                            let key =
                                (cp.image_i.min(cp.image_j), cp.image_i.max(cp.image_j));
                            if !pair_selected(key) {
                                continue;
                            }
                            let Some(&i_old) = new_to_old.get(cp.image_i as usize) else {
                                continue;
                            };
                            let Some(&j_old) = new_to_old.get(cp.image_j as usize) else {
                                continue;
                            };
                            new_pairs.push((i_old, j_old, cp.point_i, cp.point_j));
                        }
                    }
                    aurastitch_core::control_points::ControlPoints::V2(_) => {
                        return Err(
                            "control-point generator returned V2 control points; desktop regeneration currently expects pairwise V1 points".to_string(),
                        );
                    }
                }
            } else {
                let cfg = alignment_cfg_from_project(&enabled, false);
                let rects = build_exclusion_rects_map(&enabled);
                let pipe = aurastitch_core::alignment::AlignmentPipeline::new(cfg);
                let res = pipe
                    .align_images_with_masks(&images, None, Some(&masks), Some(&rects))
                    .map_err(|e| e.to_string())?;

                for cp in &res.control_points {
                    let key = (cp.image_i.min(cp.image_j), cp.image_i.max(cp.image_j));
                    if !pair_selected(key) {
                        continue;
                    }
                    let Some(&i_old) = new_to_old.get(cp.image_i as usize) else {
                        continue;
                    };
                    let Some(&j_old) = new_to_old.get(cp.image_j as usize) else {
                        continue;
                    };
                    new_pairs.push((
                        i_old,
                        j_old,
                        [cp.x_i as f64, cp.y_i as f64],
                        [cp.x_j as f64, cp.y_j as f64],
                    ));
                }
            }
            Ok::<_, String>(new_pairs)
        })
        .await
        .map_err(|e| format!("cp assistant regenerate task failed: {e}"))??;

    if new_pairs.is_empty() {
        return Err("no new control points were generated for the requested pairs".to_string());
    }

    // Apply to the live project (deduped, deterministic).
    with_session_edit_response(&state, |session| {
        use aurastitch_core::control_points::{
            ControlPoint, ControlPoint2D, ControlPoints, ControlPointsV1, ImageRef,
        };

        let use_v2 = matches!(
            session.project.control_points.as_ref(),
            Some(ControlPoints::V2(_))
        );

        if !use_v2 {
            // Existing keys for dedup (V1).
            let mut existing: std::collections::BTreeSet<(u32, u32, i32, i32, i32, i32)> =
                std::collections::BTreeSet::new();
            if let Some(ControlPoints::V1(v1)) = session.project.control_points.as_ref() {
                for cp in &v1.points {
                    existing.insert(cp_key_v1(cp.image_i, cp.image_j, cp.point_i, cp.point_j));
                }
            }

            let mut filtered: Vec<ControlPoint> = Vec::new();
            for (i, j, pi, pj) in new_pairs {
                let cp = ControlPoint {
                    id: None,
                    image_i: i,
                    image_j: j,
                    point_i: pi,
                    point_j: pj,
                    enabled: Some(true),
                    weight: None,
                };
                let k = cp_key_v1(cp.image_i, cp.image_j, cp.point_i, cp.point_j);
                if existing.insert(k) {
                    filtered.push(cp);
                }
            }
            if filtered.is_empty() {
                return Err("all generated control points were duplicates".to_string());
            }

            match session.project.control_points.take() {
                None => {
                    session.project.control_points = Some(ControlPoints::V1(ControlPointsV1 {
                        version: 1,
                        points: filtered,
                    }));
                }
                Some(ControlPoints::V1(mut v1)) => {
                    v1.points.extend(filtered);
                    session.project.control_points = Some(ControlPoints::V1(v1));
                }
                Some(other) => {
                    session.project.control_points = Some(other);
                    return Err(
                        "regenerate supports V1 control points unless the project already uses V2"
                            .to_string(),
                    );
                }
            }
        } else {
            // Existing keys + ids for dedup (V2).
            let mut existing: std::collections::BTreeSet<(u32, u32, i32, i32, i32, i32)> =
                std::collections::BTreeSet::new();
            let mut used_ids: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();

            let mut v2 = match session.project.control_points.take() {
                Some(ControlPoints::V2(v2)) => v2,
                other => {
                    session.project.control_points = other;
                    return Err("project control points are not v2".to_string());
                }
            };
            for p in &v2.points {
                used_ids.insert(p.id.clone());
            }
            let mut by_id: std::collections::BTreeMap<&str, &ControlPoint2D> =
                std::collections::BTreeMap::new();
            for p in &v2.points {
                by_id.insert(p.id.as_str(), p);
            }
            for p in &v2.points {
                let Some(link) = p.linked_to.as_deref() else {
                    continue;
                };
                if p.id.as_str() > link {
                    continue;
                }
                let Some(q) = by_id.get(link).copied() else {
                    continue;
                };
                let (ImageRef::Index(i), ImageRef::Index(j)) = (&p.image, &q.image) else {
                    continue;
                };
                existing.insert(cp_key_v1(*i, *j, [p.x, p.y], [q.x, q.y]));
            }

            let mut added_any = false;
            for (i, j, pi, pj) in new_pairs {
                let k = cp_key_v1(i, j, pi, pj);
                if !existing.insert(k) {
                    continue;
                }

                let base = format!("auto_{}_{}_{}_{}_{}_{}", k.0, k.1, k.2, k.3, k.4, k.5);
                let id_a = unique_id_deterministic(format!("{base}_a").as_str(), &used_ids);
                used_ids.insert(id_a.clone());
                let id_b = unique_id_deterministic(format!("{base}_b").as_str(), &used_ids);
                used_ids.insert(id_b.clone());

                v2.points.push(ControlPoint2D {
                    id: id_a.clone(),
                    image: ImageRef::Index(i),
                    x: pi[0],
                    y: pi[1],
                    linked_to: Some(id_b.clone()),
                    enabled: Some(true),
                    weight: None,
                });
                v2.points.push(ControlPoint2D {
                    id: id_b.clone(),
                    image: ImageRef::Index(j),
                    x: pj[0],
                    y: pj[1],
                    linked_to: Some(id_a.clone()),
                    enabled: Some(true),
                    weight: None,
                });
                added_any = true;
            }
            if !added_any {
                session.project.control_points = Some(ControlPoints::V2(v2));
                return Err("all generated control points were duplicates".to_string());
            }

            session.project.control_points = Some(ControlPoints::V2(v2));
        }

        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_stitch_mode(
    state: tauri::State<'_, AppState>,
    stitch_mode: String,
) -> Result<ProjectStateResponse, String> {
    let mode = parse_stitch_mode(&stitch_mode)?;
    with_session_edit_response(&state, |session| {
        let old = session.project.stitch_mode;
        if old == mode {
            return Ok(());
        }

        // Preserve per-mode editor state so the switch is reversible.
        match (old, mode) {
            (
                aurastitch_core::types::StitchMode::Panorama,
                aurastitch_core::types::StitchMode::PlanarMosaic,
            ) => {
                session.project.editor_ui.editor_backup_panorama =
                    Some(session.project.editor.clone());
                if let Some(saved) = session.project.editor_ui.editor_backup_planar.clone() {
                    session.project.editor = saved;
                } else {
                    // Start from a clean editor state; planar canvas can be fit explicitly.
                    session.project.editor = aurastitch_core::panorama::EditorState::default();
                    session.project.editor.crop_rect = None;
                }
            }
            (
                aurastitch_core::types::StitchMode::PlanarMosaic,
                aurastitch_core::types::StitchMode::Panorama,
            ) => {
                session.project.editor_ui.editor_backup_planar =
                    Some(session.project.editor.clone());
                if let Some(saved) = session.project.editor_ui.editor_backup_panorama.clone() {
                    session.project.editor = saved;
                } else {
                    session.project.editor = aurastitch_core::panorama::EditorState::default();
                }
            }
            _ => {}
        }

        session.project.stitch_mode = mode;

        // If the planar reference points to a missing/disabled image, clear it.
        if let Some(ref_id) = session.project.planar.reference_image_id {
            let ok = session
                .project
                .images
                .get(ref_id as usize)
                .map(|img| img.enabled)
                .unwrap_or(false);
            if !ok {
                session.project.planar.reference_image_id = None;
            }
        }

        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_planar_settings(
    state: tauri::State<'_, AppState>,
    settings: aurastitch_core::mosaic::PlanarMosaicSettingsV1,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        if let Some(ref_id) = settings.reference_image_id {
            let Some(img) = session.project.images.get(ref_id as usize) else {
                return Err(format!("invalid reference_image_id: {ref_id}"));
            };
            if !img.enabled {
                return Err(format!(
                    "reference_image_id points to a disabled image: {ref_id}"
                ));
            }
        }
        session.project.planar = settings;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_photometric(
    state: tauri::State<'_, AppState>,
    settings: aurastitch_project::PhotometricSettingsV1,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        // Photometric exclusions are original-session image ids (08b
        // checklist); reject out-of-range ids instead of storing a set that
        // can never match an image.
        if let Some(excluded) = &settings.excluded_images {
            let n = session.project.images.len() as u32;
            if let Some(&bad) = excluded.iter().find(|id| **id >= n) {
                return Err(format!(
                    "photometric excluded_images id out of range: {bad} (project has {n} images)"
                ));
            }
        }
        session.project.photometric = settings;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_color_management(
    state: tauri::State<'_, AppState>,
    settings: aurastitch_project::ColorManagementSettingsV1,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.color_management = settings;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_optimize(
    state: tauri::State<'_, AppState>,
    settings: aurastitch_project::ProjectOptimizeV1,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.optimize = Some(settings);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_parallax(
    state: tauri::State<'_, AppState>,
    parallax: aurastitch_core::parallax::ParallaxSettingsV1,
) -> Result<ProjectStateResponse, String> {
    parallax
        .validate_basic()
        .map_err(|e| format!("invalid parallax settings: {e}"))?;
    with_session_edit_response(&state, |session| {
        session.project.parallax = parallax;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_rig(
    state: tauri::State<'_, AppState>,
    rig: Option<aurastitch_project::ProjectRigV1>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let mut next = session.project.clone();
        next.rig = rig.clone();
        if let Some(r) = next.rig.as_ref() {
            r.validate_basic(next.images.len())
                .map_err(|e| e.to_string())?;
        }
        if let Some(stereo) = next.stereo.as_ref() {
            stereo.validate_basic(&next).map_err(|e| e.to_string())?;
        }
        session.project.rig = next.rig;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_set_stereo(
    state: tauri::State<'_, AppState>,
    stereo: Option<aurastitch_project::StereoSettingsV1>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let mut next = session.project.clone();
        next.stereo = stereo.clone();
        if let Some(stereo) = next.stereo.as_ref() {
            stereo.validate_basic(&next).map_err(|e| e.to_string())?;
        }
        session.project.stereo = next.stereo;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_import_rig(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    path: String,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_import_rig",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let path = paths::user_picked_existing_file(&path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let rig: aurastitch_project::ProjectRigV1 =
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    project_set_rig(state, Some(rig))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_export_rig(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    out_path: String,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "project_export_rig",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let out_path = paths::user_picked_save_path(&out_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let Some(rig) = session.project.rig.as_ref() else {
        return Err("project has no rig".to_string());
    };
    let bytes = serde_json::to_vec_pretty(rig).map_err(|e| e.to_string())?;
    crate::atomic_fs::write_file_atomic(&out_path, &bytes).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;
    use aurastitch_core::euler::{
        rotation_matrix_from_yaw_pitch_roll_deg, yaw_pitch_roll_deg_from_rotation_matrix,
    };

    fn mk_image(id: u32, path: std::path::PathBuf) -> aurastitch_project::ProjectImageV1 {
        aurastitch_project::ProjectImageV1 {
            id,
            image: aurastitch_project::ImageRef {
                path,
                content_hash: Some(format!("hash-{id}")),
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: None,
            exposure_group_id: None,
            wb_group_id: None,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0.0,
            enabled: true,
            viewpoint_correction: false,
            priority: 0,
            blend_priority: 100,
            exposure_gain_rgb: None,
            bracket_id: None,
            exposure_value: None,
            embedded_lens_profile: None,
            unplaced: None,
        }
    }

    fn two_image_project() -> aurastitch_project::AuraProjectV1 {
        let mut project = blank_project();
        project.images = vec![
            mk_image(0, std::path::PathBuf::from("a.jpg")),
            mk_image(1, std::path::PathBuf::from("b.jpg")),
        ];
        project
    }

    fn solution_with_poses(
        project: &aurastitch_project::AuraProjectV1,
        rotations: [[[f64; 3]; 3]; 2],
        sentinel_error: f64,
    ) -> aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
        let cameras: Vec<aurastitch_core::types::CameraPose> = rotations
            .iter()
            .map(|rotation| aurastitch_core::types::CameraPose {
                rotation: *rotation,
                focal_length_px: 900.0,
                lens: None,
                ca: None,
                translation: None,
            })
            .collect();
        aurastitch_project::build_camera_solution(project, &cameras, "test:solver", sentinel_error)
            .expect("solution builds for matching counts")
    }

    #[test]
    fn including_or_leaving_out_answers_an_unplaced_photo() {
        for enabled in [true, false] {
            let mut project = blank_project();
            project.images = (0..3).map(|i| mk_image(i, "a.jpg".into())).collect();
            for image in &mut project.images[1..] {
                image.enabled = false;
                image.unplaced = Some(aurastitch_project::UnplacedReasonV1::FewPoints);
            }
            include_images(&mut project, &[1].into(), enabled);
            assert_eq!(project.images[1].enabled, enabled);
            assert_eq!(project.images[1].unplaced, None);
            assert!(!project.images[2].enabled && project.images[2].unplaced.is_some());
        }
    }

    #[test]
    fn pose_edit_writes_single_channel_and_keeps_other_pose_fields() {
        let mut project = two_image_project();
        project.camera_solution = Some(solution_with_poses(
            &project,
            [
                rotation_matrix_from_yaw_pitch_roll_deg(10.0, 2.0, -1.0),
                rotation_matrix_from_yaw_pitch_roll_deg(-30.7, 2.0, -0.9),
            ],
            4.2,
        ));
        let before = project.camera_solution.clone().unwrap();

        set_image_pose_in_project(&mut project, 1, Some(-44.7375), None, None).unwrap();

        let solution = project.camera_solution.as_ref().unwrap();
        // Only the yaw channel of image 1 changed; the rest of the matrix set
        // (image 0 and the untouched channels) is unchanged.
        let pose = &solution.poses[&1];
        let (yaw, pitch, roll) = yaw_pitch_roll_deg_from_rotation_matrix(&pose.rotation);
        assert!((yaw - -44.7375).abs() < 1e-9, "yaw {yaw}");
        assert!((pitch - 2.0).abs() < 1e-9, "pitch {pitch}");
        assert!((roll - -0.9).abs() < 1e-9, "roll {roll}");
        // Focal/lens/CA/translation untouched.
        assert!((pose.focal_length_px - 900.0).abs() < 1e-12);
        assert!(pose.lens.is_none() && pose.ca.is_none() && pose.translation.is_none());
        assert_eq!(solution.poses[&0].rotation, before.poses[&0].rotation);
        // Editing no channel is a matrix no-op (decompose → recompose is exact
        // up to f64 last-ulp rounding).
        let mut project2 = project.clone();
        set_image_pose_in_project(&mut project2, 1, None, None, None).unwrap();
        let unchanged = &project2.camera_solution.as_ref().unwrap().poses[&1].rotation;
        let max_diff = unchanged
            .iter()
            .zip(pose.rotation.iter())
            .flat_map(|(row_a, row_b)| row_a.iter().zip(row_b.iter()).map(|(a, b)| (a - b).abs()))
            .fold(0.0f64, f64::max);
        assert!(
            max_diff < 1e-12,
            "no-op pose edit moved the matrix by {max_diff}"
        );
    }

    #[test]
    fn pose_edit_requires_solution_and_finite_angles() {
        let mut project = two_image_project();
        assert!(
            set_image_pose_in_project(&mut project, 0, Some(1.0), None, None)
                .unwrap_err()
                .contains("No camera solution")
        );

        project.camera_solution = Some(solution_with_poses(
            &project,
            [
                rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0),
                rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0),
            ],
            4.2,
        ));
        // Out-of-range image id.
        assert!(set_image_pose_in_project(&mut project, 7, Some(1.0), None, None).is_err());
        // Non-finite angles are rejected before touching the pose.
        let before = project.camera_solution.clone().unwrap();
        assert!(set_image_pose_in_project(&mut project, 0, Some(f64::NAN), None, None).is_err());
        assert_eq!(
            project.camera_solution.as_ref().unwrap().poses[&0].rotation,
            before.poses[&0].rotation
        );
    }

    #[test]
    fn pose_edit_pushes_undo_snapshot_and_marks_dirty() {
        let mut session = crate::SessionState {
            project_path: None,
            project: two_image_project(),
            editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
            dirty: false,
            undo: crate::undo::UndoStack::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        };
        session.project.camera_solution = Some(solution_with_poses(
            &session.project,
            [
                rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0),
                rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0),
            ],
            4.2,
        ));
        crate::services::session::apply_edit(&mut session, |s| {
            set_image_pose_in_project(&mut s.project, 0, Some(25.0), None, None)?;
            s.dirty = true;
            Ok(())
        })
        .unwrap();
        assert!(session.dirty);
        assert!(session.undo.can_undo());
        let current = crate::undo::UndoEntry {
            project: session.project.clone(),
            dirty: session.dirty,
        };
        let prev = session.undo.undo(current).unwrap();
        session.project = prev.project;
        session.dirty = prev.dirty;
        // The undo snapshot carries the pre-edit identity rotation.
        let (yaw, _, _) = yaw_pitch_roll_deg_from_rotation_matrix(
            &session.project.camera_solution.as_ref().unwrap().poses[&0].rotation,
        );
        assert!((yaw - 0.0).abs() < 1e-9);
        assert!(!session.dirty);
    }

    #[test]
    fn photometric_edit_writes_all_columns_through_one_helper() {
        let mut project = two_image_project();
        project
            .response_curves
            .push(aurastitch_core::hdr::ResponseCurveAssetV1 {
                version: aurastitch_core::hdr::RESPONSE_CURVE_VERSION,
                id: "curve-1".to_string(),
                name: "Estimated".to_string(),
                camera_model_key: None,
                channels: aurastitch_core::hdr::ResponseCurveChannelsV1::Mono {
                    samples: vec![0.0, 1.0],
                },
                provenance: Default::default(),
            });
        // Pre-existing per-image curve override: "auto" must clear it.
        project
            .image_response_curves
            .insert(0, aurastitch_core::hdr::ResponseCurveSelectionV1::Linear);

        set_image_photometric_in_project(
            &mut project,
            &[0, 1],
            Some(1.0),  // +1 stop exposure offset
            Some(-0.2), // EV column
            Some(180),  // WB kelvin
            Some(0.25), // WB tint
            Some(aurastitch_core::hdr::ResponseCurveSelectionV1::Auto),
            None, // blend_priority unchanged
        )
        .unwrap();

        for id in [0u32, 1] {
            let img = &project.images[id as usize];
            // +1 stop = uniform gain 2.0 on the existing exposure-gain path.
            assert_eq!(
                img.exposure_gain_rgb,
                Some([2.0, 2.0, 2.0]),
                "gain for {id}"
            );
            assert_eq!(img.exposure_value, Some(-0.2));
            assert_eq!(img.wb_kelvin_offset, 180);
            assert!((img.wb_tint_offset - 0.25).abs() < 1e-6);
            // "auto" cleared the per-image override (global camera curve).
            assert!(!project.image_response_curves.contains_key(&id));
        }

        clear_exposure_offset_in_project(&mut project, &[1]).unwrap();
        assert_eq!(project.images[0].exposure_gain_rgb, Some([2.0, 2.0, 2.0]));
        assert_eq!(project.images[1].exposure_gain_rgb, None);
        assert!(clear_exposure_offset_in_project(&mut project, &[9]).is_err());
    }

    #[test]
    fn photometric_edit_assigns_explicit_curve_and_validates() {
        let mut project = two_image_project();
        project
            .response_curves
            .push(aurastitch_core::hdr::ResponseCurveAssetV1 {
                version: aurastitch_core::hdr::RESPONSE_CURVE_VERSION,
                id: "curve-1".to_string(),
                name: "Estimated".to_string(),
                camera_model_key: None,
                channels: aurastitch_core::hdr::ResponseCurveChannelsV1::Mono {
                    samples: vec![0.0, 1.0],
                },
                provenance: Default::default(),
            });

        set_image_photometric_in_project(
            &mut project,
            &[1],
            None,
            None,
            None,
            None,
            Some(aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: "curve-1".to_string(),
            }),
            None,
        )
        .unwrap();
        assert_eq!(
            project.image_response_curves.get(&1),
            Some(&aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: "curve-1".to_string()
            })
        );

        // Unknown curve asset is rejected; unknown image id is rejected;
        // out-of-range exposure values are rejected.
        assert!(set_image_photometric_in_project(
            &mut project,
            &[0],
            None,
            None,
            None,
            None,
            Some(aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: "missing".to_string()
            }),
            None,
        )
        .unwrap_err()
        .contains("unknown response curve"));
        assert!(set_image_photometric_in_project(
            &mut project,
            &[9],
            Some(0.0),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap_err()
        .contains("image_id out of range"));
        assert!(set_image_photometric_in_project(
            &mut project,
            &[0],
            Some(42.0),
            None,
            None,
            None,
            None,
            None,
        )
        .is_err());
    }

    #[test]
    fn photometric_edit_sets_blend_priority_and_validates() {
        let mut project = two_image_project();
        // Neutral default from the schema (100).
        assert_eq!(project.images[0].blend_priority, 100);
        assert_eq!(project.images[1].blend_priority, 100);

        set_image_photometric_in_project(
            &mut project,
            &[0],
            None,
            None,
            None,
            None,
            None,
            Some(150),
        )
        .unwrap();
        assert_eq!(project.images[0].blend_priority, 150);
        assert_eq!(
            project.images[1].blend_priority, 100,
            "other image untouched"
        );

        // 0 is legal (image yields its whole overlap share), 10000 is the cap.
        set_image_photometric_in_project(&mut project, &[1], None, None, None, None, None, Some(0))
            .unwrap();
        assert_eq!(project.images[1].blend_priority, 0);
        set_image_photometric_in_project(
            &mut project,
            &[1],
            None,
            None,
            None,
            None,
            None,
            Some(10000),
        )
        .unwrap();
        assert_eq!(project.images[1].blend_priority, 10000);
        // Over the cap is rejected and leaves the value untouched.
        assert!(set_image_photometric_in_project(
            &mut project,
            &[1],
            None,
            None,
            None,
            None,
            None,
            Some(10001),
        )
        .unwrap_err()
        .contains("blend_priority must be within 0..=10000"));
        assert_eq!(project.images[1].blend_priority, 10000);
    }

    // ---- Real-photo regression ----
    //
    // On the real-boat project: editing one image's yaw (a) leaves the
    // solution inputs fingerprint unchanged, (b) is honored by the next
    // preview render without a re-solve (sentinel reprojection error echoed,
    // edited rotation echoed verbatim, render pixels differ), and (c) seeds
    // the next solve's initial cameras.

    fn real_boat_dir() -> std::path::PathBuf {
        // crates/aurastitch-tauri/src-tauri -> crates/aurastitch-tests/datasets/real-boat
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../aurastitch-tests/datasets/real-boat")
            .canonicalize()
            .expect("real-boat dataset exists next to the workspace")
    }

    /// Downscaled stand-ins for the boat photos keep the in-test ORB align
    /// fast in debug builds while staying on the real scene geometry.
    fn build_boat_project(dir: &std::path::Path) -> aurastitch_project::AuraProjectV1 {
        let source_dir = real_boat_dir();
        let mut project = blank_project();
        project.images.clear();
        for (id, name) in [
            "boat1.jpg",
            "boat2.jpg",
            "boat3.jpg",
            "boat4.jpg",
            "boat5.jpg",
            "boat6.jpg",
        ]
        .iter()
        .enumerate()
        {
            let img = aurastitch_core::input::load_image(&source_dir.join(name))
                .expect("dataset image loads");
            let small = img.resize(480, 480, image::imageops::FilterType::Triangle);
            let out = dir.join(name);
            small.save(&out).expect("downscaled dataset image saves");
            project.images.push(mk_image(id as u32, out.clone()));
        }
        // Small editor output keeps the two preview renders cheap.
        project.editor.output_width = 512;
        project.editor.output_height = 256;
        project
    }

    /// Convert solved observations into V1 manual control points so the
    /// observations graph has non-empty tracks (with empty tracks the
    /// in-pipeline auto-align replaces the seeded initial cameras by design —
    /// the seeding path under test requires manual control points, which is
    /// the CP-edited project state this regression guards).
    fn control_points_from_observations(
        obs: &aurastitch_core::observations::schema::ObservationsV2,
    ) -> aurastitch_core::control_points::ControlPointsV1 {
        use std::collections::BTreeMap;
        let mut by_point: BTreeMap<u32, Vec<(u32, [f64; 2])>> = BTreeMap::new();
        for o in &obs.observations {
            by_point
                .entry(o.point_idx)
                .or_default()
                .push((o.image_idx, [o.x_px, o.y_px]));
        }
        let mut points = Vec::new();
        for members in by_point.values() {
            for pair in members.windows(2) {
                points.push(aurastitch_core::control_points::ControlPoint {
                    id: None,
                    image_i: pair[0].0,
                    image_j: pair[1].0,
                    point_i: pair[0].1,
                    point_j: pair[1].1,
                    enabled: Some(true),
                    weight: None,
                });
            }
        }
        aurastitch_core::control_points::ControlPointsV1 { version: 1, points }
    }

    #[test]
    fn pose_edit_on_real_boat_renders_without_resolve_and_seeds_next_solve() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("boat.aurastitch.json");
        let project = build_boat_project(dir.path());

        let mut pipeline = aurastitch_pipeline::Pipeline::new(dir.path().join("cache"));
        // Real alignment (pure-Rust ORB in the default build) producing the
        // persisted solution the panel edits.
        let artifacts = pipeline
            .compute_alignment_artifacts(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .expect("real-boat alignment succeeds");
        let solved_error = artifacts.ba.mean_reprojection_error;
        let mut project = artifacts.project;
        // Store the solved correspondences as manual control points BEFORE
        // building the solution, so the stored inputs hash covers them (the
        // CP-edited re-optimize state is exactly what seeding serves).
        let cps = control_points_from_observations(&artifacts.obs_schema);
        assert!(
            !cps.points.is_empty(),
            "real-boat alignment produced correspondences"
        );
        project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(cps));
        let solution = aurastitch_project::build_camera_solution(
            &project,
            &artifacts.cameras,
            "test:orb-inprocess",
            // Sentinel: echoed verbatim by the no-re-solve skip path.
            4.321,
        )
        .expect("solution builds");
        project.camera_solution = Some(solution);
        let inputs_hash_before = aurastitch_project::camera_solution_inputs_hash(&project);

        let baseline = pipeline
            .stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .expect("baseline preview renders");
        assert_eq!(
            baseline.mean_reprojection_error_px,
            Some(4.321),
            "baseline render honors the stored solution (sentinel echoed)"
        );

        // The pose edit under test: image 1 yaw += 30 degrees.
        let (yaw_before, _pitch_before, _roll_before) = yaw_pitch_roll_deg_from_rotation_matrix(
            &project.camera_solution.as_ref().unwrap().poses[&1].rotation,
        );
        set_image_pose_in_project(&mut project, 1, Some(yaw_before + 30.0), None, None).unwrap();

        // (a) Fingerprint unchanged: the edit is not an alignment input.
        assert_eq!(
            aurastitch_project::camera_solution_inputs_hash(&project),
            inputs_hash_before,
            "pose edit must not change the solution inputs fingerprint"
        );

        // (b) Next preview honors the edit without re-solving.
        let edited = pipeline
            .stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .expect("edited preview renders");
        assert_eq!(
            edited.mean_reprojection_error_px,
            Some(4.321),
            "sentinel echoed after the edit: no re-solve ran"
        );
        let (yaw_after, _, _) = yaw_pitch_roll_deg_from_rotation_matrix(
            &project.camera_solution.as_ref().unwrap().poses[&1].rotation,
        );
        assert!((yaw_after - (yaw_before + 30.0)).abs() < 1e-9);
        assert_eq!(
            edited.cameras[1].rotation,
            project.camera_solution.as_ref().unwrap().poses[&1].rotation,
            "preview cameras echo the edited pose verbatim"
        );
        assert_ne!(
            edited.preview_png, baseline.preview_png,
            "editing one image's yaw must change the rendered preview"
        );
        let _ = solved_error;

        // (c) A subsequent align/optimize seeds from the edited pose.
        let images: Vec<image::DynamicImage> = project
            .images
            .iter()
            .map(|img| {
                aurastitch_core::input::load_image(&img.image.path).expect("test image loads")
            })
            .collect();
        let mut stats = aurastitch_pipeline::PipelineRunStats::default();
        let graph = pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("observations graph builds");
        assert_eq!(
            graph.initial_cameras[1].rotation,
            project.camera_solution.as_ref().unwrap().poses[&1].rotation,
            "edited pose seeds initial_cameras for the next solve"
        );
    }

    #[test]
    fn fixed_images_bypass_solution_and_next_solve_still_seeds_edit() {
        // Documented deviation (ADR-0006): with non-empty fixed_images the
        // pipeline bypasses the stored solution, so pose edits take effect at
        // the next optimize — which still seeds from the edited poses.
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("tiny.aurastitch.json");
        let mut project = blank_project();
        // Two tiny synthetic images; alignment tracks stay empty on noise.
        for (id, name) in [(0u32, "a.png"), (1u32, "b.png")] {
            let img = image::DynamicImage::new_rgb8(32, 24);
            let path = dir.path().join(name);
            img.save(&path).unwrap();
            project.images.push(mk_image(id, path));
        }
        project.images[0].image.content_hash = Some("tiny-a".to_string());
        project.images[1].image.content_hash = Some("tiny-b".to_string());
        project.editor.output_width = 128;
        project.editor.output_height = 64;
        project.camera_solution = Some(solution_with_poses(
            &project,
            [
                rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0),
                rotation_matrix_from_yaw_pitch_roll_deg(12.0, 0.0, 0.0),
            ],
            4.321,
        ));
        project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
            fixed_images: vec![0],
            ..Default::default()
        });

        set_image_pose_in_project(&mut project, 1, Some(40.0), None, None).unwrap();

        let mut pipeline = aurastitch_pipeline::Pipeline::new(dir.path().join("cache"));
        let rendered = pipeline
            .stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .expect("preview renders with fixed_images set");
        assert_ne!(
            rendered.mean_reprojection_error_px,
            Some(4.321),
            "fixed_images bypass the stored solution: the solve re-ran"
        );

        // The next optimize still seeds from the edited pose.
        let images: Vec<image::DynamicImage> = project
            .images
            .iter()
            .map(|img| {
                aurastitch_core::input::load_image(&img.image.path).expect("test image loads")
            })
            .collect();
        let mut stats = aurastitch_pipeline::PipelineRunStats::default();
        let graph = pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("observations graph builds");
        assert_eq!(
            graph.initial_cameras[1].rotation,
            project.camera_solution.as_ref().unwrap().poses[&1].rotation,
            "edited pose seeds the next optimize despite fixed_images"
        );
    }
}
