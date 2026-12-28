//! Shared secret/path redaction for diagnostics artifacts (O5 consolidation).
//!
//! Single home for the bundle-entry redaction the support-bundle builders
//! apply: the [`basename_if_pathlike`] path-collapse primitive, the
//! hook-record keyword pass ([`redact_hook_bundle_bytes`]), the unconditional
//! crash-backtrace token redaction ([`redact_crash_bundle_bytes`]), and the
//! explicit `--redact-paths` `project.json` pass
//! ([`redacted_project_bytes`]). The CLI consumes these verbatim; the
//! desktop/pipeline bundles (`panobella-tauri`, `panobella-pipeline`) can
//! reuse the same helpers when their bundle redaction needs grow (threat
//! model §5.1, O5 consolidation note).
//!
//! Behavioral contract (pinned by the tests below, byte-for-byte): same
//! functions, same messages, same bytes as when this lived in
//! `panobella-cli/src/main.rs`.

use std::path::Path;

/// Collapse a path-bearing string to its basename (O5 shared helper: the
/// single path-collapse primitive behind hook-record redaction and crash
/// report redaction). Strings without any path separator pass through.
/// Falls back to splitting on `\` when unix `Path` parsing ignores Windows
/// separators (so `C:\Users\name\...` still collapses).
fn basename_if_pathlike(s: &str) -> String {
    if !(s.contains('/') || s.contains('\\')) {
        return s.to_string();
    }
    let base = Path::new(s)
        .file_name()
        .map(|v| v.to_string_lossy().to_string())
        .unwrap_or_else(|| "redacted".to_string());
    if base == s && s.contains('\\') {
        return s
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("redacted")
            .to_string();
    }
    base
}

/// Path-redact one line of free text (crash backtrace/message): each
/// whitespace-separated token containing a path separator collapses to its
/// basename; everything else passes through — `at /Users/name/.../mod.rs:12:5`
/// becomes `at mod.rs:12:5` while prose and frame lines survive.
fn redact_pathlike_tokens(line: &str) -> String {
    line.split_whitespace()
        .map(|tok| {
            if tok.contains('/') || tok.contains('\\') {
                basename_if_pathlike(tok)
            } else {
                tok.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// O5: path-redact the free-text fields of one crash report (`backtrace`,
/// `location`, `message`) line-by-line. Frame lines without path separators
/// pass through untouched (no secret-keyword pass here: hook-secret keywords
/// legitimately appear in backtrace symbol names, and redacting whole frames
/// would hide the diagnostic payload). Best-effort: unparsable bytes pass
/// through unchanged.
pub fn redact_crash_bundle_bytes(bytes: &[u8]) -> Vec<u8> {
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return bytes.to_vec();
    };
    let Some(obj) = value.as_object_mut() else {
        return bytes.to_vec();
    };
    for key in ["backtrace", "location", "message"] {
        if let Some(serde_json::Value::String(s)) = obj.get_mut(key) {
            *s = s
                .lines()
                .map(redact_pathlike_tokens)
                .collect::<Vec<_>>()
                .join("\n");
        }
    }
    serde_json::to_vec_pretty(&value).unwrap_or_else(|_| bytes.to_vec())
}

fn redact_hook_string(s: &str, redact_paths: bool) -> String {
    let lower = s.to_ascii_lowercase();
    if lower.contains("secret")
        || lower.contains("token")
        || lower.contains("password")
        || lower.contains("api_key")
    {
        return "<redacted>".to_string();
    }
    if redact_paths {
        return basename_if_pathlike(s);
    }
    s.to_string()
}

/// Secret-keyword components for keys and CLI flags. Splitting on
/// non-alphanumerics AND camelCase transitions avoids false positives like
/// "--author" (component "author" is not "auth") while matching "--api-key",
/// "--authToken", "api_key", "access_token", "authHeader", and friends.
/// Conservative on purpose: a redactor may over-redact, never under-redact.
fn key_or_flag_is_secret_like(name: &str) -> bool {
    let mut spaced = String::with_capacity(name.len() + 4);
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            spaced.push(' ');
        }
        spaced.push(c);
    }
    spaced
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|component| {
            matches!(
                component.to_ascii_lowercase().as_str(),
                "secret"
                    | "token"
                    | "password"
                    | "passwd"
                    | "apikey"
                    | "key"
                    | "auth"
                    | "credential"
                    | "credentials"
            )
        })
}

