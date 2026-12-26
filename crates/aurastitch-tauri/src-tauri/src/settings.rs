use std::{collections::BTreeMap, path::PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::{atomic_fs::write_file_atomic, paths};

fn json_deep_merge(into: &mut serde_json::Value, overlay: &serde_json::Value) {
    use serde_json::Value;
    match (into, overlay) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                match a.get_mut(k) {
                    Some(existing) => json_deep_merge(existing, v),
                    None => {
                        a.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (into_any, overlay_any) => {
            *into_any = overlay_any.clone();
        }
    }
}

fn json_diff_overrides(
    base: &serde_json::Value,
    desired: &serde_json::Value,
) -> Option<serde_json::Value> {
    use serde_json::{Map, Value};

    if base == desired {
        return None;
    }

    match (base, desired) {
        (Value::Object(a), Value::Object(b)) => {
            let mut out = Map::new();
            let mut keys: Vec<&String> = b.keys().collect();
            keys.sort();
            for k in keys {
                let bv = a.get(k).unwrap_or(&Value::Null);
                let dv = b.get(k).unwrap_or(&Value::Null);
                if let Some(d) = json_diff_overrides(bv, dv) {
                    out.insert(k.clone(), d);
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(Value::Object(out))
            }
        }
        _ => Some(desired.clone()),
    }
}

fn json_object_keys(v: &serde_json::Value) -> std::collections::BTreeSet<String> {
    v.as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

/// Security-class preference keys that managed defaults (`managed_defaults.json`
/// in the global config dir) may never provide (threat model Finding F6).
///
/// These gates exist to require an explicit user action; whoever can write
/// the machine-level global config dir must not be able to pre-set them under
/// the user-overrides layer. The user's own setting always wins — only the
/// *managed* source is filtered, never the user's settings file.
///
/// Current list:
/// - `hooks.enabled` — runtime enable for executing external hook commands;
/// - `hooks.acknowledged_risks` — the explicit "hooks execute external
///   commands" acknowledgement;
/// - `hooks.allow_project_config` — running the hooks a project folder brings
///   along, which is off until the user turns it on;
/// - `updates.auto_check` — self-updater master gate: network update checks
///   stay opt-in per user (local-first, T5).
///
/// Surveyed and deliberately *not* excluded (still mergeable from managed):
/// - `hooks.allow_user_config` — the default is `true`; a managed writer can
///   only make it *more* restrictive (false), which is the safe direction;
/// - `warning_acknowledgements` — suppresses "do not show again" UI alerts
///   only; every enforcement gate (`hooks.acknowledged_risks`, capability
///   grants) is independent of them;
/// - grants (`PersistedGrantsV1`) and external-editor approvals
///   (`external_tools.json`) are not part of the preferences merge surface at
///   all — `ManagedDefaultsV1` carries only `preferences` + `template_dirs`.
pub const MANAGED_EXCLUDED_SECURITY_CLASS_KEYS: &[&str] = &[
    "hooks.enabled",
    "hooks.acknowledged_risks",
    "hooks.allow_project_config",
    "updates.auto_check",
];

/// Remove every security-class key from a managed preferences object before
/// it is deep-merged as the base layer. Only top-level-object children named
/// in [`MANAGED_EXCLUDED_SECURITY_CLASS_KEYS`] are touched.
fn strip_managed_security_class_keys(managed: &mut serde_json::Value) {
    let Some(obj) = managed.as_object_mut() else {
        return;
    };
    for key in MANAGED_EXCLUDED_SECURITY_CLASS_KEYS {
        let Some((top, child_key)) = key.split_once('.') else {
            // Defensive: a bare top-level key would be removed directly.
            obj.remove(*key);
            continue;
        };
        if let Some(child) = obj.get_mut(top).and_then(|v| v.as_object_mut()) {
            child.remove(child_key);
        }
    }
    // Prune child objects left empty by the strip so a managed file that only
    // carried security-class keys merges as a no-op.
    obj.retain(|_, v| !v.as_object().is_some_and(|m| m.is_empty()));
}

fn load_managed_preferences_json() -> (serde_json::Value, Option<PathBuf>, Vec<String>) {
    let loaded = aurastitch_project::load_managed_defaults();
    let managed_path = loaded.used_path.clone();
    let warnings = loaded.warnings.clone();
    let mut prefs = loaded.managed_preferences_json();
    if prefs.is_object() {
        strip_managed_security_class_keys(&mut prefs);
        (prefs, managed_path, warnings)
    } else {
        // Defensive: ManagedDefaultsV1::validate should prevent this.
        (
            serde_json::Value::Object(serde_json::Map::new()),
            managed_path,
            warnings,
        )
    }
}

fn compute_preferences_sources(
    effective_prefs: &PreferencesV1,
    managed_prefs_json: &serde_json::Value,
) -> BTreeMap<String, String> {
    let mut base =
        serde_json::to_value(PreferencesV1::default()).unwrap_or(serde_json::Value::Null);
    json_deep_merge(&mut base, managed_prefs_json);
    let desired = serde_json::to_value(effective_prefs).unwrap_or(serde_json::Value::Null);
    let overrides = json_diff_overrides(&base, &desired)
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));

    let managed_keys = json_object_keys(managed_prefs_json);
    let override_keys = json_object_keys(&overrides);

    let mut out = BTreeMap::new();
    for key in json_object_keys(&desired) {
        let src = if override_keys.contains(&key) {
            "user"
        } else if managed_keys.contains(&key) {
            "managed"
        } else {
            "default"
        };
        out.insert(key, src.to_string());
    }
    out
}

fn default_restore_last_session() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum GpuDefault {
    Off,
    On,
    #[default]
    IfAvailable,
    Specific,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum PreviewPreset {
    Fast,
    #[default]
    Balanced,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
#[derive(Default)]
pub enum ThreadCountPref {
    #[default]
    Auto,
    Manual {
        count: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum MonitorProfileMode {
    Off,
    #[default]
    Automatic,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum UiMode {
    #[default]
    Simple,
    Advanced,
}

/// UI theme preference. `None` until the user (or a managed default)
/// picks one; the frontend then defaults to dark (the darkroom palette).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemePrefV1 {
    Dark,
    Light,
    System,
}

/// One acknowledged "do not show this again" warning (`PtAlert`).
/// The value records what was acknowledged (e.g. a message fingerprint) so a
/// changed warning can legitimately ask again.
pub type WarningAcknowledgementsV1 = BTreeMap<String, String>;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MonitorColorPreviewSettingsV1 {
    #[serde(default)]
    pub mode: MonitorProfileMode,
    #[serde(default)]
    pub manual_profile: Option<PathBuf>,
    #[serde(default)]
    pub per_monitor_profiles: BTreeMap<String, PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HooksRuntimeSettingsV1 {
    /// Runtime enable for hook execution from the desktop app.
    ///
    /// Note: hook config files also have an `enabled` switch; both must be enabled.
    #[serde(default)]
    pub enabled: bool,

    /// Explicit acknowledgement that hooks execute external commands.
    #[serde(default)]
    pub acknowledged_risks: bool,

    /// Allow loading the per-user `hooks.json`.
    #[serde(default)]
    pub allow_user_config: bool,

    /// Allow loading the per-project `.aurastitch/hooks.json`. Off by default:
    /// enabling hooks for one's own scripts must not also run those of every
    /// project opened later.
    #[serde(default)]
    pub allow_project_config: bool,
}

impl Default for HooksRuntimeSettingsV1 {
    fn default() -> Self {
        Self {
            enabled: false,
            acknowledged_risks: false,
            allow_user_config: true,
            allow_project_config: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreferencesV1 {
    pub version: u32, // = 1
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub ui_mode: UiMode,
    /// UI theme; unset means the frontend default (dark) applies.
    #[serde(default)]
    pub theme: Option<ThemePrefV1>,
    /// Acknowledged "do not show again" warnings keyed by warning id.
    #[serde(default)]
    pub warning_acknowledgements: WarningAcknowledgementsV1,
    /// What happens after "Save and send to Batch
    /// Stitcher". `None`/`false` keeps the Batch Stitcher surface open (the
    /// "Leave the Batch Stitcher open" default); `true` switches back
    /// to the main window once the project is queued.
    #[serde(default)]
    pub close_batch_stitcher_when_done: Option<bool>,
    #[serde(default)]
    pub gpu_default: GpuDefault,
    #[serde(default)]
    pub gpu_device_id: Option<String>,
    #[serde(default)]
    pub cache_dir: Option<PathBuf>,
    #[serde(default)]
    pub scratch_dir: Option<PathBuf>,
    #[serde(default = "default_cache_max_mb")]
    pub cache_max_mb: u64,
    #[serde(default)]
    pub preview_preset: PreviewPreset,
    #[serde(default)]
    pub thread_count: ThreadCountPref,
    #[serde(default = "default_autosave_enabled")]
    pub autosave_enabled: bool,
    #[serde(default = "default_autosave_interval_sec")]
    pub autosave_interval_sec: u32,
    #[serde(default = "default_autosave_keep_n")]
    pub autosave_keep_n: u32,
    #[serde(default = "default_project_backup_keep_n")]
    pub project_backup_keep_n: u32,
    #[serde(default)]
    pub monitor_color_preview: MonitorColorPreviewSettingsV1,

    /// External automation hooks.
    #[serde(default)]
    pub hooks: HooksRuntimeSettingsV1,

    /// Self-updater: checks are opt-in (default off) and only run
    /// through the explicit "check now" affordance while enabled.
    #[serde(default)]
    pub updates: UpdatesRuntimeSettingsV1,
}

/// Runtime settings for the self-updater. Local-first: nothing
/// phones home unless the user turns checks on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdatesRuntimeSettingsV1 {
    /// Schema version. Defaults for payloads written by the frontend, whose
    /// preferences type omits this field — without the default every
    /// `normalizePreferences`-shaped save was rejected as missing `version`.
    #[serde(default = "default_updates_version")]
    pub version: u32,
    /// Master gate: the updater command refuses to run while false.
    #[serde(default = "default_updates_auto_check")]
    pub auto_check: bool,
}

fn default_updates_version() -> u32 {
    1
}

impl Default for UpdatesRuntimeSettingsV1 {
    fn default() -> Self {
        Self {
            version: 1,
            auto_check: false,
        }
    }
}

fn default_updates_auto_check() -> bool {
    false
}

fn default_cache_max_mb() -> u64 {
    1024
}

fn default_language() -> String {
    "en".to_string()
}

fn default_autosave_enabled() -> bool {
    true
}

fn default_autosave_interval_sec() -> u32 {
    30
}

fn default_autosave_keep_n() -> u32 {
    50
}

fn default_project_backup_keep_n() -> u32 {
    25
}

impl Default for PreferencesV1 {
    fn default() -> Self {
        Self {
            version: 1,
            language: default_language(),
            ui_mode: Default::default(),
            theme: None,
            warning_acknowledgements: BTreeMap::new(),
            close_batch_stitcher_when_done: None,
            gpu_default: Default::default(),
            gpu_device_id: None,
            cache_dir: None,
            scratch_dir: None,
            cache_max_mb: default_cache_max_mb(),
            preview_preset: Default::default(),
            thread_count: Default::default(),
            autosave_enabled: default_autosave_enabled(),
            autosave_interval_sec: default_autosave_interval_sec(),
            autosave_keep_n: default_autosave_keep_n(),
            project_backup_keep_n: default_project_backup_keep_n(),
            monitor_color_preview: Default::default(),
            hooks: HooksRuntimeSettingsV1::default(),
            updates: UpdatesRuntimeSettingsV1::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedGrantsV1 {
    #[serde(default = "persisted_grants_current_version")]
    pub version: u32, // = 1
    /// Per-window grant sets, excluding the main window (which always
    /// derives its grants from `ipc::BASELINE_GRANTED_CAPABILITIES` plus
    /// in-session user actions). Spawning a non-main window (e.g., a
    /// preview window) and granting it capabilities persists here so the
    /// grants survive an app restart.
    #[serde(default)]
    pub windows: BTreeMap<String, Vec<crate::ipc::CommandCapability>>,
}

fn persisted_grants_current_version() -> u32 {
    PersistedGrantsV1::CURRENT_VERSION
}

impl Default for PersistedGrantsV1 {
    fn default() -> Self {
        Self {
            version: Self::CURRENT_VERSION,
            windows: BTreeMap::new(),
        }
    }
}

impl PersistedGrantsV1 {
    pub const CURRENT_VERSION: u32 = 1;

    pub fn from_snapshot(snapshot: &[(String, Vec<crate::ipc::CommandCapability>)]) -> Self {
        let mut windows = BTreeMap::new();
        for (label, caps) in snapshot {
            // Skip the main window — its grants come from baseline, not
            // persistence. Persisting them would create a stale-source-of-
            // truth race with future baseline changes.
            if label == crate::ipc::DEFAULT_WINDOW_LABEL {
                continue;
            }
            if !caps.is_empty() {
                windows.insert(label.clone(), caps.clone());
            }
        }
        Self {
            version: Self::CURRENT_VERSION,
            windows,
        }
    }

    pub fn to_snapshot(&self) -> Vec<(String, Vec<crate::ipc::CommandCapability>)> {
        self.windows
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSettingsV1 {
    pub version: u32, // = 1
    #[serde(default)]
    pub recent_projects: Vec<PathBuf>,
    #[serde(default)]
    pub recent_files: Vec<RecentFileEntryV1>,
    #[serde(default)]
    pub last_open_project: Option<PathBuf>,
    #[serde(default = "default_restore_last_session")]
    pub restore_last_session: bool,
    #[serde(default)]
    pub last_session: SessionRestoreV1,
    #[serde(default)]
    pub preferences: PreferencesV1,
    /// Persisted per-window grants for non-main windows. The main window
    /// is intentionally not persisted (see [`PersistedGrantsV1`]).
    #[serde(default)]
    pub grants: PersistedGrantsV1,
}

impl Default for UserSettingsV1 {
    fn default() -> Self {
        Self {
            version: 1,
            recent_projects: Vec::new(),
            recent_files: Vec::new(),
            last_open_project: None,
            restore_last_session: default_restore_last_session(),
            last_session: SessionRestoreV1::default(),
            preferences: PreferencesV1::default(),
            grants: PersistedGrantsV1::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RecentFileKindV1 {
    Project,
    Viewer,
    BatchList,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct RecentFileEntryV1 {
    pub path: PathBuf,
    pub kind: RecentFileKindV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionWindowEntryV1 {
    pub path: PathBuf,
    pub kind: RecentFileKindV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SessionRestoreV1 {
    #[serde(default)]
    pub windows: Vec<SessionWindowEntryV1>,
}

impl UserSettingsV1 {
    pub fn load() -> anyhow::Result<Self> {
        let path = paths::settings_path()?;
        let (managed_prefs, _managed_path, _warnings) = load_managed_preferences_json();

        let raw_from_disk: serde_json::Value = if path.is_file() {
            let bytes = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?
        } else {
            serde_json::json!({ "version": 1 })
        };

        // Treat the on-disk /preferences object as overrides unless this is a legacy file.
        let prefs_format = raw_from_disk
            .pointer("/preferences_format")
            .and_then(|v| v.as_str())
            .unwrap_or("legacy");

        let user_prefs_overrides = raw_from_disk
            .pointer("/preferences")
            .cloned()
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));

        let mut base_prefs = serde_json::to_value(PreferencesV1::default())
            .context("serialize default preferences")?;
        json_deep_merge(&mut base_prefs, &managed_prefs);

        let mut effective_prefs = base_prefs.clone();
        json_deep_merge(&mut effective_prefs, &user_prefs_overrides);

        let mut effective_settings_raw = raw_from_disk.clone();
        if !effective_settings_raw.is_object() {
            effective_settings_raw = serde_json::Value::Object(serde_json::Map::new());
        }
        effective_settings_raw["version"] = serde_json::Value::Number(1.into());
        effective_settings_raw["preferences"] = effective_prefs;

        let mut s: Self = serde_json::from_value(effective_settings_raw)
            .with_context(|| format!("decode {}", path.display()))?;

        // Legacy compat only applies to legacy settings files.
        if prefs_format == "legacy" {
            apply_legacy_preferences_compat(&raw_from_disk, &mut s);
        }

        if s.version != 1 {
            s.version = 1;
        }
        Ok(s)
    }

    /// Path of the live settings file, if the config dir can be resolved.
    pub fn settings_file_path() -> Option<std::path::PathBuf> {
        paths::settings_path().ok()
    }

    /// Where an unreadable settings file is preserved before defaults kick in.
    pub fn corrupt_backup_path() -> Option<std::path::PathBuf> {
        paths::settings_path()
            .ok()
            .map(|p| p.with_extension("corrupt.json"))
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = paths::settings_path()?;
        let (managed_prefs, _managed_path, _warnings) = load_managed_preferences_json();
        let mut base_prefs = serde_json::to_value(PreferencesV1::default())
            .context("serialize default preferences")?;
        json_deep_merge(&mut base_prefs, &managed_prefs);
        let desired = serde_json::to_value(&self.preferences).context("serialize preferences")?;
        let overrides = json_diff_overrides(&base_prefs, &desired)
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));

        let mut raw = serde_json::to_value(self).context("serialize settings")?;
        if !raw.is_object() {
            raw = serde_json::Value::Object(serde_json::Map::new());
        }
        raw["version"] = serde_json::Value::Number(1.into());
        raw["preferences_format"] = serde_json::Value::String("overrides".to_string());
        raw["preferences"] = overrides;

        let bytes = serde_json::to_vec_pretty(&raw).context("serialize settings")?;
        write_file_atomic(&path, &bytes)
    }

    pub fn push_recent_project(&mut self, path: &PathBuf) {
        self.recent_projects.retain(|p| p != path);
        self.recent_projects.insert(0, path.clone());
        self.recent_projects.truncate(20);
    }

    pub fn push_recent_file(&mut self, path: &std::path::Path, kind: RecentFileKindV1) {
        self.recent_files.retain(|entry| entry.path != path);
        self.recent_files.insert(
            0,
            RecentFileEntryV1 {
                path: path.to_path_buf(),
                kind,
            },
        );
        self.recent_files.truncate(20);
    }

    pub fn set_last_session_windows<I>(&mut self, windows: I)
    where
        I: IntoIterator<Item = SessionWindowEntryV1>,
    {
        let mut normalized = Vec::new();
        for window in windows {
            if normalized.iter().any(|existing: &SessionWindowEntryV1| {
                existing.path == window.path && existing.kind == window.kind
            }) {
                continue;
            }
            normalized.push(window);
            if normalized.len() >= 8 {
                break;
            }
        }
        self.last_session = SessionRestoreV1 {
            windows: normalized,
        };
    }
}

fn apply_legacy_preferences_compat(raw: &serde_json::Value, settings: &mut UserSettingsV1) {
    let prefs_format = raw.pointer("/preferences_format").and_then(|v| v.as_str());
    if prefs_format.is_some() {
        return;
    }
    if raw.pointer("/preferences").is_some() && raw.pointer("/preferences/ui_mode").is_none() {
        settings.preferences.ui_mode = UiMode::Advanced;
    }
}

pub fn preferences_sources_for_ui(
    settings: &UserSettingsV1,
) -> (BTreeMap<String, String>, Option<PathBuf>, Vec<String>) {
    let (managed_prefs, managed_path, warnings) = load_managed_preferences_json();
    (
        compute_preferences_sources(&settings.preferences, &managed_prefs),
        managed_path,
        warnings,
    )
}

impl PreferencesV1 {
    pub fn resolved_gpu_runtime(&self) -> (bool, Option<String>) {
        match self.gpu_default {
            GpuDefault::Off => (false, None),
            GpuDefault::Specific => {
                let id = self.gpu_device_id.as_ref().and_then(|id| {
                    let trimmed = id.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_string())
                });
                (id.is_some(), id)
            }
            GpuDefault::On | GpuDefault::IfAvailable => (true, None),
        }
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
    fn preferences_default_to_automatic_monitor_preview() {
        let prefs = PreferencesV1::default();
        assert!(matches!(prefs.ui_mode, UiMode::Simple));
        assert!(matches!(
            prefs.monitor_color_preview.mode,
            MonitorProfileMode::Automatic
        ));
        assert!(prefs.gpu_device_id.is_none());
        assert!(prefs.scratch_dir.is_none());
        assert!(prefs.monitor_color_preview.manual_profile.is_none());
        assert!(prefs.monitor_color_preview.per_monitor_profiles.is_empty());
    }

    #[test]
    fn persisted_grants_roundtrip_excludes_main_window() {
        use crate::ipc::CommandCapability;
        let snapshot = vec![
            ("main".to_string(), vec![CommandCapability::CacheAdmin]),
            (
                "preview-window".to_string(),
                vec![CommandCapability::Hooks, CommandCapability::MetadataWrite],
            ),
        ];
        let persisted = PersistedGrantsV1::from_snapshot(&snapshot);
        // Main window is dropped (it derives from baseline, not persistence).
        assert!(!persisted.windows.contains_key("main"));
        assert_eq!(
            persisted.windows.get("preview-window"),
            Some(&vec![
                CommandCapability::Hooks,
                CommandCapability::MetadataWrite
            ])
        );

        // Round-trip back to a snapshot preserves the non-main window only.
        let restored = persisted.to_snapshot();
        assert!(restored.iter().all(|(l, _)| l != "main"));
        assert_eq!(restored.len(), 1);
    }

    #[test]
    fn user_settings_default_has_empty_grants() {
        let s = UserSettingsV1::default();
        assert_eq!(s.grants.version, PersistedGrantsV1::CURRENT_VERSION);
        assert!(s.grants.windows.is_empty());
    }

    #[test]
    fn user_settings_with_grants_serializes_and_deserializes() {
        use crate::ipc::CommandCapability;
        let mut s = UserSettingsV1::default();
        s.grants
            .windows
            .insert("preview-window".to_string(), vec![CommandCapability::Hooks]);
        let json = serde_json::to_string(&s).expect("serialize");
        let restored: UserSettingsV1 = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(
            restored.grants.windows.get("preview-window"),
            Some(&vec![CommandCapability::Hooks])
        );
    }

    #[test]
    fn legacy_settings_json_without_grants_field_loads_with_default() {
        // Pre-grants settings.json files (from before this field existed)
        // must continue to load, defaulting to an empty grants blob.
        let legacy = serde_json::json!({
            "version": 1,
            "recent_projects": [],
            "recent_files": [],
            "last_open_project": null,
            "restore_last_session": false,
            "last_session": { "open_tabs": [] },
            "preferences": { "version": 1, "language": "en" }
        });
        let s: UserSettingsV1 = serde_json::from_value(legacy).expect("deserialize legacy");
        assert!(s.grants.windows.is_empty());
        assert_eq!(s.grants.version, PersistedGrantsV1::CURRENT_VERSION);
    }

    #[test]
    fn legacy_settings_json_roundtrips_with_monitor_preview_defaults() {
        let json = r#"{
            "version": 1,
            "recent_projects": [],
            "recent_files": [],
            "last_open_project": null,
            "restore_last_session": true,
            "last_session": { "windows": [] },
            "preferences": {
                "version": 1,
                "ui_mode": "advanced",
                "gpu_default": "if_available",
                "gpu_device_id": null,
                "cache_dir": null,
                "scratch_dir": null,
                "cache_max_mb": 1024,
                "preview_preset": "balanced",
                "thread_count": { "mode": "auto" },
                "autosave_enabled": true,
                "autosave_interval_sec": 30,
                "autosave_keep_n": 50,
                "project_backup_keep_n": 25
            }
        }"#;
        let settings: UserSettingsV1 = serde_json::from_str(json).unwrap();
        assert_eq!(settings.preferences.language, "en");
        assert!(matches!(settings.preferences.ui_mode, UiMode::Advanced));
        assert!(matches!(
            settings.preferences.monitor_color_preview.mode,
            MonitorProfileMode::Automatic
        ));
        assert!(settings
            .preferences
            .monitor_color_preview
            .per_monitor_profiles
            .is_empty());
        assert!(settings.restore_last_session);
        assert!(settings.last_session.windows.is_empty());
    }

    #[test]
    fn legacy_settings_without_ui_mode_keep_advanced_behavior() {
        let raw = serde_json::json!({
            "version": 1,
            "recent_projects": [],
            "recent_files": [],
            "last_open_project": null,
            "restore_last_session": true,
            "last_session": { "windows": [] },
            "preferences": {
                "version": 1,
                "language": "en"
            }
        });
        let mut settings: UserSettingsV1 = serde_json::from_value(raw.clone()).unwrap();
        apply_legacy_preferences_compat(&raw, &mut settings);
        assert!(matches!(settings.preferences.ui_mode, UiMode::Advanced));
    }

    #[test]
    fn managed_defaults_apply_when_settings_file_is_missing() {
        let _guard = env_lock().lock().unwrap();
        let user_dir = tempfile::tempdir().unwrap();
        let global_dir = tempfile::tempdir().unwrap();
        std::env::set_var("AURASTITCH_CONFIG_DIR", user_dir.path());
        std::env::set_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR, global_dir.path());

        std::fs::create_dir_all(global_dir.path()).unwrap();
        std::fs::write(
            global_dir
                .path()
                .join(aurastitch_project::MANAGED_DEFAULTS_FILENAME),
            serde_json::json!({
                "version": 1,
                "preferences": {
                    "language": "fr",
                    "cache_max_mb": 2048
                },
                "template_dirs": []
            })
            .to_string(),
        )
        .unwrap();

        let loaded = UserSettingsV1::load().unwrap();
        assert_eq!(loaded.preferences.language, "fr");
        assert_eq!(loaded.preferences.cache_max_mb, 2048);

        std::env::remove_var("AURASTITCH_CONFIG_DIR");
        std::env::remove_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR);
    }

    /// Threat model F6: a machine-level `managed_defaults.json` cannot
    /// pre-set security-class preferences (`hooks.acknowledged_risks`,
    /// `hooks.enabled`, `updates.auto_check`). Non-security managed defaults
    /// still merge, and the user's own acknowledgement still works.
    #[test]
    fn managed_defaults_cannot_pre_set_security_class_preferences() {
        let _guard = env_lock().lock().unwrap();
        let user_dir = tempfile::tempdir().unwrap();
        let global_dir = tempfile::tempdir().unwrap();
        std::env::set_var("AURASTITCH_CONFIG_DIR", user_dir.path());
        std::env::set_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR, global_dir.path());

        std::fs::write(
            global_dir
                .path()
                .join(aurastitch_project::MANAGED_DEFAULTS_FILENAME),
            serde_json::json!({
                "version": 1,
                "preferences": {
                    "language": "fr",
                    "cache_max_mb": 2048,
                    "hooks": {
                        "enabled": true,
                        "acknowledged_risks": true,
                        "allow_project_config": true
                    },
                    "updates": { "version": 1, "auto_check": true }
                },
                "template_dirs": []
            })
            .to_string(),
        )
        .unwrap();

        // No user settings file: security-class keys stay at their safe
        // defaults while non-security managed defaults still merge.
        let loaded = UserSettingsV1::load().unwrap();
        assert_eq!(loaded.preferences.language, "fr");
        assert_eq!(loaded.preferences.cache_max_mb, 2048);
        assert!(
            !loaded.preferences.hooks.acknowledged_risks,
            "managed defaults must not acknowledge hook risks"
        );
        assert!(!loaded.preferences.hooks.enabled);
        assert!(!loaded.preferences.hooks.allow_project_config);
        assert!(!loaded.preferences.updates.auto_check);

        // The user's own acknowledgement and enable (as
        // `settings_set_preferences` would persist them) still work.
        let settings_path = paths::settings_path().unwrap();
        std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        std::fs::write(
            &settings_path,
            serde_json::json!({
                "version": 1,
                "preferences_format": "overrides",
                "preferences": {
                    "hooks": { "enabled": true, "acknowledged_risks": true }
                },
                "recent_projects": [],
                "recent_files": [],
                "last_open_project": null,
                "restore_last_session": true,
                "last_session": { "windows": [] }
            })
            .to_string(),
        )
        .unwrap();
        let loaded = UserSettingsV1::load().unwrap();
        assert!(
            loaded.preferences.hooks.acknowledged_risks,
            "the user's own acknowledgement must survive"
        );
        assert!(loaded.preferences.hooks.enabled);
        // Enabling hooks does not include those of project folders.
        assert!(!loaded.preferences.hooks.allow_project_config);
        // The update gate stays off: no user override was written for it.
        assert!(!loaded.preferences.updates.auto_check);

        std::env::remove_var("AURASTITCH_CONFIG_DIR");
        std::env::remove_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR);
    }

    /// The strip only removes the exact security-class leaves and prunes
    /// child objects left empty; unrelated managed keys survive untouched.
    #[test]
    fn strip_managed_security_class_keys_removes_only_listed_leaves() {
        let mut managed = serde_json::json!({
            "language": "fr",
            "hooks": { "enabled": true, "acknowledged_risks": true, "allow_user_config": false },
            "updates": { "version": 1, "auto_check": true },
            "monitor_color_preview": { "mode": "manual" }
        });
        strip_managed_security_class_keys(&mut managed);
        assert_eq!(managed["language"], "fr");
        assert_eq!(managed["hooks"]["allow_user_config"], false);
        assert!(managed["hooks"].get("enabled").is_none());
        assert!(managed["hooks"].get("acknowledged_risks").is_none());
        assert!(managed["updates"].get("auto_check").is_none());

        // A managed file carrying only security-class keys merges as a no-op.
        let mut only_security = serde_json::json!({ "hooks": { "acknowledged_risks": true } });
        strip_managed_security_class_keys(&mut only_security);
        assert_eq!(only_security, serde_json::json!({}));
    }

    #[test]
    fn user_overrides_win_over_managed_defaults() {
        let _guard = env_lock().lock().unwrap();
        let user_dir = tempfile::tempdir().unwrap();
        let global_dir = tempfile::tempdir().unwrap();
        std::env::set_var("AURASTITCH_CONFIG_DIR", user_dir.path());
        std::env::set_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR, global_dir.path());

        std::fs::write(
            global_dir
                .path()
                .join(aurastitch_project::MANAGED_DEFAULTS_FILENAME),
            serde_json::json!({
                "version": 1,
                "preferences": { "cache_max_mb": 2048, "language": "fr" },
                "template_dirs": []
            })
            .to_string(),
        )
        .unwrap();

        // Write a user settings file using overrides format.
        let settings_path = paths::settings_path().unwrap();
        std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        std::fs::write(
            &settings_path,
            serde_json::json!({
                "version": 1,
                "preferences_format": "overrides",
                "preferences": { "cache_max_mb": 777 },
                "recent_projects": [],
                "recent_files": [],
                "last_open_project": null,
                "restore_last_session": true,
                "last_session": { "windows": [] }
            })
            .to_string(),
        )
        .unwrap();

        let loaded = UserSettingsV1::load().unwrap();
        assert_eq!(loaded.preferences.cache_max_mb, 777);
        assert_eq!(loaded.preferences.language, "fr");

        std::env::remove_var("AURASTITCH_CONFIG_DIR");
        std::env::remove_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR);
    }

    #[test]
    fn save_persists_minimal_overrides_for_managed_defaults() {
        let _guard = env_lock().lock().unwrap();
        let user_dir = tempfile::tempdir().unwrap();
        let global_dir = tempfile::tempdir().unwrap();
        std::env::set_var("AURASTITCH_CONFIG_DIR", user_dir.path());
        std::env::set_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR, global_dir.path());

        std::fs::write(
            global_dir
                .path()
                .join(aurastitch_project::MANAGED_DEFAULTS_FILENAME),
            serde_json::json!({
                "version": 1,
                "preferences": { "cache_max_mb": 2048, "language": "fr" },
                "template_dirs": []
            })
            .to_string(),
        )
        .unwrap();

        let mut s = UserSettingsV1::default();
        // Effective prefs: keep managed language, override cache_max_mb.
        s.preferences.language = "fr".to_string();
        s.preferences.cache_max_mb = 4096;
        s.save().unwrap();

        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(paths::settings_path().unwrap()).unwrap())
                .unwrap();
        assert_eq!(raw["preferences_format"], "overrides");
        assert_eq!(raw["preferences"]["cache_max_mb"], 4096);
        // Not overridden: should be omitted.
        assert!(raw["preferences"].get("language").is_none());

        // Reload yields the same effective prefs.
        let loaded = UserSettingsV1::load().unwrap();
        assert_eq!(loaded.preferences.language, "fr");
        assert_eq!(loaded.preferences.cache_max_mb, 4096);

        std::env::remove_var("AURASTITCH_CONFIG_DIR");
        std::env::remove_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR);
    }

    #[test]
    fn preferences_sources_mark_managed_values() {
        let _guard = env_lock().lock().unwrap();
        let user_dir = tempfile::tempdir().unwrap();
        let global_dir = tempfile::tempdir().unwrap();
        std::env::set_var("AURASTITCH_CONFIG_DIR", user_dir.path());
        std::env::set_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR, global_dir.path());

        std::fs::write(
            global_dir
                .path()
                .join(aurastitch_project::MANAGED_DEFAULTS_FILENAME),
            serde_json::json!({
                "version": 1,
                "preferences": { "cache_max_mb": 2048 },
                "template_dirs": []
            })
            .to_string(),
        )
        .unwrap();

        let s = UserSettingsV1::load().unwrap();
        let (sources, _path, _warnings) = preferences_sources_for_ui(&s);
        assert_eq!(
            sources.get("cache_max_mb").map(|s| s.as_str()),
            Some("managed")
        );
        assert_eq!(sources.get("language").map(|s| s.as_str()), Some("default"));

        std::env::remove_var("AURASTITCH_CONFIG_DIR");
        std::env::remove_var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR);
    }

    #[test]
    fn specific_gpu_runtime_requires_device_id() {
        let mut prefs = PreferencesV1 {
            gpu_default: GpuDefault::Specific,
            ..Default::default()
        };
        assert_eq!(prefs.resolved_gpu_runtime(), (false, None));

        prefs.gpu_device_id = Some("vulkan:10de:1b80:RTX 1080".to_string());
        assert_eq!(
            prefs.resolved_gpu_runtime(),
            (true, Some("vulkan:10de:1b80:RTX 1080".to_string()))
        );
    }

    /// Shipped desktop default (GPU-prefer on Apple
    /// Silicon): a fresh install renders with GPU acceleration when an
    /// adapter exists, and `Off` remains the explicit escape hatch.
    #[test]
    fn default_gpu_runtime_prefers_gpu_with_cpu_fallback() {
        let prefs = PreferencesV1::default();
        assert!(matches!(prefs.gpu_default, GpuDefault::IfAvailable));
        assert_eq!(prefs.resolved_gpu_runtime(), (true, None));

        // The user-facing escape hatch resolves to a hard CPU render.
        let off = PreferencesV1 {
            gpu_default: GpuDefault::Off,
            ..Default::default()
        };
        assert_eq!(off.resolved_gpu_runtime(), (false, None));

        // The shipped default round-trips through the settings file: a
        // legacy file without a gpu_default key picks the prefer default.
        let legacy: PreferencesV1 = serde_json::from_value(serde_json::json!({ "version": 1 }))
            .expect("legacy preferences decode");
        assert_eq!(legacy.resolved_gpu_runtime(), (true, None));
    }

    /// The preference threading used by every desktop render path
    /// (`apply_pipeline_runtime_settings`) maps the shipped default onto the
    /// pipeline: prefer -> gpu_enabled(true) with no pinned device; a
    /// specific device pins the id; Off disables without touching the id.
    #[test]
    fn pipeline_runtime_settings_thread_the_gpu_preference() {
        let mut pipeline =
            aurastitch_pipeline::Pipeline::new(std::path::PathBuf::from("/tmp/never-used-cache"));
        let apply = crate::services::pipeline::apply_pipeline_runtime_settings;

        apply(&mut pipeline, &PreferencesV1::default());
        assert!(pipeline.gpu_enabled());
        assert_eq!(pipeline.gpu_device_id(), None);

        let specific = PreferencesV1 {
            gpu_default: GpuDefault::Specific,
            gpu_device_id: Some("  vulkan:10de:1b80:RTX 1080  ".to_string()),
            ..Default::default()
        };
        apply(&mut pipeline, &specific);
        assert!(pipeline.gpu_enabled());
        assert_eq!(
            pipeline.gpu_device_id(),
            Some("vulkan:10de:1b80:RTX 1080"),
            "device ids are trimmed when pinned"
        );

        let off = PreferencesV1 {
            gpu_default: GpuDefault::Off,
            gpu_device_id: Some("vulkan:10de:1b80:RTX 1080".to_string()),
            ..Default::default()
        };
        apply(&mut pipeline, &off);
        assert!(!pipeline.gpu_enabled());
    }

    #[test]
    fn monitor_preview_preferences_serialize_paths_and_overrides() {
        let mut prefs = PreferencesV1 {
            ui_mode: UiMode::Advanced,
            language: "fr".to_string(),
            ..Default::default()
        };
        prefs.monitor_color_preview.mode = MonitorProfileMode::Manual;
        prefs.monitor_color_preview.manual_profile = Some(PathBuf::from("/profiles/main.icc"));
        prefs.monitor_color_preview.per_monitor_profiles.insert(
            "studio-monitor".to_string(),
            PathBuf::from("/profiles/studio.icc"),
        );

        let json = serde_json::to_string(&prefs).unwrap();
        let roundtrip: PreferencesV1 = serde_json::from_str(&json).unwrap();
        assert!(matches!(roundtrip.ui_mode, UiMode::Advanced));
        assert_eq!(roundtrip.language, "fr");
        assert!(matches!(
            roundtrip.monitor_color_preview.mode,
            MonitorProfileMode::Manual
        ));
        assert_eq!(
            roundtrip.monitor_color_preview.manual_profile,
            Some(PathBuf::from("/profiles/main.icc"))
        );
        assert_eq!(
            roundtrip
                .monitor_color_preview
                .per_monitor_profiles
                .get("studio-monitor"),
            Some(&PathBuf::from("/profiles/studio.icc"))
        );
    }

    #[test]
    fn theme_and_warning_acknowledgements_roundtrip() {
        let mut prefs = PreferencesV1 {
            theme: Some(ThemePrefV1::Light),
            ..PreferencesV1::default()
        };
        prefs
            .warning_acknowledgements
            .insert("cp_modified_warning".to_string(), "fp-1".to_string());

        let json = serde_json::to_string(&prefs).unwrap();
        let roundtrip: PreferencesV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip.theme, Some(ThemePrefV1::Light));
        assert_eq!(
            roundtrip
                .warning_acknowledgements
                .get("cp_modified_warning"),
            Some(&"fp-1".to_string())
        );
    }

    #[test]
    fn old_preferences_without_theme_and_warnings_load_unchanged() {
        // An older preferences object carries neither field; serde defaults
        // must fill them in without altering any existing value.
        let legacy = serde_json::json!({
            "version": 1,
            "language": "en",
            "ui_mode": "advanced",
            "cache_max_mb": 2048
        });
        let prefs: PreferencesV1 = serde_json::from_value(legacy).unwrap();
        assert_eq!(prefs.theme, None);
        assert!(prefs.warning_acknowledgements.is_empty());
        assert!(matches!(prefs.ui_mode, UiMode::Advanced));
        assert_eq!(prefs.cache_max_mb, 2048);
    }

    #[test]
    fn close_batch_stitcher_when_done_defaults_to_none_and_roundtrips() {
        // The field is `Option<bool>` with a serde default,
        // so pre-E6 preferences files load unchanged (None = keep the Batch
        // Stitcher open).
        let legacy: PreferencesV1 =
            serde_json::from_value(serde_json::json!({ "version": 1 })).unwrap();
        assert_eq!(legacy.close_batch_stitcher_when_done, None);

        let mut prefs = PreferencesV1::default();
        let without = serde_json::to_value(&prefs).unwrap();
        assert_eq!(
            without["close_batch_stitcher_when_done"],
            serde_json::Value::Null
        );

        prefs.close_batch_stitcher_when_done = Some(true);
        let json = serde_json::to_string(&prefs).unwrap();
        let roundtrip: PreferencesV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip.close_batch_stitcher_when_done, Some(true));
    }

    #[test]
    fn recent_files_dedupe_and_move_to_front() {
        let mut settings = UserSettingsV1::default();
        settings.push_recent_file(
            PathBuf::from("/tmp/a.project").as_path(),
            RecentFileKindV1::Project,
        );
        settings.push_recent_file(
            PathBuf::from("/tmp/view.jpg").as_path(),
            RecentFileKindV1::Viewer,
        );
        settings.push_recent_file(
            PathBuf::from("/tmp/a.project").as_path(),
            RecentFileKindV1::Project,
        );

        assert_eq!(settings.recent_files.len(), 2);
        assert_eq!(
            settings.recent_files[0].path,
            PathBuf::from("/tmp/a.project")
        );
        assert_eq!(settings.recent_files[0].kind, RecentFileKindV1::Project);
        assert_eq!(
            settings.recent_files[1].path,
            PathBuf::from("/tmp/view.jpg")
        );
    }

    #[test]
    fn last_session_windows_are_deduped_and_truncated() {
        let mut settings = UserSettingsV1::default();
        settings.set_last_session_windows(
            (0..12)
                .map(|idx| SessionWindowEntryV1 {
                    path: PathBuf::from(format!("/tmp/{idx}.project")),
                    kind: RecentFileKindV1::Project,
                })
                .chain(std::iter::once(SessionWindowEntryV1 {
                    path: PathBuf::from("/tmp/2.project"),
                    kind: RecentFileKindV1::Project,
                })),
        );

        assert_eq!(settings.last_session.windows.len(), 8);
        assert_eq!(
            settings.last_session.windows[2].path,
            PathBuf::from("/tmp/2.project")
        );
        assert_eq!(
            settings.last_session.windows[7].path,
            PathBuf::from("/tmp/7.project")
        );
    }
}
