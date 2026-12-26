use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::settings::{MonitorProfileMode, PreferencesV1};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MonitorSummary {
    pub key: String,
    pub name: String,
    pub position: [i32; 2],
    pub size: [u32; 2],
    pub scale_factor: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonitorProfileSource {
    Disabled,
    Manual,
    PerMonitorOverride,
    AutomaticDetected,
    AutomaticFallback,
}

impl MonitorProfileSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Manual => "manual",
            Self::PerMonitorOverride => "per_monitor_override",
            Self::AutomaticDetected => "automatic_detected",
            Self::AutomaticFallback => "automatic_fallback",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedMonitorPreviewProfile {
    pub source: MonitorProfileSource,
    pub resolved_path: Option<PathBuf>,
    pub warnings: Vec<String>,
}

pub fn monitor_key(name: &str, position: [i32; 2], size: [u32; 2], scale_factor: f64) -> String {
    let _ = (position, scale_factor);
    format!("{}|{}x{}", sanitize_monitor_name(name), size[0], size[1])
}

pub fn resolve_monitor_preview_profile(
    prefs: &PreferencesV1,
    current_monitor: Option<&MonitorSummary>,
    config_dir: &Path,
) -> ResolvedMonitorPreviewProfile {
    let monitor_settings = &prefs.monitor_color_preview;
    match monitor_settings.mode {
        MonitorProfileMode::Off => ResolvedMonitorPreviewProfile {
            source: MonitorProfileSource::Disabled,
            resolved_path: None,
            warnings: Vec::new(),
        },
        MonitorProfileMode::Manual => {
            let mut warnings = Vec::new();
            let resolved_path = monitor_settings
                .manual_profile
                .as_ref()
                .map(|p| resolve_profile_path(config_dir, p));
            if resolved_path.is_none() {
                warnings.push(
                    "Monitor ICC preview is set to manual, but no profile path is configured."
                        .to_string(),
                );
            }
            ResolvedMonitorPreviewProfile {
                source: MonitorProfileSource::Manual,
                resolved_path,
                warnings,
            }
        }
        MonitorProfileMode::Automatic => {
            let mut warnings = Vec::new();
            let Some(monitor) = current_monitor else {
                warnings.push(
                    "Current monitor could not be determined; preview falls back to unmanaged display output."
                        .to_string(),
                );
                return ResolvedMonitorPreviewProfile {
                    source: MonitorProfileSource::AutomaticFallback,
                    resolved_path: None,
                    warnings,
                };
            };

            if let Some((path, used_legacy_key)) =
                lookup_monitor_override(monitor_settings, monitor)
            {
                if used_legacy_key {
                    warnings.push(format!(
                        "Using a legacy monitor ICC override key for '{}'; resave preferences to migrate it to the current stable monitor key.",
                        monitor.name
                    ));
                }
                warnings.push(format!(
                    "Using the saved ICC override for monitor '{}'.",
                    monitor.name
                ));
                return ResolvedMonitorPreviewProfile {
                    source: MonitorProfileSource::PerMonitorOverride,
                    resolved_path: Some(resolve_profile_path(config_dir, path)),
                    warnings,
                };
            }

            if let Some(path) = detect_automatic_profile_path(monitor, config_dir) {
                warnings.push(format!(
                    "Automatically resolved a monitor ICC profile for '{}' using environment or config-directory discovery.",
                    monitor.name
                ));
                return ResolvedMonitorPreviewProfile {
                    source: MonitorProfileSource::AutomaticDetected,
                    resolved_path: Some(path),
                    warnings,
                };
            }

            warnings.push(format!(
                "No automatic ICC profile could be resolved for '{}' on {}; preview falls back to unmanaged output until you add a per-monitor override or provide an auto-detectable profile path.",
                monitor.name,
                std::env::consts::OS
            ));
            ResolvedMonitorPreviewProfile {
                source: MonitorProfileSource::AutomaticFallback,
                resolved_path: None,
                warnings,
            }
        }
    }
}

fn lookup_monitor_override<'a>(
    settings: &'a crate::settings::MonitorColorPreviewSettingsV1,
    monitor: &MonitorSummary,
) -> Option<(&'a PathBuf, bool)> {
    if let Some(path) = settings.per_monitor_profiles.get(&monitor.key) {
        return Some((path, false));
    }
    for legacy_key in legacy_monitor_keys(monitor) {
        if let Some(path) = settings.per_monitor_profiles.get(&legacy_key) {
            return Some((path, true));
        }
    }
    None
}

