//! The `export`, `headless` and `pto` inspection commands.

use super::*;

/// `pto`: validate + inspect a PTGui-shaped (.pts JSON) file against the
/// schema-pinned interop parser (interop/pts_json.rs).
pub(crate) fn run_pto_inspect(input: &Path, fields: bool) -> anyhow::Result<()> {
    let raw =
        std::fs::read_to_string(input).with_context(|| format!("read {}", input.display()))?;
    let doc = aurastitch_core::interop::pts_json::PtsDocument::from_str(&raw)
        .map_err(|e| anyhow::anyhow!("not a valid JSON file: {e}"))?;

    println!("{}", input.display());
    println!("  content type:   {}", doc.content_type().as_str());
    println!("  schema version: {}", doc.schema_version());
    println!("  top-level keys: {}", doc.extra().len());

    if fields {
        for (key, value) in doc.extra() {
            let kind = match value {
                serde_json::Value::Null => "null".to_string(),
                serde_json::Value::Bool(v) => format!("bool ({v})"),
                serde_json::Value::Number(v) => format!("number ({v})"),
                serde_json::Value::String(v) => {
                    let preview: String = v.chars().take(48).collect();
                    format!("string (\"{preview}\")")
                }
                serde_json::Value::Array(v) => format!("array ({} items)", v.len()),
                serde_json::Value::Object(v) => format!("object ({} keys)", v.len()),
            };
            println!("    {key}: {kind}");
        }
    }
    println!("OK: envelope valid.");
    Ok(())
}

