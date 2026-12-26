//! Lens profile and lens-database commands: profile CRUD/bindings/imports/
//! exports, calibration solving, global lens-db auto-match and save flow,
//! plus the lens-group status query.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::ipc;
use crate::services::diag::diag_string;
use crate::services::project::{load_global_lens_db, save_global_lens_db};
use crate::services::session::{
    apply_edit, maybe_autosave, session_response, with_session_edit_response, ProjectStateResponse,
};
use crate::AppState;

#[derive(Debug, Serialize)]
pub(crate) struct LensProfileSummaryResponse {
    id: String,
    name: String,
    version: u32,
    kind: String,
    payload_hash: String,
    source: String,
    scope: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct LensGroupProfileSummaryResponse {
    id: String,
    name: String,
    source: String,
    payload_hash: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct LensGroupProfileStatusResponse {
    lens_group_id: String,
    binding: Option<aurastitch_project::lens_profiles::LensGroupProfileBindingV1>,
    status: String, // unbound|missing_profile|locked|in_sync|out_of_sync
    profile: Option<LensGroupProfileSummaryResponse>,
}

#[derive(Debug, Serialize)]
pub(crate) struct LensProfilesStatusResponse {
    profiles: Vec<LensProfileSummaryResponse>,
    lens_groups: Vec<LensGroupProfileStatusResponse>,
}

#[derive(Debug, Serialize)]
pub(crate) struct CalibrationSolveResponse {
    lens_group_id: String,
    before_params: aurastitch_core::lens::LensParams,
    profile_preview: aurastitch_project::lens_profiles::LensProfileV1,
    analysis: aurastitch_core::calibration::CalibrationAnalysis,
}

#[derive(Debug, Serialize)]
pub(crate) struct CalibrationSaveProfileResponse {
    profile_id: String,
    state: ProjectStateResponse,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct LensDbAutoMatchResponse {
    global_db_path: String,
    query_count: usize,
    mixed_queries: bool,
    outcome: aurastitch_project::LensDbAutoMatchOutcomeV1,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct LensDbSavePreviewResponse {
    global_db_path: String,
    preview: aurastitch_project::lens_db::LensDbSavePreviewV1,
}

#[derive(Debug, Serialize)]
pub(crate) struct LensDbWriteResponse {
    global_db_path: String,
    backups: usize,
}

/// Lens Database dialog: read-only view of the user lens DB.
#[derive(Debug, Serialize)]
pub(crate) struct LensDbListResponse {
    global_db_path: String,
    entries: Vec<aurastitch_project::lens_db::LensDbEntryV1>,
    backups: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct LensDbEntryAddedResponse {
    global_db_path: String,
    entry_stable_id: String,
    backups: usize,
}

fn lens_profile_source_tag(
    source: &aurastitch_project::lens_profiles::LensProfileSourceV1,
) -> &'static str {
    match source {
        aurastitch_project::lens_profiles::LensProfileSourceV1::Manual => "manual",
        aurastitch_project::lens_profiles::LensProfileSourceV1::OpenCv { .. } => "opencv",
        aurastitch_project::lens_profiles::LensProfileSourceV1::AuraExchange { .. } => {
            "aura_exchange"
        }
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn lens_profiles_get_status(
    state: tauri::State<'_, AppState>,
) -> Result<LensProfilesStatusResponse, String> {
    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    let proj = &session.project;

    let mut by_id: std::collections::BTreeMap<&str, (u32, String)> =
        std::collections::BTreeMap::new();
    let mut profiles = Vec::new();
    for p in &proj.lens_profiles {
        let hash = p.payload_hash().unwrap_or_else(|_| "".to_string());
        by_id.insert(p.id.as_str(), (p.version, hash.clone()));
        profiles.push(LensProfileSummaryResponse {
            id: p.id.clone(),
            name: p.name.clone(),
            version: p.version,
            kind: format!("{:?}", p.kind),
            payload_hash: hash,
            source: lens_profile_source_tag(&p.source).to_string(),
            scope: "project".to_string(),
        });
    }

    let mut lens_groups = Vec::new();
    for g in &proj.lens_groups {
        let binding = proj.lens_profile_bindings.get(&g.id).cloned();
        let profile = binding
            .as_ref()
            .and_then(|b| proj.lens_profile_by_id(&b.profile_id))
            .map(|profile| LensGroupProfileSummaryResponse {
                id: profile.id.clone(),
                name: profile.name.clone(),
                source: lens_profile_source_tag(&profile.source).to_string(),
                payload_hash: profile.payload_hash().unwrap_or_else(|_| "".to_string()),
            });
        let status = match binding.as_ref() {
            None => "unbound".to_string(),
            Some(b) => match by_id.get(b.profile_id.as_str()) {
                None => "missing_profile".to_string(),
                Some((_ver, profile_hash)) => {
                    if b.locked {
                        "locked".to_string()
                    } else if b.applied_payload_hash.as_deref() == Some(profile_hash.as_str()) {
                        "in_sync".to_string()
                    } else {
                        "out_of_sync".to_string()
                    }
                }
            },
        };
        lens_groups.push(LensGroupProfileStatusResponse {
            lens_group_id: g.id.clone(),
            binding,
            status,
            profile,
        });
    }

    Ok(LensProfilesStatusResponse {
        profiles,
        lens_groups,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_create_from_lens_group(
    state: tauri::State<'_, AppState>,
    lens_group_id: String,
    name: String,
    id: Option<String>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let g = session
            .project
            .lens_groups
            .iter()
            .find(|g| g.id == lens_group_id)
            .ok_or_else(|| format!("lens group not found: {lens_group_id}"))?;
        let pid = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let profile = aurastitch_project::lens_profiles::make_profile_from_lens_group(g, pid, name);
        session
            .project
            .add_lens_profile(profile)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_add(
    state: tauri::State<'_, AppState>,
    profile: aurastitch_project::lens_profiles::LensProfileV1,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session
            .project
            .add_lens_profile(profile)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn calibration_solve_lens_group(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    lens_group_id: String,
    preset: String,
) -> Result<CalibrationSolveResponse, String> {
    ipc::authorize_in_window(
        "calibration_solve_lens_group",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let (project_path, project, before_params) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let Some(project_path) = session.project_path.clone() else {
            return Err("no project path set".to_string());
        };
        let before_params = session
            .project
            .lens_groups
            .iter()
            .find(|g| g.id == lens_group_id)
            .map(|g| g.params)
            .ok_or_else(|| format!("lens group not found: {lens_group_id}"))?;
        (project_path, session.project.clone(), before_params)
    };

    // Guardrail: EXIF consistency (best-effort; skipped if EXIF is missing).
    {
        let mut exif = Vec::new();
        for img in &project.images {
            if img.lens_group_id.as_deref() == Some(lens_group_id.as_str()) && img.enabled {
                exif.push(img.exif.clone());
            }
        }
        if let Err(e) = aurastitch_core::calibration::validate_exif_consistency(&exif, 0.02) {
            return Err(diag_string("calibration_exif", anyhow::Error::new(e)));
        }
    }

    // Build a calibration project clone:
    // - keep only the selected lens group images enabled
    // - solve poses using current lens defaults (no mutation)
    let mut tmp = project.clone();
    for img in &mut tmp.images {
        let gid = img.lens_group_id.clone().unwrap_or_else(|| "".to_string());
        if gid != lens_group_id {
            img.enabled = false;
        }
    }

    // Solver preset: fast/accurate.
    let preset = match preset.trim().to_ascii_lowercase().as_str() {
        "fast" => aurastitch_core::calibration::CalibrationPreset::Fast,
        _ => aurastitch_core::calibration::CalibrationPreset::Accurate,
    };

    // Ensure we don't spend time on photometric calibration during the wizard solve.
    let mut opt = tmp.optimize.clone().unwrap_or_default();
    opt.optimize_poses = true;
    opt.optimize_lens = false;
    opt.optimize_distortion = false;
    opt.optimize_principal_point = false;
    opt.optimize_shift = false;
    opt.optimize_viewpoint = false;
    opt.self_calib = "off".to_string();
    opt.self_calib_iters = 1;
    opt.vignetting = "off".to_string();
    opt.ca = "off".to_string();
    tmp.optimize = Some(opt);

    // The observations + BA solve acquires the shared pipeline mutex and
    // runs full feature detection — long. Run on spawn_blocking with the
    // UI-path try_lock policy, then fit (also CPU-bound) in the same closure.
    let (fitted, analysis) = {
        let lens_group_id = lens_group_id.clone();
        let pipeline = state.pipeline.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let (obs_schema, cameras) = {
                let mut pipeline = pipeline
                    .try_lock()
                    .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
                let a = pipeline
                    .compute_alignment_artifacts(
                        &project_path,
                        &tmp,
                        aurastitch_core::ba_backend::BaBackend::InProcess,
                    )
                    .map_err(|e| diag_string("calibration_observations", e))?;
                (a.obs_schema, a.cameras)
            };

            // Fit lens params using fixed poses.
            aurastitch_core::calibration::fit_lens_group_fixed_poses(
                &obs_schema,
                &cameras,
                &lens_group_id,
                preset,
            )
            .map_err(|e| diag_string("calibration_fit", e))
        })
        .await
        .map_err(|e| format!("calibration solve task failed: {e}"))??
    };

    let mut group_for_profile = project
        .lens_groups
        .iter()
        .find(|g| g.id == lens_group_id)
        .cloned()
        .ok_or_else(|| format!("lens group not found: {lens_group_id}"))?;
    group_for_profile.params = fitted;
    let profile_preview = aurastitch_project::lens_profiles::make_profile_from_lens_group(
        &group_for_profile,
        "preview".to_string(),
        "Calibration Preview".to_string(),
    );

    Ok(CalibrationSolveResponse {
        lens_group_id,
        before_params,
        profile_preview,
        analysis,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn calibration_save_profile(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    lens_group_id: String,
    name: String,
    profile_preview: aurastitch_project::lens_profiles::LensProfileV1,
    apply_after_save: bool,
) -> Result<CalibrationSaveProfileResponse, String> {
    ipc::authorize_in_window(
        "calibration_save_profile",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("profile name must be non-empty".to_string());
    }

    let profile_id = uuid::Uuid::new_v4().to_string();
    let mut profile = profile_preview;
    profile.id = profile_id.clone();
    profile.name = name;
    if !profile.tags.iter().any(|t| t == "calibrated") {
        profile.tags.push("calibrated".to_string());
    }
    // The calibration assistant produces an in-app profile.
    profile.source = aurastitch_project::lens_profiles::LensProfileSourceV1::Manual;
    profile
        .validate_basic()
        .map_err(|e| format!("invalid profile: {e}"))?;

    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    apply_edit(&mut session, |session| {
        session
            .project
            .add_lens_profile(profile.clone())
            .map_err(|e| e.to_string())?;
        if apply_after_save {
            session
                .project
                .apply_lens_profile_to_group(
                    &lens_group_id,
                    &profile_id,
                    false,
                    aurastitch_project::lens_profiles::ApplyLensProfileOptions::default(),
                )
                .map_err(|e| e.to_string())?;
        }
        session.dirty = true;
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    Ok(CalibrationSaveProfileResponse {
        profile_id,
        state: session_response(&state)?,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_import_opencv(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    input_path: String,
    name: String,
    id: Option<String>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_lens_profile_import_opencv",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let input = PathBuf::from(input_path);
    let bytes = std::fs::read(&input).map_err(|e| format!("read {}: {e}", input.display()))?;

    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    apply_edit(&mut session, |session| {
        let pid = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let profile = aurastitch_project::lens_profiles::import_profile_from_opencv_json(
            &bytes,
            pid,
            name,
            Some(input.clone()),
        )
        .map_err(|e| e.to_string())?;
        session
            .project
            .add_lens_profile(profile)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_import_aura_exchange(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    input_path: String,
    name: Option<String>,
    id: Option<String>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_lens_profile_import_aura_exchange",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let input = PathBuf::from(input_path);
    let mut profile = aurastitch_project::lens_profiles::load_exchange_profile_json(&input)
        .map_err(|e| format!("read {}: {e}", input.display()))?;

    if let Some(id) = id {
        profile.id = id;
    }
    if let Some(name) = name {
        profile.name = name;
    }
    // Avoid embedding local machine paths inside projects by default.
    profile.source =
        aurastitch_project::lens_profiles::LensProfileSourceV1::AuraExchange { path: None };
    profile
        .validate_basic()
        .map_err(|e| format!("invalid profile: {e}"))?;

    with_session_edit_response(&state, |session| {
        session
            .project
            .add_lens_profile(profile)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_apply_to_lens_group(
    state: tauri::State<'_, AppState>,
    lens_group_id: String,
    profile_id: String,
    locked: bool,
    intrinsics: bool,
    locks_priors: bool,
    photometric: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let opts = aurastitch_project::lens_profiles::ApplyLensProfileOptions {
            apply_intrinsics: intrinsics,
            apply_locks_and_priors: locks_priors,
            apply_photometric: photometric,
        };
        session
            .project
            .apply_lens_profile_to_group(&lens_group_id, &profile_id, locked, opts)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_apply_to_lens_groups(
    state: tauri::State<'_, AppState>,
    lens_group_ids: Vec<String>,
    profile_id: String,
    locked: bool,
    intrinsics: bool,
    locks_priors: bool,
    photometric: bool,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        let opts = aurastitch_project::lens_profiles::ApplyLensProfileOptions {
            apply_intrinsics: intrinsics,
            apply_locks_and_priors: locks_priors,
            apply_photometric: photometric,
        };
        for lens_group_id in &lens_group_ids {
            session
                .project
                .apply_lens_profile_to_group(lens_group_id, &profile_id, locked, opts)
                .map_err(|e| e.to_string())?;
        }
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_reapply_bindings(
    state: tauri::State<'_, AppState>,
    lens_group_ids: Vec<String>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session
            .project
            .reapply_lens_profile_bindings(&lens_group_ids)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

/// Input lens model for a lens group (the Lens
/// Settings "Type" dropdown). Switching the model re-derives the focal from
/// the image circle (fisheye) or the size heuristic (pinhole) and resets the
/// model-specific distortion coefficients via `set_lens_group_model` — a
/// fresh calibration basis. The lens groups feed the
/// camera-solution inputs hash, so the change invalidates any stored
/// solution and the next preview/export re-solves through the new model.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_group_set_model(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    lens_group_id: String,
    model: String,
    circle_format: Option<String>,
    fov_deg: Option<f64>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_lens_group_set_model",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    use aurastitch_core::lens::{FisheyeCircleParams, FisheyeFormat, LensModelKind};
    let (kind, fisheye) = match model.trim().to_ascii_lowercase().as_str() {
        "pinhole-radtan" | "rectilinear" => {
            (LensModelKind::PinholeRadtan, FisheyeCircleParams::default())
        }
        "fisheye-equidistant" => {
            let format = match circle_format
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
            {
                None => FisheyeFormat::Circular,
                Some(ref s) if s == "circular" => FisheyeFormat::Circular,
                Some(ref s) if s == "fullframe" || s == "full-frame" => FisheyeFormat::Fullframe,
                Some(other) => {
                    return Err(format!(
                        "invalid circle format '{other}' (expected circular|fullframe)"
                    ))
                }
            };
            let fov = fov_deg.unwrap_or(180.0);
            if !(fov.is_finite() && fov > 1.0 && fov < 359.0) {
                return Err(format!(
                    "invalid fisheye fov_deg {fov} (expected a finite value in (1, 359))"
                ));
            }
            (
                LensModelKind::FisheyeEquidistant,
                FisheyeCircleParams {
                    format,
                    fov_deg: fov,
                    fisheye_factor: 0.0,
                },
            )
        }
        other => {
            return Err(format!(
                "invalid lens model '{other}' (expected pinhole-radtan|fisheye-equidistant)"
            ))
        }
    };
    with_session_edit_response(&state, |session| {
        let target_size = session.project_path.as_ref().and_then(|project_path| {
            aurastitch_project::lens_db::probe_group_image_size(
                project_path,
                &session.project,
                &lens_group_id,
            )
        });
        let group = session
            .project
            .lens_groups
            .iter_mut()
            .find(|g| g.id == lens_group_id)
            .ok_or_else(|| format!("unknown lens group '{lens_group_id}'"))?;
        aurastitch_project::lens_db::set_lens_group_model(group, kind, fisheye, target_size);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_db_auto_match(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    lens_group_id: String,
) -> Result<LensDbAutoMatchResponse, String> {
    ipc::authorize_in_window(
        "project_lens_db_auto_match",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let db = load_global_lens_db()?;
    let global_db_path = aurastitch_project::default_lens_db_path()
        .map_err(|e| e.to_string())?
        .display()
        .to_string();
    Ok(LensDbAutoMatchResponse {
        global_db_path,
        query_count: session
            .project
            .lens_db_query_count_for_group(&lens_group_id)
            .map_err(|e| e.to_string())?,
        mixed_queries: session
            .project
            .lens_db_group_has_mixed_queries(&lens_group_id)
            .map_err(|e| e.to_string())?,
        outcome: session
            .project
            .auto_match_lens_group_from_db(&lens_group_id, &db)
            .map_err(|e| e.to_string())?,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_db_apply_resolved_match(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    lens_group_id: String,
    resolved: aurastitch_project::lens_db::LensDbResolvedMatchV1,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_lens_db_apply_resolved_match",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        let db = load_global_lens_db()?;
        let target_size = session.project_path.as_ref().and_then(|project_path| {
            aurastitch_project::lens_db::probe_group_image_size(
                project_path,
                &session.project,
                &lens_group_id,
            )
        });
        session
            .project
            .apply_lens_db_match_to_group(&lens_group_id, &db, &resolved, target_size)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_db_record_outcome(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    lens_group_id: String,
    outcome: aurastitch_project::LensDbAutoMatchOutcomeV1,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_lens_db_record_outcome",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        session
            .project
            .record_lens_db_no_match_for_group(&lens_group_id, &outcome)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_db_clear_decision(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    lens_group_id: String,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_lens_db_clear_decision",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        session.project.clear_lens_db_decision(&lens_group_id);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_db_prepare_save(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    lens_group_id: String,
    target: aurastitch_project::lens_db::LensDbSaveTargetV1,
    variant_key: aurastitch_project::lens_db::LensDbVariantKeyV1,
    quality: aurastitch_project::lens_db::LensDbQualityMetricsV1,
) -> Result<LensDbSavePreviewResponse, String> {
    ipc::authorize_in_window(
        "project_lens_db_prepare_save",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let db = load_global_lens_db()?;
    let group = session
        .project
        .lens_groups
        .iter()
        .find(|group| group.id == lens_group_id)
        .ok_or_else(|| format!("lens group not found: {lens_group_id}"))?;
    let project_id = session
        .project_path
        .as_ref()
        .and_then(|path| path.file_stem())
        .and_then(|value| value.to_str())
        .unwrap_or("project");
    let preview = db
        .prepare_save_from_lens_group(
            group,
            target,
            variant_key,
            quality,
            &session.project.lens_db_compatibility_corpus(project_id),
            session.project_path.as_ref().and_then(|project_path| {
                aurastitch_project::lens_db::probe_group_image_size(
                    project_path,
                    &session.project,
                    &lens_group_id,
                )
            }),
        )
        .map_err(|e| e.to_string())?;
    Ok(LensDbSavePreviewResponse {
        global_db_path: aurastitch_project::default_lens_db_path()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
        preview,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_db_commit_save(
    window: tauri::Window,
    preview: aurastitch_project::lens_db::LensDbSavePreviewV1,
) -> Result<LensDbWriteResponse, String> {
    ipc::authorize_in_window(
        "project_lens_db_commit_save",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let mut db = load_global_lens_db()?;
    db.commit_save_preview(&preview, true)
        .map_err(|e| e.to_string())?;
    save_global_lens_db(&db)?;
    Ok(LensDbWriteResponse {
        global_db_path: aurastitch_project::default_lens_db_path()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
        backups: db.backups.len(),
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_db_restore_backup(
    window: tauri::Window,
    backup_id: String,
) -> Result<LensDbWriteResponse, String> {
    ipc::authorize_in_window(
        "project_lens_db_restore_backup",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let mut db = load_global_lens_db()?;
    db.restore_backup(&backup_id).map_err(|e| e.to_string())?;
    save_global_lens_db(&db)?;
    Ok(LensDbWriteResponse {
        global_db_path: aurastitch_project::default_lens_db_path()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
        backups: db.backups.len(),
    })
}

/// Lens Database dialog: list the user lens DB entries plus the
/// bundled factory entries (merged view; user entries override factory entries
/// on identity conflict — see `aurastitch_project::factory_db`). Factory rows
/// are read-only: `lens_db_delete` only ever touches the user store.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn lens_db_list() -> Result<LensDbListResponse, String> {
    let db = load_global_lens_db()?;
    let merged = aurastitch_project::factory_db::merged_lens_db(&db);
    Ok(LensDbListResponse {
        global_db_path: aurastitch_project::default_lens_db_path()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
        entries: merged.entries,
        backups: db.backups.len(),
    })
}

/// Delete a user lens DB entry. Every variant is backed up
/// first — the same backup discipline `project_lens_db_commit_save` uses for
/// replaces — so `project_lens_db_restore_backup` can resurrect the entry.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn lens_db_delete(
    window: tauri::Window,
    entry_stable_id: String,
) -> Result<LensDbWriteResponse, String> {
    ipc::authorize_in_window(
        "lens_db_delete",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let mut db = load_global_lens_db()?;
    db.delete_entry(&entry_stable_id, true)
        .map_err(|e| e.to_string())?;
    save_global_lens_db(&db)?;
    Ok(LensDbWriteResponse {
        global_db_path: aurastitch_project::default_lens_db_path()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
        backups: db.backups.len(),
    })
}

/// Lens Database dialog: append a fresh placeholder entry
/// (the "+" action). Refinement goes through the calibration/save flows.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn lens_db_add_entry(window: tauri::Window) -> Result<LensDbEntryAddedResponse, String> {
    ipc::authorize_in_window(
        "lens_db_add_entry",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let mut db = load_global_lens_db()?;
    let entry_stable_id = db.add_placeholder_entry().map_err(|e| e.to_string())?;
    save_global_lens_db(&db)?;
    Ok(LensDbEntryAddedResponse {
        global_db_path: aurastitch_project::default_lens_db_path()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
        entry_stable_id,
        backups: db.backups.len(),
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_remove(
    state: tauri::State<'_, AppState>,
    profile_id: String,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.remove_lens_profile(&profile_id);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_rename(
    state: tauri::State<'_, AppState>,
    profile_id: String,
    name: String,
) -> Result<ProjectStateResponse, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("profile name must be non-empty".to_string());
    }
    with_session_edit_response(&state, |session| {
        let mut p = session
            .project
            .lens_profile_by_id(&profile_id)
            .cloned()
            .ok_or_else(|| format!("lens profile not found: {profile_id}"))?;
        p.name = name.clone();
        session
            .project
            .update_lens_profile(p)
            .map_err(|e| e.to_string())?;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_export_aura_exchange(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    profile_id: String,
    out_path: String,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "project_lens_profile_export_aura_exchange",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    let p = session
        .project
        .lens_profile_by_id(&profile_id)
        .cloned()
        .ok_or_else(|| format!("lens profile not found: {profile_id}"))?;
    let path = std::path::Path::new(&out_path);
    aurastitch_project::lens_profiles::save_exchange_profile_json(&p, path)
        .map_err(|e| format!("export lens profile to {out_path}: {e}"))?;
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_lens_profile_export_opencv(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    profile_id: String,
    out_path: String,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "project_lens_profile_export_opencv",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    let p = session
        .project
        .lens_profile_by_id(&profile_id)
        .cloned()
        .ok_or_else(|| format!("lens profile not found: {profile_id}"))?;
    let bytes = aurastitch_project::lens_profiles::export_profile_to_opencv_json(&p)
        .map_err(|e| e.to_string())?;
    std::fs::write(&out_path, bytes).map_err(|e| format!("write {out_path}: {e}"))?;
    Ok(())
}
