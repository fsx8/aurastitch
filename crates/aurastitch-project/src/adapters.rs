//! External tool pins for the blend and control-point adapters.
//!
//! Two files are read. The user's `adapters.json` names the programs, their
//! arguments and whether unverified tools may run. A project's
//! `.aurastitch/adapters.json` travels with the project, so it can come from
//! anyone: it can only add requirements (a version, or no unverified tools)
//! for tools the user has set up. Whatever else it says is ignored and
//! reported. [`load_effective_adapters`] is the only place that combines the
//! two; do not merge them elsewhere.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use aurastitch_core::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};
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
        let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
            .with_context(|| format!("read {}", path.display()))?;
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

/// A tool entry of a project's `adapters.json`. `executable` and
/// `version_args` are still parsed, because older versions wrote them, but
/// never used.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectToolPinV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub version_args: Vec<String>,
}

/// A project's `adapters.json`: requirements only, see the module notes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectAdaptersConfigV1 {
    pub version: u32,

    /// `false` forbids unverified tools for this project; `true` has no effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_nondeterministic: Option<bool>,

    #[serde(default)]
    pub tools: BTreeMap<String, ProjectToolPinV1>,
}

impl ProjectAdaptersConfigV1 {
    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
            .with_context(|| format!("read {}", path.display()))?;
        let v: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
        if v.version != 1 {
            anyhow::bail!("unsupported adapters config version {}", v.version);
        }
        if v.tools.keys().any(|id| id.trim().is_empty()) {
            anyhow::bail!("tool pin id must not be empty");
        }
        Ok(v)
    }
}

/// The settings adapters run with, and where they came from.
#[derive(Debug, Clone, Default)]
pub struct EffectiveAdapters {
    /// The user's settings, with `allow_nondeterministic` possibly turned off
    /// by the project.
    pub config: AdaptersConfigV1,
    /// Versions the project requires, for tools the user has set up. They
    /// apply on top of the user's own pin and never replace it.
    pub project_versions: BTreeMap<String, String>,
    /// Tools only the project mentions; they cannot run.
    pub project_only_tools: BTreeSet<String>,
    pub user_path: PathBuf,
    pub project_path: Option<PathBuf>,
    /// One message per project setting that was ignored.
    pub ignored_project_settings: Vec<String>,
}

impl EffectiveAdapters {
    /// Why `tool_id` cannot run although the project has an entry for it;
    /// `None` when the user has set it up or the project does not mention it.
    pub fn missing_tool_message(&self, tool_id: &str) -> Option<String> {
        self.project_only_tools.contains(tool_id).then(|| {
            format!(
                "tool '{tool_id}': a project cannot choose which program runs; \
                 set the tool up in {}",
                self.user_path.display()
            )
        })
    }

    fn apply_project(&mut self, project: ProjectAdaptersConfigV1) {
        match project.allow_nondeterministic {
            Some(false) => self.config.allow_nondeterministic = false,
            Some(true) if !self.config.allow_nondeterministic => {
                self.ignored_project_settings.push(format!(
                    "allow_nondeterministic: a project cannot allow unverified tools; \
                     allow them in {}",
                    self.user_path.display()
                ));
            }
            _ => {}
        }
        for (id, pin) in project.tools {
            let Some(user) = self.config.tools.get(&id) else {
                self.project_only_tools.insert(id.clone());
                let message = self.missing_tool_message(&id);
                self.ignored_project_settings.extend(message);
                continue;
            };
            // Files written by older versions repeat the user's own values.
            if pin.executable.is_some_and(|exe| exe != user.executable)
                || (!pin.version_args.is_empty() && pin.version_args != user.version_args)
            {
                self.ignored_project_settings.push(format!(
                    "tool '{id}': the program and arguments of the project are not used; \
                     those in {} are",
                    self.user_path.display()
                ));
            }
            if let Some(version) = pin.pinned_version {
                let version = version.trim();
                if !version.is_empty() {
                    self.project_versions.insert(id, version.to_string());
                }
            }
        }
    }
}

/// Loads the user's adapter settings and applies the requirements of the
/// project at `project_path`. An unreadable or invalid file is an error.
pub fn load_effective_adapters(project_path: Option<&Path>) -> anyhow::Result<EffectiveAdapters> {
    let user_path = default_adapters_config_path_user()?;
    let mut out = EffectiveAdapters {
        user_path,
        project_path: project_path.map(default_adapters_config_path_project),
        ..Default::default()
    };
    if out.user_path.is_file() {
        out.config = AdaptersConfigV1::load_json(&out.user_path)
            .with_context(|| format!("load adapters config {}", out.user_path.display()))?;
    }
    if let Some(path) = out.project_path.clone().filter(|p| p.is_file()) {
        let project = ProjectAdaptersConfigV1::load_json(&path)
            .with_context(|| format!("load adapters config {}", path.display()))?;
        out.apply_project(project);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(allow_nondeterministic: bool) -> EffectiveAdapters {
        let mut out = EffectiveAdapters {
            user_path: PathBuf::from("/user/adapters.json"),
            ..Default::default()
        };
        out.config.allow_nondeterministic = allow_nondeterministic;
        out.config.tools.insert(
            "enblend".to_string(),
            ToolPinV1 {
                executable: PathBuf::from("/usr/bin/enblend"),
                pinned_version: Some("4.2".to_string()),
                version_args: vec!["--version".to_string()],
            },
        );
        out
    }

    fn project(json: serde_json::Value) -> ProjectAdaptersConfigV1 {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn a_project_cannot_choose_programs_arguments_or_allow_unverified_tools() {
        let mut eff = user(false);
        let before = eff.config.clone();
        eff.apply_project(project(serde_json::json!({
            "version": 1,
            "allow_nondeterministic": true,
            "tools": {
                "enblend": {"executable": "/bin/sh", "version_args": ["-c", "true"], "pinned_version": "e"},
                "cpgen-json": {"executable": "/bin/sh", "pinned_version": "1"},
            }
        })));
        assert_eq!(eff.config, before);
        // The version of a tool the user set up is a further requirement.
        assert_eq!(eff.project_versions["enblend"], "e");
        assert!(!eff.project_versions.contains_key("cpgen-json"));
        assert_eq!(eff.ignored_project_settings.len(), 3, "{eff:?}");
        assert!(eff.missing_tool_message("cpgen-json").is_some());
        assert!(eff.missing_tool_message("enblend").is_none());
    }

    #[test]
    fn a_project_can_forbid_unverified_tools_and_leave_the_choice_open() {
        let mut eff = user(true);
        eff.apply_project(project(serde_json::json!({"version": 1})));
        assert!(eff.config.allow_nondeterministic);
        eff.apply_project(project(serde_json::json!({
            "version": 1,
            "allow_nondeterministic": false,
            // As older versions wrote it: the user's own values.
            "tools": {"enblend": {
                "executable": "/usr/bin/enblend",
                "version_args": ["--version"],
                "pinned_version": null,
            }}
        })));
        assert!(!eff.config.allow_nondeterministic);
        assert!(eff.project_versions.is_empty());
        assert!(eff.ignored_project_settings.is_empty(), "{eff:?}");
    }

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
