//! Session-scoped helpers shared across project-touching command domains:
//! the undo-tracked edit wrapper, autosave, the canonical session response,
//! and the response structs those commands return.

use serde::Serialize;

use crate::paths;
use crate::settings;
use crate::undo;
use crate::OpenTargetKind;
use crate::{AppState, SessionState};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RecentFileEntryResponse {
    pub(crate) path: String,
    pub(crate) kind: OpenTargetKind,
}
/// Standard command boilerplate: lock the session, run an undo-tracked edit,
/// autosave, release the lock, and build the standard response.
///
/// Single implementation so the lock discipline (never acquire `settings`
/// while holding `session` -- acquire the settings snapshot first, see
/// `project_save`) and the edit/autosave ordering cannot drift per command.
pub(crate) fn with_session_edit_response(
    state: &AppState,
    edit: impl FnOnce(&mut SessionState) -> Result<(), String>,
) -> Result<ProjectStateResponse, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    apply_edit(&mut session, edit)?;
    maybe_autosave(state, &mut session)?;
    drop(session);
    session_response(state)
}
pub(crate) fn apply_edit<F>(session: &mut SessionState, f: F) -> Result<(), String>
where
    F: FnOnce(&mut SessionState) -> Result<(), String>,
{
    let before_project = session.project.clone();
    let before_dirty = session.dirty;
    let before_path = session.project_path.clone();

    if let Err(e) = f(session) {
        session.project = before_project;
        session.dirty = before_dirty;
        session.project_path = before_path;
        return Err(e);
    }

    session.undo.push_undo(undo::UndoEntry {
        project: before_project,
        dirty: before_dirty,
    });
    session.undo.clear_redo();
    Ok(())
}
pub(crate) fn blank_project() -> aurastitch_project::AuraProjectV1 {
    aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::for_new_capture(),
        color_management: Default::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1 {
            level_from_lines: true,
            ..Default::default()
        },
        editor: aurastitch_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}
