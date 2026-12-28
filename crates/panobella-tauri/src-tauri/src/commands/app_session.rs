//! App/session lifecycle commands: launch context, recent files, per-window
//! session target registration, and open-path planning.

use crate::services::launch::OpenedFiles;
use serde::Serialize;
use std::path::PathBuf;

use crate::ipc;
use crate::paths;
use crate::services::batch_list::{summarize_batch_list_path, BatchListSummaryResponse};
use crate::services::launch::{
    classify_open_path, is_image_extension, path_extension_lower,
    spawn_additional_instance_for_target, LaunchContext, OpenTargetKind, ResolvedOpenTarget,
};
use crate::services::session::{
    load_recent_file_responses, record_recent_path, RecentFileEntryResponse,
};
use crate::services::session_runtime::{
    load_session_runtime, prune_stale_runtime_windows, runtime_targets, save_session_runtime,
    session_runtime_now_unix_sec, SessionRuntimeEntryV1,
};
use crate::settings;
use crate::AppState;

#[derive(Debug, Serialize)]
pub(crate) struct OpenPathPlanResponse {
    image_paths: Vec<String>,
    project_paths: Vec<String>,
    viewer_paths: Vec<String>,
    batch_lists: Vec<BatchListSummaryResponse>,
    unsupported_paths: Vec<String>,
    errors: Vec<String>,
}

/// Only the main renderer may complete a user-confirmed native quit. The
/// confirmation is explicit: menu quit can also carry exit code 0.
#[tauri::command]
pub(crate) fn app_quit_confirmed(
    app: tauri::AppHandle,
    window: tauri::Window,
    confirmation: tauri::State<'_, crate::app_runtime::QuitConfirmation>,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "app_quit_confirmed",
        ipc::CommandCapability::AppAdmin,
        window.label(),
    )?;
    if window.label() != "main" {
        return Err("only the main window may confirm quit".into());
    }
    confirmation
        .0
        .store(true, std::sync::atomic::Ordering::SeqCst);
    app.exit(0);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn app_get_launch_context(
    state: tauri::State<'_, AppState>,
    opened: tauri::State<'_, OpenedFiles>,
) -> LaunchContext {
    opened.launch_context(&state.launch_context)
}

