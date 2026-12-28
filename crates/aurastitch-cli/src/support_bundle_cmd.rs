//! Support bundles: collectors for hooks, crashes, round-trip and seam
//! constraint artifacts, and the zip writer.

use super::*;

pub(crate) fn write_support_bundle_zip(
    out: &std::path::Path,
    entries: &[(&str, &[u8])],
    extra: Option<(&str, &[u8])>,
) -> anyhow::Result<()> {
    use std::io::Write as _;
    let f = std::fs::File::create(out)?;
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(f));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);

    let mut all: Vec<(&str, &[u8])> =
        Vec::with_capacity(entries.len() + if extra.is_some() { 1 } else { 0 });
    all.extend_from_slice(entries);
    if let Some((name, bytes)) = extra {
        all.push((name, bytes));
    }
    all.sort_by(|a, b| a.0.cmp(b.0));

    for (name, bytes) in all {
        zip.start_file(name, opts)?;
        zip.write_all(bytes)?;
    }
    zip.finish()?;
    Ok(())
}

pub(crate) fn collect_roundtrip_bundle_entries(
    project_path: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) {
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let reports_dir = project_dir.join("assets").join("roundtrip").join("reports");
    let Ok(rd) = std::fs::read_dir(&reports_dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = rd.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if !path.is_file() {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&path) {
            let name = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("roundtrip.json")
                .to_string();
            out.push((format!("roundtrip/reports/{name}"), bytes));
        }
    }
}

pub(crate) fn collect_hook_config_bundle_entries(
    project_path: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
    redact_paths: bool,
) {
    if let Ok(user_hooks_path) = aurastitch_project::hooks::default_user_hooks_config_path() {
        if let Ok(bytes) = std::fs::read(&user_hooks_path) {
            out.push((
                "hooks/config.user.json".to_string(),
                aurastitch_diagnostics::redact::redact_hook_bundle_bytes(
                    "hooks/config.user.json",
                    &bytes,
                    redact_paths,
                ),
            ));
        }
    }
    let project_hooks_path =
        aurastitch_project::hooks::default_project_hooks_config_path(project_path);
    if let Ok(bytes) = aurastitch_core::input_guard::read_regular_file(&project_hooks_path) {
        out.push((
            "hooks/config.project.json".to_string(),
            aurastitch_diagnostics::redact::redact_hook_bundle_bytes(
                "hooks/config.project.json",
                &bytes,
                redact_paths,
            ),
        ));
    }
}

/// Crash context rides along when present (newest 5, local-only
/// files the user opted into sharing by building the bundle). Best-effort:
/// a missing or unreadable crash dir contributes nothing.
pub(crate) fn collect_crash_bundle_entries(out: &mut Vec<(String, Vec<u8>)>) {
    if let Ok(config_dir) = aurastitch_project::global_db::default_user_config_dir() {
        collect_crash_bundle_entries_from(&config_dir, out);
    }
}

/// Testable core of [`collect_crash_bundle_entries`]: reads crash reports
/// from an explicit config dir. Captured backtraces are path-redacted
/// unconditionally (O5): frame lines keep function names and `file.rs:line`
/// code locations, but the machine-specific source tree (which includes the
/// username) collapses to basenames.
pub(crate) fn collect_crash_bundle_entries_from(
    config_dir: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) {
    for (name, bytes) in aurastitch_diagnostics::crash::bundle_entries(config_dir, 5) {
        out.push((
            name,
            aurastitch_diagnostics::redact::redact_crash_bundle_bytes(&bytes),
        ));
    }
}