pub(crate) fn load_recent_file_responses(
    settings: &settings::UserSettingsV1,
) -> Vec<RecentFileEntryResponse> {
    settings
        .recent_files
        .iter()
        .map(|entry| RecentFileEntryResponse {
            path: entry.path.display().to_string(),
            kind: entry.kind.into(),
        })
        .collect()
}
#[derive(Debug, Serialize)]
pub(crate) struct ProjectStateResponse {
    pub(crate) project_path: Option<String>,
    pub(crate) autosave_path: Option<String>,
    pub(crate) recovery_available: bool,
    /// True when the config-dir autosave of the last
    /// untitled session exists while a *saved* project is open — the crash
    /// left unsaved work the boot restore skipped. The UI offers to restore
    /// it via `project_restore_autosave { which: "untitled" }`.
    #[serde(default)]
    pub(crate) untitled_autosave_available: bool,
    pub(crate) dirty: bool,
    pub(crate) undo: UndoStateResponse,
    pub(crate) project: aurastitch_project::AuraProjectV1,
    pub(crate) editor_preview_mode: aurastitch_project::EditorPreviewModeV1,
    pub(crate) recent_projects: Vec<String>,
    pub(crate) recent_files: Vec<RecentFileEntryResponse>,
    pub(crate) session_restore_enabled: bool,
    pub(crate) preferences: settings::PreferencesV1,
    #[serde(default)]
    pub(crate) preferences_sources: BTreeMap<String, String>,
    pub(crate) managed_defaults_path: Option<String>,
    #[serde(default)]
    pub(crate) managed_defaults_warnings: Vec<String>,
    /// Stale-solution warning: true when a stored camera solution
    /// no longer matches its alignment inputs (edited control points, changed
    /// images/lens data) or no longer covers every image — i.e. the next
    /// render/optimize will re-solve. Computed backend-side by re-running
    /// `camera_solution_inputs_hash`; false when no solution is stored.
    #[serde(default)]
    pub(crate) solution_stale: bool,
}
#[derive(Debug, Serialize)]
pub(crate) struct UndoStateResponse {
    pub(crate) can_undo: bool,
    pub(crate) can_redo: bool,
    pub(crate) undo_len: usize,
    pub(crate) redo_len: usize,
}
pub(crate) fn autosave_path_for_project(project_path: Option<&Path>) -> anyhow::Result<PathBuf> {
    match project_path {
        Some(p) => {
            let parent = p.parent().unwrap_or_else(|| Path::new("."));
            let stem = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("project.json");
            Ok(parent.join(format!("{stem}.autosave.json")))
        }
        None => Ok(paths::config_dir()?.join("unsaved.autosave.json")),
    }
}
/// Best-effort removal of the untitled session's config-dir autosave
/// (`unsaved.autosave.json`, `autosave_path_for_project(None)`).
///
/// That file is stale once the user has explicitly
/// discarded the untitled session (new/open with "Discard changes") or saved
/// it under a real path (save/Save As) — keeping it made the session response
/// report `untitled_autosave_available` forever, which kept re-raising the
/// recovery prompt.
pub(crate) fn remove_untitled_autosave() {
    if let Ok(dir) = paths::config_dir() {
        remove_untitled_autosave_at(&dir);
    }
}
/// `remove_untitled_autosave` against an explicit config dir (unit-testable;
/// `paths::config_dir` itself is not redirectable in tests).
pub(crate) fn remove_untitled_autosave_at(config_dir: &Path) {
    let _ = std::fs::remove_file(config_dir.join("unsaved.autosave.json"));
}
pub(crate) fn recovery_available(project_path: Option<&Path>, autosave_path: &Path) -> bool {
    if !autosave_path.is_file() {
        return false;
    }
    let Ok(as_meta) = std::fs::metadata(autosave_path) else {
        return false;
    };
    let as_mtime = as_meta.modified().ok();

    let Some(project_path) = project_path else {
        return true;
    };
    if !project_path.is_file() {
        return true;
    }
    let Ok(p_meta) = std::fs::metadata(project_path) else {
        return true;
    };
    let p_mtime = p_meta.modified().ok();
    match (as_mtime, p_mtime) {
        (Some(a), Some(p)) => a > p,
        _ => true,
    }
}
pub(crate) fn session_response(state: &AppState) -> Result<ProjectStateResponse, String> {
    session_response_handles(&state.session, &state.settings)
}

/// Handle-based `session_response` for the blocking edit cores:
/// `spawn_blocking` closures own cloned `Arc` handles, not an `&AppState`
/// (see the `AppState` field notes in main.rs).
pub(crate) fn session_response_handles(
    session: &Arc<Mutex<SessionState>>,
    settings: &Arc<Mutex<settings::UserSettingsV1>>,
) -> Result<ProjectStateResponse, String> {
    let (
        project_path,
        dirty,
        undo,
        project,
        editor_preview_mode,
        autosave_path,
        recovery_available,
        untitled_autosave_available,
        solution_stale,
    ) = {
        let session = session.lock().map_err(|_| "session lock poisoned")?;
        let autosave_path = autosave_path_for_project(session.project_path.as_deref())
            .map_err(|e| e.to_string())?;
        let recovery_available =
            recovery_available(session.project_path.as_deref(), autosave_path.as_path());
        // The config-dir autosave of the last *untitled*
        // session. Only interesting while a saved project is open — when no
        // project is open this same file IS the session's own autosave, and
        // `recovery_available` already covers it.
        let untitled_autosave_available = session.project_path.is_some()
            && autosave_path_for_project(None)
                .map(|p| p.is_file())
                .unwrap_or(false);
        let solution_stale = solution_stale_flag(&session.project);
        (
            session.project_path.clone(),
            session.dirty,
            UndoStateResponse {
                can_undo: session.undo.can_undo(),
                can_redo: session.undo.can_redo(),
                undo_len: session.undo.undo_len(),
                redo_len: session.undo.redo_len(),
            },
            session.project.clone(),
            session.editor_preview_mode,
            autosave_path,
            recovery_available,
            untitled_autosave_available,
            solution_stale,
        )
    };

    let settings = settings.lock().map_err(|_| "settings lock poisoned")?;

    let (prefs_sources, managed_path, warnings) = settings::preferences_sources_for_ui(&settings);

    Ok(ProjectStateResponse {
        project_path: project_path.as_ref().map(|p| p.display().to_string()),
        autosave_path: Some(autosave_path.display().to_string()),
        recovery_available,
        untitled_autosave_available,
        dirty,
        undo,
        project,
        editor_preview_mode,
        recent_projects: settings
            .recent_projects
            .iter()
            .map(|p| p.display().to_string())
            .collect(),
        recent_files: load_recent_file_responses(&settings),
        session_restore_enabled: settings.restore_last_session,
        preferences: settings.preferences.clone(),
        preferences_sources: prefs_sources,
        managed_defaults_path: managed_path.map(|p| p.display().to_string()),
        managed_defaults_warnings: warnings,
        solution_stale,
    })
}