/// Render a saved project to an output image (the `export` command body).
// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_export(
    project: &std::path::Path,
    out: PathBuf,
    format: Option<String>,
    jpeg_quality: u8,
    jpeg_chroma: aurastitch_core::export::options::JpegChroma,
    compression: String,
    bigtiff: String,
    hdr_sample_format: String,
    dng_f16_shift: Option<String>,
    exr_compression: String,
    bundle: String,
    handoff_manifest: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
    stereo: String,
    stereo_layout: String,
    dither: Option<String>,
    blend_planes: bool,
    hdr_blend_planes: bool,
    hdr_merge_using: Option<String>,
    hdr_raw_motion_rejection: bool,
    gpu_on: bool,
    metrics_on: bool,
    vram_cap_bytes_global: Option<u64>,
) -> anyhow::Result<()> {
    let proj = load_project_for_cli(project)?;
    // Disabled images must not join the panorama (same normalization the
    // desktop applies before every render). No-op when all are enabled.
    let mut proj = aurastitch_project::project_enabled_only(&proj).0;
    if hdr_raw_motion_rejection {
        proj.photometric.hdr_raw_motion_rejection = true;
    }
    if let Some(d) = dither.as_deref() {
        let mode = aurastitch_core::dither::DitherMode::parse(d).ok_or_else(|| {
            anyhow::anyhow!("unsupported --dither {d} (expected off|ordered|floyd-steinberg)")
        })?;
        proj.output.dither = mode;
    }
    if blend_planes {
        // Export-only override (same pattern as --dither / --format): flip
        // the in-memory project field; the stored project file is untouched.
        proj.output.blend_planes = true;
    }
    if hdr_blend_planes {
        proj.output.hdr_blend_planes = true;
    }
    if let Some(mu) = hdr_merge_using.as_deref() {
        proj.photometric.hdr_merge_using = Some(parse_hdr_merge_using(mu)?);
    }
    if hdr_blend_planes || hdr_merge_using.is_some() {
        // Re-run the schema validation so the in-memory overrides flow
        // through the SAME gates as the persisted fields with identical
        // messages (LDR/HDR mutual exclusion, merge_using needs planes,
        // merge_using vs hdr_workflow, DNG rejection). Default off (no HDR
        // overrides) skips this — the load already validated the file.
        proj.validate_basic()?;
    }
    let cache_dir = cache_dir.unwrap_or_else(|| {
        project
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch-cache")
    });
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let stereo_mode = stereo.trim().to_ascii_lowercase();
    let stereo_enabled = proj.stereo.as_ref().is_some_and(|s| s.enabled);
    let do_stereo = match stereo_mode.as_str() {
        "auto" => stereo_enabled,
        "mono" => false,
        "stereo" => true,
        other => {
            anyhow::bail!("unsupported --stereo {other} (expected auto|mono|stereo)")
        }
    };
    if do_stereo && !stereo_enabled {
        anyhow::bail!("--stereo=stereo requested but project.stereo.enabled is not true");
    }
    let fmt_raw = format
        .as_deref()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| {
            out.extension()
                .and_then(|s| s.to_str())
                .unwrap_or(proj.output.format.as_str())
                .to_ascii_lowercase()
        });
    let fmt = match fmt_raw.as_str() {
        "jpg" => "jpeg",
        "tif" => "tiff16",
        "tif16f" | "tiff16f" => "tiff16f",
        "exr" => "exr",
        "dng" => "dng",
        "tiff32f" | "tiff32" => "tiff32f",
        "j2k" => "jp2",
        other => other,
    };
    if proj.output.blend_planes {
        // Format gate keyed on the EFFECTIVE output format so `--format dng
        // --blend-planes` (or a `.dng` output name) fails before any render
        // time is spent (blend planes are not available for DNG output).
        aurastitch_core::blend_planes::validate_output_format(fmt)?;
        // Patches need a single blend plane: more than one plane + patches is
        // undefined for the emitted planes and fails here before any render
        // time.
        aurastitch_pipeline::blend_planes::validate_patches_single_plane_precondition(&proj)?;
        if do_stereo {
            anyhow::bail!(
                "--blend-planes is not supported for stereo exports; use --stereo=mono or omit the flag"
            );
        }
    }
    if proj.output.hdr_blend_planes {
        // Same shared gates as the LDR flag (the HDR planes name the SAME
        // `<stem>_exposure_<n>.tif` files, blend-then-merge remnant), keyed on
        // the effective output format like the LDR block above.
        aurastitch_core::blend_planes::validate_output_format(fmt)?;
        aurastitch_pipeline::blend_planes::validate_patches_single_plane_precondition(&proj)?;
        if do_stereo {
            anyhow::bail!(
                "--hdr-blend-planes is not supported for stereo exports; use --stereo=mono or omit the flag"
            );
        }
        // Merge-using consumption: the merged panorama REPLACES the main
        // output (desktop create parity). True HDR is a scene-linear
        // radiance map and needs a float-capable effective container
        // (8/16-bit integer output would clip everything above 1.0);
        // exposure fusion is tone-mapped LDR and fits any format. This is
        // the preflight `hdr_merge_true_hdr_requires_float_output` gate
        // keyed on the effective CLI format; with a float-capable
        // `--format` override the in-memory project's container is synced to
        // it first so the preflight gate below sees the container actually
        // written (the stored project file is untouched).
        if let Some(mode) = proj.photometric.hdr_merge_using {
            if mode == aurastitch_core::hdr::HdrMergeUsing::TrueHdr {
                if matches!(fmt, "exr" | "tiff16f" | "tiff32f") {
                    if !proj.output.format.eq_ignore_ascii_case(fmt) {
                        proj.output.format = fmt.to_string();
                    }
                } else {
                    anyhow::bail!(
                        "HDR merge using 'true_hdr' produces a float radiance panorama, \
                         but the effective output format '{fmt}' is a low-dynamic-range \
                         container; use --format exr or a float TIFF (tiff16f/tiff32f), \
                         or --hdr-merge-using exposure-fusion for LDR output"
                    );
                }
            }
        }
    }
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    // Pro/debug bundles require generated control-point diagnostics.
    pipeline.set_omit_generated_render_tracks(bundle == "basic");
    pipeline.set_gpu_enabled(gpu_on);
    // Honor the global --vram-cap-mb and --metrics-collection flags like every
    // sibling render command (previously silently ignored here).
    pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes_global);
    pipeline.set_metrics_enabled(metrics_on);

    let pre = aurastitch_pipeline::preflight::run_preflight(
        aurastitch_pipeline::preflight::PreflightOperation::RenderFinal,
        project,
        &proj,
        gpu_on,
    );
    for issue in &pre.issues {
        match issue.severity {
            aurastitch_pipeline::preflight::PreflightSeverity::Error => {
                tracing::error!(preflight_id=%issue.id, message=%issue.message, remediation=%issue.remediation, "preflight error");
            }
            aurastitch_pipeline::preflight::PreflightSeverity::Warning => {
                tracing::warn!(preflight_id=%issue.id, message=%issue.message, remediation=%issue.remediation, "preflight warning");
            }
            aurastitch_pipeline::preflight::PreflightSeverity::Info => {
                tracing::info!(preflight_id=%issue.id, message=%issue.message, "preflight info");
            }
        }
    }
    if pre.has_errors() {
        if let Some(first) = pre.issues.iter().find(|i| {
            matches!(
                i.severity,
                aurastitch_pipeline::preflight::PreflightSeverity::Error
            )
        }) {
            if first.id == "not_enough_inputs" {
                return Err(anyhow::Error::new(aurastitch_core::Error::NotEnoughInputs));
            }
            if let Some(id_s) = first.id.strip_prefix("missing_input:") {
                if let Ok(id) = id_s.parse::<u32>() {
                    if let Some(img) = proj.images.get(id as usize) {
                        let project_dir = project.parent().unwrap_or_else(|| Path::new("."));
                        let abs = if img.image.path.is_absolute() {
                            img.image.path.clone()
                        } else {
                            project_dir.join(&img.image.path)
                        };
                        return Err(anyhow::Error::new(aurastitch_core::Error::ReadFile {
                            path: abs,
                            source: std::io::Error::new(
                                std::io::ErrorKind::NotFound,
                                "missing input",
                            ),
                        }));
                    }
                }
            }
        }
        anyhow::bail!("preflight failed");
    }

    let est_bytes = aurastitch_pipeline::preflight::estimate_output_bytes(&proj)
        .saturating_mul(if do_stereo { 2 } else { 1 });
    if let Some(issue) = aurastitch_pipeline::preflight::disk_space_issue(out.as_path(), est_bytes)
    {
        tracing::warn!(preflight_id=%issue.id, message=%issue.message, remediation=%issue.remediation, "preflight warning");
    }

    let hdr_sample_format = parse_hdr_sample_format(&hdr_sample_format)?;
    let dng_f16_shift = match dng_f16_shift.as_deref() {
        Some(s) => parse_dng_f16_shift(s)?,
        None => None,
    };
    let mut tiff_opts = parse_tiff_opts(&compression, &bigtiff, hdr_sample_format, dng_f16_shift)?;
    if fmt == "tiff16f" {
        tiff_opts.hdr_sample_format = aurastitch_core::export::options::HdrSampleFormat::Float16;
    }
    let exr_opts = parse_exr_opts(&exr_compression)?;
    let jpeg_opts = aurastitch_core::export::options::JpegOptions {
        quality: jpeg_quality,
        chroma: jpeg_chroma,
    };

    let out_dir = out.parent().unwrap_or_else(|| Path::new("."));

    if do_stereo {
        if handoff_manifest.is_some() {
            anyhow::bail!(
                            "--handoff-manifest is not supported for stereo exports (yet); use --stereo=mono or omit the flag"
                        );
        }
        let layout = crate::stereo_export::parse_stereo_layout_arg(
            &stereo_layout,
            &proj.output.stereo_layout,
        )?;
        let manifest_path = out_dir.join("stereo_export.json");

        match layout {
            crate::stereo_export::StereoLayout::Separate => {
                let (out_l, out_r) = stereo_output_paths(&out)?;
                if let Some(parent) = out_l.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                if let Some(parent) = out_r.parent() {
                    std::fs::create_dir_all(parent)?;
                }

                let export_color = resolve_export_color_for_format(&proj, fmt);

                let (left_res, right_res) = if fmt == "tiff16" {
                    let mut out_l16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
                    let mut out_r16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
                    let res = pipeline.render_final_stereo_to_outputs_rgb16(
                        project,
                        &proj,
                        aurastitch_core::ba_backend::BaBackend::InProcess,
                        &mut out_l16,
                        &mut out_r16,
                    )?;
                    let (wl, hl, rgb16_l) =
                        out_l16.into_rgb16().map_err(|e| anyhow::anyhow!("{e}"))?;
                    let (wr, hr, rgb16_r) =
                        out_r16.into_rgb16().map_err(|e| anyhow::anyhow!("{e}"))?;
                    anyhow::ensure!(
                        (wl, hl) == (wr, hr),
                        "stereo outputs differ in size: left={wl}x{hl} right={wr}x{hr}"
                    );
                    aurastitch_core::export::formats::tiff::write_rgb16_tiff_with_icc(
                        &out_l,
                        wl,
                        hl,
                        &rgb16_l,
                        tiff_opts,
                        Some(export_color.icc_profile.as_slice()),
                    )?;
                    aurastitch_core::export::formats::tiff::write_rgb16_tiff_with_icc(
                        &out_r,
                        wr,
                        hr,
                        &rgb16_r,
                        tiff_opts,
                        Some(export_color.icc_profile.as_slice()),
                    )?;
                    res
                } else if fmt == "exr" || fmt == "tiff16f" || fmt == "tiff32f" || fmt == "dng" {
                    let mut out_lf32 =
                        aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
                    let mut out_rf32 =
                        aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
                    let res = pipeline.render_final_stereo_to_outputs_rgb_f32(
                        project,
                        &proj,
                        aurastitch_core::ba_backend::BaBackend::InProcess,
                        &mut out_lf32,
                        &mut out_rf32,
                    )?;
                    let (wl, hl, rgb_l) = out_lf32
                        .into_rgb_f32()
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let (wr, hr, rgb_r) = out_rf32
                        .into_rgb_f32()
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    anyhow::ensure!(
                        (wl, hl) == (wr, hr),
                        "stereo outputs differ in size: left={wl}x{hl} right={wr}x{hr}"
                    );
                    let stereo_xmp = build_xmp_for_output(&proj, wl, hl, false);
                    let stereo_camera_model = project_dng_camera_model(&proj);
                    encode_and_write_output_f32(
                        &out_l,
                        fmt,
                        wl,
                        hl,
                        &rgb_l,
                        tiff_opts,
                        exr_opts,
                        export_color.primaries,
                        Some(export_color.icc_profile.as_slice()),
                        stereo_camera_model.as_deref(),
                        stereo_xmp.as_deref(),
                    )?;
                    encode_and_write_output_f32(
                        &out_r,
                        fmt,
                        wr,
                        hr,
                        &rgb_r,
                        tiff_opts,
                        exr_opts,
                        export_color.primaries,
                        Some(export_color.icc_profile.as_slice()),
                        stereo_camera_model.as_deref(),
                        stereo_xmp.as_deref(),
                    )?;
                    if fmt == "exr" {
                        let mut icc_l = out_l.clone();
                        icc_l.set_extension("icc");
                        let _ = std::fs::write(icc_l, &export_color.icc_profile);
                        let mut icc_r = out_r.clone();
                        icc_r.set_extension("icc");
                        let _ = std::fs::write(icc_r, &export_color.icc_profile);
                    }
                    res
                } else {
                    let mut mem_l = aurastitch_core::render::InMemoryTiledOutput::default();
                    let mut mem_r = aurastitch_core::render::InMemoryTiledOutput::default();
                    let res = pipeline.render_final_stereo_to_outputs(
                        project,
                        &proj,
                        aurastitch_core::ba_backend::BaBackend::InProcess,
                        &mut mem_l,
                        &mut mem_r,
                    )?;
                    let rgba_l = mem_l
                        .into_image_rgba8()
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let rgba_r = mem_r
                        .into_image_rgba8()
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let (wl, hl) = rgba_l.dimensions();
                    let (wr, hr) = rgba_r.dimensions();
                    anyhow::ensure!(
                        (wl, hl) == (wr, hr),
                        "stereo outputs differ in size: left={wl}x{hl} right={wr}x{hr}"
                    );
                    let bytes_l = rgba_l.into_raw();
                    let bytes_r = rgba_r.into_raw();
                    let xmp = build_xmp_for_output(&proj, wl, hl, false);
                    let stereo_camera_model = project_dng_camera_model(&proj);
                    encode_and_write_output(
                        &out_l,
                        fmt,
                        wl,
                        hl,
                        &bytes_l,
                        jpeg_opts,
                        tiff_opts,
                        exr_opts,
                        xmp.as_deref(),
                        export_color.primaries,
                        Some(("AuraStitch", export_color.icc_profile.as_slice())),
                        stereo_camera_model.as_deref(),
                        aurastitch_core::export::formats::jxl::JxlColorSpec::from_output(
                            export_color.primaries,
                            export_color.encoding,
                        ),
                    )?;
                    encode_and_write_output(
                        &out_r,
                        fmt,
                        wr,
                        hr,
                        &bytes_r,
                        jpeg_opts,
                        tiff_opts,
                        exr_opts,
                        xmp.as_deref(),
                        export_color.primaries,
                        Some(("AuraStitch", export_color.icc_profile.as_slice())),
                        stereo_camera_model.as_deref(),
                        aurastitch_core::export::formats::jxl::JxlColorSpec::from_output(
                            export_color.primaries,
                            export_color.encoding,
                        ),
                    )?;
                    res
                };

                let _ = write_color_sidecar_json(&out_l, &proj, fmt);
                let _ = write_color_sidecar_json(&out_r, &proj, fmt);
                embed_source_exif(&proj, &out_l)?;
                embed_source_exif(&proj, &out_r)?;
                let _ = crate::stereo_export::write_stereo_export_manifest(
                    out_dir,
                    &manifest_path,
                    project,
                    fmt,
                    &bundle,
                    layout,
                    Some(&out_l),
                    Some(&out_r),
                    None,
                    proj.stereo.as_ref(),
                );

                if bundle != "basic" {
                    let (metrics_l, _cameras_l, exposure_l, seam_l, _stats_l, run_report_l) =
                        left_res;
                    let (metrics_r, _cameras_r, exposure_r, seam_r, _stats_r, run_report_r) =
                        right_res;

                    std::fs::write(
                        out_dir.join("metrics.left.json"),
                        serde_json::to_vec_pretty(&metrics_l)?,
                    )?;
                    std::fs::write(
                        out_dir.join("metrics.right.json"),
                        serde_json::to_vec_pretty(&metrics_r)?,
                    )?;
                    std::fs::write(
                        out_dir.join("report.left.json"),
                        serde_json::to_vec_pretty(&run_report_l)?,
                    )?;
                    std::fs::write(
                        out_dir.join("report.right.json"),
                        serde_json::to_vec_pretty(&run_report_r)?,
                    )?;
                    if let Some(exp) = exposure_l.as_ref() {
                        std::fs::write(
                            out_dir.join("gains.left.json"),
                            serde_json::to_vec_pretty(&exp.gains)?,
                        )?;
                    }
                    if let Some(exp) = exposure_r.as_ref() {
                        std::fs::write(
                            out_dir.join("gains.right.json"),
                            serde_json::to_vec_pretty(&exp.gains)?,
                        )?;
                    }
                    if let Some(seam) = seam_l.as_ref() {
                        write_seam_labels_tiff(&out_dir.join("seam_labels.left.tif"), seam)?;
                        let preview = seam_preview_png_bytes(seam)?;
                        if !preview.is_empty() {
                            std::fs::write(out_dir.join("seam_preview.left.png"), preview)?;
                        }
                    }
                    if let Some(seam) = seam_r.as_ref() {
                        write_seam_labels_tiff(&out_dir.join("seam_labels.right.tif"), seam)?;
                        let preview = seam_preview_png_bytes(seam)?;
                        if !preview.is_empty() {
                            std::fs::write(out_dir.join("seam_preview.right.png"), preview)?;
                        }
                    }

                    if bundle == "debug" || bundle == "pro" {
                        tracing::info!(
                            "stereo export: skipping debug artifact pack (not stereo-aware yet)"
                        );
                    }
                }

                tracing::info!(
                    "wrote stereo export to {} and {}",
                    out_l.display(),
                    out_r.display()
                );
            }
            crate::stereo_export::StereoLayout::SideBySide
            | crate::stereo_export::StereoLayout::OverUnder => {
                let export_color = resolve_export_color_for_format(&proj, fmt);
                let (left_res, right_res) = if fmt == "tiff16" {
                    let mut out_l16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
                    let mut out_r16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
                    let res = pipeline.render_final_stereo_to_outputs_rgb16(
                        project,
                        &proj,
                        aurastitch_core::ba_backend::BaBackend::InProcess,
                        &mut out_l16,
                        &mut out_r16,
                    )?;
                    let (wl, hl, rgb16_l) =
                        out_l16.into_rgb16().map_err(|e| anyhow::anyhow!("{e}"))?;
                    let (wr, hr, rgb16_r) =
                        out_r16.into_rgb16().map_err(|e| anyhow::anyhow!("{e}"))?;
                    anyhow::ensure!(
                        (wl, hl) == (wr, hr),
                        "stereo outputs differ in size: left={wl}x{hl} right={wr}x{hr}"
                    );
                    let (wo, ho, rgb16) =
                        crate::stereo_export::combine_rgb16(layout, wl, hl, &rgb16_l, &rgb16_r)?;
                    aurastitch_core::export::formats::tiff::write_rgb16_tiff_with_icc(
                        &out,
                        wo,
                        ho,
                        &rgb16,
                        tiff_opts,
                        Some(export_color.icc_profile.as_slice()),
                    )?;
                    res
                } else if fmt == "exr" || fmt == "tiff16f" || fmt == "tiff32f" || fmt == "dng" {
                    let mut out_lf32 =
                        aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
                    let mut out_rf32 =
                        aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
                    let res = pipeline.render_final_stereo_to_outputs_rgb_f32(
                        project,
                        &proj,
                        aurastitch_core::ba_backend::BaBackend::InProcess,
                        &mut out_lf32,
                        &mut out_rf32,
                    )?;
                    let (wl, hl, rgb_l) = out_lf32
                        .into_rgb_f32()
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let (wr, hr, rgb_r) = out_rf32
                        .into_rgb_f32()
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    anyhow::ensure!(
                        (wl, hl) == (wr, hr),
                        "stereo outputs differ in size: left={wl}x{hl} right={wr}x{hr}"
                    );
                    let (wo, ho, rgb) =
                        crate::stereo_export::combine_rgb_f32(layout, wl, hl, &rgb_l, &rgb_r)?;
                    let stereo_xmp = build_xmp_for_output(&proj, wo, ho, false);
                    encode_and_write_output_f32(
                        &out,
                        fmt,
                        wo,
                        ho,
                        &rgb,
                        tiff_opts,
                        exr_opts,
                        export_color.primaries,
                        Some(export_color.icc_profile.as_slice()),
                        project_dng_camera_model(&proj).as_deref(),
                        stereo_xmp.as_deref(),
                    )?;
                    if fmt == "exr" {
                        let mut icc = out.clone();
                        icc.set_extension("icc");
                        let _ = std::fs::write(icc, &export_color.icc_profile);
                    }
                    res
                } else {
                    let mut mem_l = aurastitch_core::render::InMemoryTiledOutput::default();
                    let mut mem_r = aurastitch_core::render::InMemoryTiledOutput::default();
                    let res = pipeline.render_final_stereo_to_outputs(
                        project,
                        &proj,
                        aurastitch_core::ba_backend::BaBackend::InProcess,
                        &mut mem_l,
                        &mut mem_r,
                    )?;
                    let rgba_l = mem_l
                        .into_image_rgba8()
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let rgba_r = mem_r
                        .into_image_rgba8()
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let (wl, hl) = rgba_l.dimensions();
                    let (wr, hr) = rgba_r.dimensions();
                    anyhow::ensure!(
                        (wl, hl) == (wr, hr),
                        "stereo outputs differ in size: left={wl}x{hl} right={wr}x{hr}"
                    );
                    let bytes_l = rgba_l.into_raw();
                    let bytes_r = rgba_r.into_raw();
                    let (wo, ho, bytes) =
                        crate::stereo_export::combine_rgba8(layout, wl, hl, &bytes_l, &bytes_r)?;
                    let xmp = build_xmp_for_output(&proj, wo, ho, false);
                    encode_and_write_output(
                        &out,
                        fmt,
                        wo,
                        ho,
                        &bytes,
                        jpeg_opts,
                        tiff_opts,
                        exr_opts,
                        xmp.as_deref(),
                        export_color.primaries,
                        Some(("AuraStitch", export_color.icc_profile.as_slice())),
                        project_dng_camera_model(&proj).as_deref(),
                        aurastitch_core::export::formats::jxl::JxlColorSpec::from_output(
                            export_color.primaries,
                            export_color.encoding,
                        ),
                    )?;
                    res
                };

                let _ = write_color_sidecar_json(&out, &proj, fmt);
                embed_source_exif(&proj, &out)?;
                let _ = crate::stereo_export::write_stereo_export_manifest(
                    out_dir,
                    &manifest_path,
                    project,
                    fmt,
                    &bundle,
                    layout,
                    None,
                    None,
                    Some(&out),
                    proj.stereo.as_ref(),
                );

                if bundle != "basic" {
                    let (metrics_l, _cameras_l, exposure_l, seam_l, _stats_l, run_report_l) =
                        left_res;
                    let (metrics_r, _cameras_r, exposure_r, seam_r, _stats_r, run_report_r) =
                        right_res;

                    std::fs::write(
                        out_dir.join("metrics.left.json"),
                        serde_json::to_vec_pretty(&metrics_l)?,
                    )?;
                    std::fs::write(
                        out_dir.join("metrics.right.json"),
                        serde_json::to_vec_pretty(&metrics_r)?,
                    )?;
                    std::fs::write(
                        out_dir.join("report.left.json"),
                        serde_json::to_vec_pretty(&run_report_l)?,
                    )?;
                    std::fs::write(
                        out_dir.join("report.right.json"),
                        serde_json::to_vec_pretty(&run_report_r)?,
                    )?;
                    if let Some(exp) = exposure_l.as_ref() {
                        std::fs::write(
                            out_dir.join("gains.left.json"),
                            serde_json::to_vec_pretty(&exp.gains)?,
                        )?;
                    }
                    if let Some(exp) = exposure_r.as_ref() {
                        std::fs::write(
                            out_dir.join("gains.right.json"),
                            serde_json::to_vec_pretty(&exp.gains)?,
                        )?;
                    }
                    if let Some(seam) = seam_l.as_ref() {
                        write_seam_labels_tiff(&out_dir.join("seam_labels.left.tif"), seam)?;
                        let preview = seam_preview_png_bytes(seam)?;
                        if !preview.is_empty() {
                            std::fs::write(out_dir.join("seam_preview.left.png"), preview)?;
                        }
                    }
                    if let Some(seam) = seam_r.as_ref() {
                        write_seam_labels_tiff(&out_dir.join("seam_labels.right.tif"), seam)?;
                        let preview = seam_preview_png_bytes(seam)?;
                        if !preview.is_empty() {
                            std::fs::write(out_dir.join("seam_preview.right.png"), preview)?;
                        }
                    }

                    if bundle == "debug" || bundle == "pro" {
                        tracing::info!(
                            "stereo export: skipping debug artifact pack (not stereo-aware yet)"
                        );
                    }
                }

                tracing::info!("wrote stereo export to {}", out.display());
            }
        }
    } else {
        let export_color = resolve_export_color_for_format(&proj, fmt);
        let mut handoff_out: Option<roundtrip::handoff_manifest::ExportHandoffOutputV1> = None;
        let (metrics, _cameras, exposure, seam, _stats, run_report) = if fmt == "tiff16" {
            let mut out16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
            let res = pipeline.render_final_to_output_rgb16(
                project,
                &proj,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut out16,
            )?;
            let (w, h, rgb16) = out16.into_rgb16().map_err(|e| anyhow::anyhow!("{e}"))?;
            if handoff_manifest.is_some() {
                handoff_out = Some(roundtrip::handoff_manifest::ExportHandoffOutputV1 {
                    path: out.display().to_string(),
                    format: fmt.to_string(),
                    width: w,
                    height: h,
                    pixel_hash: roundtrip::interop_pixel_hash::hash_rgb16_v1(w, h, &rgb16),
                    pixel_hash_alg: roundtrip::interop_pixel_hash::PIXEL_HASH_ALG_V1.to_string(),
                    pixel_format: "rgb16".to_string(),
                    encoding: match export_color.encoding {
                        aurastitch_core::color::OutputEncoding::SRGB => "srgb".to_string(),
                        aurastitch_core::color::OutputEncoding::Linear => "linear".to_string(),
                    },
                });
            }
            aurastitch_core::export::formats::tiff::write_rgb16_tiff_with_icc(
                &out,
                w,
                h,
                &rgb16,
                tiff_opts,
                Some(export_color.icc_profile.as_slice()),
            )?;
            res
        } else if fmt == "exr" || fmt == "tiff16f" || fmt == "tiff32f" {
            let mut out_f32 = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
            let res = pipeline.render_final_to_output_rgb_f32(
                project,
                &proj,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut out_f32,
            )?;
            let (w, h, rgb_f32) = out_f32.into_rgb_f32().map_err(|e| anyhow::anyhow!("{e}"))?;
            let xmp = build_xmp_for_output(&proj, w, h, false);
            encode_and_write_output_f32(
                &out,
                fmt,
                w,
                h,
                &rgb_f32,
                tiff_opts,
                exr_opts,
                export_color.primaries,
                Some(export_color.icc_profile.as_slice()),
                project_dng_camera_model(&proj).as_deref(),
                xmp.as_deref(),
            )?;
            if fmt == "exr" {
                let mut icc = out.clone();
                icc.set_extension("icc");
                let _ = std::fs::write(icc, &export_color.icc_profile);
            }
            if handoff_manifest.is_some() {
                let (pixel_hash, pixel_format) = if fmt == "tiff16f" {
                    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&out)?)
                        .with_context(|| format!("decode {}", out.display()))?;
                    match dec
                        .read_image()
                        .with_context(|| format!("decode pixels for {}", out.display()))?
                    {
                        tiff::decoder::DecodingResult::F16(v) => {
                            let bits: Vec<u16> = v.into_iter().map(|x| x.to_bits()).collect();
                            (
                                roundtrip::interop_pixel_hash::hash_rgbf16_v1(w, h, &bits),
                                "rgbf16".to_string(),
                            )
                        }
                        other => {
                            tracing::warn!("expected F16 pixels for handoff hash; got {other:?}");
                            (
                                roundtrip::interop_pixel_hash::hash_rgbf32_v1(w, h, &rgb_f32),
                                "rgbf32".to_string(),
                            )
                        }
                    }
                } else {
                    (
                        roundtrip::interop_pixel_hash::hash_rgbf32_v1(w, h, &rgb_f32),
                        "rgbf32".to_string(),
                    )
                };
                handoff_out = Some(roundtrip::handoff_manifest::ExportHandoffOutputV1 {
                    path: out.display().to_string(),
                    format: fmt.to_string(),
                    width: w,
                    height: h,
                    pixel_hash,
                    pixel_hash_alg: roundtrip::interop_pixel_hash::PIXEL_HASH_ALG_V1.to_string(),
                    pixel_format,
                    encoding: match export_color.encoding {
                        aurastitch_core::color::OutputEncoding::SRGB => "srgb".to_string(),
                        aurastitch_core::color::OutputEncoding::Linear => "linear".to_string(),
                    },
                });
            }
            res
        } else if fmt == "dng" {
            let mut out_f32 = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
            let res = pipeline.render_final_to_output_rgb_f32(
                project,
                &proj,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut out_f32,
            )?;
            let (w, h, rgb_f32) = out_f32.into_rgb_f32().map_err(|e| anyhow::anyhow!("{e}"))?;
            let xmp = build_xmp_for_output(&proj, w, h, false);
            encode_and_write_output_f32(
                &out,
                fmt,
                w,
                h,
                &rgb_f32,
                tiff_opts,
                exr_opts,
                export_color.primaries,
                Some(export_color.icc_profile.as_slice()),
                project_dng_camera_model(&proj).as_deref(),
                xmp.as_deref(),
            )?;
            if handoff_manifest.is_some() {
                let (pixel_hash, pixel_format) = if matches!(
                    tiff_opts.hdr_sample_format,
                    aurastitch_core::export::options::HdrSampleFormat::Float16
                ) {
                    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&out)?)
                        .with_context(|| format!("decode {}", out.display()))?;
                    match dec
                        .read_image()
                        .with_context(|| format!("decode pixels for {}", out.display()))?
                    {
                        tiff::decoder::DecodingResult::F16(v) => {
                            let bits: Vec<u16> = v.into_iter().map(|x| x.to_bits()).collect();
                            (
                                roundtrip::interop_pixel_hash::hash_rgbf16_v1(w, h, &bits),
                                "rgbf16".to_string(),
                            )
                        }
                        other => {
                            tracing::warn!("expected F16 pixels for handoff hash; got {other:?}");
                            (
                                roundtrip::interop_pixel_hash::hash_rgbf32_v1(w, h, &rgb_f32),
                                "rgbf32".to_string(),
                            )
                        }
                    }
                } else {
                    (
                        roundtrip::interop_pixel_hash::hash_rgbf32_v1(w, h, &rgb_f32),
                        "rgbf32".to_string(),
                    )
                };
                handoff_out = Some(roundtrip::handoff_manifest::ExportHandoffOutputV1 {
                    path: out.display().to_string(),
                    format: fmt.to_string(),
                    width: w,
                    height: h,
                    pixel_hash,
                    pixel_hash_alg: roundtrip::interop_pixel_hash::PIXEL_HASH_ALG_V1.to_string(),
                    pixel_format,
                    encoding: match export_color.encoding {
                        aurastitch_core::color::OutputEncoding::SRGB => "srgb".to_string(),
                        aurastitch_core::color::OutputEncoding::Linear => "linear".to_string(),
                    },
                });
            }
            res
        } else {
            let mut mem = aurastitch_core::render::InMemoryTiledOutput::default();
            let res = pipeline.render_final_to_output(
                project,
                &proj,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut mem,
            )?;
            let rgba = mem.into_image_rgba8().map_err(|e| anyhow::anyhow!("{e}"))?;
            let (w, h) = rgba.dimensions();
            let bytes = rgba.into_raw();
            if handoff_manifest.is_some() {
                handoff_out = Some(roundtrip::handoff_manifest::ExportHandoffOutputV1 {
                    path: out.display().to_string(),
                    format: fmt.to_string(),
                    width: w,
                    height: h,
                    pixel_hash: roundtrip::interop_pixel_hash::hash_rgba8_v1(w, h, &bytes),
                    pixel_hash_alg: roundtrip::interop_pixel_hash::PIXEL_HASH_ALG_V1.to_string(),
                    pixel_format: "rgba8".to_string(),
                    encoding: match export_color.encoding {
                        aurastitch_core::color::OutputEncoding::SRGB => "srgb".to_string(),
                        aurastitch_core::color::OutputEncoding::Linear => "linear".to_string(),
                    },
                });
            }
            let xmp = build_xmp_for_output(&proj, w, h, false);
            encode_and_write_output(
                &out,
                fmt,
                w,
                h,
                &bytes,
                jpeg_opts,
                tiff_opts,
                exr_opts,
                xmp.as_deref(),
                export_color.primaries,
                Some(("AuraStitch", export_color.icc_profile.as_slice())),
                project_dng_camera_model(&proj).as_deref(),
                aurastitch_core::export::formats::jxl::JxlColorSpec::from_output(
                    export_color.primaries,
                    export_color.encoding,
                ),
            )?;
            res
        };

        let _ = write_color_sidecar_json(&out, &proj, fmt);
        embed_source_exif(&proj, &out)?;

        // Optional blend planes: one
        // full-canvas RGBA 8-bit LZW TIFF per exposure group next to the
        // main output (`<stem>_exposure_<n>.tif`). Only runs when requested
        // (--blend-planes or the project field) — off = nothing extra is
        // rendered or written, byte-identical to the historical path. The
        // artifacts come from the cached pipeline, so this reuses the same
        // solve the main render just did.
        if proj.output.blend_planes {
            let artifacts = pipeline.compute_final_artifacts(
                project,
                &proj,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )?;
            let planes = aurastitch_pipeline::blend_planes::write_blend_planes(&artifacts, &out)?;
            tracing::info!(
                "wrote {} blend plane(s) next to {}",
                planes.plane_paths.len(),
                out.display()
            );
        }

        // Optional HDR blend planes: the SAME `<stem>_exposure_<n>.tif` names as
        // the LDR emission above in scene-linear 32-bit-float radiance
        // normalized by each group's exposure scale. Off = nothing extra is
        // rendered or written. With `photometric.hdr_merge_using` set, the
        // merged panorama REPLACES the main output just written (desktop create
        // parity — the planes are intermediates): True HDR re-encodes the float
        // radiance through the same f32 writer the main arm used (EXR or float
        // TIFF — gated above) and exposure fusion writes the tone-mapped LDR
        // result through the same LDR writer. The standard render above still
        // ran; this overwrite is the documented cost of the blend-then-merge
        // arm, same as the desktop flow.
        if proj.output.hdr_blend_planes {
            let artifacts = pipeline.compute_final_artifacts(
                project,
                &proj,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )?;
            let planes = aurastitch_pipeline::blend_planes::render_hdr_blend_planes(&artifacts)?;
            let plane_paths =
                aurastitch_pipeline::blend_planes::write_rendered_hdr_blend_planes(&out, &planes)?;
            tracing::info!(
                "wrote {} HDR blend plane(s) (32-bit float radiance) next to {}",
                plane_paths.len(),
                out.display()
            );
            if let Some(mode) = proj.photometric.hdr_merge_using {
                let merged =
                    aurastitch_pipeline::blend_planes::merge_hdr_blend_planes(&planes, mode)?;
                let (w, h) = proj.editor.output_size();
                let xmp = build_xmp_for_output(&proj, w, h, false);
                match merged {
                    aurastitch_pipeline::blend_planes::MergedBlendPlanes::Radiance(radiance) => {
                        let radiance = radiance.into_raw();
                        encode_and_write_output_f32(
                            &out,
                            fmt,
                            w,
                            h,
                            &radiance,
                            tiff_opts,
                            exr_opts,
                            export_color.primaries,
                            Some(export_color.icc_profile.as_slice()),
                            project_dng_camera_model(&proj).as_deref(),
                            xmp.as_deref(),
                        )?;
                        tracing::info!(
                            "merged HDR panorama (true HDR) replaced the main output at {}",
                            out.display()
                        );
                    }
                    aurastitch_pipeline::blend_planes::MergedBlendPlanes::Ldr(fused) => {
                        let (fw, fh) = fused.dimensions();
                        let bytes = fused.into_raw();
                        encode_and_write_output(
                            &out,
                            fmt,
                            fw,
                            fh,
                            &bytes,
                            jpeg_opts,
                            tiff_opts,
                            exr_opts,
                            xmp.as_deref(),
                            export_color.primaries,
                            Some(("AuraStitch", export_color.icc_profile.as_slice())),
                            project_dng_camera_model(&proj).as_deref(),
                            aurastitch_core::export::formats::jxl::JxlColorSpec::from_output(
                                export_color.primaries,
                                export_color.encoding,
                            ),
                        )?;
                        tracing::info!(
                            "exposure-fused panorama replaced the main output at {}",
                            out.display()
                        );
                    }
                }
            }
        }

        if let Some(manifest_path) = handoff_manifest.as_ref() {
            let out_meta = handoff_out
                .clone()
                .context("internal error: missing handoff output metadata")?;
            let editor = roundtrip::layers_manifest::EditorManifestV1 {
                projection: proj.editor.projection.as_str().to_string(),
                global_yaw_deg: proj.editor.global_yaw_deg,
                global_pitch_deg: proj.editor.global_pitch_deg,
                global_roll_deg: proj.editor.global_roll_deg,
                base_output_width: Some(proj.editor.output_width),
                base_output_height: Some(proj.editor.output_height),
                crop_rect: proj.editor.crop_rect.as_ref().map(|c| {
                    roundtrip::layers_manifest::CropRectManifestV1 {
                        x: c.x,
                        y: c.y,
                        width: c.width,
                        height: c.height,
                    }
                }),
            };
            let manifest = roundtrip::handoff_manifest::ExportHandoffManifestV1 {
                version: 1,
                project: project.display().to_string(),
                exported_at_unix: time::OffsetDateTime::now_utc().unix_timestamp(),
                editor,
                output: out_meta,
            };
            if let Some(parent) = manifest_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(manifest_path, serde_json::to_vec_pretty(&manifest)?)
                .with_context(|| format!("write handoff manifest {}", manifest_path.display()))?;
        }

        if bundle != "basic" {
            std::fs::write(
                out_dir.join("metrics.json"),
                serde_json::to_vec_pretty(&metrics)?,
            )?;
            std::fs::write(
                out_dir.join("report.json"),
                serde_json::to_vec_pretty(&run_report)?,
            )?;
            if let Some(exp) = exposure.as_ref() {
                std::fs::write(
                    out_dir.join("gains.json"),
                    serde_json::to_vec_pretty(&exp.gains)?,
                )?;
            }
            if let Some(seam) = seam.as_ref() {
                write_seam_labels_tiff(&out_dir.join("seam_labels.tif"), seam)?;
                let preview = seam_preview_png_bytes(seam)?;
                if !preview.is_empty() {
                    std::fs::write(out_dir.join("seam_preview.png"), preview)?;
                }
            }

            // Debug artifacts (best-effort, cached).
            if bundle == "debug" || bundle == "pro" {
                let artifacts = pipeline.compute_final_artifacts(
                    project,
                    &proj,
                    aurastitch_core::ba_backend::BaBackend::InProcess,
                )?;

                std::fs::write(
                    out_dir.join("lens_groups.json"),
                    serde_json::to_vec_pretty(&artifacts.ba.lens_groups)?,
                )?;
                std::fs::write(
                    out_dir.join("image_lens_group_ids.json"),
                    serde_json::to_vec_pretty(&artifacts.ba.image_lens_group_ids)?,
                )?;

                #[derive(serde::Serialize)]
                struct LensParamsDelta {
                    id: String,
                    before: aurastitch_core::lens::LensParams,
                    after: aurastitch_core::lens::LensParams,
                    delta_fx: f64,
                    delta_fy: f64,
                    delta_cx: f64,
                    delta_cy: f64,
                    delta_k1: f64,
                    delta_k2: f64,
                    delta_k3: f64,
                    delta_p1: f64,
                    delta_p2: f64,
                }

                let mut before_by = std::collections::BTreeMap::new();
                for g in &artifacts.obs_schema.lens_groups {
                    before_by.insert(g.id.clone(), g.params);
                }
                let mut deltas = Vec::new();
                for g in &artifacts.ba.lens_groups {
                    let before = before_by.get(&g.id).copied().unwrap_or(g.params);
                    let after = g.params;
                    deltas.push(LensParamsDelta {
                        id: g.id.clone(),
                        before,
                        after,
                        delta_fx: after.fx - before.fx,
                        delta_fy: after.fy - before.fy,
                        delta_cx: after.cx - before.cx,
                        delta_cy: after.cy - before.cy,
                        delta_k1: after.k1 - before.k1,
                        delta_k2: after.k2 - before.k2,
                        delta_k3: after.k3 - before.k3,
                        delta_p1: after.p1 - before.p1,
                        delta_p2: after.p2 - before.p2,
                    });
                }
                std::fs::write(
                    out_dir.join("lens_params_before_after.json"),
                    serde_json::to_vec_pretty(&deltas)?,
                )?;

                // Always written: a header-only file means no correction was
                // applied, so a curve left by an earlier export into the same
                // folder cannot be mistaken for this render's.
                let mut csv = String::from("lens_group_id,r,v\n");
                for (gid, params) in artifacts
                    .vignetting
                    .iter()
                    .flat_map(|v| v.by_lens_group.iter())
                {
                    for i in 0..=100u32 {
                        let r = (i as f64) / 100.0;
                        let vv = params.v(r);
                        csv.push_str(&format!("{gid},{r:.4},{vv:.8}\n"));
                    }
                }
                std::fs::write(out_dir.join("vignetting.csv"), csv)?;

                if let Some(ca) = artifacts.chromatic_aberration.as_ref() {
                    std::fs::write(
                        out_dir.join("chromatic_aberration.json"),
                        serde_json::to_vec_pretty(ca)?,
                    )?;
                }

                if let Some(lw) = artifacts.localwarp.as_ref() {
                    std::fs::write(
                        out_dir.join("meshwarp.json"),
                        serde_json::to_vec_pretty(lw.meshes())?,
                    )?;
                    std::fs::write(
                        out_dir.join("meshwarp_retained.json"),
                        serde_json::to_vec_pretty(&artifacts.localwarp_retained)?,
                    )?;
                }

                if let Some(dg) = artifacts.deghost.as_ref() {
                    // Export a lightweight ghost probability preview at the deghost resolution.
                    let mut gray = vec![0u8; (dg.w as usize) * (dg.h as usize)];
                    for (i, px) in gray.iter_mut().enumerate() {
                        let v = dg.ghost.get(i).copied().unwrap_or(0.0);
                        *px = (v.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                    aurastitch_core::export::formats::png::write_gray8_png(
                        &out_dir.join("ghost_map.png"),
                        dg.w,
                        dg.h,
                        &gray,
                    )?;

                    if bundle == "debug" {
                        std::fs::write(
                            out_dir.join("deghost_bias.json"),
                            serde_json::to_vec_pretty(dg)?,
                        )?;
                    }
                }
            }
        }

        tracing::info!("wrote export to {}", out.display());
    }
    Ok(())
}

