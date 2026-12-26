use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::global_db::{default_user_config_dir, ensure_parent_dir};

pub fn default_adapters_config_path_user() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("AURASTITCH_ADAPTERS_CONFIG") {
        return Ok(PathBuf::from(path));
    }
    Ok(default_user_config_dir()?.join("adapters.json"))
}

pub fn default_adapters_config_path_project(project_path: &Path) -> PathBuf {
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    project_dir.join(".aurastitch").join("adapters.json")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ToolPinV1 {
    pub executable: PathBuf,
    #[serde(default)]
    pub pinned_version: Option<String>,
    #[serde(default)]
    pub version_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AdaptersConfigV1 {
    pub version: u32,

    /// If true, allow running adapters that cannot prove determinism (unpinned or unverified
    /// external tool versions). UI/CLI should treat enabling this as an explicit confirmation.
    #[serde(default)]
    pub allow_nondeterministic: bool,

    /// External tool pins used by adapters.
    ///
    /// Keys are stable tool IDs (e.g. "enblend", "smartblend", "autopano").
    #[serde(default)]
    pub tools: BTreeMap<String, ToolPinV1>,
}

impl Default for AdaptersConfigV1 {
    fn default() -> Self {
        Self {
            version: 1,
            allow_nondeterministic: false,
            tools: BTreeMap::new(),
        }
    }
}

impl AdaptersConfigV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        for (tool_id, pin) in &self.tools {
            if tool_id.trim().is_empty() {
                anyhow::bail!("tool pin id must not be empty");
            }
            if pin.executable.as_os_str().is_empty() {
                anyhow::bail!("tool '{tool_id}' executable must not be empty");
            }
        }
        Ok(())
    }

    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let v: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
        if v.version != 1 {
            anyhow::bail!("unsupported adapters config version {}", v.version);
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
        let mut cfg = AdaptersConfigV1 {
            allow_nondeterministic: true,
            ..Default::default()
        };
        cfg.tools.insert(
            "enblend".to_string(),
            ToolPinV1 {
                executable: PathBuf::from("/usr/bin/enblend"),
                pinned_version: Some("4.2".to_string()),
                version_args: vec!["--version".to_string()],
            },
        );
        let s1 = serde_json::to_string_pretty(&cfg).unwrap();
        let rt: AdaptersConfigV1 = serde_json::from_str(&s1).unwrap();
        assert_eq!(rt, cfg);
        let s2 = serde_json::to_string_pretty(&rt).unwrap();
        assert_eq!(s1, s2);
    }

    #[test]
    fn user_config_path_respects_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.json");
        std::env::set_var("AURASTITCH_ADAPTERS_CONFIG", &p);
        let got = default_adapters_config_path_user().unwrap();
        assert_eq!(got, p);
        std::env::remove_var("AURASTITCH_ADAPTERS_CONFIG");
    }
}