/// Stale-solution warning: a stored solution is stale when it no longer
/// covers every image, or its recorded alignment-inputs fingerprint no longer
/// matches the project (edited control points, changed image content, lens
/// data, etc.). No stored solution = nothing to be stale relative to.
pub(crate) fn solution_stale_flag(project: &aurastitch_project::AuraProjectV1) -> bool {
    let Some(solution) = project.camera_solution.as_ref() else {
        return false;
    };
    // v2 = solver world y-up (ADR-0011); v1 solutions are stale by definition.
    if solution.version != 2 {
        return true;
    }
    if solution.poses.len() != project.images.len()
        || !project
            .images
            .iter()
            .all(|img| solution.poses.contains_key(&img.id))
    {
        return true;
    }
    aurastitch_project::camera_solution_inputs_hash(project) != solution.inputs_hash
}
pub(crate) fn record_recent_path(
    settings: &mut settings::UserSettingsV1,
    path: &Path,
    kind: settings::RecentFileKindV1,
) {
    settings.push_recent_file(path, kind);
    if kind == settings::RecentFileKindV1::Project {
        let project_path = path.to_path_buf();
        settings.last_open_project = Some(project_path.clone());
        settings.push_recent_project(&project_path);
    }
}
pub(crate) fn maybe_autosave(state: &AppState, session: &mut SessionState) -> Result<(), String> {
    maybe_autosave_handles(&state.settings, session)
}