fn legacy_monitor_keys(monitor: &MonitorSummary) -> Vec<String> {
    vec![format!(
        "{}|{}x{}|{},{}|{:.3}",
        sanitize_monitor_name(&monitor.name),
        monitor.size[0],
        monitor.size[1],
        monitor.position[0],
        monitor.position[1],
        monitor.scale_factor
    )]
}

fn detect_automatic_profile_path(monitor: &MonitorSummary, config_dir: &Path) -> Option<PathBuf> {
    let env_suffix = sanitize_monitor_env_suffix(&monitor.name);
    for key in [
        format!("AURASTITCH_MONITOR_ICC_{env_suffix}"),
        "AURASTITCH_MONITOR_ICC".to_string(),
        "ICC_PROFILE".to_string(),
        "DISPLAY_ICC_PROFILE".to_string(),
    ] {
        if let Some(value) = std::env::var_os(&key).filter(|value| !value.is_empty()) {
            return Some(resolve_profile_path(config_dir, Path::new(&value)));
        }
    }

    let stem = sanitize_monitor_file_stem(&monitor.name);
    [
        config_dir.join("monitor-icc").join(format!("{stem}.icc")),
        config_dir.join("monitor-icc").join(format!("{stem}.icm")),
        config_dir
            .join("monitor-icc")
            .join(format!("{}.icc", monitor.key)),
        config_dir
            .join("monitor-icc")
            .join(format!("{}.icm", monitor.key)),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

pub fn resolve_profile_path(config_dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        config_dir.join(path)
    }
}

fn sanitize_monitor_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        "unnamed-monitor".to_string()
    } else {
        trimmed.replace('|', "/")
    }
}

