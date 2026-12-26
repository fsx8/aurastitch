use std::path::{Path, PathBuf};

use anyhow::Context as _;
use aurastitch_core::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};
use serde::{Deserialize, Serialize};

use crate::global_db::{default_user_config_dir, ensure_parent_dir};

pub fn default_user_hooks_config_path() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("AURASTITCH_HOOKS_CONFIG") {
        return Ok(PathBuf::from(path));
    }
    Ok(default_user_config_dir()?.join("hooks.json"))
}

pub fn default_project_hooks_config_path(project_path: &Path) -> PathBuf {
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    project_dir.join(".aurastitch").join("hooks.json")
}

fn default_timeout_ms() -> u64 {
    60_000
}

fn default_on_failure() -> String {
    "fail_job".to_string()
}

fn default_work_dir() -> String {
    "output".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HookSpecV1 {
    pub id: String,

    /// Executable path. Prefer an absolute path for portability.
    pub executable: PathBuf,

    #[serde(default)]
    pub args: Vec<String>,

    /// Optional arguments used to query the hook executable version.
    ///
    /// When omitted, AuraStitch will try `--version` best-effort for diagnostics only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub version_args: Vec<String>,

    /// Timeout in milliseconds (default: 60000).
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,

    /// Working directory selector.
    ///
    /// - "output" (default): the job output directory.
    /// - "project": the project directory.
    /// - any other value: treated as a path relative to the project directory.
    #[serde(default = "default_work_dir")]
    pub work_dir: String,

    /// Failure behavior: "fail_job" (default) or "warn".
    #[serde(default = "default_on_failure")]
    pub on_failure: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HooksConfigV1 {
    pub version: u32,

    /// Master enable switch for this config file.
    ///
    /// Note: hooks are still opt-in at runtime; callers must explicitly enable hook execution.
    #[serde(default)]
    pub enabled: bool,

    #[serde(default)]
    pub pre: Vec<HookSpecV1>,
    #[serde(default)]
    pub post: Vec<HookSpecV1>,
}

impl Default for HooksConfigV1 {
    fn default() -> Self {
        Self {
            version: 1,
            enabled: false,
            pre: vec![],
            post: vec![],
        }
    }
}

impl HooksConfigV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        let mut seen_ids = std::collections::BTreeSet::new();
        for (stage_name, hooks) in [("pre", &self.pre), ("post", &self.post)] {
            for (idx, hook) in hooks.iter().enumerate() {
                let hook_id = hook.id.trim();
                if hook_id.is_empty() {
                    anyhow::bail!("{stage_name}[{idx}].id must not be empty");
                }
                if !seen_ids.insert((stage_name, hook_id.to_string())) {
                    anyhow::bail!("duplicate hook id '{hook_id}' in stage '{stage_name}'");
                }
                if hook.executable.as_os_str().is_empty() {
                    anyhow::bail!("{stage_name}[{idx}].executable must not be empty");
                }
                if hook.timeout_ms == 0 {
                    anyhow::bail!("{stage_name}[{idx}].timeout_ms must be greater than 0");
                }
                if hook.work_dir.trim().is_empty() {
                    anyhow::bail!("{stage_name}[{idx}].work_dir must not be empty");
                }
                match hook.on_failure.trim().to_ascii_lowercase().as_str() {
                    "fail_job" | "warn" => {}
                    other => anyhow::bail!(
                        "{stage_name}[{idx}].on_failure='{other}' is unsupported (expected fail_job|warn)"
                    ),
                }
            }
        }
        Ok(())
    }

    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
            .with_context(|| format!("read {}", path.display()))?;
        let v: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
        if v.version != 1 {
            anyhow::bail!("unsupported hooks config version {}", v.version);
        }
        v.validate()?;
        Ok(v)
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        ensure_parent_dir(path)?;
        let bytes = serde_json::to_vec_pretty(self)?;
        std::fs::write(path, bytes).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrips_and_is_deterministic() {
        let cfg = HooksConfigV1::default();
        let s1 = serde_json::to_string_pretty(&cfg).unwrap();
        let rt: HooksConfigV1 = serde_json::from_str(&s1).unwrap();
        assert_eq!(rt, cfg);
        let s2 = serde_json::to_string_pretty(&rt).unwrap();
        assert_eq!(s1, s2);
    }

    #[test]
    fn config_json_snapshot() {
        let cfg = HooksConfigV1::default();
        let s = serde_json::to_string_pretty(&cfg).unwrap();
        let expected =
            "{\n  \"version\": 1,\n  \"enabled\": false,\n  \"pre\": [],\n  \"post\": []\n}";
        assert_eq!(s, expected);
    }

    #[test]
    fn user_config_path_respects_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("hooks.json");
        std::env::set_var("AURASTITCH_HOOKS_CONFIG", &p);
        let got = default_user_hooks_config_path().unwrap();
        assert_eq!(got, p);
        std::env::remove_var("AURASTITCH_HOOKS_CONFIG");
    }

    #[test]
    fn project_config_path_is_scoped_to_project_dir() {
        let p = PathBuf::from("/tmp/some_project/project.json");
        let got = default_project_hooks_config_path(&p);
        assert_eq!(
            got,
            PathBuf::from("/tmp/some_project/.aurastitch/hooks.json")
        );
    }

    #[test]
    fn validate_rejects_unsupported_on_failure() {
        let cfg = HooksConfigV1 {
            version: 1,
            enabled: true,
            pre: vec![HookSpecV1 {
                id: "bad".to_string(),
                executable: PathBuf::from("/bin/true"),
                args: vec![],
                version_args: vec![],
                timeout_ms: 1000,
                work_dir: "output".to_string(),
                on_failure: "ignore".to_string(),
            }],
            post: vec![],
        };
        let err = cfg.validate().unwrap_err();
        assert!(format!("{err:#}").contains("on_failure"));
    }
}
