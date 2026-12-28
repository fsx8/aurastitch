use std::path::{Path, PathBuf};

use anyhow::Context as _;
use aurastitch_core::input_guard::{
    open_regular_file, read_regular_file, read_regular_file_up_to, MAX_DOCUMENT_BYTES,
};

use crate::handoff_manifest;
use crate::interop_pixel_hash;
use crate::manifest_paths::is_inside;

#[derive(Debug, Clone, Default)]
pub struct ReimportOptions {
    pub dry_run: bool,
    pub apply_editor: bool,
}

fn read_handoff_manifest(path: &Path) -> anyhow::Result<handoff_manifest::ExportHandoffManifestV1> {
    let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
        .with_context(|| format!("read {}", path.display()))?;
    let m: handoff_manifest::ExportHandoffManifestV1 =
        serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
    if m.version != 1 {
        anyhow::bail!("unsupported handoff manifest version {}", m.version);
    }
    Ok(m)
}

fn resolve_edited_path(
    manifest_path: &Path,
    manifest: &handoff_manifest::ExportHandoffManifestV1,
    edited_path: Option<&Path>,
) -> PathBuf {
    let path = PathBuf::from(&manifest.output.path);
    let resolved = if path.is_absolute() {
        path
    } else {
        manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(path)
    };
    if let Some(path) = edited_path {
        let requested = path.to_path_buf();
        if requested != resolved {
            let requested_abs = std::fs::canonicalize(&requested).unwrap_or(requested.clone());
            let resolved_abs = std::fs::canonicalize(&resolved).unwrap_or(resolved.clone());
            if requested_abs != resolved_abs {
                return requested;
            }
        }
    }
    resolved
}

fn manifest_base_size(
    editor: &crate::layers_manifest::EditorManifestV1,
    output_w: u32,
    output_h: u32,
) -> Option<(u32, u32)> {
    match (editor.base_output_width, editor.base_output_height) {
        (Some(w), Some(h)) => Some((w.max(1), h.max(1))),
        (None, None) if editor.crop_rect.is_none() => Some((output_w.max(1), output_h.max(1))),
        _ => None,
    }
}