fn sanitize_monitor_file_stem(name: &str) -> String {
    sanitize_monitor_name(name)
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

fn sanitize_monitor_env_suffix(name: &str) -> String {
    let suffix = sanitize_monitor_name(name)
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    suffix.trim_matches('_').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{MonitorColorPreviewSettingsV1, MonitorProfileMode};
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn clear_monitor_icc_env() {
        unsafe {
            std::env::remove_var("AURASTITCH_MONITOR_ICC_STUDIO_DISPLAY");
            std::env::remove_var("AURASTITCH_MONITOR_ICC");
            std::env::remove_var("ICC_PROFILE");
            std::env::remove_var("DISPLAY_ICC_PROFILE");
        }
    }

    fn prefs(mode: MonitorProfileMode) -> PreferencesV1 {
        PreferencesV1 {
            monitor_color_preview: MonitorColorPreviewSettingsV1 {
                mode,
                manual_profile: None,
                per_monitor_profiles: Default::default(),
            },
            ..PreferencesV1::default()
        }
    }

    fn monitor() -> MonitorSummary {
        MonitorSummary {
            key: monitor_key("Studio Display", [0, 0], [5120, 2880], 2.0),
            name: "Studio Display".to_string(),
            position: [0, 0],
            size: [5120, 2880],
            scale_factor: 2.0,
        }
    }

    #[test]
    fn monitor_key_is_stable_and_sanitized() {
        assert_eq!(
            monitor_key("Left | Panel", [10, 20], [1920, 1080], 1.25),
            "Left / Panel|1920x1080"
        );
    }

    #[test]
    fn manual_mode_uses_explicit_profile() {
        let mut p = prefs(MonitorProfileMode::Manual);
        p.monitor_color_preview.manual_profile = Some(PathBuf::from("profiles/main.icc"));
        let resolved = resolve_monitor_preview_profile(&p, Some(&monitor()), Path::new("/cfg"));
        assert_eq!(resolved.source, MonitorProfileSource::Manual);
        assert_eq!(
            resolved.resolved_path,
            Some(PathBuf::from("/cfg/profiles/main.icc"))
        );
        assert!(resolved.warnings.is_empty());
    }

    #[test]
    fn automatic_mode_prefers_saved_override() {
        let m = monitor();
        let mut p = prefs(MonitorProfileMode::Automatic);
        p.monitor_color_preview
            .per_monitor_profiles
            .insert(m.key.clone(), PathBuf::from("icc/studio.icc"));
        let resolved = resolve_monitor_preview_profile(&p, Some(&m), Path::new("/cfg"));
        assert_eq!(resolved.source, MonitorProfileSource::PerMonitorOverride);
        assert_eq!(
            resolved.resolved_path,
            Some(PathBuf::from("/cfg/icc/studio.icc"))
        );
        assert!(resolved
            .warnings
            .iter()
            .any(|w| w.contains("saved ICC override")));
    }

    #[test]
    fn automatic_mode_accepts_legacy_override_keys() {
        let m = monitor();
        let mut p = prefs(MonitorProfileMode::Automatic);
        p.monitor_color_preview.per_monitor_profiles.insert(
            format!(
                "{}|{}x{}|{},{}|{:.3}",
                m.name, m.size[0], m.size[1], m.position[0], m.position[1], m.scale_factor
            ),
            PathBuf::from("icc/legacy.icc"),
        );

        let resolved = resolve_monitor_preview_profile(&p, Some(&m), Path::new("/cfg"));
        assert_eq!(resolved.source, MonitorProfileSource::PerMonitorOverride);
        assert_eq!(
            resolved.resolved_path,
            Some(PathBuf::from("/cfg/icc/legacy.icc"))
        );
        assert!(resolved
            .warnings
            .iter()
            .any(|w| w.contains("legacy monitor ICC override key")));
    }

    #[test]
    fn automatic_mode_detects_profile_in_config_dir() {
        let _guard = env_lock().lock().unwrap();
        clear_monitor_icc_env();
        let dir = tempfile::tempdir().unwrap();
        let auto_dir = dir.path().join("monitor-icc");
        std::fs::create_dir_all(&auto_dir).unwrap();
        let detected = auto_dir.join("studio-display.icc");
        std::fs::write(&detected, b"icc").unwrap();

        let resolved = resolve_monitor_preview_profile(
            &prefs(MonitorProfileMode::Automatic),
            Some(&monitor()),
            dir.path(),
        );
        assert_eq!(resolved.source, MonitorProfileSource::AutomaticDetected);
        assert_eq!(resolved.resolved_path, Some(detected));
    }

    #[test]
    fn automatic_mode_detects_profile_from_environment() {
        let _guard = env_lock().lock().unwrap();
        clear_monitor_icc_env();
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join("display.icc");
        std::fs::write(&env_path, b"icc").unwrap();
        unsafe {
            std::env::set_var("AURASTITCH_MONITOR_ICC_STUDIO_DISPLAY", &env_path);
        }

        let resolved = resolve_monitor_preview_profile(
            &prefs(MonitorProfileMode::Automatic),
            Some(&monitor()),
            dir.path(),
        );
        assert_eq!(resolved.source, MonitorProfileSource::AutomaticDetected);
        assert_eq!(resolved.resolved_path, Some(env_path.clone()));

        unsafe {
            std::env::remove_var("AURASTITCH_MONITOR_ICC_STUDIO_DISPLAY");
        }
    }

    #[test]
    fn automatic_mode_warns_without_override() {
        let _guard = env_lock().lock().unwrap();
        clear_monitor_icc_env();
        let resolved = resolve_monitor_preview_profile(
            &prefs(MonitorProfileMode::Automatic),
            Some(&monitor()),
            Path::new("/cfg"),
        );
        assert_eq!(resolved.source, MonitorProfileSource::AutomaticFallback);
        assert!(resolved.resolved_path.is_none());
        assert!(resolved
            .warnings
            .iter()
            .any(|w| w.contains("No automatic ICC profile could be resolved")));
    }

    #[test]
    fn automatic_mode_warns_when_monitor_unknown() {
        let resolved = resolve_monitor_preview_profile(
            &prefs(MonitorProfileMode::Automatic),
            None,
            Path::new("/cfg"),
        );
        assert_eq!(resolved.source, MonitorProfileSource::AutomaticFallback);
        assert!(resolved
            .warnings
            .iter()
            .any(|w| w.contains("Current monitor could not be determined")));
    }
}