/// A CLI flag argument that carries its secret as the NEXT argument
/// (e.g. `--token ghp_abc123`): the flag name itself is redacted by the
/// keyword pass, so the following value must be too.
fn arg_is_secret_carrying_flag(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.starts_with("--") && key_or_flag_is_secret_like(trimmed)
}

fn redact_hook_json_value(value: &mut serde_json::Value, redact_paths: bool) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                let key_lower = key.to_ascii_lowercase();
                if matches!(
                    key_lower.as_str(),
                    "executable"
                        | "work_dir"
                        | "context_path"
                        | "stdout_path"
                        | "stderr_path"
                        | "project_path"
                        | "project_dir"
                        | "output_dir"
                        | "output_path"
                        | "engine_report_path"
                ) {
                    if let Some(s) = value.as_str() {
                        *value = serde_json::Value::String(redact_hook_string(s, redact_paths));
                        continue;
                    }
                }
                // A secret-named key redacts its value regardless of the
                // value's own content ({"api_token": "abc"} used to leak "abc").
                // The ORIGINAL key (not the lowercased copy): the camelCase
                // split needs the uppercase transitions.
                if key_or_flag_is_secret_like(key) {
                    if let serde_json::Value::String(s) = value {
                        *s = "<redacted>".to_string();
                        continue;
                    }
                }
                redact_hook_json_value(value, redact_paths);
            }
        }
        serde_json::Value::Array(values) => {
            // A secret-carrying flag ("--token") redacts the next array
            // element too, so ["--token", "ghp_x"] leaks nothing.
            let mut redact_next = false;
            for value in values.iter_mut() {
                if redact_next {
                    if let serde_json::Value::String(s) = value {
                        *s = "<redacted>".to_string();
                    }
                    redact_next = false;
                    continue;
                }
                if let serde_json::Value::String(s) = value {
                    redact_next = arg_is_secret_carrying_flag(s);
                }
                redact_hook_json_value(value, redact_paths);
            }
        }
        serde_json::Value::String(s) => {
            *s = redact_hook_string(s, redact_paths);
        }
        _ => {}
    }
}

/// Redact one support-bundle entry by name/shape: `.jsonl` line-by-line,
/// `.json` whole-document, `.txt` line-by-line, everything else verbatim.
/// `redact_paths` gates the path-basenaming (the secret-keyword pass is
/// unconditional).
pub fn redact_hook_bundle_bytes(name: &str, bytes: &[u8], redact_paths: bool) -> Vec<u8> {
    if name.ends_with(".jsonl") {
        let text = String::from_utf8_lossy(bytes);
        let mut out = Vec::new();
        for line in text.lines() {
            if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(line) {
                redact_hook_json_value(&mut value, redact_paths);
                if let Ok(line) = serde_json::to_string(&value) {
                    out.extend_from_slice(line.as_bytes());
                    out.push(b'\n');
                    continue;
                }
            }
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
        }
        return out;
    }
    if name.ends_with(".json") {
        if let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(bytes) {
            redact_hook_json_value(&mut value, redact_paths);
            if let Ok(redacted) = serde_json::to_vec_pretty(&value) {
                return redacted;
            }
        }
    }
    if name.ends_with(".txt") {
        return String::from_utf8_lossy(bytes)
            .lines()
            .map(|line| redact_hook_string(line, redact_paths))
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes();
    }
    bytes.to_vec()
}

