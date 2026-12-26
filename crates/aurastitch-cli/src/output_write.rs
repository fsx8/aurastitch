//! Writing render results: format encoders, atomic writes, color sidecars,
//! XMP/DNG metadata and the export option parsers.

use super::*;

#[derive(Debug, Clone)]
pub(crate) struct ResolvedExportColor {
    pub(crate) kind: aurastitch_core::color::OutputPixelKind,
    pub(crate) decision: aurastitch_core::color::OutputProfileDecision,
    pub(crate) primaries: aurastitch_core::color::OutputPrimaries,
    pub(crate) encoding: aurastitch_core::color::OutputEncoding,
    pub(crate) icc_profile: Vec<u8>,
}

pub(crate) fn resolve_export_color_for_format(
    project: &aurastitch_project::AuraProjectV1,
    format: &str,
) -> ResolvedExportColor {
    let fmt = format.trim().to_ascii_lowercase();
    let is_hdr = matches!(fmt.as_str(), "exr" | "tiff16f" | "tiff32f" | "dng");
    let kind = if is_hdr {
        aurastitch_core::color::OutputPixelKind::Hdr
    } else {
        aurastitch_core::color::OutputPixelKind::Ldr
    };
    let requested = match kind {
        aurastitch_core::color::OutputPixelKind::Hdr => project.output.requested_hdr_profile(),
        aurastitch_core::color::OutputPixelKind::Ldr => project.output.requested_ldr_profile(),
    };
    let decision = aurastitch_core::color::resolve_output_profile(&requested, &fmt, kind);
    if decision.requested != decision.resolved || !decision.warnings.is_empty() {
        tracing::info!(
            format = %fmt,
            kind = ?kind,
            requested = %decision.requested,
            resolved = %decision.resolved,
            reason = %decision.reason,
            warnings = ?decision.warnings,
            "output color profile policy"
        );
    }
    let policy = aurastitch_core::color::ColorPolicy::with_strings(
        "linear-srgb",
        decision.resolved.as_str(),
        project.output.input_assume.as_str(),
    );
    let icc_profile = aurastitch_core::color::build_output_icc_profile_bytes(
        policy.output_primaries,
        policy.output,
    );
    ResolvedExportColor {
        kind,
        decision,
        primaries: policy.output_primaries,
        encoding: policy.output,
        icc_profile,
    }
}

