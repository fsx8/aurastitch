//! User settings and preferences commands, GPU device listing, and the
//! monitor-preview status query.

use serde::Serialize;
use std::collections::BTreeMap;

use crate::ipc;
use crate::services::dirs::resolved_cache_dir;
use crate::services::monitor::{monitor_preview_status_for_window, MonitorPreviewStatusResponse};
use crate::services::pipeline::apply_pipeline_runtime_settings;
use crate::services::session::{session_response, ProjectStateResponse};
use crate::settings;
use crate::AppState;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct GpuDeviceInfoResponse {
    id: String,
    name: String,
    backend: String,
    device_type: String,
    vendor: u32,
    device: u32,
}

#[derive(Debug, Serialize)]
pub(crate) struct SettingsPreferencesResponse {
    preferences: settings::PreferencesV1,
    #[serde(default)]
    preferences_sources: BTreeMap<String, String>,
    managed_defaults_path: Option<String>,
    #[serde(default)]
    managed_defaults_warnings: Vec<String>,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn settings_get(
    state: tauri::State<'_, AppState>,
) -> Result<SettingsPreferencesResponse, String> {
    let settings = state
        .settings
        .lock()
        .map(|s| s.clone())
        .map_err(|_| "settings lock poisoned".to_string())?;
    let (prefs_sources, managed_path, warnings) = settings::preferences_sources_for_ui(&settings);
    Ok(SettingsPreferencesResponse {
        preferences: settings.preferences,
        preferences_sources: prefs_sources,
        managed_defaults_path: managed_path.map(|p| p.display().to_string()),
        managed_defaults_warnings: warnings,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn settings_set_restore_last_session(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    enabled: bool,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "settings_set_restore_last_session",
        ipc::CommandCapability::AppAdmin,
        window.label(),
    )?;
    {
        let mut settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        settings.restore_last_session = enabled;
        settings.save().map_err(|e| e.to_string())?;
    }
    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn settings_list_gpu_devices() -> Result<Vec<GpuDeviceInfoResponse>, String> {
    // Async command: adapter enumeration can take seconds and must not block
    // the main/UI thread at startup.
    aurastitch_gpu::wgpu_device::list_devices()
        .await
        .map(|devices| {
            devices
                .into_iter()
                .map(|device| GpuDeviceInfoResponse {
                    id: device.id,
                    name: device.name,
                    backend: device.backend,
                    device_type: device.device_type,
                    vendor: device.vendor,
                    device: device.device,
                })
                .collect()
        })
        .map_err(|e| e.to_string())
}

/// Last completed desktop render's GPU-path observation for the Preferences
/// ▸ Advanced diagnostics readout. `None` until the first render; the
/// observation is updated by every render the app runs (create, export,
/// align/optimize, editor preview) from the renderer's own fallback
/// telemetry.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn settings_get_gpu_render_diagnostics(
    state: tauri::State<'_, AppState>,
) -> Result<Option<crate::services::pipeline::GpuRenderDiagnosticsSnapshot>, String> {
    state
        .gpu_diagnostics
        .lock()
        .map(|guard| guard.clone())
        .map_err(|_| "gpu diagnostics lock poisoned".to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn settings_set_preferences(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    preferences: settings::PreferencesV1,
) -> Result<SettingsPreferencesResponse, String> {
    ipc::authorize_in_window(
        "settings_set_preferences",
        ipc::CommandCapability::AppAdmin,
        window.label(),
    )?;
    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    let old_cache_dir = resolved_cache_dir(&settings.preferences);
    let old_classic = settings.preferences.classic_window;
    settings.preferences = preferences;
    settings.save().map_err(|e| e.to_string())?;
    // The two main windows have their own menus.
    let classic = settings.preferences.classic_window;
    if old_classic != classic {
        crate::app_runtime::build_app_menu(&app, classic)
            .and_then(|menu| app.set_menu(menu))
            .map_err(|e| e.to_string())?;
    }

    // Apply runtime effects (best-effort).
    let cache_dir = resolved_cache_dir(&settings.preferences);
    drop(settings);

    // This sync command used to park the MAIN THREAD on the job-held
    // pipeline mutex when a job (align/optimize/final render) was running.
    // Both updates are best-effort, so they use try_lock and are skipped
    // while a job holds the pipeline: the running job keeps its pipeline, and
    // the next pipeline consumer re-creates it with the resolved cache dir
    // and re-applies the GPU settings (every render site sets them). Behavior
    // is identical when no job runs (try_lock succeeds immediately).
    if old_cache_dir != cache_dir {
        if let Ok(mut guard) = state.pipeline.try_lock() {
            *guard = aurastitch_pipeline::Pipeline::new(cache_dir);
        }
    }
    if let Ok(mut guard) = state.pipeline.try_lock() {
        let prefs = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?
            .preferences
            .clone();
        apply_pipeline_runtime_settings(&mut guard, &prefs);
    }

    let settings = state
        .settings
        .lock()
        .map(|s| s.clone())
        .map_err(|_| "settings lock poisoned".to_string())?;
    let (prefs_sources, managed_path, warnings) = settings::preferences_sources_for_ui(&settings);
    Ok(SettingsPreferencesResponse {
        preferences: settings.preferences,
        preferences_sources: prefs_sources,
        managed_defaults_path: managed_path.map(|p| p.display().to_string()),
        managed_defaults_warnings: warnings,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn settings_get_monitor_preview_status(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
) -> Result<MonitorPreviewStatusResponse, String> {
    let prefs = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?
        .preferences
        .clone();
    monitor_preview_status_for_window(&window, &prefs)
}
