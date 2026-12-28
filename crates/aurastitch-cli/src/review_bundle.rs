use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewBundleManifestV1 {
    pub version: u32,
    pub created_at: String,
    pub app_version: String,
    pub redacted_paths: bool,
    pub base_digest_v1: String,
    pub entries: Vec<ReviewBundleEntryV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewBundleEntryV1 {
    pub path: String,
    pub kind: String,
    pub bytes: u64,
    #[serde(default)]
    pub sha256: Option<String>,
}

impl ReviewBundleManifestV1 {
    pub fn new(created_at: String, redacted_paths: bool, base_digest_v1: String) -> Self {
        Self {
            version: 1,
            created_at,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            redacted_paths,
            base_digest_v1,
            entries: Vec::new(),
        }
    }

    pub fn add_entry(&mut self, path: impl Into<String>, kind: impl Into<String>, bytes: &[u8]) {
        let path = normalize_bundle_path(&path.into());
        let sha256 = Some(sha256_hex(bytes));
        self.entries.push(ReviewBundleEntryV1 {
            path,
            kind: kind.into(),
            bytes: bytes.len() as u64,
            sha256,
        });
    }

    pub fn sort_entries(&mut self) {
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));
    }

    pub fn entry_by_path(&self, path: &str) -> Option<&ReviewBundleEntryV1> {
        let key = normalize_bundle_path(path);
        self.entries.iter().find(|e| e.path == key)
    }
}

pub fn normalize_bundle_path(p: &str) -> String {
    let mut s = p.replace('\\', "/");
    while s.starts_with("./") {
        s = s[2..].to_string();
    }
    let parts: Vec<&str> = s.split('/').collect();
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        if part == ".." {
            out.push("_");
        } else if part.is_empty() {
            continue;
        } else {
            out.push(part);
        }
    }
    let joined = out.join("/");
    if joined.is_empty() {
        "_".to_string()
    } else {
        joined
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

/// A redaction-friendly digest tying a review bundle to a project *without embedding paths*.
pub fn review_base_digest_v1(project: &aurastitch_project::AuraProjectV1) -> String {
    // Only include fields that can meaningfully identify the render state while avoiding paths.
    #[derive(Serialize)]
    struct Sig<'a> {
        version: u32,
        n_images: usize,
        images: Vec<ImageSig<'a>>,
        lens_groups: &'a Vec<aurastitch_core::lens::LensGroup>,
        control_points: &'a Option<aurastitch_core::control_points::ControlPoints>,
        photometric: &'a aurastitch_project::PhotometricSettingsV1,
        output: &'a aurastitch_project::OutputSettingsV1,
        editor: &'a aurastitch_core::panorama::EditorState,
        parallax: &'a aurastitch_core::parallax::ParallaxSettingsV1,
    }

    #[derive(Serialize)]
    struct ImageSig<'a> {
        id: u32,
        content_hash: Option<&'a str>,
        hash_algorithm: &'a str,

        enabled: bool,
        viewpoint_correction: bool,
        priority: i32,
        exposure_gain_rgb: Option<[f32; 3]>,
        bracket_id: Option<&'a str>,
        exposure_value: Option<f32>,

        lens_group_id: Option<&'a str>,
        exposure_group_id: Option<&'a str>,
        wb_group_id: Option<&'a str>,
        wb_kelvin_offset: i32,
        wb_tint_offset: f32,
    }

    let mut images = Vec::with_capacity(project.images.len());
    for img in &project.images {
        images.push(ImageSig {
            id: img.id,
            content_hash: img.image.content_hash.as_deref(),
            hash_algorithm: img.image.hash_algorithm.as_str(),
            enabled: img.enabled,
            viewpoint_correction: img.viewpoint_correction,
            priority: img.priority,
            exposure_gain_rgb: img.exposure_gain_rgb,
            bracket_id: img.bracket_id.as_deref(),
            exposure_value: img.exposure_value,
            lens_group_id: img.lens_group_id.as_deref(),
            exposure_group_id: img.exposure_group_id.as_deref(),
            wb_group_id: img.wb_group_id.as_deref(),
            wb_kelvin_offset: img.wb_kelvin_offset,
            wb_tint_offset: img.wb_tint_offset,
        });
    }

    let sig = Sig {
        version: project.version,
        n_images: project.images.len(),
        images,
        lens_groups: &project.lens_groups,
        control_points: &project.control_points,
        photometric: &project.photometric,
        output: &project.output,
        editor: &project.editor,
        parallax: &project.parallax,
    };

    let mut h = sha2::Sha256::new();
    h.update(b"m12-e4-review-base-v1\0");
    if let Ok(bytes) = serde_json::to_vec(&sig) {
        h.update(&bytes);
    }
    hex::encode(h.finalize())
}