/// Encode large outputs to a temp sibling and rename into place, so a failed
/// or interrupted encode never leaves a truncated final file behind.
pub(crate) fn atomic_output_write<F>(final_path: &std::path::Path, encode: F) -> anyhow::Result<()>
where
    F: FnOnce(&std::path::Path) -> anyhow::Result<()>,
{
    let parent = final_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let file_name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "output".to_string());
    let tmp = parent.join(format!(".{file_name}.tmp-{}", std::process::id()));
    let result = encode(&tmp);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Ok(f) = std::fs::File::open(&tmp) {
        let _ = f.sync_all();
    }
    // Commit through the shared replace primitive (POSIX rename / Windows
    // MoveFileExW): a plain remove-then-rename here would open a window
    // where the destination is deleted with no atomic replacement — the
    // exact failure mode aurastitch-storage's write path documents as
    // banned. On POSIX this is a single rename; on Windows the previous
    // output survives any crash up to the atomic replace.
    aurastitch_project::project_fs::atomic_replace_file(&tmp, final_path)
        .with_context(|| format!("finalize {}", final_path.display()))?;
    if let Ok(d) = std::fs::File::open(parent) {
        let _ = d.sync_all();
    }
    Ok(())
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_and_write_output_f32(
    output_path: &std::path::Path,
    format: &str,
    w: u32,
    h: u32,
    rgb_f32: &[f32],
    tiff_opts: aurastitch_core::export::options::TiffOptions,
    exr_opts: aurastitch_core::export::options::ExrOptions,
    exr_primaries: aurastitch_core::color::OutputPrimaries,
    icc_profile: Option<&[u8]>,
    unique_camera_model: Option<&str>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    atomic_output_write(output_path, |tmp_out| {
        let output_path: &std::path::Path = tmp_out;
        match format {
            "exr" => {
                aurastitch_core::export::formats::exr::write_rgb32f_exr_with_primaries_and_xmp(
                    output_path,
                    w,
                    h,
                    rgb_f32,
                    exr_opts,
                    exr_primaries,
                    xmp_packet,
                )?;
                Ok(())
            }
            "dng" => {
                aurastitch_core::export::formats::tiff::write_dng_rgb32f_with_icc_and_model_xmp(
                    output_path,
                    w,
                    h,
                    rgb_f32,
                    tiff_opts,
                    icc_profile,
                    exr_primaries,
                    unique_camera_model,
                    xmp_packet,
                )?;
                Ok(())
            }
            "tiff16f" | "tiff32f" | "tiff" | "tif" => {
                aurastitch_core::export::formats::tiff::write_rgb32f_tiff_with_icc_and_xmp(
                    output_path,
                    w,
                    h,
                    rgb_f32,
                    tiff_opts,
                    icc_profile,
                    xmp_packet,
                )?;
                Ok(())
            }
            _ => {
                // For other formats, we must tonemap first?
                // Or just fail.
                anyhow::bail!("unsupported float output format: {format}");
            }
        }
    })
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_and_write_output(
    output_path: &std::path::Path,
    format: &str,
    w: u32,
    h: u32,
    rgba: &[u8],
    jpeg_opts: aurastitch_core::export::options::JpegOptions,
    tiff_opts: aurastitch_core::export::options::TiffOptions,
    exr_opts: aurastitch_core::export::options::ExrOptions,
    xmp_packet: Option<&str>,
    exr_primaries: aurastitch_core::color::OutputPrimaries,
    icc_profile: Option<(&str, &[u8])>,
    unique_camera_model: Option<&str>,
    jxl_color: aurastitch_core::export::formats::jxl::JxlColorSpec,
) -> anyhow::Result<()> {
    atomic_output_write(output_path, |tmp_out| {
        let output_path: &std::path::Path = tmp_out;
        match format {
            "exr" => {
                let mut rgb_f32 = vec![0.0f32; (w as usize) * (h as usize) * 3];
                for p in 0..(w as usize) * (h as usize) {
                    rgb_f32[p * 3] = (rgba[p * 4] as f32) / 255.0;
                    rgb_f32[p * 3 + 1] = (rgba[p * 4 + 1] as f32) / 255.0;
                    rgb_f32[p * 3 + 2] = (rgba[p * 4 + 2] as f32) / 255.0;
                }
                aurastitch_core::export::formats::exr::write_rgb32f_exr_with_primaries_and_xmp(
                    output_path,
                    w,
                    h,
                    &rgb_f32,
                    exr_opts,
                    exr_primaries,
                    xmp_packet,
                )?;
                Ok(())
            }
            "dng" => {
                let mut rgb_f32 = vec![0.0f32; (w as usize) * (h as usize) * 3];
                for p in 0..(w as usize) * (h as usize) {
                    rgb_f32[p * 3] = (rgba[p * 4] as f32) / 255.0;
                    rgb_f32[p * 3 + 1] = (rgba[p * 4 + 1] as f32) / 255.0;
                    rgb_f32[p * 3 + 2] = (rgba[p * 4 + 2] as f32) / 255.0;
                }
                aurastitch_core::export::formats::tiff::write_dng_rgb32f_with_icc_and_model_xmp(
                    output_path,
                    w,
                    h,
                    &rgb_f32,
                    tiff_opts,
                    icc_profile.map(|(_, b)| b),
                    exr_primaries,
                    unique_camera_model,
                    xmp_packet,
                )?;
                Ok(())
            }
            "tiff16f" | "tiff32f" => {
                let mut rgb_f32 = vec![0.0f32; (w as usize) * (h as usize) * 3];
                for p in 0..(w as usize) * (h as usize) {
                    rgb_f32[p * 3] = (rgba[p * 4] as f32) / 255.0;
                    rgb_f32[p * 3 + 1] = (rgba[p * 4 + 1] as f32) / 255.0;
                    rgb_f32[p * 3 + 2] = (rgba[p * 4 + 2] as f32) / 255.0;
                }
                aurastitch_core::export::formats::tiff::write_rgb32f_tiff_with_icc_and_xmp(
                    output_path,
                    w,
                    h,
                    &rgb_f32,
                    tiff_opts,
                    icc_profile.map(|(_, b)| b),
                    xmp_packet,
                )?;
                Ok(())
            }
            "png" => {
                aurastitch_core::export::formats::png::write_rgba8_png_with_icc_and_xmp(
                    output_path,
                    w,
                    h,
                    rgba,
                    icc_profile,
                    xmp_packet,
                )?;
                Ok(())
            }
            "png16" => {
                // 16-bit PNG (tiff16 naming precedent): the 8-bit render is
                // promoted with the same v*257 full-range scaling as tiff16.
                let mut rgba16 = vec![0u16; (w as usize) * (h as usize) * 4];
                for p in 0..(w as usize) * (h as usize) {
                    rgba16[p * 4] = (rgba[p * 4] as u16) * 257;
                    rgba16[p * 4 + 1] = (rgba[p * 4 + 1] as u16) * 257;
                    rgba16[p * 4 + 2] = (rgba[p * 4 + 2] as u16) * 257;
                    rgba16[p * 4 + 3] = (rgba[p * 4 + 3] as u16) * 257;
                }
                aurastitch_core::export::formats::png::write_rgba16_png_with_icc_and_xmp(
                    output_path,
                    w,
                    h,
                    &rgba16,
                    icc_profile,
                    xmp_packet,
                )?;
                Ok(())
            }
            "jpg" | "jpeg" => {
                let mut rgb = vec![0u8; (w as usize) * (h as usize) * 3];
                for p in 0..(w as usize) * (h as usize) {
                    rgb[p * 3] = rgba[p * 4];
                    rgb[p * 3 + 1] = rgba[p * 4 + 1];
                    rgb[p * 3 + 2] = rgba[p * 4 + 2];
                }
                match (xmp_packet, icc_profile) {
                    (Some(xmp), Some((_name, icc))) => {
                        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp_and_icc(
                            output_path,
                            w,
                            h,
                            &rgb,
                            jpeg_opts,
                            xmp,
                            icc,
                        )?;
                    }
                    (Some(xmp), None) => {
                        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                            output_path,
                            w,
                            h,
                            &rgb,
                            jpeg_opts,
                            xmp,
                        )?;
                    }
                    (None, Some((_name, icc))) => {
                        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_icc(
                            output_path,
                            w,
                            h,
                            &rgb,
                            jpeg_opts,
                            icc,
                        )?;
                    }
                    (None, None) => {
                        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg(
                            output_path,
                            w,
                            h,
                            &rgb,
                            jpeg_opts,
                        )?;
                    }
                }
                Ok(())
            }
            "tiff16" | "tif16" => {
                let mut rgb16 = vec![0u16; (w as usize) * (h as usize) * 3];
                for p in 0..(w as usize) * (h as usize) {
                    rgb16[p * 3] = (rgba[p * 4] as u16) * 257;
                    rgb16[p * 3 + 1] = (rgba[p * 4 + 1] as u16) * 257;
                    rgb16[p * 3 + 2] = (rgba[p * 4 + 2] as u16) * 257;
                }
                aurastitch_core::export::formats::tiff::write_rgb16_tiff_with_icc_and_xmp(
                    output_path,
                    w,
                    h,
                    &rgb16,
                    tiff_opts,
                    icc_profile.map(|(_, b)| b),
                    xmp_packet,
                )?;
                Ok(())
            }
            "jxl" => {
                let mut rgb = vec![0u8; (w as usize) * (h as usize) * 3];
                for p in 0..(w as usize) * (h as usize) {
                    rgb[p * 3] = rgba[p * 4];
                    rgb[p * 3 + 1] = rgba[p * 4 + 1];
                    rgb[p * 3 + 2] = rgba[p * 4 + 2];
                }
                aurastitch_core::export::formats::jxl::write_rgb8_jxl_with_color_and_xmp(
                    output_path,
                    w,
                    h,
                    &rgb,
                    jxl_color,
                    xmp_packet,
                )?;
                Ok(())
            }
            "jxl16" => {
                // 16-bit JXL (png16 naming precedent): the 8-bit render is
                // promoted with the same v*257 full-range scaling as tiff16.
                let mut rgb16 = vec![0u16; (w as usize) * (h as usize) * 3];
                for p in 0..(w as usize) * (h as usize) {
                    rgb16[p * 3] = (rgba[p * 4] as u16) * 257;
                    rgb16[p * 3 + 1] = (rgba[p * 4 + 1] as u16) * 257;
                    rgb16[p * 3 + 2] = (rgba[p * 4 + 2] as u16) * 257;
                }
                aurastitch_core::export::formats::jxl::write_rgb16_jxl_with_color_and_xmp(
                    output_path,
                    w,
                    h,
                    &rgb16,
                    jxl_color,
                    xmp_packet,
                )?;
                Ok(())
            }
            "jp2" => {
                let mut rgb = vec![0u8; (w as usize) * (h as usize) * 3];
                for p in 0..(w as usize) * (h as usize) {
                    rgb[p * 3] = rgba[p * 4];
                    rgb[p * 3 + 1] = rgba[p * 4 + 1];
                    rgb[p * 3 + 2] = rgba[p * 4 + 2];
                }
                // XMP rides the same unified rule as the other formats
                // (metadata-presence OR photosphere, `build_xmp_for_output`):
                // spliced as a `uuid` box between jp2h and jp2c (the OpenJPEG
                // encoder itself has no metadata-box API).
                aurastitch_core::export::formats::jp2::write_rgb8_jp2_with_xmp(
                    output_path,
                    w,
                    h,
                    &rgb,
                    xmp_packet,
                )?;
                Ok(())
            }
            "psd" | "psb" | "psd16" | "psb16" => {
                // Photoshop document: one transparent layer plus the merged
                // composite. PSD and PSB (large document) are separate
                // choices: a PSD that would pass 30000 px per
                // side or 2 GB fails with a "use PSB" error instead of
                // writing large-document bytes under a .psd name. 16-bit uses
                // the png16/tiff16 v*257 full-range promotion.
                use aurastitch_core::export::formats::psd;
                let sixteen = format.ends_with("16");
                let version = if format.starts_with("psb") {
                    psd::PsdVersion::Psb
                } else {
                    psd::PsdVersion::Psd
                };
                let icc = icc_profile.map(|(_, b)| b);
                if sixteen {
                    let rgba16: Vec<u16> = rgba.iter().map(|&v| u16::from(v) * 257).collect();
                    psd::write_rgba16_psd_with_icc_and_xmp(
                        output_path,
                        w,
                        h,
                        &rgba16,
                        icc,
                        xmp_packet,
                        version,
                    )?;
                } else {
                    psd::write_rgba8_psd_with_icc_and_xmp(
                        output_path,
                        w,
                        h,
                        rgba,
                        icc,
                        xmp_packet,
                        version,
                    )?;
                }
                Ok(())
            }
            other => anyhow::bail!(
            "unsupported --output-format {other} (expected png|png16|jpg|tiff16|tiff16f|tiff32f|exr|dng|jxl|jxl16|jp2|psd|psd16|psb|psb16)"
        ),
        }
    })
}