fn ensure_project_editor_matches_or_apply(
    project: &mut aurastitch_project::AuraProjectV1,
    manifest: &handoff_manifest::ExportHandoffManifestV1,
    apply: bool,
) -> anyhow::Result<()> {
    let proj = &project.editor;
    let man = &manifest.editor;
    let manifest_output_size = (manifest.output.width.max(1), manifest.output.height.max(1));
    let project_output_size = proj.output_size();
    let manifest_base_size = manifest_base_size(man, manifest.output.width, manifest.output.height);
    if !apply {
        if project_output_size != manifest_output_size {
            anyhow::bail!(
                "project output size differs from export ({}x{} vs {}x{}); reimport would misalign (use --apply-editor to adopt export settings)",
                project_output_size.0,
                project_output_size.1,
                manifest_output_size.0,
                manifest_output_size.1,
            );
        }
        if let Some((base_w, base_h)) = manifest_base_size {
            if proj.base_size() != (base_w, base_h) {
                anyhow::bail!(
                    "project base output size differs from export ({}x{} vs {}x{}); reimport would misalign (use --apply-editor to adopt export settings)",
                    proj.output_width,
                    proj.output_height,
                    base_w,
                    base_h,
                );
            }
        }
        if proj.projection.as_str() != man.projection
            || (proj.global_yaw_deg - man.global_yaw_deg).abs() > 1e-9
            || (proj.global_pitch_deg - man.global_pitch_deg).abs() > 1e-9
            || (proj.global_roll_deg - man.global_roll_deg).abs() > 1e-9
        {
            anyhow::bail!(
                "project editor state differs from export (projection/yaw/pitch/roll); reimport would misalign (use --apply-editor to adopt export settings)"
            );
        }

        let proj_crop = proj.crop_rect;
        let man_crop = man.crop_rect.as_ref();
        match (proj_crop, man_crop) {
            (None, None) => {}
            (Some(pc), Some(mc)) => {
                if pc.x != mc.x || pc.y != mc.y || pc.width != mc.width || pc.height != mc.height {
                    anyhow::bail!(
                        "project crop_rect differs from export; reimport would misalign (use --apply-editor to adopt export settings)"
                    );
                }
            }
            _ => {
                anyhow::bail!(
                    "project crop_rect presence differs from export; reimport would misalign (use --apply-editor to adopt export settings)"
                );
            }
        }
        return Ok(());
    }

    // Apply.
    match manifest_base_size {
        Some((base_w, base_h)) => {
            project.editor.output_width = base_w;
            project.editor.output_height = base_h;
        }
        None if man.crop_rect.is_some() => {
            anyhow::bail!(
                "handoff manifest is missing base output size for a cropped export; re-export with a newer build before using --apply-editor"
            );
        }
        None => {
            project.editor.output_width = manifest_output_size.0;
            project.editor.output_height = manifest_output_size.1;
        }
    }
    project.editor.global_yaw_deg = man.global_yaw_deg;
    project.editor.global_pitch_deg = man.global_pitch_deg;
    project.editor.global_roll_deg = man.global_roll_deg;
    project.editor.projection = {
        let raw = man.projection.trim().to_ascii_lowercase();
        match raw.as_str() {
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
            other => anyhow::bail!("unsupported projection '{other}' in handoff manifest"),
        }
    };
    project.editor.crop_rect =
        man.crop_rect
            .as_ref()
            .map(|c| aurastitch_core::panorama::CropRect {
                x: c.x,
                y: c.y,
                width: c.width,
                height: c.height,
            });
    Ok(())
}

fn pixel_hash_for_path(
    path: &Path,
    expected_format: &str,
    expected_w: u32,
    expected_h: u32,
) -> anyhow::Result<String> {
    let fmt = expected_format.trim();
    match fmt {
        "rgb16" => {
            let mut dec = tiff::decoder::Decoder::new(open_regular_file(path)?)
                .with_context(|| format!("decode {}", path.display()))?;
            let (w, h) = dec.dimensions()?;
            anyhow::ensure!(
                (w, h) == (expected_w, expected_h),
                "{} has wrong dimensions {}x{} expected {}x{}",
                path.display(),
                w,
                h,
                expected_w,
                expected_h
            );
            match dec.read_image()? {
                tiff::decoder::DecodingResult::U16(v) => Ok(interop_pixel_hash::hash_rgb16_v1(
                    expected_w, expected_h, &v,
                )),
                other => anyhow::bail!(
                    "unsupported TIFF pixel type {other:?} for {}",
                    path.display()
                ),
            }
        }
        "rgbf32" => {
            let mut dec = tiff::decoder::Decoder::new(open_regular_file(path)?)
                .with_context(|| format!("decode {}", path.display()))?;
            let (w, h) = dec.dimensions()?;
            anyhow::ensure!(
                (w, h) == (expected_w, expected_h),
                "{} has wrong dimensions {}x{} expected {}x{}",
                path.display(),
                w,
                h,
                expected_w,
                expected_h
            );
            match dec.read_image()? {
                tiff::decoder::DecodingResult::F32(v) => Ok(interop_pixel_hash::hash_rgbf32_v1(
                    expected_w, expected_h, &v,
                )),
                other => anyhow::bail!(
                    "unsupported TIFF pixel type {other:?} for {}",
                    path.display()
                ),
            }
        }
        "rgbf16" => {
            let mut dec = tiff::decoder::Decoder::new(open_regular_file(path)?)
                .with_context(|| format!("decode {}", path.display()))?;
            let (w, h) = dec.dimensions()?;
            anyhow::ensure!(
                (w, h) == (expected_w, expected_h),
                "{} has wrong dimensions {}x{} expected {}x{}",
                path.display(),
                w,
                h,
                expected_w,
                expected_h
            );
            match dec.read_image()? {
                tiff::decoder::DecodingResult::F16(v) => {
                    let bits: Vec<u16> = v.into_iter().map(|x| x.to_bits()).collect();
                    Ok(interop_pixel_hash::hash_rgbf16_v1(
                        expected_w, expected_h, &bits,
                    ))
                }
                other => anyhow::bail!(
                    "unsupported TIFF pixel type {other:?} for {}",
                    path.display()
                ),
            }
        }
        "rgba8" => {
            let bytes =
                read_regular_file(path).with_context(|| format!("read {}", path.display()))?;
            let img = image::load_from_memory(&bytes)
                .with_context(|| format!("decode {}", path.display()))?;
            anyhow::ensure!(
                img.width() == expected_w && img.height() == expected_h,
                "{} has wrong dimensions {}x{} expected {}x{}",
                path.display(),
                img.width(),
                img.height(),
                expected_w,
                expected_h
            );
            Ok(interop_pixel_hash::hash_rgba8_v1(
                expected_w,
                expected_h,
                &img.to_rgba8().into_raw(),
            ))
        }
        other => anyhow::bail!("unsupported handoff pixel_format='{other}'"),
    }
}

