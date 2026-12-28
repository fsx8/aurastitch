use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use sha2::Digest as _;

use crate::interop_pixel_hash;
use crate::layers_bridge_photoshop::read_layers_manifest;
use crate::layers_manifest;
use crate::manifest_paths::resolve_in;

#[derive(Debug, Clone)]
pub struct ReimportOptions {
    pub dry_run: bool,
    pub apply_editor: bool,
    pub ingest_layers: bool,
    pub ingest_masks: bool,
}

impl Default for ReimportOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            apply_editor: false,
            ingest_layers: true,
            ingest_masks: true,
        }
    }
}

fn collect_unexpected_export_files(
    layers_dir: &Path,
    manifest: &layers_manifest::LayersManifestV1,
) -> anyhow::Result<Vec<String>> {
    let mut expected: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    expected.insert(PathBuf::from("manifest.json"));
    expected.insert(PathBuf::from("photoshop_import.jsx"));
    for layer in &manifest.layers {
        expected.insert(PathBuf::from(&layer.rgb));
        expected.insert(PathBuf::from(&layer.alpha));
    }
    for patch in &manifest.patches {
        expected.insert(PathBuf::from(&patch.rgb));
        expected.insert(PathBuf::from(&patch.alpha));
    }
    for mask in &manifest.masks {
        expected.insert(PathBuf::from(&mask.path));
    }
    expected.extend(manifest.layered_psd.iter().map(PathBuf::from));
    for plane in &manifest.blend_planes {
        expected.insert(PathBuf::from(&plane.rgb));
        expected.insert(PathBuf::from(&plane.alpha));
    }
    // The planes are also exported as `<project>_exposure_<n>.tif`.
    let is_standalone_plane = |name: &str| {
        manifest
            .blend_planes
            .iter()
            .any(|p| name.ends_with(&format!("_exposure_{}.tif", p.plane_index + 1)))
    };

    let mut unexpected = Vec::new();
    for entry in
        std::fs::read_dir(layers_dir).with_context(|| format!("read {}", layers_dir.display()))?
    {
        let entry = entry.with_context(|| format!("read entry in {}", layers_dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let rel = path.strip_prefix(layers_dir).unwrap_or(&path).to_path_buf();
        let rel_name = rel
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if rel_name.starts_with("seam_labels") {
            continue;
        }
        if !expected.contains(&rel) && !is_standalone_plane(rel_name) {
            unexpected.push(rel.display().to_string());
        }
    }
    unexpected.sort();
    Ok(unexpected)
}

fn compute_pixel_hash_for_file(
    path: &Path,
    expected_format: &str,
    expected_w: u32,
    expected_h: u32,
) -> anyhow::Result<String> {
    let bytes = aurastitch_core::input_guard::read_regular_file(path)
        .with_context(|| format!("read {}", path.display()))?;
    let img =
        image::load_from_memory(&bytes).with_context(|| format!("decode {}", path.display()))?;
    if img.width() != expected_w || img.height() != expected_h {
        anyhow::bail!(
            "{} has wrong dimensions {}x{} expected {}x{}",
            path.display(),
            img.width(),
            img.height(),
            expected_w,
            expected_h
        );
    }

    match expected_format {
        "rgba8" => Ok(interop_pixel_hash::hash_rgba8_v1(
            expected_w,
            expected_h,
            &img.to_rgba8().into_raw(),
        )),
        "rgb16" => Ok(interop_pixel_hash::hash_rgb16_v1(
            expected_w,
            expected_h,
            &img.to_rgb16().into_raw(),
        )),
        "gray16" => Ok(interop_pixel_hash::hash_gray16_v1(
            expected_w,
            expected_h,
            &img.to_luma16().into_raw(),
        )),
        "rgba16" => Ok(interop_pixel_hash::hash_rgba16_v1(
            expected_w,
            expected_h,
            &img.to_rgba16().into_raw(),
        )),
        other => anyhow::bail!("unsupported pixel_format='{other}' for {}", path.display()),
    }
}

fn compute_mask_values_hash(path: &Path) -> anyhow::Result<String> {
    let bytes = aurastitch_core::input_guard::read_regular_file(path)
        .with_context(|| format!("read {}", path.display()))?;
    let img =
        image::load_from_memory(&bytes).with_context(|| format!("decode {}", path.display()))?;
    let mask = aurastitch_core::render::MaskImage::from_image_rgb(&img);
    Ok(aurastitch_project::compute_mask_hash(&mask))
}

fn patch_id_for_reimport(kind: &str, stable_id: &str, rgb_hash: &str, alpha_hash: &str) -> String {
    fn sanitize_component(s: &str) -> String {
        let mut out = String::with_capacity(s.len().min(48));
        for ch in s.chars() {
            if out.len() >= 48 {
                break;
            }
            let ok = ch.is_ascii_alphanumeric() || ch == '-' || ch == '_';
            out.push(if ok { ch } else { '_' });
        }
        while out.ends_with('_') {
            out.pop();
        }
        if out.is_empty() {
            "id".to_string()
        } else {
            out
        }
    }

    let mut h = sha2::Sha256::new();
    h.update(b"m11-e3-rt\0");
    h.update(kind.as_bytes());
    h.update(b"\0");
    h.update(stable_id.as_bytes());
    h.update(b"\0");
    h.update(rgb_hash.as_bytes());
    h.update(b"\0");
    h.update(alpha_hash.as_bytes());
    let digest = hex::encode(h.finalize());
    let sid = sanitize_component(stable_id);
    format!("rt_{kind}_{sid}_{}", &digest[0..12])
}

fn stable_id_for_project_image(
    project_dir: &Path,
    img: &aurastitch_project::ProjectImageV1,
) -> anyhow::Result<String> {
    let abs = if img.image.path.is_absolute() {
        img.image.path.clone()
    } else {
        project_dir.join(&img.image.path)
    };
    if let Some(h) = img
        .image
        .content_hash
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        return Ok(format!("sha256-first-1mb:{h}"));
    }
    let h = aurastitch_project::compute_image_hash_first_1mb(&abs)
        .with_context(|| format!("compute sha256-first-1mb for {}", abs.display()))?;
    Ok(format!("sha256-first-1mb:{h}"))
}

fn build_project_stable_id_map(
    project_dir: &Path,
    project: &aurastitch_project::AuraProjectV1,
) -> anyhow::Result<BTreeMap<String, u32>> {
    let mut out = BTreeMap::new();
    for (idx, img) in project.images.iter().enumerate() {
        let sid = stable_id_for_project_image(project_dir, img)?;
        // Prefer the first match deterministically.
        out.entry(sid).or_insert(idx as u32);
    }
    Ok(out)
}

fn resolve_manifest_image_id(
    manifest_image_id: u32,
    manifest_stable_id: Option<&str>,
    stable_id_to_project_image_id: &BTreeMap<String, u32>,
) -> anyhow::Result<u32> {
    if let Some(sid) = manifest_stable_id.map(str::trim).filter(|s| !s.is_empty()) {
        stable_id_to_project_image_id
            .get(sid)
            .copied()
            .with_context(|| format!("no matching project image for image_stable_id='{sid}'"))
    } else {
        Ok(manifest_image_id)
    }
}

fn manifest_base_size(manifest: &layers_manifest::LayersManifestV1) -> Option<(u32, u32)> {
    match (
        manifest.editor.base_output_width,
        manifest.editor.base_output_height,
    ) {
        (Some(w), Some(h)) => Some((w.max(1), h.max(1))),
        (None, None) if manifest.editor.crop_rect.is_none() => {
            Some((manifest.output_width.max(1), manifest.output_height.max(1)))
        }
        _ => None,
    }
}

fn ensure_project_editor_matches_or_apply(
    project: &mut aurastitch_project::AuraProjectV1,
    manifest: &layers_manifest::LayersManifestV1,
    apply: bool,
) -> anyhow::Result<()> {
    let ds = manifest.downscale.max(1);

    let proj = &project.editor;
    let man = &manifest.editor;
    let proj_output_size = proj.output_size();
    let expected_output_size = (
        manifest.output_width.saturating_mul(ds),
        manifest.output_height.saturating_mul(ds),
    );
    let expected_base_size =
        manifest_base_size(manifest).map(|(w, h)| (w.saturating_mul(ds), h.saturating_mul(ds)));
    let proj_proj = proj.projection.as_str();
    if !apply {
        if proj_output_size != expected_output_size {
            anyhow::bail!(
                "project output size differs from layers export ({}x{} vs {}x{}); reimport would misalign (use --apply-editor to adopt export settings)",
                proj_output_size.0,
                proj_output_size.1,
                expected_output_size.0,
                expected_output_size.1,
            );
        }
        if let Some((base_w, base_h)) = expected_base_size {
            if proj.base_size() != (base_w, base_h) {
                anyhow::bail!(
                    "project base output size differs from layers export ({}x{} vs {}x{}); reimport would misalign (use --apply-editor to adopt export settings)",
                    proj.output_width,
                    proj.output_height,
                    base_w,
                    base_h,
                );
            }
        }
        if proj_proj != man.projection
            || (proj.global_yaw_deg - man.global_yaw_deg).abs() > 1e-9
            || (proj.global_pitch_deg - man.global_pitch_deg).abs() > 1e-9
            || (proj.global_roll_deg - man.global_roll_deg).abs() > 1e-9
        {
            anyhow::bail!(
                "project editor state differs from layers export (projection/yaw/pitch/roll); reimport would misalign (use --apply-editor to adopt export settings)"
            );
        }

        let proj_crop = proj.crop_rect;
        let man_crop = man.crop_rect.as_ref();
        match (proj_crop, man_crop) {
            (None, None) => {}
            (Some(pc), Some(mc)) => {
                // Require exact divisibility for safe comparison.
                if pc.x % ds != 0 || pc.y % ds != 0 || pc.width % ds != 0 || pc.height % ds != 0 {
                    anyhow::bail!(
                        "project crop_rect is not divisible by export downscale={ds}; cannot validate round-trip alignment"
                    );
                }
                if pc.x / ds != mc.x
                    || pc.y / ds != mc.y
                    || pc.width / ds != mc.width
                    || pc.height / ds != mc.height
                {
                    anyhow::bail!(
                        "project crop_rect differs from layers export; reimport would misalign (use --apply-editor to adopt export settings)"
                    );
                }
            }
            _ => {
                anyhow::bail!(
                    "project crop_rect presence differs from layers export; reimport would misalign (use --apply-editor to adopt export settings)"
                );
            }
        }

        return Ok(());
    }

    // Apply.
    match expected_base_size {
        Some((base_w, base_h)) => {
            project.editor.output_width = base_w;
            project.editor.output_height = base_h;
        }
        None if man.crop_rect.is_some() => {
            anyhow::bail!(
                "layers manifest is missing base output size for a cropped export; re-export with a newer build before using --apply-editor"
            );
        }
        None => {
            project.editor.output_width = expected_output_size.0;
            project.editor.output_height = expected_output_size.1;
        }
    }
    project.editor.global_yaw_deg = man.global_yaw_deg;
    project.editor.global_pitch_deg = man.global_pitch_deg;
    project.editor.global_roll_deg = man.global_roll_deg;
    project.editor.projection = {
        let raw = man.projection.trim().to_ascii_lowercase();
        let mut key = String::with_capacity(raw.len());
        let mut prev_dash = false;
        for ch in raw.chars() {
            let mapped = match ch {
                '_' | ' ' => '-',
                _ => ch,
            };
            if mapped == '-' {
                if prev_dash {
                    continue;
                }
                prev_dash = true;
                key.push('-');
            } else {
                prev_dash = false;
                key.push(mapped);
            }
        }
        let key = key.trim_matches('-');
        match key {
            "spherical" | "equirectangular" => aurastitch_core::types::Projection::Spherical,
            "cylindrical" => aurastitch_core::types::Projection::Cylindrical,
            "mercator" => aurastitch_core::types::Projection::Mercator,
            "transverse-equirectangular" => {
                aurastitch_core::types::Projection::TransverseEquirectangular
            }
            "transverse-cylindrical" => aurastitch_core::types::Projection::TransverseCylindrical,
            "transverse-mercator" => aurastitch_core::types::Projection::TransverseMercator,
            "rectilinear" => aurastitch_core::types::Projection::Rectilinear,
            "circular-fisheye" | "circular" => aurastitch_core::types::Projection::CircularFisheye,
            "fullframe-fisheye" | "fullframe" | "full-frame-fisheye" => {
                aurastitch_core::types::Projection::FullframeFisheye
            }
            "vedutismo" => aurastitch_core::types::Projection::Vedutismo,
            "transverse-vedutismo" => aurastitch_core::types::Projection::TransverseVedutismo,
            "stereographic" => aurastitch_core::types::Projection::Stereographic,
            "stereographic-down" | "stereographic-down-facing" | "stereographic-downfacing" => {
                aurastitch_core::types::Projection::StereographicDown
            }
            other => anyhow::bail!("unsupported projection '{other}' in layers manifest"),
        }
    };
    project.editor.crop_rect =
        man.crop_rect
            .as_ref()
            .map(|c| aurastitch_core::panorama::CropRect {
                x: c.x.saturating_mul(ds),
                y: c.y.saturating_mul(ds),
                width: c.width.saturating_mul(ds),
                height: c.height.saturating_mul(ds),
            });
    Ok(())
}

pub fn reimport_layers_export(
    project_path: &Path,
    layers_dir: &Path,
    opts: &ReimportOptions,
) -> anyhow::Result<serde_json::Value> {
    let mut project = aurastitch_project::AuraProjectV1::load_json(project_path)
        .with_context(|| format!("load project {}", project_path.display()))?;
    let manifest = read_layers_manifest(layers_dir)?;
    let unexpected_files = collect_unexpected_export_files(layers_dir, &manifest)?;
    anyhow::ensure!(
        unexpected_files.is_empty(),
        "unexpected files in export directory: {}",
        unexpected_files.join(", ")
    );

    ensure_project_editor_matches_or_apply(&mut project, &manifest, opts.apply_editor)?;

    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));

    let stable_id_map = build_project_stable_id_map(project_dir, &project)?;

    let mut added_patches: Vec<String> = Vec::new();
    let mut updated_masks: Vec<u32> = Vec::new();
    let mut unchanged_layers: u32 = 0;
    let mut unchanged_masks: u32 = 0;
    let mut layer_changes: Vec<serde_json::Value> = Vec::new();
    let mut mask_changes: Vec<serde_json::Value> = Vec::new();

    // Ingest modified warped layers as external patches.
    if opts.ingest_layers {
        for l in &manifest.layers {
            let Some(rgb_expected) = l.rgb_pixel_hash.as_deref() else {
                anyhow::bail!(
                    "manifest missing rgb_pixel_hash for image_id={}; re-export layers with a newer build",
                    l.image_id
                );
            };
            let Some(alpha_expected) = l.alpha_pixel_hash.as_deref() else {
                anyhow::bail!(
                    "manifest missing alpha_pixel_hash for image_id={}; re-export layers with a newer build",
                    l.image_id
                );
            };
            let Some(rgb_fmt) = l.rgb_pixel_format.as_deref() else {
                anyhow::bail!(
                    "manifest missing rgb_pixel_format for image_id={}; re-export layers with a newer build",
                    l.image_id
                );
            };
            let Some(alpha_fmt) = l.alpha_pixel_format.as_deref() else {
                anyhow::bail!(
                    "manifest missing alpha_pixel_format for image_id={}; re-export layers with a newer build",
                    l.image_id
                );
            };

            let w = l.rgb_width.unwrap_or(manifest.output_width);
            let h = l.rgb_height.unwrap_or(manifest.output_height);

            let rgb_path = resolve_in(layers_dir, &l.rgb)?;
            let alpha_path = resolve_in(layers_dir, &l.alpha)?;
            let embedded_alpha = rgb_fmt.starts_with("rgba") || l.rgb == l.alpha;
            if !rgb_path.is_file() {
                anyhow::bail!("missing layer rgb file: {}", rgb_path.display());
            }
            if !embedded_alpha && !alpha_path.is_file() {
                anyhow::bail!("missing layer alpha file: {}", alpha_path.display());
            }

            let rgb_now = compute_pixel_hash_for_file(&rgb_path, rgb_fmt, w, h)?;
            let alpha_now = if embedded_alpha {
                rgb_now.clone()
            } else {
                compute_pixel_hash_for_file(&alpha_path, alpha_fmt, w, h)?
            };
            if rgb_now == rgb_expected && alpha_now == alpha_expected {
                unchanged_layers += 1;
                layer_changes.push(serde_json::json!({
                    "image_id": l.image_id,
                    "image_stable_id": l.image_stable_id.clone(),
                    "status": "unchanged",
                    "rgb": l.rgb.clone(),
                    "alpha": l.alpha.clone(),
                }));
                continue;
            }

            // Create a new patch that overlays this edited layer.
            let stable_id = l
                .image_stable_id
                .as_deref()
                .map(str::to_string)
                .unwrap_or_else(|| format!("image_id:{}", l.image_id));
            let patch_id = patch_id_for_reimport("layer", &stable_id, &rgb_now, &alpha_now);
            if project.patches.iter().any(|p| p.id == patch_id) {
                // Already imported.
                unchanged_layers += 1;
                layer_changes.push(serde_json::json!({
                    "image_id": l.image_id,
                    "image_stable_id": l.image_stable_id.clone(),
                    "status": "already_imported",
                    "patch_id": patch_id.clone(),
                    "rgb": l.rgb.clone(),
                    "alpha": l.alpha.clone(),
                }));
                continue;
            }

            let assets_dir = project_dir.join("assets").join("roundtrip");
            std::fs::create_dir_all(&assets_dir)
                .with_context(|| format!("create {}", assets_dir.display()))?;

            let rgb_ext = rgb_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("bin");
            let rel_rgb = PathBuf::from("assets")
                .join("roundtrip")
                .join(format!("{patch_id}_rgb.{rgb_ext}"));
            let abs_rgb = project_dir.join(&rel_rgb);
            let (rel_alpha, abs_alpha) = if embedded_alpha {
                (None, None)
            } else {
                let alpha_ext = alpha_path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("bin");
                let rel = PathBuf::from("assets")
                    .join("roundtrip")
                    .join(format!("{patch_id}_alpha.{alpha_ext}"));
                let abs = project_dir.join(&rel);
                (Some(rel), Some(abs))
            };

            if !opts.dry_run {
                std::fs::copy(&rgb_path, &abs_rgb).with_context(|| {
                    format!("copy {} -> {}", rgb_path.display(), abs_rgb.display())
                })?;
                if let Some(abs_alpha) = abs_alpha.as_ref() {
                    std::fs::copy(&alpha_path, abs_alpha).with_context(|| {
                        format!("copy {} -> {}", alpha_path.display(), abs_alpha.display())
                    })?;
                }
            }

            let rgb_file_hash = aurastitch_project::compute_image_hash_first_1mb(&rgb_path).ok();
            let alpha_file_hash = if embedded_alpha {
                None
            } else {
                aurastitch_project::compute_image_hash_first_1mb(&alpha_path).ok()
            };
            let rgb_mtime = std::fs::metadata(&rgb_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());

            let region = if let Some(c) = manifest.editor.crop_rect.as_ref() {
                aurastitch_core::panorama::CropRect {
                    x: c.x.saturating_mul(manifest.downscale.max(1)),
                    y: c.y.saturating_mul(manifest.downscale.max(1)),
                    width: c.width.saturating_mul(manifest.downscale.max(1)),
                    height: c.height.saturating_mul(manifest.downscale.max(1)),
                }
            } else {
                aurastitch_core::panorama::CropRect {
                    x: 0,
                    y: 0,
                    width: manifest
                        .output_width
                        .saturating_mul(manifest.downscale.max(1)),
                    height: manifest
                        .output_height
                        .saturating_mul(manifest.downscale.max(1)),
                }
            };

            let new_priority = project
                .patches
                .iter()
                .map(|p| p.priority)
                .max()
                .unwrap_or(0)
                .saturating_add(1);

            let patch = aurastitch_core::patch::Patch {
                id: patch_id.clone(),
                name: if let Some(sid) = l.image_stable_id.as_deref() {
                    format!("Roundtrip layer {sid}")
                } else {
                    format!("Roundtrip layer image_id {}", l.image_id)
                },
                enabled: true,
                region,
                mask: None,
                source: aurastitch_core::patch::PatchSource::ExternalLayer {
                    rgb_path: rel_rgb.clone(),
                    alpha_path: rel_alpha.clone(),
                    encoding: manifest.color_output.clone(),
                    scale_num: 1,
                    scale_den: manifest.downscale.max(1),
                    rgb_content_hash: rgb_file_hash,
                    alpha_content_hash: alpha_file_hash,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: rgb_mtime,
                    resolved_rgb_path: None,
                    resolved_alpha_path: None,
                },
                opacity: 1.0,
                feather: 0.0,
                priority: new_priority,
            };

            if !opts.dry_run {
                project.patches.push(patch);
            }
            layer_changes.push(serde_json::json!({
                "image_id": l.image_id,
                "image_stable_id": l.image_stable_id.clone(),
                "status": "create_patch",
                "patch_id": patch_id.clone(),
                "rgb": l.rgb.clone(),
                "alpha": l.alpha.clone(),
                "target_rgb": rel_rgb.display().to_string(),
                "target_alpha": rel_alpha.as_ref().map(|p| p.display().to_string()),
            }));
            added_patches.push(patch_id);
        }
    }

    // Ingest modified masks.
    if opts.ingest_masks {
        for m in &manifest.masks {
            let Some(expected) = m.mask_hash.as_deref() else {
                anyhow::bail!(
                    "manifest missing mask_hash for image_id={}; re-export layers with a newer build",
                    m.image_id
                );
            };
            let p = resolve_in(layers_dir, &m.path)?;
            if !p.is_file() {
                anyhow::bail!("missing exported mask file: {}", p.display());
            }
            let now = compute_mask_values_hash(&p)?;
            if now == expected {
                unchanged_masks += 1;
                mask_changes.push(serde_json::json!({
                    "image_id": m.image_id,
                    "image_stable_id": m.image_stable_id.clone(),
                    "status": "unchanged",
                    "path": m.path.clone(),
                }));
                continue;
            }

            let image_id = resolve_manifest_image_id(
                m.image_id,
                m.image_stable_id.as_deref(),
                &stable_id_map,
            )?;
            let idx = image_id as usize;
            if idx >= project.images.len() {
                anyhow::bail!(
                    "mask resolved to unknown image_id={} (project has {} images)",
                    image_id,
                    project.images.len()
                );
            }

            // Ensure image hash is present (used to build deterministic mask filenames).
            if project.images[idx].image.content_hash.is_none() {
                let abs_img = project_dir.join(&project.images[idx].image.path);
                project.images[idx].image.content_hash =
                    Some(aurastitch_project::compute_image_hash_first_1mb(&abs_img)?);
                project.images[idx].image.hash_algorithm = "sha256-first-1mb".to_string();
            }
            let image_hash = project.images[idx]
                .image
                .content_hash
                .as_deref()
                .unwrap_or("unknown");

            let bytes = aurastitch_core::input_guard::read_regular_file(&p)
                .with_context(|| format!("read {}", p.display()))?;
            let img = image::load_from_memory(&bytes)
                .with_context(|| format!("decode {}", p.display()))?;
            let mask = aurastitch_core::render::MaskImage::from_image_rgb(&img);

            if !opts.dry_run {
                let mr = aurastitch_project::write_mask_asset_png(
                    project_dir,
                    image_id,
                    image_hash,
                    &mask,
                )?;
                project.masks.insert(image_id, mr);
            }
            mask_changes.push(serde_json::json!({
                "image_id": image_id,
                "image_stable_id": m.image_stable_id.clone(),
                "status": "update_mask",
                "path": m.path.clone(),
            }));
            updated_masks.push(image_id);
        }
    }

    let mut report = serde_json::json!({
        "version": 1,
        "project": project_path.display().to_string(),
        "layers_dir": layers_dir.display().to_string(),
        "dry_run": opts.dry_run,
        "strict_manifest_only": true,
        "added_patches": added_patches,
        "updated_masks": updated_masks,
        "unchanged_layers": unchanged_layers,
        "unchanged_masks": unchanged_masks,
        "unexpected_files": unexpected_files,
        "layer_changes": layer_changes,
        "mask_changes": mask_changes,
    });

    if !opts.dry_run {
        project.save_json(project_path)?;

        // Write an audit report under the project assets.
        let audit_dir = project_dir.join("assets").join("roundtrip").join("reports");
        std::fs::create_dir_all(&audit_dir)
            .with_context(|| format!("create {}", audit_dir.display()))?;
        // Nanosecond resolution: two reimports within one second (scripted
        // retries, batch) must not silently overwrite the first audit record.
        let ts = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
        let audit_path = audit_dir.join(format!("reimport_{ts}.json"));
        if let Some(obj) = report.as_object_mut() {
            obj.insert(
                "audit_path".to_string(),
                serde_json::Value::String(audit_path.display().to_string()),
            );
        }

        let bytes = serde_json::to_vec_pretty(&report)?;

        if let Err(e) = std::fs::write(&audit_path, bytes)
            .with_context(|| format!("write {}", audit_path.display()))
        {
            tracing::warn!("failed to write reimport audit report: {e:#}");
            if let Some(obj) = report.as_object_mut() {
                obj.insert(
                    "audit_write_error".to_string(),
                    serde_json::Value::String(format!("{e:#}")),
                );
            }
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_hash_errors_on_dimension_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.png");
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(4, 4))
            .save(&p)
            .unwrap();
        let err = compute_pixel_hash_for_file(&p, "rgba8", 2, 2).unwrap_err();
        assert!(format!("{err:#}").contains("wrong dimensions"));
    }
}