pub(crate) fn write_color_sidecar_json(
    output_path: &std::path::Path,
    project: &aurastitch_project::AuraProjectV1,
    format_used: &str,
) -> anyhow::Result<()> {
    let mut color_path = output_path.to_path_buf();
    color_path.set_extension("color.json");

    let export_color = resolve_export_color_for_format(project, format_used);
    let fmt = format_used.trim().to_ascii_lowercase();
    let embeds_icc = matches!(
        fmt.as_str(),
        "png"
            | "png16"
            | "jpg"
            | "jpeg"
            | "tiff16"
            | "tiff16f"
            | "tiff32f"
            | "dng"
            | "psd"
            | "psd16"
            | "psb"
            | "psb16"
    );
    let embeds_exr_chromaticities = fmt == "exr";
    let wrote_icc_sidecar = fmt == "exr";

    let doc = serde_json::json!({
        "schema_version": 2,
        "working_space": "linear-srgb",
        "output": {
            "format": format_used,
            "colorspace_legacy": project.output.colorspace,
            "ldr_profile": project.output.ldr_profile,
            "hdr_profile": project.output.hdr_profile,
            "requested_profile": match export_color.kind {
                aurastitch_core::color::OutputPixelKind::Hdr => project.output.requested_hdr_profile(),
                aurastitch_core::color::OutputPixelKind::Ldr => project.output.requested_ldr_profile(),
            },
            "resolved_profile": export_color.decision.resolved,
            "resolved_kind": match export_color.kind {
                aurastitch_core::color::OutputPixelKind::Hdr => "hdr",
                aurastitch_core::color::OutputPixelKind::Ldr => "ldr",
            },
            "resolved_primaries": format!("{:?}", export_color.primaries),
            "resolved_transfer": match export_color.encoding {
                aurastitch_core::color::OutputEncoding::Linear => "linear",
                aurastitch_core::color::OutputEncoding::SRGB => "srgb",
            },
            "policy_reason": export_color.decision.reason,
            "policy_warnings": export_color.decision.warnings,
            "embedding": {
                "embeds_icc": embeds_icc,
                "embeds_exr_chromaticities": embeds_exr_chromaticities,
                "wrote_icc_sidecar": wrote_icc_sidecar,
                "icc_sidecar_extension": if wrote_icc_sidecar { Some("icc") } else { None },
            },
            "input_assume": project.output.input_assume,
        },
        "color_management": {
            "enabled": project.color_management.enabled,
            "ocio_config": project.color_management.ocio_config,
            "display": project.color_management.display,
            "view": project.color_management.view,
        }
    });
    if let Some(parent) = color_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(color_path, serde_json::to_vec_pretty(&doc)?)?;
    Ok(())
}