fn patch_id_for_handoff(kind: &str, pixel_hash: &str) -> String {
    let short = pixel_hash.get(0..12).unwrap_or(pixel_hash);
    format!("rt_{kind}_{short}")
}

pub fn reimport_handoff_edit(
    project_path: &Path,
    manifest_path: &Path,
    edited_path: Option<&Path>,
    opts: &ReimportOptions,
) -> anyhow::Result<serde_json::Value> {
    let mut project = aurastitch_project::AuraProjectV1::load_json(project_path)
        .with_context(|| format!("load project {}", project_path.display()))?;
    let manifest = read_handoff_manifest(manifest_path)?;
    ensure_project_editor_matches_or_apply(&mut project, &manifest, opts.apply_editor)?;

    let edited = resolve_edited_path(manifest_path, &manifest, edited_path);
    let manifest_edited = resolve_edited_path(manifest_path, &manifest, None);
    let edited_abs = std::fs::canonicalize(&edited).unwrap_or_else(|_| edited.clone());
    let manifest_edited_abs =
        std::fs::canonicalize(&manifest_edited).unwrap_or_else(|_| manifest_edited.clone());
    anyhow::ensure!(
        edited_abs == manifest_edited_abs,
        "unexpected edited file {}; reimport only accepts the manifest-tracked output {}",
        edited.display(),
        manifest_edited.display()
    );
    // An export may write its manifest and its output to different folders, but
    // a manifest from elsewhere could name any file of this computer, which
    // the reimport would copy into the project. So the user names that file.
    let manifest_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    anyhow::ensure!(
        edited_path.is_some() || !edited.exists() || is_inside(manifest_dir, &edited)?,
        "the manifest names a file outside its own folder: {}; \
         if this is the file you edited, choose it as the edited file (--edited)",
        edited.display()
    );

    let expected_w = manifest.output.width;
    let expected_h = manifest.output.height;
    let now_hash = pixel_hash_for_path(
        &edited,
        &manifest.output.pixel_format,
        expected_w,
        expected_h,
    )
    .with_context(|| format!("compute pixel hash for {}", edited.display()))?;

    let mut added_patches: Vec<String> = Vec::new();
    let mut unchanged: bool = false;
    let mut mapping_preview: Vec<serde_json::Value> = Vec::new();

    if now_hash == manifest.output.pixel_hash {
        unchanged = true;
        mapping_preview.push(serde_json::json!({
            "type": "final_output",
            "status": "unchanged",
            "source_path": edited.display().to_string(),
            "pixel_hash": now_hash,
        }));
    } else {
        let patch_id = patch_id_for_handoff("final", &now_hash);
        if !project.patches.iter().any(|p| p.id == patch_id) {
            let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
            let assets_dir = project_dir.join("assets").join("roundtrip");
            std::fs::create_dir_all(&assets_dir)
                .with_context(|| format!("create {}", assets_dir.display()))?;

            let ext = edited.extension().and_then(|s| s.to_str()).unwrap_or("bin");
            let rel_rgb = PathBuf::from("assets")
                .join("roundtrip")
                .join(format!("{patch_id}_final.{ext}"));
            let abs_rgb = project_dir.join(&rel_rgb);
            if !opts.dry_run {
                std::fs::copy(&edited, &abs_rgb).with_context(|| {
                    format!("copy {} -> {}", edited.display(), abs_rgb.display())
                })?;
            }

            let file_hash = aurastitch_project::compute_image_hash_first_1mb(&edited).ok();
            let mtime = std::fs::metadata(&edited)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());

            let region = project
                .editor
                .crop_rect
                .unwrap_or(aurastitch_core::panorama::CropRect {
                    x: 0,
                    y: 0,
                    width: project.editor.output_width.max(1),
                    height: project.editor.output_height.max(1),
                });

            let new_priority = project
                .patches
                .iter()
                .map(|p| p.priority)
                .max()
                .unwrap_or(0)
                .saturating_add(1);

            let patch = aurastitch_core::patch::Patch {
                id: patch_id.clone(),
                name: format!("Roundtrip final edit ({})", manifest.output.format),
                enabled: true,
                region,
                mask: None,
                source: aurastitch_core::patch::PatchSource::ExternalLayer {
                    rgb_path: rel_rgb.clone(),
                    alpha_path: None,
                    encoding: manifest.output.encoding.clone(),
                    scale_num: 1,
                    scale_den: 1,
                    rgb_content_hash: file_hash,
                    alpha_content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: mtime,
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
            mapping_preview.push(serde_json::json!({
                "type": "patch",
                "status": "create",
                "patch_id": patch_id.clone(),
                "source_path": edited.display().to_string(),
                "target_asset": rel_rgb.display().to_string(),
                "encoding": manifest.output.encoding.clone(),
                "format": manifest.output.format.clone(),
            }));
            added_patches.push(patch_id);
        } else {
            mapping_preview.push(serde_json::json!({
                "type": "patch",
                "status": "already_imported",
                "patch_id": patch_id.clone(),
                "source_path": edited.display().to_string(),
                "pixel_hash": now_hash,
            }));
        }
    }

    let mut report = serde_json::json!({
        "version": 1,
        "project": project_path.display().to_string(),
        "manifest": manifest_path.display().to_string(),
        "edited": edited.display().to_string(),
        "dry_run": opts.dry_run,
        "strict_manifest_only": true,
        "unchanged": unchanged,
        "added_patches": added_patches,
        "mapping_preview": mapping_preview,
    });

    if !opts.dry_run {
        project.save_json(project_path)?;

        let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
        let audit_dir = project_dir.join("assets").join("roundtrip").join("reports");
        std::fs::create_dir_all(&audit_dir)
            .with_context(|| format!("create {}", audit_dir.display()))?;
        // Nanosecond resolution: two reimports within one second must not
        // overwrite each other's audit records.
        let ts = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
        let audit_path = audit_dir.join(format!("handoff_reimport_{ts}.json"));
        if let Some(obj) = report.as_object_mut() {
            obj.insert(
                "audit_path".to_string(),
                serde_json::Value::String(audit_path.display().to_string()),
            );
        }
        let bytes = serde_json::to_vec_pretty(&report)?;
        std::fs::write(&audit_path, bytes)
            .with_context(|| format!("write {}", audit_path.display()))?;
    }

    Ok(report)
}