pub struct ReviewExportOptions {
    pub cache_dir: PathBuf,
    pub ba_backend: aurastitch_core::ba_backend::BaBackend,
    pub created_at: String,
    pub include_settings: bool,
    pub include_overlays: bool,
}

pub fn export_review_bundle_zip(
    project_path: &Path,
    out_zip: &Path,
    opts: &ReviewExportOptions,
) -> anyhow::Result<ReviewBundleManifestV1> {
    let project = aurastitch_project::AuraProjectV1::load_json(project_path)
        .with_context(|| format!("load project {}", project_path.display()))?;
    let project_dir = project_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    std::fs::create_dir_all(&opts.cache_dir)
        .with_context(|| format!("create {}", opts.cache_dir.display()))?;

    let mut pipeline = aurastitch_pipeline::Pipeline::new(opts.cache_dir.clone());
    pipeline.set_gpu_enabled(false);

    let preview = pipeline
        .stitch_preview(project_path, &project, opts.ba_backend.clone())
        .with_context(|| "render preview")?
        .preview_png;

    // Ensure the preview is valid and discover its dimensions.
    let _img = image::load_from_memory(&preview).with_context(|| "decode preview png")?;

    let annotations_doc = project.editor_ui.annotations.normalized_for_export();
    let annotations_json = serde_json::to_vec_pretty(&annotations_doc)?;

    let settings_json = if opts.include_settings {
        // Review bundles go to collaborators; the GPS payload is
        // user-identifying and stripped exactly like the support-bundle
        // redaction (`aurastitch_diagnostics::redact` sets `metadata.gps`
        // to None) — independent of the export-time `use_source_gps` opt-out,
        // which only governs the rendered output's embedded metadata.
        let mut metadata = project.metadata.clone();
        metadata.gps = None;
        let settings = aurastitch_project::review::ReviewSettingsV1 {
            version: 1,
            editor: Some(project.editor.clone()),
            metadata: Some(metadata),
            overlays: if opts.include_overlays {
                Some(project.editor_ui.overlays.clone())
            } else {
                None
            },
        };
        Some(serde_json::to_vec_pretty(&settings)?)
    } else {
        None
    };

    let base_digest = review_base_digest_v1(&project);
    let mut manifest = ReviewBundleManifestV1::new(opts.created_at.clone(), true, base_digest);
    manifest.add_entry("preview.png", "preview", &preview);
    manifest.add_entry("annotations.json", "annotations", &annotations_json);
    if let Some(b) = settings_json.as_ref() {
        manifest.add_entry("settings.json", "settings", b);
    }
    manifest.sort_entries();
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;

    // Write zip deterministically.
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    entries.push(("preview.png".to_string(), preview));
    entries.push(("annotations.json".to_string(), annotations_json));
    if let Some(b) = settings_json {
        entries.push(("settings.json".to_string(), b));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let f =
        std::fs::File::create(out_zip).with_context(|| format!("create {}", out_zip.display()))?;
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(f));
    let fixed_time = zip::DateTime::default();
    let file_opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(fixed_time)
        .unix_permissions(0o644);
    use std::io::Write as _;

    // Files first, manifest last.
    for (name, bytes) in &entries {
        zip.start_file(name, file_opts)?;
        zip.write_all(bytes)?;
    }
    zip.start_file("manifest.json", file_opts)?;
    zip.write_all(&manifest_bytes)?;
    zip.finish()?;

    // Best-effort sanity check: ensure project assets didn't escape the project directory.
    // (Review bundles intentionally do not include source images.)
    let _ = project_dir; // reserved for future redaction checks

    Ok(manifest)
}

/// (manifest, support bundle zip bytes, hooks zip bytes, optional annotations zip bytes)
type ReviewBundleZipParts = (ReviewBundleManifestV1, Vec<u8>, Vec<u8>, Option<Vec<u8>>);