/// The authored seam-constraint sidecar (content-addressed PNG next to the
/// mask assets) rides in support bundles like crash records do: contained
/// inside the project directory — a project JSON from elsewhere names a
/// path, and the collector must never copy bytes the project does not own —
/// capped at one file, best-effort like every other collector. Raw bytes on
/// purpose: a hash-mismatched or corrupt sidecar is precisely what a support
/// bundle should carry for diagnosis, so inclusion does not require the
/// sidecar to validate.
pub(crate) fn collect_seam_constraint_bundle_entries(
    project_path: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) {
    /// A sidecar beyond this size is not a seam-constraint layer; refuse it
    /// rather than ballooning the bundle (real layers are ~canvas-sized
    /// 16-bit PNGs, a few MB compressed).
    const MAX_SIDECAR_BYTES: u64 = 64 * 1024 * 1024;

    let Ok(project) = aurastitch_project::AuraProjectV1::load_json(project_path) else {
        return;
    };
    let Some(sc) = project.seam_constraints.as_ref() else {
        return;
    };
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let abs = if sc.layer.path.is_absolute() {
        sc.layer.path.clone()
    } else {
        project_dir.join(&sc.layer.path)
    };
    // Containment: the canonicalized file must live inside the
    // canonicalized project directory. Canonicalize resolves symlinks, so a
    // symlinked escape is refused too. Unreadable/absent paths skip (the
    // bundle is best-effort); a render would surface the real error.
    let (Ok(contained_dir), Ok(contained_file)) = (
        std::fs::canonicalize(project_dir),
        std::fs::canonicalize(&abs),
    ) else {
        return;
    };
    if !contained_file.starts_with(&contained_dir) {
        tracing::warn!(
            "support bundle: seam constraint sidecar {} escapes the project directory; skipping",
            abs.display()
        );
        return;
    }
    let Ok(meta) = std::fs::metadata(&contained_file) else {
        return;
    };
    if !meta.is_file() || meta.len() > MAX_SIDECAR_BYTES {
        tracing::warn!(
            "support bundle: seam constraint sidecar {} is not an ordinary file of at most {MAX_SIDECAR_BYTES} bytes ({}); skipping",
            abs.display(),
            meta.len()
        );
        return;
    }
    if let Ok(bytes) =
        aurastitch_core::input_guard::read_regular_file_up_to(&contained_file, MAX_SIDECAR_BYTES)
    {
        let name = abs
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("seam_constraints.png")
            .to_string();
        out.push((format!("seam_constraints/{name}"), bytes));
    }
}

pub(crate) fn write_minimal_support_bundle(
    out_zip: &Path,
    project_path: &Path,
    out_dir: &Path,
    cache_dir: Option<&Path>,
    err: &str,
) -> anyhow::Result<()> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    entries.push(("error.txt".to_string(), format!("{err}\n").into_bytes()));
    if let Ok(b) = std::fs::read(project_path) {
        entries.push(("project.json".to_string(), b));
    }
    collect_roundtrip_bundle_entries(project_path, &mut entries);
    collect_seam_constraint_bundle_entries(project_path, &mut entries);
    collect_hook_config_bundle_entries(project_path, &mut entries, true);
    let ck = out_dir.join("render_state.json");
    if let Ok(b) = std::fs::read(&ck) {
        entries.push(("render_state.json".to_string(), b));
    }
    let rep = out_dir.join("report.json");
    if let Ok(b) = std::fs::read(&rep) {
        entries.push(("report.json".to_string(), b));
    }
    let drift = out_dir.join("drift_report.json");
    if let Ok(b) = std::fs::read(&drift) {
        entries.push(("drift_report.json".to_string(), b));
    }

    // Hook execution records.
    let hooks_dir = out_dir.join("hooks");
    if hooks_dir.is_dir() {
        let mut hook_files: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&hooks_dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_file() {
                    hook_files.push(p);
                }
            }
        }
        hook_files.sort();
        for p in hook_files {
            if let Ok(b) = std::fs::read(&p) {
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("hook.bin");
                let bundle_name = format!("hooks/{name}");
                entries.push((
                    bundle_name.clone(),
                    aurastitch_diagnostics::redact::redact_hook_bundle_bytes(
                        &bundle_name,
                        &b,
                        true,
                    ),
                ));
            }
        }
    }

    // Crash-report context: newest 5, local-only.
    collect_crash_bundle_entries(&mut entries);

    if let Some(cache_dir) = cache_dir {
        let stats = (|| -> anyhow::Result<Vec<u8>> {
            let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir.to_path_buf());
            pipeline.set_gpu_enabled(false);
            Ok(serde_json::to_vec_pretty(pipeline.cache.stats())?)
        })();
        if let Ok(b) = stats {
            entries.push(("cache.stats.json".to_string(), b));
        }
    }

    if let Some(logs) = captured_logs_text() {
        if !logs.trim().is_empty() {
            entries.push(("logs/cli.txt".to_string(), logs.into_bytes()));
        }
    }

    // Add a deterministic manifest (best-effort).
    let created_at = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "".to_string());
    let mut manifest =
        aurastitch_pipeline::support_bundle::SupportBundleManifestV1::new(created_at, false);
    for (path, bytes) in &entries {
        let kind = if path.starts_with("logs/") {
            "logs"
        } else if path.starts_with("hooks/") {
            "hooks"
        } else if path.starts_with("crashes/") {
            "crashes"
        } else if path.starts_with("seam_constraints/") {
            "seam_constraints"
        } else {
            "misc"
        };
        manifest.add_entry(path.clone(), kind.to_string(), bytes.len() as u64);
    }
    manifest.sort_entries();
    if let Ok(b) = serde_json::to_vec_pretty(&manifest) {
        entries.push(("manifest.json".to_string(), b));
    }

    let mut refs: Vec<(&str, &[u8])> = Vec::new();
    for (name, bytes) in &entries {
        refs.push((name.as_str(), bytes.as_slice()));
    }
    write_support_bundle_zip(out_zip, &refs, None)
}

