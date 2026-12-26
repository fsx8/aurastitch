use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::global_db::{default_user_config_dir, ensure_parent_dir};

pub fn default_external_tools_config_path() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("AURASTITCH_EXTERNAL_TOOLS_CONFIG") {
        return Ok(PathBuf::from(path));
    }
    Ok(default_user_config_dir()?.join("external_tools.json"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExternalEditorV1 {
    pub id: String,
    pub name: String,
    pub executable: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    /// Explicit user approval gate for launching external executables.
    #[serde(default)]
    pub approved: bool,
    /// RFC3339 timestamp captured when the executable was approved.
    #[serde(default)]
    pub approved_at: Option<String>,
    /// Best-effort version output captured during approval/save.
    #[serde(default)]
    pub last_verified_version: Option<String>,
    /// SHA-256 of the approved executable captured during approval/save.
    #[serde(default)]
    pub executable_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HandoffPresetKindV1 {
    /// Render a final panorama output (single file) with optional handoff manifest.
    Final {
        format: String,
        #[serde(default)]
        compression: Option<String>,
        #[serde(default)]
        bigtiff: Option<String>,
        #[serde(default)]
        hdr_sample_format: Option<String>,
        #[serde(default)]
        exr_compression: Option<String>,
        #[serde(default)]
        handoff_manifest: bool,
    },

    /// Export per-image warped layers to a folder (manifest + assets).
    Layers {
        #[serde(default)]
        downscale: u32,
        format: String,
        #[serde(default)]
        layers_mode: String,
        #[serde(default)]
        include_masks: bool,
        #[serde(default)]
        include_seam: bool,
        #[serde(default)]
        compression: Option<String>,
        #[serde(default)]
        bigtiff: Option<String>,
        #[serde(default)]
        photoshop_bridge: bool,
    },
}

fn default_preset_out_dir() -> String {
    "exports".to_string()
}

fn default_open_target() -> String {
    "output".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HandoffPresetV1 {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub editor_id: Option<String>,

    /// Output directory relative to the project directory.
    #[serde(default = "default_preset_out_dir")]
    pub out_dir: String,

    /// What to open after exporting: "output" (default) or "dir".
    #[serde(default = "default_open_target")]
    pub open: String,

    pub kind: HandoffPresetKindV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExternalToolsConfigV1 {
    pub version: u32,
    #[serde(default)]
    pub editors: Vec<ExternalEditorV1>,
    #[serde(default)]
    pub presets: Vec<HandoffPresetV1>,
}

impl Default for ExternalToolsConfigV1 {
    fn default() -> Self {
        Self {
            version: 1,
            editors: vec![],
            presets: vec![
                HandoffPresetV1 {
                    id: "lightroom_dng".to_string(),
                    name: "Lightroom (DNG)".to_string(),
                    editor_id: None,
                    out_dir: "exports/lightroom_dng".to_string(),
                    open: "output".to_string(),
                    kind: HandoffPresetKindV1::Final {
                        format: "dng".to_string(),
                        compression: Some("zip".to_string()),
                        bigtiff: Some("auto".to_string()),
                        hdr_sample_format: Some("float16".to_string()),
                        exr_compression: None,
                        handoff_manifest: true,
                    },
                },
                HandoffPresetV1 {
                    id: "photoshop_layers".to_string(),
                    name: "Photoshop (Layered Export)".to_string(),
                    editor_id: None,
                    out_dir: "exports/photoshop_layers".to_string(),
                    open: "dir".to_string(),
                    kind: HandoffPresetKindV1::Layers {
                        downscale: 1,
                        format: "tiff16".to_string(),
                        layers_mode: "rgba".to_string(),
                        include_masks: true,
                        include_seam: true,
                        compression: Some("zip".to_string()),
                        bigtiff: Some("auto".to_string()),
                        photoshop_bridge: true,
                    },
                },
            ],
        }
    }
}

impl ExternalToolsConfigV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        let mut editor_ids = std::collections::BTreeSet::new();
        for (idx, editor) in self.editors.iter().enumerate() {
            let id = editor.id.trim();
            if id.is_empty() {
                anyhow::bail!("editors[{idx}].id must not be empty");
            }
            if editor.name.trim().is_empty() {
                anyhow::bail!("editors[{idx}].name must not be empty");
            }
            if editor.executable.as_os_str().is_empty() {
                anyhow::bail!("editors[{idx}].executable must not be empty");
            }
            if !editor.executable.is_absolute() {
                anyhow::bail!("editors[{idx}].executable must be an absolute path");
            }
            if editor.args.iter().any(|arg| arg.bytes().any(|b| b == 0)) {
                anyhow::bail!("editors[{idx}].args must not contain NUL bytes");
            }
            if is_shell_executable(&editor.executable) {
                anyhow::bail!("editors[{idx}].executable must not be a shell interpreter");
            }
            if !editor_ids.insert(id.to_string()) {
                anyhow::bail!("duplicate editor id '{id}'");
            }
        }

        let mut preset_ids = std::collections::BTreeSet::new();
        for (idx, preset) in self.presets.iter().enumerate() {
            let id = preset.id.trim();
            if id.is_empty() {
                anyhow::bail!("presets[{idx}].id must not be empty");
            }
            if preset.name.trim().is_empty() {
                anyhow::bail!("presets[{idx}].name must not be empty");
            }
            if !preset_ids.insert(id.to_string()) {
                anyhow::bail!("duplicate preset id '{id}'");
            }
            if let Some(editor_id) = preset.editor_id.as_deref() {
                if !editor_ids.contains(editor_id) {
                    anyhow::bail!(
                        "presets[{idx}].editor_id references unknown editor '{editor_id}'"
                    );
                }
            }
            match preset.open.trim().to_ascii_lowercase().as_str() {
                "output" | "dir" => {}
                other => anyhow::bail!(
                    "presets[{idx}].open='{other}' is unsupported (expected output|dir)"
                ),
            }
            if preset.out_dir.trim().is_empty() {
                anyhow::bail!("presets[{idx}].out_dir must not be empty");
            }
            match &preset.kind {
                HandoffPresetKindV1::Final { format, .. } => {
                    if format.trim().is_empty() {
                        anyhow::bail!("presets[{idx}].kind.format must not be empty");
                    }
                }
                HandoffPresetKindV1::Layers {
                    downscale,
                    format,
                    layers_mode,
                    ..
                } => {
                    if *downscale == 0 {
                        anyhow::bail!("presets[{idx}].kind.downscale must be greater than 0");
                    }
                    if format.trim().is_empty() {
                        anyhow::bail!("presets[{idx}].kind.format must not be empty");
                    }
                    if layers_mode.trim().is_empty() {
                        anyhow::bail!("presets[{idx}].kind.layers_mode must not be empty");
                    }
                }
            }
        }
        Ok(())
    }

    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let v: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
        if v.version != 1 {
            anyhow::bail!("unsupported external tools config version {}", v.version);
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

/// Streamed SHA-256 (hex) of a file. Shared by the CLI and desktop launch
/// paths so both hash identically (1 MiB chunks; case-insensitive compare
/// happens at the call sites below).
pub fn compute_executable_sha256_hex(path: &Path) -> anyhow::Result<String> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut h = sha2::Sha256::new();
    let mut buf = [0u8; 1024 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Full launch invariant for an [`ExternalEditorV1`]: the editor must be
/// approved, its executable an existing absolute file, a stored SHA-256
/// fingerprint must exist, and the current file's digest must match it.
///
/// This is the single source of truth for the "fingerprint-required external
/// editors" property (threat model T4/§3.7): the CLI handoff path and the
/// desktop direct-launch path (`validate_external_editor_launch`) both route
/// through here, so a binary swapped after approval is refused by both.
pub fn validate_editor_launch_approval(editor: &ExternalEditorV1) -> anyhow::Result<()> {
    anyhow::ensure!(
        editor.approved,
        "external editor '{}' is not approved for launch",
        editor.id
    );
    anyhow::ensure!(
        editor.executable.is_absolute() && editor.executable.is_file(),
        "external editor '{}' executable is not an existing absolute file: {}",
        editor.id,
        editor.executable.display()
    );
    let expected = editor.executable_sha256.as_deref().ok_or_else(|| {
        anyhow::anyhow!(
            "external editor '{}' is approved but has no stored executable fingerprint; \
             revoke and re-approve so a SHA-256 is captured before launch",
            editor.id
        )
    })?;
    let actual = compute_executable_sha256_hex(&editor.executable)?;
    anyhow::ensure!(
        actual.eq_ignore_ascii_case(expected),
        "external editor '{}' executable fingerprint changed; revoke and re-approve before launch",
        editor.id
    );
    Ok(())
}

fn is_shell_executable(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "cmd"
            | "cmd.exe"
            | "powershell"
            | "powershell.exe"
            | "pwsh"
            | "pwsh.exe"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "wscript.exe"
            | "cscript.exe"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrips_and_is_deterministic() {
        let cfg = ExternalToolsConfigV1::default();
        let s1 = serde_json::to_string_pretty(&cfg).unwrap();
        let rt: ExternalToolsConfigV1 = serde_json::from_str(&s1).unwrap();
        assert_eq!(rt, cfg);
        let s2 = serde_json::to_string_pretty(&rt).unwrap();
        assert_eq!(s1, s2);
    }

    #[test]
    fn config_path_respects_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.json");
        std::env::set_var("AURASTITCH_EXTERNAL_TOOLS_CONFIG", &p);
        let got = default_external_tools_config_path().unwrap();
        assert_eq!(got, p);
        std::env::remove_var("AURASTITCH_EXTERNAL_TOOLS_CONFIG");
    }

    #[test]
    fn editor_configs_require_absolute_non_shell_executables() {
        let mut cfg = ExternalToolsConfigV1::default();
        cfg.editors.push(ExternalEditorV1 {
            id: "bad".to_string(),
            name: "Bad".to_string(),
            executable: PathBuf::from("cmd.exe"),
            args: vec![],
            approved: true,
            approved_at: None,
            last_verified_version: None,
            executable_sha256: None,
        });
        assert!(cfg.validate().is_err());

        cfg.editors[0].executable = if cfg!(windows) {
            PathBuf::from(r"C:\Windows\System32\cmd.exe")
        } else {
            PathBuf::from("/bin/sh")
        };
        assert!(cfg.validate().is_err());
    }

    /// Mirrors the CLI test `external_editor_approval_rejects_unapproved_and_changed_fingerprint`
    /// (crates/aurastitch-cli/src/main.rs): the shared launch invariant
    /// rejects unapproved editors, approved editors without a stored
    /// fingerprint, and binaries swapped after approval.
    #[test]
    fn editor_launch_approval_rejects_unapproved_missing_and_changed_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("editor-bin");
        std::fs::write(&exe, b"v1").unwrap();
        let mut editor = ExternalEditorV1 {
            id: "editor".to_string(),
            name: "Editor".to_string(),
            executable: exe.clone(),
            args: vec![],
            approved: false,
            approved_at: None,
            last_verified_version: None,
            executable_sha256: None,
        };

        // Unapproved -> rejected.
        assert!(validate_editor_launch_approval(&editor).is_err());

        // Approved but no stored fingerprint -> rejected (forces re-approval).
        editor.approved = true;
        let err = validate_editor_launch_approval(&editor).unwrap_err();
        assert!(
            err.to_string().contains("no stored executable fingerprint"),
            "err={err:#}"
        );

        // Approved with matching fingerprint -> accepted.
        editor.executable_sha256 = Some(compute_executable_sha256_hex(&exe).unwrap());
        validate_editor_launch_approval(&editor).unwrap();

        // Approved but fingerprint differs (binary swapped) -> rejected.
        std::fs::write(&exe, b"v2").unwrap();
        let err = validate_editor_launch_approval(&editor).unwrap_err();
        assert!(
            err.to_string().contains("fingerprint changed"),
            "err={err:#}"
        );

        // Digest comparison is case-insensitive on the stored hex.
        std::fs::write(&exe, b"v1").unwrap();
        editor.executable_sha256 = Some(
            compute_executable_sha256_hex(&exe)
                .unwrap()
                .to_ascii_uppercase(),
        );
        validate_editor_launch_approval(&editor).unwrap();
    }
}