pub fn read_review_bundle_zip(zip_path: &Path) -> anyhow::Result<ReviewBundleZipParts> {
    let f = aurastitch_core::input_guard::open_regular_file(zip_path)
        .with_context(|| format!("open {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(f))
        .with_context(|| format!("read zip {}", zip_path.display()))?;

    // Review bundles arrive from collaborators, so they are untrusted input:
    // cap decompressed entry size BEFORE reading (the manifest size check used
    // to run only after the whole entry was already in memory — a small zip
    // bomb could exhaust it).
    const REVIEW_BUNDLE_MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
    fn read_file<R: std::io::Read + std::io::Seek>(
        archive: &mut zip::ZipArchive<R>,
        name: &str,
    ) -> anyhow::Result<Vec<u8>> {
        let file = archive
            .by_name(name)
            .with_context(|| format!("missing {name} in review bundle"))?;
        if file.size() > REVIEW_BUNDLE_MAX_ENTRY_BYTES {
            anyhow::bail!(
                "review bundle entry {name} declares {} bytes, over the {}-byte cap",
                file.size(),
                REVIEW_BUNDLE_MAX_ENTRY_BYTES
            );
        }
        let cap = REVIEW_BUNDLE_MAX_ENTRY_BYTES as usize + 1;
        let mut out = Vec::with_capacity((file.size() as usize).min(cap));
        use std::io::Read;
        file.take(REVIEW_BUNDLE_MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut out)
            .with_context(|| format!("read {name} from review bundle"))?;
        if out.len() as u64 > REVIEW_BUNDLE_MAX_ENTRY_BYTES {
            anyhow::bail!(
                "review bundle entry {name} decompressed past the {}-byte cap",
                REVIEW_BUNDLE_MAX_ENTRY_BYTES
            );
        }
        Ok(out)
    }

    let manifest_bytes = read_file(&mut archive, "manifest.json")?;
    let manifest: ReviewBundleManifestV1 =
        serde_json::from_slice(&manifest_bytes).with_context(|| "parse manifest.json")?;
    if manifest.version != 1 {
        anyhow::bail!(
            "unsupported review bundle manifest version {} (supports v1)",
            manifest.version
        );
    }

    fn verify_entry(
        manifest: &ReviewBundleManifestV1,
        path: &str,
        expected_kind: &str,
        bytes: &[u8],
    ) -> anyhow::Result<()> {
        let e = manifest
            .entry_by_path(path)
            .ok_or_else(|| anyhow::anyhow!("manifest missing entry for {path}"))?;
        if e.kind != expected_kind {
            anyhow::bail!(
                "manifest kind mismatch for {}: got '{}' expected '{}'",
                path,
                e.kind,
                expected_kind
            );
        }
        if e.bytes != bytes.len() as u64 {
            anyhow::bail!(
                "manifest size mismatch for {}: got {} expected {}",
                path,
                bytes.len(),
                e.bytes
            );
        }
        let expected_sha = e
            .sha256
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("manifest sha256 missing for {path}"))?;
        let got_sha = sha256_hex(bytes);
        if got_sha != expected_sha {
            anyhow::bail!(
                "manifest sha256 mismatch for {}: got {} expected {}",
                path,
                got_sha,
                expected_sha
            );
        }
        Ok(())
    }

    if manifest.base_digest_v1.trim().is_empty() {
        anyhow::bail!("manifest base_digest_v1 must be non-empty");
    }

    let preview = read_file(&mut archive, "preview.png")?;
    verify_entry(&manifest, "preview.png", "preview", &preview)?;

    let annotations = read_file(&mut archive, "annotations.json")?;
    verify_entry(&manifest, "annotations.json", "annotations", &annotations)?;

    let settings_expected = manifest.entry_by_path("settings.json").is_some();
    let settings = if settings_expected {
        let b = read_file(&mut archive, "settings.json")?;
        verify_entry(&manifest, "settings.json", "settings", &b)?;
        Some(b)
    } else {
        None
    };

    Ok((manifest, preview, annotations, settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_bundle_path_matches_support_bundle_rules() {
        assert_eq!(normalize_bundle_path("./a/b"), "a/b");
        assert_eq!(normalize_bundle_path("a\\b"), "a/b");
        assert_eq!(normalize_bundle_path("a//b"), "a/b");
        assert_eq!(normalize_bundle_path("../secrets.txt"), "_/secrets.txt");
        assert_eq!(normalize_bundle_path(""), "_");
    }

    #[test]
    fn manifest_json_snapshot_is_deterministic() {
        let mut m = ReviewBundleManifestV1::new(
            "2026-01-01T00:00:00Z".to_string(),
            true,
            "deadbeef".to_string(),
        );
        m.add_entry("preview.png", "preview", b"abc");
        m.add_entry("annotations.json", "annotations", b"{}\n");
        m.sort_entries();
        let s = serde_json::to_string_pretty(&m).unwrap();
        let expected = format!(
            "{{\n  \"version\": 1,\n  \"created_at\": \"2026-01-01T00:00:00Z\",\n  \"app_version\": \"{}\",\n  \"redacted_paths\": true,\n  \"base_digest_v1\": \"deadbeef\",\n  \"entries\": [\n    {{\n      \"path\": \"annotations.json\",\n      \"kind\": \"annotations\",\n      \"bytes\": 3,\n      \"sha256\": \"{}\"\n    }},\n    {{\n      \"path\": \"preview.png\",\n      \"kind\": \"preview\",\n      \"bytes\": 3,\n      \"sha256\": \"{}\"\n    }}\n  ]\n}}",
            env!("CARGO_PKG_VERSION"),
            sha256_hex(b"{}\n"),
            sha256_hex(b"abc")
        );
        assert_eq!(s, expected);
    }
}