pub(crate) fn stereo_output_paths(out: &Path) -> anyhow::Result<(PathBuf, PathBuf)> {
    let parent = out.parent().unwrap_or_else(|| Path::new("."));
    let stem = out
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("invalid --out path: {}", out.display()))?;
    let ext = out.extension().and_then(|s| s.to_str()).unwrap_or("");
    let left_name = if ext.is_empty() {
        format!("{stem}_L")
    } else {
        format!("{stem}_L.{ext}")
    };
    let right_name = if ext.is_empty() {
        format!("{stem}_R")
    } else {
        format!("{stem}_R.{ext}")
    };
    Ok((parent.join(left_name), parent.join(right_name)))
}

pub(crate) fn core_output_metadata_from_project(
    proj: &aurastitch_project::AuraProjectV1,
) -> aurastitch_core::export::metadata::OutputMetadata {
    let mut out = aurastitch_core::export::metadata::OutputMetadata::default();
    if let Some(gps) = proj.metadata.gps.as_ref() {
        out.gps = Some(aurastitch_core::export::metadata::GpsMetadata {
            lat_deg: gps.lat_deg,
            lon_deg: gps.lon_deg,
            alt_m: gps.alt_m,
        });
    }
    out.heading_deg = proj.metadata.heading_deg;
    out.pitch_deg = proj.metadata.pitch_deg;
    out.roll_deg = proj.metadata.roll_deg;
    out
}