/// Redacted `project.json` variant for shared support bundles
/// (`support-bundle --redact-paths`): image, mask, patch layer, lens profile
/// and seam-constraint references collapse to basenames and the
/// export-embedding GPS fix is dropped (O5: source filenames and `metadata.gps` are the
/// user-identifying payload). The rest of the project stays verbatim —
/// cameras, control points and settings are what make a bundle reproducible.
pub fn redacted_project_bytes(
    project: &panobella_project::PanobellaProjectV1,
) -> anyhow::Result<Vec<u8>> {
    fn basename_only(p: &Path) -> std::path::PathBuf {
        p.file_name()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("redacted"))
    }
    let mut pr = project.clone();
    for img in &mut pr.images {
        img.image.path = basename_only(&img.image.path);
        // Notes about unreadable metadata name the file, in the text as well.
        for issue in [&mut img.exif, &mut img.source_metadata]
            .into_iter()
            .flatten()
            .flat_map(|summary| &mut summary.issues)
        {
            let name = basename_only(Path::new(&issue.path));
            let name = name.to_string_lossy();
            issue.message = issue.message.replace(&issue.path, &name);
            issue.path = name.into_owned();
        }
    }
    for mr in pr.masks.values_mut() {
        mr.path = basename_only(&mr.path);
    }
    for patch in &mut pr.patches {
        if let panobella_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            ..
        } = &mut patch.source
        {
            *rgb_path = basename_only(rgb_path);
            *alpha_path = alpha_path.as_deref().map(basename_only);
        }
    }
    for profile in &mut pr.lens_profiles {
        use panobella_project::lens_profiles::LensProfileSourceV1 as Source;
        match &mut profile.source {
            Source::Manual => {}
            Source::OpenCv { path } | Source::PanobellaExchange { path } => {
                *path = path.as_deref().map(basename_only);
            }
        }
    }
    if let Some(sc) = pr.seam_constraints.as_mut() {
        sc.layer.path = basename_only(&sc.layer.path);
    }
    // The OCIO config reference is usually an absolute path under the user's
    // home — basename it like the other path-bearing fields.
    {
        let cm = &mut pr.color_management;
        if let Some(ocio) = cm.ocio_config.as_ref() {
            cm.ocio_config = Some(
                basename_only(std::path::Path::new(ocio))
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    pr.metadata.gps = None;
    Ok(serde_json::to_vec_pretty(&pr)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_json_redaction_removes_paths_and_secrets() {
        let input = br#"{
  "id": "upload",
  "executable": "/opt/private/bin/uploader",
  "args": ["--token", "SECRET_TOKEN=abc", "/tmp/project/input.tif"],
  "work_dir": "/tmp/project/out"
}"#;

        let out = redact_hook_bundle_bytes("hooks/config.project.json", input, true);
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("/opt/private"));
        assert!(!text.contains("SECRET_TOKEN=abc"));
        assert!(!text.contains("/tmp/project"));
        assert!(text.contains("uploader"));
        assert!(text.contains("<redacted>"));
    }

    #[test]
    fn hook_jsonl_redaction_preserves_jsonl_shape() {
        let input = b"{\"context_path\":\"/tmp/a/context.json\",\"args\":[\"password=abc\"]}\n";
        let out = redact_hook_bundle_bytes("hooks/hook_events.jsonl", input, true);
        let lines: Vec<_> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(lines.len(), 1);
        let value: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(value["context_path"], "context.json");
        assert_eq!(value["args"][0], "<redacted>");
    }

    /// The flag's VALUE argument and secret-named object keys must be redacted
    /// even when the secret itself carries no keyword (the earlier test only
    /// passed because its secret happened to contain "TOKEN").
    #[test]
    fn hook_redaction_covers_flag_values_and_secret_named_keys() {
        let input = br#"{
  "id": "upload",
  "args": ["--token", "ghp_abc123", "--verbose", "/tmp/project/input.tif"],
  "api_token": "hunter2",
  "nested": { "authHeader": "Bearer xyz" }
}"#;
        let out = redact_hook_bundle_bytes("hooks/config.project.json", input, true);
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("ghp_abc123"), "flag value must be redacted");
        assert!(
            !text.contains("hunter2"),
            "secret-named key value must be redacted"
        );
        assert!(
            !text.contains("Bearer xyz"),
            "nested secret-named key must be redacted"
        );
        assert!(text.contains("--verbose"));
        // The flag NAME was already keyword-redacted before this fix; the new
        // guarantee is that the VALUE argument is gone too (checked above).
        assert!(text.contains("input.tif"));
    }

    /// O5: crash reports ride in bundles with backtraces path-redacted
    /// unconditionally — frame lines keep function names and code locations
    /// (`file.rs:line:col`), the machine-specific tree (including the
    /// username) collapses to basenames, and hook-secret keywords inside
    /// symbol names do NOT nuke frames (no keyword pass on crash text).
    #[test]
    fn crash_report_paths_are_token_redacted_in_bundle_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = dir.path();
        let crashes = config.join("crashes");
        std::fs::create_dir_all(&crashes).unwrap();
        let report = serde_json::json!({
            "schema": "aurastitch.crash.v1",
            "created_at": "2026-10-17T00:00:00Z",
            "app_version": "9.9.9",
            "os": "macos",
            "arch": "aarch64",
            "thread": "main",
            "message": "failed to open /Users/alex/private/inputs/beach.jpg: boom",
            "location": "crates/panobella-core/src/seam/graphcut.rs:210:9",
            "backtrace": "   0: panobella_core::seam::graphcut::GridGraph::with_token_budget\n             at /Users/alex/private/tree/crates/panobella-core/src/seam/graphcut.rs:210:9\n   1: std::panicking::begin_panic_handler",
        });
        std::fs::write(
            crashes.join("crash-test-1.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();

        // The same data path the CLI's bundle builder performs: crash
        // records from `crash::bundle_entries`, redacted at bundle time.
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        for (name, bytes) in crate::crash::bundle_entries(config, 5) {
            entries.push((name, redact_crash_bundle_bytes(&bytes)));
        }
        assert_eq!(entries.len(), 1);
        assert!(entries[0].0.starts_with("crashes/crash-"));
        let text = String::from_utf8(entries[0].1.clone()).expect("utf8 record");
        assert!(!text.contains("/Users/alex"), "machine tree gone: {text}");
        assert!(
            text.contains("at graphcut.rs:210:9"),
            "code location kept: {text}"
        );
        assert!(
            text.contains("with_token_budget"),
            "keyword-bearing frame survives (no keyword pass on crash text): {text}"
        );
        assert!(
            text.contains("failed to open beach.jpg: boom"),
            "message prose survives, path basenamed: {text}"
        );
        assert!(
            text.contains("aurastitch.crash.v1") && text.contains("9.9.9"),
            "schema/version untouched: {text}"
        );
    }

    /// The shared basename helper also collapses Windows-style paths whose
    /// separators unix `Path` parsing ignores.
    #[test]
    fn basename_if_pathlike_collapses_windows_separators() {
        assert_eq!(basename_if_pathlike("frame-only-line"), "frame-only-line");
        assert_eq!(basename_if_pathlike("assets/pano.png"), "pano.png");
        assert_eq!(
            basename_if_pathlike("C:\\Users\\alex\\src\\main.rs:12:5"),
            "main.rs:12:5"
        );
    }

    /// O5: `--redact-paths` project redaction covers the seam-constraint
    /// sidecar reference and drops the export-embedding GPS fix, alongside
    /// the pre-existing image/mask basenaming.
    #[test]
    fn redacted_project_drops_gps_and_basenames_asset_refs() {
        let dir = tempfile::tempdir().unwrap();
        let raster = panobella_project::SeamConstraintRasterV1 {
            canvas_width: 4,
            canvas_height: 2,
            pins: vec![0, 1, 2, 0, 3, 0, 1, 0],
        };
        let sc = panobella_project::write_seam_constraint_asset_png(dir.path(), &raster).unwrap();
        let project: panobella_project::PanobellaProjectV1 =
            serde_json::from_value(serde_json::json!({
                "version": 1,
                "images": [
                    {"id": 0, "image": {"path": "/Users/alex/private/beach.jpg"}}
                ],
                "masks": {
                    "0": {"path": "/Users/alex/private/assets/mask_0.png"}
                },
                "metadata": {"gps": {"lat_deg": 51.5, "lon_deg": -0.12, "alt_m": null}},
                "seam_constraints": sc,
            }))
            .unwrap();

        let redacted: serde_json::Value =
            serde_json::from_slice(&redacted_project_bytes(&project).unwrap()).unwrap();
        assert!(
            redacted["metadata"].get("gps").is_none() || redacted["metadata"]["gps"].is_null(),
            "gps dropped: {redacted}"
        );
        assert_eq!(redacted["images"][0]["image"]["path"], "beach.jpg");
        assert_eq!(redacted["masks"]["0"]["path"], "mask_0.png");
        assert!(
            redacted["seam_constraints"]["layer"]["path"]
                .as_str()
                .unwrap()
                .starts_with("seam_constraints_"),
            "sidecar ref basenamed: {redacted}"
        );
    }

    #[test]
    fn redacted_project_basenames_patch_layers_and_lens_profiles() {
        let mut project: panobella_project::PanobellaProjectV1 =
            serde_json::from_value(serde_json::json!({
                "version": 1,
                "images": [{"id": 0, "image": {"path": "a.jpg"}, "exif": {
                    "has_exif": true,
                    "issues": [{
                        "path": "/Users/alex/private/a.jpg",
                        "field": "orientation",
                        "source": "xmp",
                        "message": "/Users/alex/private/a.jpg: malformed orientation",
                    }],
                }}],
                "patches": [{
                    "id": "p1",
                    "name": "Layer",
                    "enabled": true,
                    "region": {"x": 0, "y": 0, "width": 4, "height": 4},
                    "source": {
                        "type": "external_layer",
                        "rgb_path": "/Users/alex/private/sky.tif",
                        "alpha_path": "/Users/alex/private/sky_alpha.png",
                    },
                }],
            }))
            .unwrap();
        let group = panobella_core::lens::grouping::infer_lens_groups(
            &[(40, 30)],
            &[None],
            &Default::default(),
        )
        .0
        .remove(0);
        let profile = serde_json::from_value(serde_json::json!({
            "version": 1,
            "id": "l1",
            "name": "Lens",
            "kind": group.kind,
            "params": group.params,
            "source": {"type": "open_cv", "path": "/Users/alex/private/calib.json"},
        }));
        project.lens_profiles.push(profile.unwrap());
        let text = String::from_utf8(redacted_project_bytes(&project).unwrap()).unwrap();
        assert!(!text.contains("alex"), "{text}");
        for name in ["sky.tif", "sky_alpha.png", "calib.json"] {
            assert!(text.contains(name), "{name} is kept: {text}");
        }
    }

    /// The OCIO config reference is usually an absolute path under the user's
    /// home; it must be basenamed like the other path-bearing fields.
    #[test]
    fn redacted_project_basenames_ocio_config() {
        let project: panobella_project::PanobellaProjectV1 =
            serde_json::from_value(serde_json::json!({
                "version": 1,
                "images": [{"id": 0, "image": {"path": "a.jpg"}}],
                "color_management": {
                    "enabled": true,
                    "ocio_config": "/Users/alex/configs/aces_1.3.ocio"
                },
            }))
            .unwrap();
        let redacted: serde_json::Value =
            serde_json::from_slice(&redacted_project_bytes(&project).unwrap()).unwrap();
        assert_eq!(
            redacted["color_management"]["ocio_config"], "aces_1.3.ocio",
            "ocio_config basenamed: {redacted}"
        );
    }
}