/// Process one dual-fisheye source into its front/back split, save both eyes
/// (and masks) under the project assets dir, and push the two outputs onto
/// `outputs` as (project path, alignment image, mask path). Copies the source
/// camera EXIF into a finished output (JPEG, PNG, classic TIFF). Other formats
/// are left as written.
fn embed_source_exif(proj: &aurastitch_project::AuraProjectV1, out: &Path) -> anyhow::Result<()> {
    if aurastitch_engine::embed_output_exif(proj, out)? {
        tracing::info!("embedded source EXIF in {}", out.display());
    }
    Ok(())
}

pub(crate) fn push_dual_fisheye_split(
    outputs: &mut Vec<(PathBuf, image::DynamicImage, Option<PathBuf>)>,
    path: &Path,
    index: usize,
    assets_dir: &Path,
    params: &aurastitch_core::alignment::dual_fisheye::DualFisheyeParams,
) -> anyhow::Result<()> {
    let import = aurastitch_core::alignment::dual_fisheye::DualFisheyeProcessor::process(
        &path.to_path_buf(),
        params,
    )?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");

    let front_path = assets_dir.join(format!("{}_front_{index}.png", stem));
    let back_path = assets_dir.join(format!("{}_back_{index}.png", stem));

    import.front_image.save(&front_path)?;
    import.back_image.save(&back_path)?;

    let front_mask_path = match &import.front_mask {
        Some(mask) => {
            let mask_path = assets_dir.join(format!("{}_front_{index}_mask.png", stem));
            mask.save(&mask_path)?;
            Some(mask_path)
        }
        None => None,
    };
    outputs.push((front_path, import.front_image, front_mask_path));

    let back_mask_path = match &import.back_mask {
        Some(mask) => {
            let mask_path = assets_dir.join(format!("{}_back_{index}_mask.png", stem));
            mask.save(&mask_path)?;
            Some(mask_path)
        }
        None => None,
    };
    outputs.push((back_path, import.back_image, back_mask_path));
    Ok(())
}