pub(crate) fn build_xmp_for_output(
    proj: &aurastitch_project::AuraProjectV1,
    w: u32,
    h: u32,
    force_photosphere: bool,
) -> Option<String> {
    let meta = core_output_metadata_from_project(proj);
    let photosphere = force_photosphere
        || (proj.editor.projection == aurastitch_core::Projection::Spherical
            && w > 0
            && h > 0
            && w == h.saturating_mul(2));
    if meta == aurastitch_core::export::metadata::OutputMetadata::default() && !photosphere {
        return None;
    }
    Some(aurastitch_core::export::metadata::build_xmp_packet(
        &meta,
        w,
        h,
        photosphere,
    ))
}

/// Deterministic DNG UniqueCameraModel string from the project's source EXIF
/// (so color apps key camera profiles to the camera instead of inventing
/// per-file ones). Only RAW sources qualify; `None` lets the writer fall back
/// to its fixed default.
pub(crate) fn project_dng_camera_model(proj: &aurastitch_project::AuraProjectV1) -> Option<String> {
    proj.images.iter().find_map(|img| {
        if !aurastitch_core::raw::RawProcessor::is_raw(&img.image.path) {
            return None;
        }
        let exif = img.exif.as_ref()?;
        let model = exif.model_name.as_deref()?.trim();
        if model.is_empty() {
            return None;
        }
        match exif
            .make_name
            .as_deref()
            .map(str::trim)
            .filter(|make| !make.is_empty())
        {
            Some(make) => Some(format!("{make} {model}")),
            None => Some(model.to_string()),
        }
    })
}