pub(crate) fn cmd_support_bundle(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        metrics_on,
        ..
    } = g;
    let Command::SupportBundle {
        project,
        out,
        cache_dir,
        redact_paths,
        debug,
        ba_backend,
        validate_input,
        validate_recursive,
        validate_policy,
        validate_expect_photosphere,
        validate_expect_icc,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    let p = aurastitch_project::AuraProjectV1::load_json(&project)?;
    let cache_dir = cache_dir.unwrap_or_else(|| {
        project
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch-cache")
    });
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(gpu_on);
    pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes_global);
    pipeline.set_metrics_enabled(metrics_on);
    let ba_backend = parse_ba_backend(&ba_backend)?;

    // Always include the project bytes (optionally redacted), even if preview fails.

    fn project_enabled_only(
        project: &aurastitch_project::AuraProjectV1,
    ) -> aurastitch_project::AuraProjectV1 {
        let mut out = project.clone();
        let mut images = Vec::new();
        let mut old_to_new: std::collections::BTreeMap<u32, u32> =
            std::collections::BTreeMap::new();
        for img in &project.images {
            if !img.enabled {
                continue;
            }
            let new_id = images.len() as u32;
            old_to_new.insert(img.id, new_id);
            let mut cloned = img.clone();
            cloned.id = new_id;
            images.push(cloned);
        }
        out.images = images;
        aurastitch_project::remap_project_image_indices_inplace(&mut out, &old_to_new);
        out
    }

    let project_bytes = if redact_paths {
        aurastitch_diagnostics::redact::redacted_project_bytes(&p)?
    } else {
        std::fs::read(&project)?
    };

    let logs_bytes = captured_logs_text().unwrap_or_default().into_bytes();
    let cache_stats_bytes = serde_json::to_vec_pretty(pipeline.cache.stats())?;

    // Collect entries into owned storage for deterministic ordering.
    let mut files: std::collections::BTreeMap<String, Vec<u8>> = std::collections::BTreeMap::new();
    files.insert("project.json".to_string(), project_bytes);
    files.insert("cache.stats.json".to_string(), cache_stats_bytes);
    if !logs_bytes.is_empty() {
        files.insert("logs/cli.txt".to_string(), logs_bytes);
    }
    // Crash context rides along when present (newest 5,
    // local-only files the user opted into sharing by building the
    // bundle). Independent of captured CLI logs: a quiet run with
    // an empty log buffer still deserves its crash records.
    {
        let mut crash_entries: Vec<(String, Vec<u8>)> = Vec::new();
        collect_crash_bundle_entries(&mut crash_entries);
        for (name, bytes) in crash_entries {
            files.insert(name, bytes);
        }
    }
    {
        let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
        collect_roundtrip_bundle_entries(&project, &mut extra_entries);
        collect_seam_constraint_bundle_entries(&project, &mut extra_entries);
        collect_hook_config_bundle_entries(&project, &mut extra_entries, redact_paths);
        for (name, bytes) in extra_entries {
            files.insert(name, bytes);
        }
    }

    // Alignment assistant artifacts for CP diagnostics.
    // Best-effort and included even when --debug is off.
    let project_dir = project.parent().unwrap_or_else(|| Path::new("."));
    {
        let enabled = project_enabled_only(&p);
        match aurastitch_pipeline::load_images_and_masks(project_dir, &enabled) {
            Ok((images, masks, _sensor_clip_levels)) => {
                let mut cfg = aurastitch_core::alignment::AlignmentPipelineConfig::fast();
                cfg.sensitivity_preset = match enabled
                    .control_point_assistant
                    .sensitivity_preset
                    .trim()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "dark_low_texture" | "dark" | "night" => {
                        aurastitch_core::alignment::MatchingSensitivityPreset::DarkLowTexture
                    }
                    _ => aurastitch_core::alignment::MatchingSensitivityPreset::Default,
                };
                cfg.assistant.missing_pairs_cap =
                    enabled.control_point_assistant.missing_pairs_cap.max(1);
                cfg.cp_exclusion.exclude_from_mask_red =
                    enabled.control_point_assistant.exclude_from_mask_red;
                cfg.cp_exclusion.mask_red_threshold =
                    enabled.control_point_assistant.mask_red_threshold;
                cfg.generate_debug_artifacts = false;

                let mut rects: std::collections::BTreeMap<
                    u32,
                    Vec<aurastitch_core::alignment::features::ExclusionRect>,
                > = std::collections::BTreeMap::new();
                for (&id, rs) in &enabled.control_point_assistant.exclusion_rects {
                    rects.insert(
                        id,
                        rs.iter()
                            .map(|r| aurastitch_core::alignment::features::ExclusionRect {
                                x: r.x,
                                y: r.y,
                                w: r.w,
                                h: r.h,
                            })
                            .collect(),
                    );
                }

                let pipe = aurastitch_core::alignment::AlignmentPipeline::new(cfg);
                match pipe.align_images_with_masks(&images, None, Some(&masks), Some(&rects)) {
                    Ok(res) => {
                        if let Some(rep) = res.report.control_point_assistant.as_ref() {
                            if let Ok(b) = serde_json::to_vec_pretty(rep) {
                                files.insert("alignment_assistant/report.json".to_string(), b);
                            }
                        }

                        #[derive(serde::Serialize)]
                        struct PairRow {
                            i: u32,
                            j: u32,
                            valid: bool,
                            reason: Option<String>,
                            keypoints_i: u32,
                            keypoints_j: u32,
                            raw_matches: u32,
                            inliers: u32,
                            inlier_ratio: f32,
                            mean_residual_px: f32,
                        }
                        #[derive(serde::Serialize)]
                        struct MatchGraphDebugV1 {
                            version: u32,
                            pairs: Vec<PairRow>,
                        }

                        let mut pairs = Vec::new();
                        for mr in &res.match_results {
                            let di = res
                                .detections
                                .get(mr.pair.i as usize)
                                .map(|d| d.count() as u32)
                                .unwrap_or(0);
                            let dj = res
                                .detections
                                .get(mr.pair.j as usize)
                                .map(|d| d.count() as u32)
                                .unwrap_or(0);
                            pairs.push(PairRow {
                                i: mr.pair.i,
                                j: mr.pair.j,
                                valid: mr.is_valid(),
                                reason: mr.rejection_reason.clone(),
                                keypoints_i: di,
                                keypoints_j: dj,
                                raw_matches: mr.num_raw_matches,
                                inliers: mr.num_inliers,
                                inlier_ratio: mr.inlier_ratio,
                                mean_residual_px: mr.residuals.mean_px,
                            });
                        }
                        if let Ok(b) =
                            serde_json::to_vec_pretty(&MatchGraphDebugV1 { version: 1, pairs })
                        {
                            files.insert("alignment_assistant/match_graph.json".to_string(), b);
                        }

                        #[derive(serde::Serialize)]
                        struct ResidualHistogramV1 {
                            version: u32,
                            bucket_px: f32,
                            max_px: f32,
                            counts: Vec<u32>,
                        }
                        let bucket_px = 0.5f32;
                        let max_px = 10.0f32;
                        let buckets = ((max_px / bucket_px).ceil() as usize).max(1);
                        let mut counts = vec![0u32; buckets];
                        for mr in &res.match_results {
                            for km in &mr.inlier_matches {
                                let e = km.reprojection_error_px;
                                if !e.is_finite() || e < 0.0 {
                                    continue;
                                }
                                let idx = ((e / bucket_px).floor() as usize).min(counts.len() - 1);
                                counts[idx] = counts[idx].saturating_add(1);
                            }
                        }
                        if let Ok(b) = serde_json::to_vec_pretty(&ResidualHistogramV1 {
                            version: 1,
                            bucket_px,
                            max_px,
                            counts,
                        }) {
                            files.insert(
                                "alignment_assistant/residual_histogram.json".to_string(),
                                b,
                            );
                        }
                    }
                    Err(e) => {
                        files.insert(
                            "alignment_assistant/error.txt".to_string(),
                            format!("{e}\n").into_bytes(),
                        );
                    }
                }
            }
            Err(e) => {
                files.insert(
                    "alignment_assistant/error.txt".to_string(),
                    format!("{e:#}\n").into_bytes(),
                );
            }
        }
    }

    // Best-effort: compute preview + diagnostics. If it fails, still write a bundle.
    match pipeline.stitch_preview(&project, &p, ba_backend) {
        Ok(preview) => {
            let exposure_bytes = serde_json::to_vec_pretty(&preview.exposure)?;
            let pipeline_stats_bytes = serde_json::to_vec_pretty(&preview.stats)?;
            let run_report_bytes = serde_json::to_vec_pretty(&preview.run_report)?;

            let seam_png_bytes = preview
                .seam
                .as_ref()
                .map(seam_preview_png_bytes)
                .transpose()?;

            let seam_map_bin_bytes = preview.seam.as_ref().map(|seam| {
                let (w, h) = seam.dimensions();
                let mut out = Vec::with_capacity(8 + (w as usize) * (h as usize) * 2);
                out.extend_from_slice(&w.to_le_bytes());
                out.extend_from_slice(&h.to_le_bytes());
                for y in 0..h {
                    for x in 0..w {
                        out.extend_from_slice(&seam.label_at(x, y).to_le_bytes());
                    }
                }
                out
            });

            let mut optimizer_report_bytes = Vec::new();
            if let Ok((images, _, _sensor_clip_levels)) =
                aurastitch_pipeline::load_images_and_masks(project_dir, &p)
            {
                if let Ok(graph) =
                    pipeline.compute_observations_graph(&p, &images, &mut preview.stats.clone())
                {
                    if let Ok(report) = graph.generate_optimizer_report(&preview.cameras) {
                        optimizer_report_bytes = serde_json::to_vec_pretty(&report)?;
                    }
                }
            }

            files.insert("preview.png".to_string(), preview.preview_png.clone());
            files.insert("exposure.gains.json".to_string(), exposure_bytes);
            files.insert("pipeline.stats.json".to_string(), pipeline_stats_bytes);
            files.insert("run_report.json".to_string(), run_report_bytes);
            if !optimizer_report_bytes.is_empty() {
                files.insert("optimizer.report.json".to_string(), optimizer_report_bytes);
            }
            if let Some(b) = seam_png_bytes {
                files.insert("seam.png".to_string(), b);
            }
            if debug {
                if let Some(b) = seam_map_bin_bytes {
                    files.insert("debug/seam_labels.bin".to_string(), b);
                }
            }
        }
        Err(e) => {
            let info = diag::diagnose_anyhow(&e, Some("support_bundle"));
            files.insert(
                "error.txt".to_string(),
                format!("{}\n", info.format_user_message()).into_bytes(),
            );
        }
    }

    let created_at =
        time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?;

    // Optional third-party validation report.
    if !validate_input.is_empty() {
        let v_args = validate_cli::ValidateArgs {
            input: validate_input.clone(),
            recursive: validate_recursive,
            policy: validate_policy,
            expect_photosphere: validate_expect_photosphere,
            expect_icc: validate_expect_icc,
            out: None,
            created_at: Some(created_at.clone()),
            fail_on_warning: false,
        };
        match validate_cli::validate_to_report(&v_args) {
            Ok(mut rep) => {
                if redact_paths {
                    for f in &mut rep.files {
                        let name = std::path::Path::new(&f.path)
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| "redacted".to_string());
                        f.path = name;
                    }
                }
                if let Ok(b) = serde_json::to_vec_pretty(&rep) {
                    files.insert("validation/report.json".to_string(), b);
                }
            }
            Err(e) => {
                files.insert(
                    "validation/error.txt".to_string(),
                    format!("{e:#}\n").into_bytes(),
                );
            }
        }
    }

    let mut manifest = aurastitch_pipeline::support_bundle::SupportBundleManifestV1::new(
        created_at.clone(),
        redact_paths,
    );
    for (path, bytes) in &files {
        let kind = if path.starts_with("logs/") {
            "logs"
        } else if path.starts_with("debug/") {
            "debug"
        } else if path.starts_with("alignment_assistant/") {
            "alignment"
        } else if path.starts_with("crashes/") {
            "crashes"
        } else if path.starts_with("seam_constraints/") {
            "seam_constraints"
        } else if path.ends_with(".txt") {
            "text"
        } else if path.ends_with(".png") {
            "image"
        } else if path.ends_with(".json") {
            "json"
        } else {
            "misc"
        };
        manifest.add_entry(path.clone(), kind.to_string(), bytes.len() as u64);
    }
    manifest.sort_entries();
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    files.insert("manifest.json".to_string(), manifest_bytes);

    // Build borrowed refs for zip writing.
    let mut refs: Vec<(&str, &[u8])> = Vec::with_capacity(files.len());
    for (k, v) in &files {
        refs.push((k.as_str(), v.as_slice()));
    }
    write_support_bundle_zip(&out, &refs, None)?;
    tracing::info!("wrote support bundle to {}", out.display());
    Ok(())
}