pub(crate) fn run_headless(
    args: HeadlessArgs,
    _gpu_on: bool,
    vram_cap_bytes_global: Option<u64>,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(&args.out_dir)
        .with_context(|| format!("create {}", args.out_dir.display()))?;

    let mut proj = aurastitch_project::AuraProjectV1::load_json(&args.project)
        .map_err(|e| ExitCodeError::new(10, format!("project load failed: {e:#}")))?;

    if let Some(tpath) = args.template.as_ref() {
        let t = aurastitch_project::TemplateV1::load_json(tpath)
            .map_err(|e| ExitCodeError::new(11, format!("template load failed: {e:#}")))?;
        t.settings.apply_to_project(&mut proj);
    }

    if let (Some(w), Some(h)) = (args.final_width, args.final_height) {
        if w > 0 && h > 0 {
            proj.editor.output_width = w;
            proj.editor.output_height = h;
        }
    }

    if let Some(fmt) = args.format.as_ref() {
        proj.output.format = fmt.trim().to_ascii_lowercase();
    }

    // `headless` uses the engine runner (RGB16 tiles). Reject formats the engine cannot produce.
    let Some(fmt_norm) = normalize_engine_output_format(&proj.output.format) else {
        return Err(ExitCodeError::new(
            2,
            format!(
                "headless output.format='{}' is unsupported (supported: png|png16|jpg|jxl|jxl16|jp2|tiff16); use `aurastitch export` for exr/tiff16f/tiff32f/dng",
                proj.output.format
            ),
        )
        .into());
    };
    proj.output.format = fmt_norm.to_string();

    // The engine runner reads inputs relative to the project file. Since we write a resolved
    // project into `out_dir`, make all asset paths absolute so the run is location-independent.
    let src_dir = args.project.parent().unwrap_or_else(|| Path::new("."));
    for img in &mut proj.images {
        if !img.image.path.is_absolute() {
            let abs = resolve_project_path(src_dir, &img.image.path);
            img.image.path = std::fs::canonicalize(&abs).unwrap_or(abs);
        }
    }
    for mr in proj.masks.values_mut() {
        if !mr.path.is_absolute() {
            let abs = resolve_project_path(src_dir, &mr.path);
            mr.path = std::fs::canonicalize(&abs).unwrap_or(abs);
        }
    }
    // Same location-independence for the remaining sidecar assets: the
    // absolutize loop above covered images and masks only, so seam
    // constraints / patch layers / the OCIO config still resolved against
    // the SOURCE dir after the project is written into out_dir.
    if let Some(sc) = proj.seam_constraints.as_mut() {
        if !sc.layer.path.is_absolute() {
            let abs = resolve_project_path(src_dir, &sc.layer.path);
            sc.layer.path = std::fs::canonicalize(&abs).unwrap_or(abs);
        }
    }
    if let Some(ocio) = proj
        .color_management
        .ocio_config
        .as_ref()
        .filter(|p| !std::path::Path::new(p).is_absolute())
        .cloned()
    {
        let abs = resolve_project_path(src_dir, Path::new(&ocio));
        proj.color_management.ocio_config = Some(
            std::fs::canonicalize(&abs)
                .unwrap_or(abs)
                .to_string_lossy()
                .into_owned(),
        );
    }
    for patch in &mut proj.patches {
        if let aurastitch_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            ..
        } = &mut patch.source
        {
            if !rgb_path.is_absolute() {
                let abs = resolve_project_path(src_dir, rgb_path);
                *rgb_path = std::fs::canonicalize(&abs).unwrap_or(abs);
            }
            if let Some(a) = alpha_path.as_mut() {
                if !a.is_absolute() {
                    let abs = resolve_project_path(src_dir, a);
                    *a = std::fs::canonicalize(&abs).unwrap_or(abs);
                }
            }
        }
    }

    let derived_project_path = args.out_dir.join("project.resolved.json");
    proj.save_json(&derived_project_path)?;

    let cache_dir = args
        .cache_dir
        .clone()
        .unwrap_or_else(|| args.out_dir.join(".aurastitch-cache"));
    std::fs::create_dir_all(&cache_dir)
        .with_context(|| format!("create {}", cache_dir.display()))?;

    let tiff_opts = parse_tiff_opts(
        &args.compression,
        &args.bigtiff,
        aurastitch_core::export::options::HdrSampleFormat::Float32,
        // The engine runner rejects dng output; keep the auto policy (no DNG
        // is ever written from this path).
        None,
    )?;
    let ba_backend = parse_ba_backend(&args.ba_backend)?;

    let cfg = aurastitch_engine::EngineRunConfig {
        project_path: derived_project_path.clone(),
        out_dir: args.out_dir.clone(),
        cache_dir: cache_dir.clone(),
        scratch_dir: None,
        shared_cache: args.cache_shared,
        resume: args.resume,
        checkpoint_every_tiles: args.checkpoint_every_tiles,
        tile_size: args.tile_size,
        ram_budget_bytes: args.ram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
        gpu: _gpu_on,
        gpu_device_id: std::env::var("AURASTITCH_GPU_DEVICE_ID").ok(),
        vram_cap_bytes: args
            .vram_cap_mb
            .map(|mb| mb.saturating_mul(1024 * 1024))
            .or(vram_cap_bytes_global),
        tiff_opts,
        ba_backend,
        stop_after_tiles: args.stop_after_tiles,
        hooks: aurastitch_engine::EngineHookSettings {
            enabled: args.hooks,
            // Use the source project directory for the default project hook config location.
            project_config_path: Some(
                aurastitch_project::hooks::default_project_hooks_config_path(&args.project),
            ),
            ..Default::default()
        },
    };

    let res = aurastitch_engine::run_project(cfg);
    match res {
        Ok(rep) => {
            let out = serde_json::json!({
                "out_dir": args.out_dir,
                "output_path": rep.output_path,
                "output_sha256": rep.output_sha256,
                "tiles_written": rep.tiles_written,
                "report": "report.json",
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        Err(e) => {
            if args.support_bundle_on_fail {
                let zip_path = args.out_dir.join("support_bundle.zip");
                let _ = write_minimal_support_bundle(
                    &zip_path,
                    &derived_project_path,
                    &args.out_dir,
                    Some(&cache_dir),
                    &format!("{e:#}"),
                );
            }
            if let Some(eng) = e.downcast_ref::<aurastitch_engine::EngineError>() {
                if matches!(eng, aurastitch_engine::EngineError::StoppedEarly { .. }) {
                    return Err(ExitCodeError::new(32, format!("{e:#}")).into());
                }
            }
            Err(ExitCodeError::new(30, format!("{e:#}")).into())
        }
    }
}

pub(crate) fn cmd_export(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        metrics_on,
        ..
    } = g;
    let Command::Export {
        project,
        out,
        format,
        jpeg_quality,
        jpeg_chroma,
        compression,
        bigtiff,
        hdr_sample_format,
        dng_f16_shift,
        exr_compression,
        bundle,
        handoff_manifest,
        cache_dir,
        stereo,
        stereo_layout,
        dither,
        blend_planes,
        hdr_blend_planes,
        hdr_merge_using,
        hdr_raw_motion_rejection,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    run_export(
        &project,
        out,
        format,
        jpeg_quality,
        jpeg_chroma,
        compression,
        bigtiff,
        hdr_sample_format,
        dng_f16_shift,
        exr_compression,
        bundle,
        handoff_manifest,
        cache_dir,
        stereo,
        stereo_layout,
        dither,
        blend_planes,
        hdr_blend_planes,
        hdr_merge_using,
        hdr_raw_motion_rejection,
        gpu_on,
        metrics_on,
        vram_cap_bytes_global,
    )?;
    Ok(())
}

pub(crate) fn cmd_export360(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        ..
    } = g;
    let Command::Export360 {
        project,
        out_dir,
        mode,
        cubemap_face_size,
        metadata,
        nadir_patch,
        nadir_radius_deg,
        cache_dir,
        qtvr,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    if mode != "equirect" && mode != "cubemap" && mode != "both" {
        return Err(ExitCodeError::new(2, "--mode must be equirect|cubemap|both").into());
    }
    let proj = load_project_for_cli(&project)?;
    let cache_dir = cache_dir.unwrap_or_else(|| {
        project
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch-cache")
    });
    std::fs::create_dir_all(&out_dir)?;
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(gpu_on);
    pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes_global);
    let mut mem = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_metrics, _cameras, _exposure, _seam, _stats, run_report) = pipeline
        .render_final_to_output(
            &project,
            &proj,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut mem,
        )?;
    let rgba = mem.into_image_rgba8().map_err(|e| anyhow::anyhow!("{e}"))?;
    let (w, h) = rgba.dimensions();
    let dyn_img = image::DynamicImage::ImageRgba8(rgba.clone());

    if mode == "equirect" || mode == "cubemap" || mode == "both" || qtvr {
        if proj.editor.projection != aurastitch_core::Projection::Spherical {
            return Err(ExitCodeError::new(
                2,
                format!(
                    "export360 requires spherical projection output; got {}",
                    proj.editor.projection.as_str()
                ),
            )
            .into());
        }
        aurastitch_core::export::vr360::validate_equirect_image_dimensions(w, h).map_err(|e| {
            ExitCodeError::new(2, format!("export360 requires 2:1 equirect output: {e}"))
        })?;
    }

    if mode == "equirect" || mode == "both" || qtvr {
        let bytes = rgba.clone().into_raw();
        write_rgba8_png(&out_dir.join("equirect.png"), w, h, &bytes)?;

        // Photo Sphere XMP embedding is primarily supported in JPEG.
        let mut rgb = vec![0u8; (w as usize) * (h as usize) * 3];
        for p in 0..(w as usize) * (h as usize) {
            rgb[p * 3] = bytes[p * 4];
            rgb[p * 3 + 1] = bytes[p * 4 + 1];
            rgb[p * 3 + 2] = bytes[p * 4 + 2];
        }
        let xmp = build_xmp_for_output(&proj, w, h, true).unwrap_or_else(|| {
            aurastitch_core::export::metadata::build_xmp_packet(
                &aurastitch_core::export::metadata::OutputMetadata::default(),
                w,
                h,
                true,
            )
        });
        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
            &out_dir.join("equirect.jpg"),
            w,
            h,
            &rgb,
            aurastitch_core::export::options::JpegOptions {
                quality: 95,
                ..Default::default()
            },
            &xmp,
        )?;
    }
    if qtvr {
        let jpg_path = out_dir.join("equirect.jpg");
        let jpg = std::fs::read(&jpg_path)
            .with_context(|| format!("read equirect jpeg for qtvr: {}", jpg_path.display()))?;
        let mov_path = out_dir.join("qtvr.mov");
        aurastitch_core::export::qtvr::write_legacy_qtvr_mov_jpeg(&mov_path, w, h, &jpg)?;
        tracing::info!("wrote legacy QTVR mov to {}", mov_path.display());
    }
    if mode == "cubemap" || mode == "both" {
        let face_size = cubemap_face_size.max(1);
        let faces =
            aurastitch_core::export::vr360::equirect_to_cubemap_faces_rgba8(&dyn_img, face_size)?;
        for (name, img) in faces {
            let p = out_dir.join(format!("cubemap_{name}.png"));
            img.save(&p)?;
        }
    }
    if metadata {
        let meta = serde_json::json!({
            "projection": "equirect",
            "width": w,
            "height": h,
            "cubemap_face_size": cubemap_face_size.max(1),
            "report": run_report,
        });
        std::fs::write(
            out_dir.join("metadata.json"),
            serde_json::to_vec_pretty(&meta)?,
        )?;
    }
    if nadir_patch == "suggest" {
        let mut mask = image::GrayImage::new(w, h);
        let cx = (w / 2) as i32;
        let cy = (h.saturating_sub(1)) as i32;
        let radius_px = ((nadir_radius_deg / 180.0) * (h as f64))
            .round()
            .clamp(1.0, h as f64) as i32;
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let dx = x - cx;
                let dy = y - cy;
                if dx * dx + dy * dy <= radius_px * radius_px {
                    mask.put_pixel(x as u32, y as u32, image::Luma([255u8]));
                }
            }
        }
        mask.save(out_dir.join("nadir_patch_mask.png"))?;
    }
    tracing::info!("wrote 360 outputs to {}", out_dir.display());
    Ok(())
}