/// Handle-based `maybe_autosave` for the blocking edit cores
/// (spawn_blocking closures own the cloned settings `Arc`, not an
/// `&AppState`). The serialize + writes still hold the CALLER's session lock
/// by design (one atomic edit + autosave under the same acquisition) — the
/// commands converted to the pattern simply run that combined section on
/// the blocking pool instead of the main thread.
pub(crate) fn maybe_autosave_handles(
    settings: &Arc<Mutex<settings::UserSettingsV1>>,
    session: &mut SessionState,
) -> Result<(), String> {
    let autosave_path =
        autosave_path_for_project(session.project_path.as_deref()).map_err(|e| e.to_string())?;
    let (autosave_enabled, autosave_interval_sec, autosave_keep_n) = {
        let settings = settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        (
            settings.preferences.autosave_enabled,
            settings.preferences.autosave_interval_sec,
            settings.preferences.autosave_keep_n,
        )
    };
    if autosave_enabled {
        let interval = std::time::Duration::from_secs(autosave_interval_sec.max(1) as u64);
        let now = std::time::Instant::now();
        if let Some(last) = session.last_autosave_at {
            if now.duration_since(last) < interval {
                return Ok(());
            }
        }

        // Serialize once and re-use the bytes for both the single autosave file and the rolling
        // autosave timeline.
        let mut p = session.project.clone();
        p.normalize_for_save();
        let bytes = serde_json::to_vec_pretty(&p).map_err(|e| e.to_string())?;

        // Keep the legacy single autosave file for quick recovery detection.
        let opts = aurastitch_project::project_fs::ProjectSaveOptions {
            disable_backups: true,
            backup_keep_n: 0,
            ..Default::default()
        };
        let _ = aurastitch_project::project_fs::save_project_bytes(&autosave_path, &bytes, &opts);

        // Also write a rolling autosave snapshot (timeline) when we have a real project path.
        if let Some(project_path) = session.project_path.as_deref() {
            let prev = session.last_autosave_bytes.as_deref();
            let keep_n = autosave_keep_n as usize;
            let _ = aurastitch_project::project_fs::save_autosave_snapshot(
                project_path,
                &bytes,
                prev,
                keep_n.max(1),
                true,
            );
        }

        session.last_autosave_at = Some(now);
        session.last_autosave_bytes = Some(bytes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_project_enables_image_leveling_and_optimum_seams() {
        let project = blank_project();
        assert!(project.metadata_placement.auto_level);
        assert!(project.metadata_placement.level_from_lines);
        assert_eq!(project.photometric.seam, "on");
        assert_eq!(project.photometric.seam_mode, "graphcut");
        assert_eq!(project.photometric.seam_precision, -1);
        assert_eq!(project.photometric.seam_mincut_band, 8);
        assert!(project.photometric.seam_align);
        assert_eq!(project.photometric.deghost, "auto");
    }
    use crate::undo;
    use crate::SessionState;
    #[test]
    fn apply_edit_pushes_undo_and_undo_restores_project_and_dirty() {
        let mut session = SessionState {
            project_path: None,
            project: blank_project(),
            editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
            dirty: false,
            undo: undo::UndoStack::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        };
        let w0 = session.project.editor.output_width;
        assert!(!session.undo.can_undo());
        apply_edit(&mut session, |s| {
            s.project.editor.output_width = w0 + 123;
            s.dirty = true;
            Ok(())
        })
        .unwrap();
        assert!(session.undo.can_undo());
        assert!(!session.undo.can_redo());
        assert_eq!(session.project.editor.output_width, w0 + 123);
        assert!(session.dirty);
        let current = undo::UndoEntry {
            project: session.project.clone(),
            dirty: session.dirty,
        };
        let prev = session.undo.undo(current).expect("expected undo entry");
        session.project = prev.project;
        session.dirty = prev.dirty;
        assert_eq!(session.project.editor.output_width, w0);
        assert!(!session.dirty);
    }
    #[test]
    fn redo_is_cleared_on_new_edit_after_undo() {
        let mut session = SessionState {
            project_path: None,
            project: blank_project(),
            editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
            dirty: false,
            undo: undo::UndoStack::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        };
        let w0 = session.project.editor.output_width;
        apply_edit(&mut session, |s| {
            s.project.editor.output_width = w0 + 1;
            s.dirty = true;
            Ok(())
        })
        .unwrap();
        apply_edit(&mut session, |s| {
            s.project.editor.output_width = w0 + 2;
            s.dirty = true;
            Ok(())
        })
        .unwrap();
        // Undo last edit (back to +1) leaving redo available.
        let current = undo::UndoEntry {
            project: session.project.clone(),
            dirty: session.dirty,
        };
        let prev = session.undo.undo(current).unwrap();
        session.project = prev.project;
        session.dirty = prev.dirty;
        assert_eq!(session.project.editor.output_width, w0 + 1);
        assert!(session.undo.can_redo());
        // New edit should clear redo.
        apply_edit(&mut session, |s| {
            s.project.editor.output_width = w0 + 77;
            s.dirty = true;
            Ok(())
        })
        .unwrap();
        assert!(!session.undo.can_redo());
    }
    #[test]
    fn apply_edit_rolls_back_on_error_and_does_not_push_undo() {
        let mut session = SessionState {
            project_path: None,
            project: blank_project(),
            editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
            dirty: false,
            undo: undo::UndoStack::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        };
        let w0 = session.project.editor.output_width;
        let err = apply_edit(&mut session, |s| {
            s.project.editor.output_width = w0 + 999;
            s.dirty = true;
            Err("boom".to_string())
        })
        .unwrap_err();
        assert!(err.contains("boom"));
        assert_eq!(session.project.editor.output_width, w0);
        assert!(!session.dirty);
        assert!(!session.undo.can_undo());
        assert_eq!(session.undo.undo_len(), 0);
        assert_eq!(session.undo.redo_len(), 0);
    }

    fn image(id: u32) -> aurastitch_project::ProjectImageV1 {
        aurastitch_project::ProjectImageV1 {
            id,
            image: aurastitch_project::ImageRef {
                path: format!("img{id}.jpg").into(),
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
        }
    }

    /// The untitled-autosave marker is removed (and
    /// removal is idempotent) — the discard/save paths call this so a stale
    /// `unsaved.autosave.json` cannot keep re-raising the recovery prompt.
    #[test]
    fn remove_untitled_autosave_at_deletes_marker_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("unsaved.autosave.json");
        std::fs::write(&marker, b"{}").unwrap();
        remove_untitled_autosave_at(dir.path());
        assert!(!marker.exists());
        // Missing marker: a no-op, not an error.
        remove_untitled_autosave_at(dir.path());
    }

    /// The staleness flag mirrors the render path's own
    /// solution reuse checks (`project_camera_solution_result`).
    #[test]
    fn solution_stale_flag_tracks_inputs_hash_and_coverage() {
        let mut project = blank_project();
        project.images.push(image(0));
        project.images.push(image(1));
        project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: None,
                    image_i: 0,
                    image_j: 1,
                    point_i: [10.0, 10.0],
                    point_j: [20.0, 12.0],
                    enabled: Some(true),
                    weight: None,
                }],
            },
        ));

        // No stored solution: nothing to be stale relative to.
        assert!(!solution_stale_flag(&project));

        // Fresh solution covering every image: not stale.
        let identity = || aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let poses: std::collections::BTreeMap<u32, aurastitch_core::types::CameraPose> =
            [(0u32, identity()), (1u32, identity())]
                .into_iter()
                .collect();
        project.camera_solution = Some(
            aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
                version: 2, // solver world y-up (ADR-0011)
                poses: poses.clone(),
                inputs_hash: aurastitch_project::camera_solution_inputs_hash(&project),
                mean_reprojection_error_px: 0.5,
                solver: "test".to_string(),
                placement: None,
            },
        );
        assert!(!solution_stale_flag(&project));

        // Editing a control point invalidates the fingerprint.
        if let Some(aurastitch_core::control_points::ControlPoints::V1(v1)) =
            project.control_points.as_mut()
        {
            v1.points[0].point_j[1] += 2.0;
        }
        assert!(
            solution_stale_flag(&project),
            "CP edit must mark the solution stale"
        );

        // A solution that no longer covers every image is stale outright.
        let mut short = blank_project();
        short.images.push(image(0));
        short.images.push(image(1));
        short.images.push(image(2));
        short.camera_solution = Some(
            aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
                version: 2, // solver world y-up (ADR-0011)
                poses,
                inputs_hash: aurastitch_project::camera_solution_inputs_hash(&short),
                mean_reprojection_error_px: 0.5,
                solver: "test".to_string(),
                placement: None,
            },
        );
        assert!(
            solution_stale_flag(&short),
            "pose coverage gap must mark the solution stale"
        );
    }
}