#[cfg(test)]
mod support_bundle_collector_tests {
    use super::*;

    /// Epic stretch: the canonical seam-constraint sidecar (the one the
    /// project references) rides in support bundles like crash records;
    /// constraint-free or unreadable projects contribute nothing.
    #[test]
    fn collect_seam_constraint_bundle_entries_includes_canonical_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");

        // Constraint-free project: nothing to include.
        std::fs::write(&project_path, br#"{"version":1,"images":[]}"#).unwrap();
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        collect_seam_constraint_bundle_entries(&project_path, &mut entries);
        assert!(entries.is_empty());

        // Project referencing an authored sidecar: exactly that PNG rides.
        let raster = aurastitch_project::SeamConstraintRasterV1 {
            canvas_width: 4,
            canvas_height: 2,
            pins: vec![0, 1, 2, 0, 3, 0, 1, 0],
        };
        let sc = aurastitch_project::write_seam_constraint_asset_png(dir.path(), &raster).unwrap();
        let project = serde_json::json!({
            "version": 1,
            "images": [],
            "seam_constraints": serde_json::to_value(&sc).unwrap(),
        });
        std::fs::write(&project_path, serde_json::to_vec(&project).unwrap()).unwrap();
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        collect_seam_constraint_bundle_entries(&project_path, &mut entries);
        assert_eq!(entries.len(), 1, "canonical sidecar only");
        let expected_name = format!(
            "seam_constraints/{}",
            sc.layer.path.file_name().unwrap().to_string_lossy()
        );
        assert_eq!(entries[0].0, expected_name);
        assert_eq!(
            entries[0].1,
            std::fs::read(dir.path().join(&sc.layer.path)).unwrap()
        );

        // Something that is no ordinary file cannot be read to its end.
        #[cfg(unix)]
        {
            let sidecar = dir.path().join(&sc.layer.path);
            std::fs::remove_file(&sidecar).unwrap();
            let made = std::process::Command::new("mkfifo").arg(&sidecar).status();
            assert!(made.unwrap().success());
            let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
            collect_seam_constraint_bundle_entries(&project_path, &mut entries);
            assert!(entries.is_empty());
        }

        // Unparsable project bytes: best-effort, nothing contributed.
        std::fs::write(&project_path, b"{ not json").unwrap();
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        collect_seam_constraint_bundle_entries(&project_path, &mut entries);
        assert!(entries.is_empty());
    }
}