pub(crate) fn write_seam_labels_tiff(
    out: &Path,
    seam: &aurastitch_core::seam::SeamMap,
) -> anyhow::Result<()> {
    let aurastitch_core::seam::SeamMap::LabelMap {
        width,
        height,
        labels,
    } = seam;
    if *width == 0 || *height == 0 {
        anyhow::bail!("seam map is empty");
    }
    let expected = (*width as usize) * (*height as usize);
    if labels.len() != expected {
        anyhow::bail!("seam label length mismatch");
    }

    aurastitch_core::export::formats::tiff::write_gray16_tiff(
        out,
        *width,
        *height,
        labels,
        aurastitch_core::export::options::TiffOptions::default(),
    )?;
    Ok(())
}

pub(crate) fn write_rgba8_png(out: &Path, w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<()> {
    use image::ImageEncoder as _;
    let f = std::fs::File::create(out)?;
    let mut wtr = std::io::BufWriter::new(f);
    let enc = image::codecs::png::PngEncoder::new(&mut wtr);
    enc.write_image(rgba, w, h, image::ExtendedColorType::Rgba8)?;
    Ok(())
}

pub(crate) fn seam_preview_png_bytes(
    seam: &aurastitch_core::seam::SeamMap,
) -> anyhow::Result<Vec<u8>> {
    let (w, h) = seam.dimensions();
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }
    let max_dim = 1024u32;
    let scale = (w.max(h) as f64 / (max_dim as f64)).ceil().max(1.0) as u32;
    let pw = (w / scale).max(1);
    let ph = (h / scale).max(1);
    let mut img = image::RgbImage::new(pw, ph);

    for y in 0..ph {
        for x in 0..pw {
            let sx = (x * scale).min(w - 1);
            let sy = (y * scale).min(h - 1);
            let lab = seam.label_at(sx, sy);
            let (r, g, b) = if lab == u16::MAX {
                (0u8, 0u8, 0u8)
            } else {
                let mut v = (lab as u32).wrapping_mul(2654435761);
                v ^= v >> 16;
                (
                    (v & 0xFF) as u8,
                    ((v >> 8) & 0xFF) as u8,
                    ((v >> 16) & 0xFF) as u8,
                )
            };
            img.put_pixel(x, y, image::Rgb([r, g, b]));
        }
    }

    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)?;
    Ok(out)
}

pub(crate) fn parse_hdr_sample_format(
    s: &str,
) -> anyhow::Result<aurastitch_core::export::options::HdrSampleFormat> {
    match s.trim().to_ascii_lowercase().as_str() {
        "float16" | "half" | "f16" | "16f" => {
            Ok(aurastitch_core::export::options::HdrSampleFormat::Float16)
        }
        "float32" | "full" | "f32" | "32f" => {
            Ok(aurastitch_core::export::options::HdrSampleFormat::Float32)
        }
        other => {
            anyhow::bail!("unsupported --hdr-sample-format '{other}' (supported: float32|float16)")
        }
    }
}

/// Parse the `--hdr-merge-using` selector ("Merge the blend
/// planes using:"). Kebab and snake spellings are both accepted; the stored
/// schema value is the snake_case serde form.
pub(crate) fn parse_hdr_merge_using(
    s: &str,
) -> anyhow::Result<aurastitch_core::hdr::HdrMergeUsing> {
    match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "true_hdr" => Ok(aurastitch_core::hdr::HdrMergeUsing::TrueHdr),
        "exposure_fusion" => Ok(aurastitch_core::hdr::HdrMergeUsing::ExposureFusion),
        other => anyhow::bail!(
            "unsupported --hdr-merge-using '{other}' (expected true-hdr|exposure-fusion)"
        ),
    }
}

