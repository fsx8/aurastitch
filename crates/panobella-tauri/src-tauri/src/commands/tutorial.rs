//! First-run tutorial: materializes the tiny sample tutorial project and
//! opens it as the live session.

use crate::ipc;
use crate::paths;
use crate::services::diag::diag_string;
use crate::services::session::{record_recent_path, session_response, ProjectStateResponse};
use crate::settings;
use crate::AppState;

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn tutorial_start_tiny(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "tutorial_start_tiny",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let base = paths::config_dir()
        .map_err(|e| e.to_string())?
        .join("onboarding");
    let dir = base.join("tutorial_tiny");
    panobella_project::samples::write_sample_project(
        panobella_project::samples::SampleProjectKind::TutorialTiny,
        &dir,
    )
    .map_err(|e| diag_string("tutorial_start_tiny", e))?;
    let project_path = dir.join("project.json");
    let mut proj = panobella_project::PanobellaProjectV1::load_json(&project_path)
        .map_err(|e| diag_string("tutorial_start_tiny", e))?;

    // Ensure the tutorial project stays in sync with the built-in tutorial recipe.
    // This also makes the recipe documentation truthful (the tutorial really uses it).
    let recipe = panobella_project::recipes::builtin_recipes()
        .into_iter()
        .find(|r| r.id == "tutorial_deterministic")
        .ok_or_else(|| "missing builtin recipe tutorial_deterministic".to_string())?;
    recipe.apply_to_project(&mut proj);
    proj.save_json(&project_path)
        .map_err(|e| diag_string("tutorial_start_tiny", e))?;

    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let preview_mode = proj.editor_ui.post_process.preview_mode;
    session.project_path = Some(project_path.clone());
    session.project = proj;
    session.editor_preview_mode = preview_mode;
    session.dirty = false;
    session.undo.clear();
    session.last_autosave_at = None;
    session.last_autosave_bytes = None;
    drop(session);

    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    record_recent_path(
        &mut settings,
        &project_path,
        settings::RecentFileKindV1::Project,
    );
    settings.save().map_err(|e| e.to_string())?;
    drop(settings);

    session_response(&state)
}
