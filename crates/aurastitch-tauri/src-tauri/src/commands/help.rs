//! Help and cookbook lookup from the development tree and packaged resources.

use base64::Engine as _;
use serde::Serialize;
use tauri::Manager as _;

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HelpPageResponse {
    doc_path: String,
    resolved_path: String,
    markdown: String,
    online_url: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub(crate) struct HelpAssetResponse {
    asset_path: String,
    mime: String,
    base64: String,
}
pub(crate) fn is_safe_docs_rel_path(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let p = Path::new(path);
    if p.is_absolute() {
        return false;
    }
    if !path.starts_with("docs/cookbook/")
        && !path.starts_with("docs/compatibility/")
        && path != "docs/release/LOCAL_PUBLISH.md"
    {
        return false;
    }
    for c in p.components() {
        match c {
            std::path::Component::Normal(_) => {}
            // Reject root, prefix, current/parent dirs.
            _ => return false,
        }
    }
    true
}
#[cfg(any(debug_assertions, test))]
fn repo_root_from_manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn help_resource_path(app: &tauri::AppHandle, path: &str) -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    {
        let on_disk = repo_root_from_manifest_dir().join(path);
        if on_disk.is_file() {
            return Some(on_disk);
        }
    }
    let packaged = app
        .path()
        .resolve(
            Path::new("../../..").join(path),
            tauri::path::BaseDirectory::Resource,
        )
        .ok()?;
    packaged.is_file().then_some(packaged)
}
pub(crate) fn embedded_help_markdown(doc_path: &str) -> Option<&'static str> {
    match doc_path {
        "docs/cookbook/README.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/README.md"
        ))),
        "docs/cookbook/main_window.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/main_window.md"
        ))),
        "docs/cookbook/batch_center.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/batch_center.md"
        ))),
        "docs/cookbook/batch_builder.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/batch_builder.md"
        ))),
        "docs/cookbook/diagnostics.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/diagnostics.md"
        ))),
        "docs/cookbook/masks.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/masks.md"
        ))),
        "docs/cookbook/patches.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/patches.md"
        ))),
        "docs/cookbook/assistant.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/assistant.md"
        ))),
        "docs/cookbook/source_images.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/source_images.md"
        ))),
        "docs/cookbook/photometric.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/photometric.md"
        ))),
        "docs/cookbook/lens_profiles.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/lens_profiles.md"
        ))),
        "docs/cookbook/editor.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/cookbook/editor.md"
        ))),
        "docs/compatibility/compatibility_matrix.json" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/compatibility/compatibility_matrix.json"
        ))),
        "docs/compatibility/compatibility_matrix.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/compatibility/compatibility_matrix.md"
        ))),
        "docs/compatibility/validation_checklist.md" => Some(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/compatibility/validation_checklist.md"
        ))),
        _ => None,
    }
}
pub(crate) fn embedded_help_asset(asset_path: &str) -> Option<(&'static [u8], &'static str)> {
    match asset_path {
        "docs/cookbook/assets/assistant_tab.svg" => Some((
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../docs/cookbook/assets/assistant_tab.svg"
            )),
            "image/svg+xml",
        )),
        "docs/cookbook/assets/mask_overlay.svg" => Some((
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../docs/cookbook/assets/mask_overlay.svg"
            )),
            "image/svg+xml",
        )),
        "docs/cookbook/assets/retouch_tab.svg" => Some((
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../docs/cookbook/assets/retouch_tab.svg"
            )),
            "image/svg+xml",
        )),
        _ => None,
    }
}
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn help_get_page(
    app: tauri::AppHandle,
    doc_path: String,
) -> Result<HelpPageResponse, String> {
    if !is_safe_docs_rel_path(&doc_path) {
        return Err("invalid doc_path".to_string());
    }

    let online_url = std::env::var("AURASTITCH_HELP_BASE_URL").ok().map(|base| {
        let trimmed = base.trim_end_matches('/');
        format!("{}/{}", trimmed, doc_path)
    });

    if let Some(on_disk) = help_resource_path(&app, &doc_path) {
        let markdown = std::fs::read_to_string(&on_disk)
            .map_err(|e| format!("read {}: {e}", on_disk.display()))?;
        return Ok(HelpPageResponse {
            doc_path,
            resolved_path: on_disk.display().to_string(),
            markdown,
            online_url,
        });
    }

    let Some(markdown) = embedded_help_markdown(&doc_path) else {
        return Err(format!("help doc not bundled: {doc_path}"));
    };
    Ok(HelpPageResponse {
        resolved_path: format!("embedded:{doc_path}"),
        doc_path,
        markdown: markdown.to_string(),
        online_url,
    })
}
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn help_get_asset_base64(
    app: tauri::AppHandle,
    asset_path: String,
) -> Result<HelpAssetResponse, String> {
    if asset_path.is_empty() {
        return Err("invalid asset_path".to_string());
    }
    if asset_path.starts_with("http://") || asset_path.starts_with("https://") {
        return Err("remote assets not supported".to_string());
    }

    // Allow only docs-relative assets.
    if !is_safe_docs_rel_path(&asset_path) {
        return Err("invalid asset_path".to_string());
    }

    if let Some(on_disk) = help_resource_path(&app, &asset_path) {
        let bytes =
            std::fs::read(&on_disk).map_err(|e| format!("read {}: {e}", on_disk.display()))?;
        let mime = if asset_path.ends_with(".svg") {
            "image/svg+xml"
        } else if asset_path.ends_with(".png") {
            "image/png"
        } else if asset_path.ends_with(".jpg") || asset_path.ends_with(".jpeg") {
            "image/jpeg"
        } else {
            "application/octet-stream"
        };
        return Ok(HelpAssetResponse {
            asset_path,
            mime: mime.to_string(),
            base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        });
    }

    let Some((bytes, mime)) = embedded_help_asset(&asset_path) else {
        return Err(format!("help asset not bundled: {asset_path}"));
    };
    Ok(HelpAssetResponse {
        asset_path,
        mime: mime.to_string(),
        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_files_recursive(&p, out);
            } else {
                out.push(p);
            }
        }
    }

    fn slugify_heading(s: &str) -> String {
        let mut out = String::new();
        let mut last_dash = false;
        for ch in s
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| *c != '`' && *c != '*' && *c != '_')
        {
            if ch.is_ascii_alphanumeric() {
                out.push(ch);
                last_dash = false;
                continue;
            }
            if ch == '-' {
                if !last_dash && !out.is_empty() {
                    out.push('-');
                    last_dash = true;
                }
                continue;
            }
            if ch.is_ascii_whitespace() {
                if !last_dash && !out.is_empty() {
                    out.push('-');
                    last_dash = true;
                }
                continue;
            }
            // Drop punctuation.
        }
        while out.ends_with('-') {
            out.pop();
        }
        out
    }

    fn collect_anchors(markdown: &str) -> HashSet<String> {
        let mut anchors = HashSet::new();
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut in_fence = false;

        for raw in markdown.lines() {
            let line = raw.trim_end();
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }

            let trimmed = line.trim_start();
            let mut hashes = 0usize;
            for ch in trimmed.chars() {
                if ch == '#' {
                    hashes += 1;
                } else {
                    break;
                }
            }
            if hashes == 0 {
                continue;
            }
            let after = trimmed[hashes..].trim_start();
            if after.is_empty() || hashes > 6 {
                continue;
            }
            let base = slugify_heading(after);
            if base.is_empty() {
                continue;
            }
            let n = counts.entry(base.clone()).or_insert(0);
            *n += 1;
            let id = if *n == 1 {
                base
            } else {
                format!("{}-{}", base, *n - 1)
            };
            anchors.insert(id);
        }

        anchors
    }

    fn extract_markdown_links(markdown: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut in_fence = false;
        for raw in markdown.lines() {
            let line = raw;
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }

            let mut s = line;
            while let Some(pos) = s.find("](") {
                let rest = &s[pos + 2..];
                if let Some(end) = rest.find(')') {
                    let href = rest[..end].trim().to_string();
                    out.push(href);
                    s = &rest[end + 1..];
                    continue;
                }
                break;
            }
        }
        out
    }

    #[test]
    fn docs_version_matches_app_version() {
        let root = repo_root_from_manifest_dir();
        let cookbook_dir = root.join("docs/cookbook");
        let want = format!("App version: {}", env!("CARGO_PKG_VERSION"));

        let mut files = Vec::new();
        collect_files_recursive(&cookbook_dir, &mut files);
        let md_files: Vec<PathBuf> = files
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .collect();

        assert!(!md_files.is_empty(), "no cookbook markdown files found");
        for p in md_files {
            let md = std::fs::read_to_string(&p).expect("read cookbook md");
            assert!(
                md.lines().any(|l| l.trim() == want),
                "expected '{}' in {}",
                want,
                p.display()
            );
        }
    }

    #[test]
    fn docs_links_and_assets_resolve() {
        let root = repo_root_from_manifest_dir();
        let docs_dir = root.join("docs");
        assert!(docs_dir.is_dir(), "missing docs/ at {}", docs_dir.display());

        let mut files = Vec::new();
        collect_files_recursive(&docs_dir, &mut files);
        let md_files: Vec<PathBuf> = files
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            // docs/review/ only holds measuring tools; the link contract this
            // test enforces applies to PRODUCT documentation.
            .filter(|p| !p.starts_with(docs_dir.join("review")))
            .collect();

        let mut anchors_by_path: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        let mut markdown_by_path: HashMap<PathBuf, String> = HashMap::new();
        for p in &md_files {
            let md = std::fs::read_to_string(p).unwrap_or_default();
            anchors_by_path.insert(p.clone(), collect_anchors(&md));
            markdown_by_path.insert(p.clone(), md);
        }

        for p in &md_files {
            let md = markdown_by_path.get(p).expect("md");
            let links = extract_markdown_links(md);
            let base_dir = p.parent().unwrap_or(&docs_dir);

            for href in links {
                if href.is_empty() {
                    continue;
                }
                if href.starts_with("http://")
                    || href.starts_with("https://")
                    || href.starts_with("mailto:")
                    || href.starts_with("tel:")
                {
                    continue;
                }

                // Same-file anchors.
                if href.starts_with('#') {
                    let a = href.trim_start_matches('#');
                    let anchors = anchors_by_path.get(p).unwrap();
                    assert!(
                        anchors.contains(a),
                        "missing anchor #{a} in {}",
                        p.display()
                    );
                    continue;
                }

                let (path_part, anchor_part) = match href.split_once('#') {
                    Some((a, b)) => (a, Some(b)),
                    None => (href.as_str(), None),
                };
                if path_part.is_empty() {
                    continue;
                }

                let rel = Path::new(path_part);
                assert!(
                    !rel.is_absolute(),
                    "absolute doc link '{}' in {}",
                    path_part,
                    p.display()
                );
                let target = base_dir.join(rel);
                assert!(
                    target.exists(),
                    "broken link '{}' in {} (resolved {})",
                    href,
                    p.display(),
                    target.display()
                );

                if let Some(anchor) = anchor_part {
                    if target.extension().is_some_and(|e| e == "md") {
                        let anchors = anchors_by_path.get(&target).unwrap_or_else(|| {
                            panic!("missing anchors map for {}", target.display())
                        });
                        assert!(
                            anchors.contains(anchor),
                            "missing anchor #{} in {} (linked from {})",
                            anchor,
                            target.display(),
                            p.display()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn help_path_validation_rejects_traversal() {
        assert!(!is_safe_docs_rel_path(""));
        assert!(!is_safe_docs_rel_path("../docs/cookbook/masks.md"));
        assert!(!is_safe_docs_rel_path("docs/../Cargo.toml"));
        assert!(!is_safe_docs_rel_path("/etc/passwd"));
        assert!(!is_safe_docs_rel_path("docs"));
        assert!(!is_safe_docs_rel_path("docs/review/README.md"));
        assert!(is_safe_docs_rel_path("docs/cookbook/masks.md"));
        assert!(is_safe_docs_rel_path(
            "docs/cookbook/assets/mask_overlay.svg"
        ));
    }

    #[test]
    fn help_docs_and_assets_are_embedded() {
        for p in [
            "docs/cookbook/assistant.md",
            "docs/cookbook/batch_center.md",
            "docs/cookbook/batch_builder.md",
            "docs/cookbook/diagnostics.md",
            "docs/cookbook/source_images.md",
            "docs/cookbook/masks.md",
            "docs/cookbook/patches.md",
            "docs/cookbook/photometric.md",
            "docs/cookbook/lens_profiles.md",
            "docs/cookbook/editor.md",
            "docs/compatibility/compatibility_matrix.json",
            "docs/compatibility/compatibility_matrix.md",
            "docs/compatibility/validation_checklist.md",
        ] {
            assert!(
                embedded_help_markdown(p).is_some(),
                "missing embedded doc {p}"
            );
        }
        for a in [
            "docs/cookbook/assets/assistant_tab.svg",
            "docs/cookbook/assets/mask_overlay.svg",
            "docs/cookbook/assets/retouch_tab.svg",
        ] {
            assert!(
                embedded_help_asset(a).is_some(),
                "missing embedded asset {a}"
            );
        }
    }

    #[test]
    fn tauri_conf_includes_docs_resources() {
        let root = repo_root_from_manifest_dir();
        let conf_path = root.join("crates/aurastitch-tauri/src-tauri/tauri.conf.json");
        let raw = std::fs::read_to_string(&conf_path).expect("read tauri.conf.json");
        let json: serde_json::Value = serde_json::from_str(&raw).expect("parse tauri.conf.json");
        if let Some(v) = json.get("version").and_then(|v| v.as_str()) {
            assert_eq!(
                v,
                env!("CARGO_PKG_VERSION"),
                "tauri.conf.json version should match Cargo package version"
            );
        }
        let resources = json
            .get("bundle")
            .and_then(|b| b.get("resources"))
            .and_then(|r| r.as_array())
            .cloned()
            .unwrap_or_default();
        let has_docs = resources.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.contains("docs") && (s.contains("**") || s.contains("docs/")))
        });
        assert!(
            has_docs,
            "expected bundle.resources to include docs ({}), got {:?}",
            conf_path.display(),
            resources
        );
    }

    #[test]
    fn tauri_conf_includes_cli_resource_bundle() {
        let root = repo_root_from_manifest_dir();
        let conf_path = root.join("crates/aurastitch-tauri/src-tauri/tauri.conf.json");
        let raw = std::fs::read_to_string(&conf_path).expect("read tauri.conf.json");
        let json: serde_json::Value = serde_json::from_str(&raw).expect("parse tauri.conf.json");
        let resources = json
            .get("bundle")
            .and_then(|b| b.get("resources"))
            .and_then(|r| r.as_array())
            .cloned()
            .unwrap_or_default();
        let has_cli = resources.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.contains("gen/resources") || s.contains("aurastitch-cli"))
        });
        assert!(
            has_cli,
            "expected bundle.resources to include the bundled aurastitch-cli binary ({}), got {:?}",
            conf_path.display(),
            resources
        );
    }

    #[test]
    fn tauri_capability_limits_renderer_to_core_default() {
        let root = repo_root_from_manifest_dir();
        let cap_path =
            root.join("crates/aurastitch-tauri/src-tauri/capabilities/main-renderer.json");
        let raw = std::fs::read_to_string(&cap_path).expect("read capability");
        let json: serde_json::Value = serde_json::from_str(&raw).expect("parse capability");
        assert_eq!(
            json.get("identifier").and_then(|v| v.as_str()),
            Some("main-renderer")
        );
        assert_eq!(
            json.get("windows")
                .and_then(|v| v.as_array())
                .unwrap()
                .len(),
            1
        );
        let permissions = json
            .get("permissions")
            .and_then(|v| v.as_array())
            .expect("permissions array");
        assert!(permissions
            .iter()
            .any(|v| v.as_str() == Some("core:default")));
        assert!(
            !permissions.iter().any(|v| v
                .as_str()
                .is_some_and(|s| s.contains("shell") || s.contains("fs:"))),
            "main renderer capability should not grant shell/fs plugin permissions by default"
        );
    }
}