/// Parse the `--dng-f16-shift` value (ADR-0020 CLI surface).
///
/// `auto` (also the behavior when the flag is omitted) keeps the
/// data-dependent policy (`None`): the writer picks the smallest shift k with
/// sample/2^k <= 1.0 and records +k EV in BaselineExposure. `off` disables
/// the workaround entirely (`Some(0)`, byte-identical to the pre-ADR-0020
/// writer). `N` pins a fixed shift 1..=16.
pub(crate) fn parse_dng_f16_shift(s: &str) -> anyhow::Result<Option<u8>> {
    let trimmed = s.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "auto" => Ok(None),
        "off" => Ok(Some(0)),
        _ => match trimmed.parse::<u8>() {
            Ok(n) if (1..=16).contains(&n) => Ok(Some(n)),
            Ok(n) => anyhow::bail!(
                "unsupported --dng-f16-shift '{n}' (fixed shift must be in 1..=16; \
                 supported: auto|off|1..=16)"
            ),
            Err(_) => anyhow::bail!(
                "unsupported --dng-f16-shift '{trimmed}' (supported: auto|off|<1-16>)"
            ),
        },
    }
}

pub(crate) fn parse_tiff_opts(
    compression: &str,
    bigtiff: &str,
    hdr_sample_format: aurastitch_core::export::options::HdrSampleFormat,
    dng_f16_shift: Option<u8>,
) -> anyhow::Result<aurastitch_core::export::options::TiffOptions> {
    let compression = match compression.trim().to_ascii_lowercase().as_str() {
        "zip" | "deflate" => aurastitch_core::export::options::TiffCompression::Deflate,
        "lzw" => aurastitch_core::export::options::TiffCompression::Lzw,
        "jxl" => aurastitch_core::export::options::TiffCompression::JpegXl,
        "none" | "off" => aurastitch_core::export::options::TiffCompression::None,
        other => anyhow::bail!(
            "unsupported --compression '{other}' (supported: zip|deflate|lzw|none|jxl)"
        ),
    };
    Ok(aurastitch_core::export::options::TiffOptions {
        bigtiff: aurastitch_engine::parse::bigtiff(bigtiff)?,
        compression,
        hdr_sample_format,
        dng_f16_baseline_exposure_shift: dng_f16_shift,
    })
}

pub(crate) fn parse_exr_opts(
    compression: &str,
) -> anyhow::Result<aurastitch_core::export::options::ExrOptions> {
    let compression = match compression.trim().to_ascii_lowercase().as_str() {
        "none" | "off" => aurastitch_core::export::options::ExrCompression::None,
        "rle" => aurastitch_core::export::options::ExrCompression::Rle,
        "zip" | "zips" | "zip16" => aurastitch_core::export::options::ExrCompression::Zip,
        "piz" => aurastitch_core::export::options::ExrCompression::Piz,
        "dwaa" => aurastitch_core::export::options::ExrCompression::Dwaa,
        "htj2k" | "htj2k256" => aurastitch_core::export::options::ExrCompression::Htj2k256,
        other => anyhow::bail!(
            "unsupported --exr-compression '{other}' (supported: zip|piz|dwaa|htj2k256|rle|none)"
        ),
    };
    Ok(aurastitch_core::export::options::ExrOptions { compression })
}

pub(crate) fn write_dyn_image_by_extension(
    out: &Path,
    img: &image::DynamicImage,
    jpeg_quality: u8,
) -> anyhow::Result<()> {
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            aurastitch_core::export::formats::png::write_rgba8_png(out, w, h, &rgba.into_raw())
        }
        "jpg" | "jpeg" => {
            let rgb = img.to_rgb8();
            let (w, h) = rgb.dimensions();
            aurastitch_core::export::formats::jpeg::write_rgb8_jpeg(
                out,
                w,
                h,
                &rgb.into_raw(),
                aurastitch_core::export::options::JpegOptions {
                    quality: jpeg_quality,
                    ..Default::default()
                },
            )
        }
        other => anyhow::bail!("unsupported output extension '.{other}' (use .png or .jpg)"),
    }
}

pub(crate) fn fmt_f_for_filename(mut v: f64) -> String {
    if !v.is_finite() {
        v = 0.0;
    }
    if v.abs() < 5e-7 {
        v = 0.0;
    }
    // Stable, short, filesystem-friendly.
    let s = format!("{v:.2}");
    s.replace('-', "m").replace('.', "p")
}
