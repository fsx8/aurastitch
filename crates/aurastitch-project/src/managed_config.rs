use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

pub const ENV_GLOBAL_CONFIG_DIR: &str = "AURASTITCH_GLOBAL_CONFIG_DIR";
pub const MANAGED_DEFAULTS_FILENAME: &str = "managed_defaults.json";
pub const USER_TEMPLATES_DIRNAME: &str = "templates";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ManagedDefaultsV1 {
    pub version: u32,
    #[serde(default = "default_preferences_json")]
    pub preferences: serde_json::Value,
    #[serde(default)]
    pub template_dirs: Vec<PathBuf>,
}

fn default_preferences_json() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

impl Default for ManagedDefaultsV1 {
    fn default() -> Self {
        Self {
            version: 1,
            preferences: default_preferences_json(),
            template_dirs: Vec::new(),
        }
    }
}

impl ManagedDefaultsV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!("unsupported managed defaults version {}", self.version);
        }
        if !self.preferences.is_object() {
            anyhow::bail!("managed defaults preferences must be a JSON object");
        }
        Ok(())
    }

    pub fn resolved_template_dirs(&self, base_dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for d in &self.template_dirs {
            let resolved = if d.is_absolute() {
                d.clone()
            } else {
                base_dir.join(d)
            };
            if out.iter().any(|p| p == &resolved) {
                continue;
            }
            out.push(resolved);
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct ManagedDefaultsLoad {
    pub search_paths: Vec<PathBuf>,
    pub used_path: Option<PathBuf>,
    pub managed_defaults: Option<ManagedDefaultsV1>,
    pub warnings: Vec<String>,
}

impl ManagedDefaultsLoad {
    pub fn managed_preferences_json(&self) -> serde_json::Value {
        self.managed_defaults
            .as_ref()
            .map(|d| d.preferences.clone())
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()))
    }
}

pub fn global_config_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var(ENV_GLOBAL_CONFIG_DIR) {
        if !p.trim().is_empty() {
            return Some(PathBuf::from(p));
        }
    }

    Some(default_global_config_dir())
}

pub fn default_global_config_dir() -> PathBuf {
    if cfg!(windows) {
        let base = std::env::var_os("PROGRAMDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        return base.join("AuraStitch");
    }
    if cfg!(target_os = "macos") {
        return PathBuf::from("/Library/Application Support/AuraStitch");
    }
    // Linux and other Unix-ish targets.
    PathBuf::from("/etc/aurastitch")
}

pub fn managed_defaults_search_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = global_config_dir() {
        out.push(dir.join(MANAGED_DEFAULTS_FILENAME));
    }
    out
}

pub fn default_user_templates_dir() -> anyhow::Result<PathBuf> {
    Ok(crate::global_db::default_user_config_dir()?.join(USER_TEMPLATES_DIRNAME))
}

/// Best-effort load of managed defaults.
///
/// - Missing files are not an error.
/// - Unreadable/invalid files are reported as warnings and ignored.
pub fn load_managed_defaults() -> ManagedDefaultsLoad {
    let search_paths = managed_defaults_search_paths();
    let mut warnings = Vec::new();

    for path in search_paths.iter().cloned() {
        if !path.is_file() {
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                warnings.push(format!(
                    "managed defaults unreadable ({}): {e}",
                    path.display()
                ));
                continue;
            }
        };
        let parsed: ManagedDefaultsV1 = match serde_json::from_slice(&bytes)
            .with_context(|| format!("parse {}", path.display()))
        {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!(
                    "managed defaults invalid ({}): {e:#}",
                    path.display()
                ));
                continue;
            }
        };
        if let Err(e) = parsed.validate() {
            warnings.push(format!(
                "managed defaults rejected ({}): {e:#}",
                path.display()
            ));
            continue;
        }

        return ManagedDefaultsLoad {
            search_paths,
            used_path: Some(path),
            managed_defaults: Some(parsed),
            warnings,
        };
    }

    ManagedDefaultsLoad {
        search_paths,
        used_path: None,
        managed_defaults: None,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_lock() -> &'static std::sync::Mutex<()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        &LOCK
    }

    #[test]
    fn search_paths_include_env_override_dir() {
        let _guard = env_lock().lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var(ENV_GLOBAL_CONFIG_DIR, dir.path());
        let paths = managed_defaults_search_paths();
        assert_eq!(paths, vec![dir.path().join(MANAGED_DEFAULTS_FILENAME)]);
        std::env::remove_var(ENV_GLOBAL_CONFIG_DIR);
    }

    #[test]
    fn missing_managed_defaults_is_not_an_error() {
        let _guard = env_lock().lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var(ENV_GLOBAL_CONFIG_DIR, dir.path());
        let loaded = load_managed_defaults();
        assert!(loaded.managed_defaults.is_none());
        assert!(loaded.used_path.is_none());
        assert!(loaded.warnings.is_empty());
        std::env::remove_var(ENV_GLOBAL_CONFIG_DIR);
    }

    #[test]
    fn invalid_managed_defaults_are_ignored_with_warning() {
        let _guard = env_lock().lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var(ENV_GLOBAL_CONFIG_DIR, dir.path());
        let p = dir.path().join(MANAGED_DEFAULTS_FILENAME);
        std::fs::write(&p, b"{ not json ").unwrap();
        let loaded = load_managed_defaults();
        assert!(loaded.managed_defaults.is_none());
        assert!(loaded.used_path.is_none());
        assert!(!loaded.warnings.is_empty());
        std::env::remove_var(ENV_GLOBAL_CONFIG_DIR);
    }

    #[test]
    fn template_dirs_resolve_relative_paths_against_base() {
        let cfg = ManagedDefaultsV1 {
            template_dirs: vec![PathBuf::from("templates"), PathBuf::from("/abs/t")],
            ..Default::default()
        };
        let base = Path::new("/etc/aurastitch");
        let resolved = cfg.resolved_template_dirs(base);
        assert_eq!(resolved[0], PathBuf::from("/etc/aurastitch/templates"));
        assert_eq!(resolved[1], PathBuf::from("/abs/t"));
    }
}
