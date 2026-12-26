//! Recipe browsing and application: built-in recipe listing/export and
//! applying recipes (builtin or file) to the live project.

use serde::Serialize;

use crate::ipc;
use crate::paths;
use crate::services::diag::diag_string;
use crate::services::session::{
    apply_edit, maybe_autosave, session_response, ProjectStateResponse,
};
use crate::AppState;

#[derive(Debug, Serialize)]
pub(crate) struct RecipeSummaryResponse {
    id: String,
    name: String,
    description: Option<String>,
    app_version_min: String,
    explanation_md: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct ApplyRecipeResponse {
    recipe_id: String,
    changed: Vec<String>,
    state: ProjectStateResponse,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn recipes_list_builtin() -> Result<Vec<RecipeSummaryResponse>, String> {
    let recipes = aurastitch_project::recipes::builtin_recipes();
    Ok(recipes
        .into_iter()
        .map(|r| RecipeSummaryResponse {
            id: r.id,
            name: r.name,
            description: r.description,
            app_version_min: r.app_version_min,
            explanation_md: r.explanation_md,
        })
        .collect())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn recipe_export_builtin(
    window: tauri::Window,
    id: String,
    out_path: String,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "recipe_export_builtin",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let out_path = paths::user_picked_save_path(&out_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let recipes = aurastitch_project::recipes::builtin_recipes();
    let r = recipes
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("unknown builtin recipe id={id}"))?;
    r.save_json(&out_path).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_apply_builtin_recipe(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    recipe_id: String,
) -> Result<ApplyRecipeResponse, String> {
    ipc::authorize_in_window(
        "project_apply_builtin_recipe",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let recipes = aurastitch_project::recipes::builtin_recipes();
    let recipe = recipes
        .into_iter()
        .find(|r| r.id == recipe_id)
        .ok_or_else(|| format!("unknown recipe id={recipe_id}"))?;

    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let before = session.project.clone();
    apply_edit(&mut session, |session| {
        recipe.apply_to_project(&mut session.project);
        session.dirty = true;
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    let after = session.project.clone();
    drop(session);

    let changed = aurastitch_project::RecipeV1::diff_summary_paths(&before, &after)
        .map_err(|e| diag_string("project_apply_builtin_recipe", e))?;
    let state_resp = session_response(&state)?;
    Ok(ApplyRecipeResponse {
        recipe_id: recipe.id,
        changed,
        state: state_resp,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_apply_recipe_file(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    recipe_path: String,
) -> Result<ApplyRecipeResponse, String> {
    ipc::authorize_in_window(
        "project_apply_recipe_file",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let recipe_path = paths::user_picked_existing_file(&recipe_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let recipe = aurastitch_project::RecipeV1::load_json(&recipe_path)
        .map_err(|e| diag_string("project_apply_recipe_file", e))?;

    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let before = session.project.clone();
    apply_edit(&mut session, |session| {
        recipe.apply_to_project(&mut session.project);
        session.dirty = true;
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    let after = session.project.clone();
    drop(session);

    let changed = aurastitch_project::RecipeV1::diff_summary_paths(&before, &after)
        .map_err(|e| diag_string("project_apply_recipe_file", e))?;
    let state_resp = session_response(&state)?;
    Ok(ApplyRecipeResponse {
        recipe_id: recipe.id,
        changed,
        state: state_resp,
    })
}