/// The project Finder asked for, once.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn app_take_opened_file(opened: tauri::State<'_, OpenedFiles>) -> Option<String> {
    opened.take().map(|path| path.display().to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn app_get_recent_files(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<RecentFileEntryResponse>, String> {
    let settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    Ok(load_recent_file_responses(&settings))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn app_mark_recent_file(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    path: String,
    kind: OpenTargetKind,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "app_mark_recent_file",
        ipc::CommandCapability::AppAdmin,
        window.label(),
    )?;
    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    let path = PathBuf::from(path);
    let recent_kind = match kind {
        OpenTargetKind::Project => settings::RecentFileKindV1::Project,
        OpenTargetKind::Viewer => settings::RecentFileKindV1::Viewer,
        OpenTargetKind::BatchList => settings::RecentFileKindV1::BatchList,
        OpenTargetKind::None | OpenTargetKind::Unsupported => {
            return Err("unsupported recent file kind".to_string())
        }
    };
    record_recent_path(&mut settings, &path, recent_kind);
    settings.save().map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn app_register_session_target(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    path: String,
    kind: OpenTargetKind,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "app_register_session_target",
        ipc::CommandCapability::AppAdmin,
        window.label(),
    )?;
    let recent_kind = match kind {
        OpenTargetKind::Project => settings::RecentFileKindV1::Project,
        OpenTargetKind::Viewer => settings::RecentFileKindV1::Viewer,
        OpenTargetKind::BatchList => settings::RecentFileKindV1::BatchList,
        OpenTargetKind::None | OpenTargetKind::Unsupported => {
            return Err("unsupported session target kind".to_string())
        }
    };
    let path = PathBuf::from(path);
    let now = session_runtime_now_unix_sec();
    let pid = std::process::id();

    let mut runtime = load_session_runtime();
    prune_stale_runtime_windows(&mut runtime, now);
    runtime.windows.retain(|entry| entry.pid != pid);
    runtime.windows.push(SessionRuntimeEntryV1 {
        pid,
        path: path.clone(),
        kind: recent_kind,
        updated_unix_sec: now,
    });
    save_session_runtime(&runtime)?;
    let session_windows = runtime_targets(&runtime);

    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    let mut settings_changed = false;
    if settings.recent_files.first()
        != Some(&settings::RecentFileEntryV1 {
            path: path.clone(),
            kind: recent_kind,
        })
    {
        record_recent_path(&mut settings, &path, recent_kind);
        settings_changed = true;
    }
    if settings.last_session.windows != session_windows {
        settings.set_last_session_windows(session_windows);
        settings_changed = true;
    }
    if settings_changed {
        settings.save().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn app_unregister_session_target(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "app_unregister_session_target",
        ipc::CommandCapability::AppAdmin,
        window.label(),
    )?;
    let now = session_runtime_now_unix_sec();
    let pid = std::process::id();
    let mut runtime = load_session_runtime();
    prune_stale_runtime_windows(&mut runtime, now);
    runtime.windows.retain(|entry| entry.pid != pid);
    save_session_runtime(&runtime)?;

    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    if !runtime.windows.is_empty() {
        settings.set_last_session_windows(runtime_targets(&runtime));
        settings.save().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn app_plan_open_paths(paths: Vec<String>) -> Result<OpenPathPlanResponse, String> {
    let mut image_paths = Vec::new();
    let mut project_paths = Vec::new();
    let mut viewer_paths = Vec::new();
    let mut batch_lists = Vec::new();
    let mut unsupported_paths = Vec::new();
    let mut errors = Vec::new();

    for raw in paths {
        if paths::reject_url_like_path(&raw).is_err() {
            unsupported_paths.push(raw);
            continue;
        }
        let path = PathBuf::from(&raw);
        if path_extension_lower(&path)
            .as_deref()
            .is_some_and(is_image_extension)
        {
            image_paths.push(raw);
            continue;
        }
        match classify_open_path(&path, false) {
            OpenTargetKind::Project => project_paths.push(raw),
            OpenTargetKind::Viewer => viewer_paths.push(raw),
            OpenTargetKind::BatchList => match summarize_batch_list_path(&path) {
                Ok(summary) => batch_lists.push(summary),
                Err(err) => errors.push(err),
            },
            OpenTargetKind::Unsupported | OpenTargetKind::None => unsupported_paths.push(raw),
        }
    }

    Ok(OpenPathPlanResponse {
        image_paths,
        project_paths,
        viewer_paths,
        batch_lists,
        unsupported_paths,
        errors,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn app_open_path_in_new_window(
    window: tauri::Window,
    path: String,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "app_open_path_in_new_window",
        ipc::CommandCapability::OpenExternal,
        window.label(),
    )?;
    let path = PathBuf::from(path);
    let kind = classify_open_path(&path, false);
    if matches!(kind, OpenTargetKind::Unsupported | OpenTargetKind::None) {
        return Err(format!("unsupported open target: {}", path.display()));
    }
    spawn_additional_instance_for_target(&ResolvedOpenTarget { path, kind })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;

    #[test]
    fn app_plan_open_paths_keeps_valid_entries_when_a_batch_list_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");
        blank_project().save_json(&project_path).unwrap();

        let valid_batch_path = dir.path().join("batch_state.json");
        panobella_batch::save_state_atomic(
            &valid_batch_path,
            &panobella_batch::BatchState::new(vec![panobella_batch::BatchJob {
                id: "job-1".to_string(),
                name: "job-1".to_string(),
                project_path: project_path.clone(),
                output_dir: dir.path().join("out"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            }]),
        )
        .unwrap();

        let invalid_batch_path = dir.path().join("broken.batch.json");
        std::fs::write(&invalid_batch_path, b"{{ not json ").unwrap();

        let plan = app_plan_open_paths(vec![
            valid_batch_path.display().to_string(),
            invalid_batch_path.display().to_string(),
        ])
        .unwrap();

        assert_eq!(plan.batch_lists.len(), 1);
        assert_eq!(
            plan.batch_lists[0].path,
            valid_batch_path.display().to_string()
        );
        assert_eq!(plan.errors.len(), 1);
        assert!(plan.errors[0].contains("broken.batch.json"));
    }
}
