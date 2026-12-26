//! Monitor-preview ICC resolution and compensation shared by the settings
//! command and the editor render commands.

use serde::Serialize;

use crate::monitor_preview;
use crate::paths;
use crate::settings;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub(crate) struct MonitorPreviewStatusResponse {
    current_monitor: Option<monitor_preview::MonitorSummary>,
    available_monitors: Vec<monitor_preview::MonitorSummary>,
    mode: settings::MonitorProfileMode,
    resolved_source: String,
    resolved_profile_path: Option<String>,
    resolved_profile_description: Option<String>,
    applied: bool,
    #[serde(default)]
    warnings: Vec<String>,
}
pub(crate) fn monitor_summary_from_tauri(
    monitor: &tauri::Monitor,
) -> monitor_preview::MonitorSummary {
    let name = monitor
        .name()
        .cloned()
        .unwrap_or_else(|| "Unnamed monitor".to_string());
    let position = [monitor.position().x, monitor.position().y];
    let size = [monitor.size().width, monitor.size().height];
    monitor_preview::MonitorSummary {
        key: monitor_preview::monitor_key(&name, position, size, monitor.scale_factor()),
        name,
        position,
        size,
        scale_factor: monitor.scale_factor(),
    }
}
pub(crate) fn monitor_preview_status_for_window(
    window: &tauri::Window,
    prefs: &settings::PreferencesV1,
) -> Result<MonitorPreviewStatusResponse, String> {
    let current_monitor = window
        .current_monitor()
        .map_err(|e| e.to_string())?
        .as_ref()
        .map(monitor_summary_from_tauri);
    let available_monitors = window
        .available_monitors()
        .map_err(|e| e.to_string())?
        .iter()
        .map(monitor_summary_from_tauri)
        .collect::<Vec<_>>();
    let config_dir = paths::config_dir().unwrap_or_else(|_| PathBuf::from("."));
    let resolved = monitor_preview::resolve_monitor_preview_profile(
        prefs,
        current_monitor.as_ref(),
        &config_dir,
    );
    let mut warnings = resolved.warnings.clone();
    let mut applied = false;
    let mut resolved_profile_description = None;

    if let Some(path) = resolved.resolved_path.as_ref() {
        if !path.is_file() {
            warnings.push(format!(
                "Monitor ICC profile not found: {}. Preview falls back to unmanaged output.",
                path.display()
            ));
        } else {
            match aurastitch_core::color::inspect_icc_profile(path) {
                Ok(info) => {
                    resolved_profile_description = info.description.clone();
                    warnings.extend(info.warnings.clone());
                    if info.supports_matrix_shaper_preview {
                        applied = true;
                    } else {
                        warnings.push(format!(
                            "Monitor ICC profile '{}' is not suitable for preview compensation in this build; preview falls back to unmanaged output.",
                            path.display()
                        ));
                    }
                }
                Err(e) => warnings.push(format!(
                    "Monitor ICC profile '{}' is invalid or unsupported: {e}. Preview falls back to unmanaged output.",
                    path.display()
                )),
            }
        }
    }

    warnings.sort();
    warnings.dedup();

    Ok(MonitorPreviewStatusResponse {
        current_monitor,
        available_monitors,
        mode: prefs.monitor_color_preview.mode.clone(),
        resolved_source: resolved.source.as_str().to_string(),
        resolved_profile_path: resolved
            .resolved_path
            .as_ref()
            .map(|p| p.display().to_string()),
        resolved_profile_description,
        applied,
        warnings,
    })
}
pub(crate) fn apply_monitor_preview_compensation(
    window: &tauri::Window,
    prefs: &settings::PreferencesV1,
    rgba: &mut image::RgbaImage,
    warnings: &mut Vec<String>,
) {
    if let Ok(status) = monitor_preview_status_for_window(window, prefs) {
        warnings.extend(status.warnings.clone());
        if let Some(path) = status.resolved_profile_path.as_ref() {
            if status.applied {
                match aurastitch_core::color::load_display_icc_profile(Path::new(path)) {
                    Ok(profile) => profile.apply_to_srgb_rgba8(rgba.as_mut()),
                    Err(e) => warnings.push(format!(
                        "Monitor ICC profile '{}' could not be applied after validation: {e}",
                        path
                    )),
                }
            }
        }
    }
}
