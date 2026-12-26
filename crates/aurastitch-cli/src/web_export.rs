//! Web viewer and virtual tour export.

use super::*;

pub(crate) const WEB_VIEWER_INDEX_HTML: &str = include_str!("../assets/web_viewer/index.html");

pub(crate) const WEB_VIEWER_STYLE_CSS: &str = include_str!("../assets/web_viewer/style.css");

pub(crate) const WEB_VIEWER_JS: &str = include_str!("../assets/web_viewer/viewer.js");

pub(crate) const WEB_VIEWER_THEME_CSS: &str = include_str!("../assets/web_viewer/theme.css");

pub(crate) const WEB_VIEWER_EMBED_HTML: &str = include_str!("../assets/web_viewer/embed.html");

pub(crate) const WEB_VIEWER_README_MD: &str = include_str!("../assets/web_viewer/README.md");

pub(crate) fn write_web_viewer_assets(out_dir: &Path) -> anyhow::Result<()> {
    std::fs::write(out_dir.join("index.html"), WEB_VIEWER_INDEX_HTML.as_bytes())?;
    std::fs::write(out_dir.join("style.css"), WEB_VIEWER_STYLE_CSS.as_bytes())?;
    std::fs::write(out_dir.join("viewer.js"), WEB_VIEWER_JS.as_bytes())?;
    std::fs::write(out_dir.join("theme.css"), WEB_VIEWER_THEME_CSS.as_bytes())?;
    std::fs::write(out_dir.join("embed.html"), WEB_VIEWER_EMBED_HTML.as_bytes())?;
    std::fs::write(out_dir.join("README.md"), WEB_VIEWER_README_MD.as_bytes())?;
    Ok(())
}

pub(crate) fn rgba8_to_rgb8(rgba: &[u8]) -> Vec<u8> {
    let px = rgba.len() / 4;
    let mut rgb = vec![0u8; px * 3];
    for i in 0..px {
        rgb[i * 3] = rgba[i * 4];
        rgb[i * 3 + 1] = rgba[i * 4 + 1];
        rgb[i * 3 + 2] = rgba[i * 4 + 2];
    }
    rgb
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebInitialViewV1 {
    pub(crate) yaw_deg: f64,
    pub(crate) pitch_deg: f64,
    pub(crate) fov_deg: f64,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebThemeV1 {
    #[serde(default = "default_theme_version")]
    pub(crate) version: u32,
    #[serde(default)]
    pub(crate) vars: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) css_path: Option<String>,
}

pub(crate) fn default_theme_version() -> u32 {
    1
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebApiV1 {
    #[serde(default = "default_api_version")]
    pub(crate) version: u32,
}

pub(crate) fn default_api_version() -> u32 {
    1
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebSceneInfoV1 {
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) initial_view: Option<WebInitialViewV1>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebGps {
    pub(crate) lat_deg: f64,
    pub(crate) lon_deg: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) alt_m: Option<f64>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) gps: Option<WebGps>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) heading_deg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pitch_deg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) roll_deg: Option<f64>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebAssets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) equirect: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cubemap: Option<std::collections::BTreeMap<String, String>>,
}

pub(crate) fn default_web_stereo_layout() -> String {
    "separate".to_string()
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebStereoV1 {
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default = "default_web_stereo_layout")]
    pub(crate) layout: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) left: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) right: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) combined: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub(crate) struct WebSceneConfigV2 {
    pub(crate) version: u32,
    pub(crate) mode: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cubemap_face_size: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) deep_zoom_manifest: Option<String>,
    pub(crate) assets: WebAssets,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stereo: Option<WebStereoV1>,
    #[serde(default)]
    pub(crate) metadata: WebMeta,
    pub(crate) scene: WebSceneInfoV1,
    #[serde(default)]
    pub(crate) api: WebApiV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) theme: Option<WebThemeV1>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebHotspotV1 {
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) yaw_deg: f64,
    pub(crate) pitch_deg: f64,
    pub(crate) target_scene: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) target_view: Option<WebInitialViewV1>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebTourSceneV1 {
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) config: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) initial_view: Option<WebInitialViewV1>,
    #[serde(default)]
    pub(crate) hotspots: Vec<WebHotspotV1>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct WebTourConfigV1 {
    pub(crate) version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) initial_scene: String,
    #[serde(default)]
    pub(crate) api: WebApiV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) theme: Option<WebThemeV1>,
    pub(crate) scenes: Vec<WebTourSceneV1>,
}

#[derive(serde::Deserialize, Debug, Clone)]
pub(crate) struct TourSpecV1 {
    pub(crate) version: u32,
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(default)]
    pub(crate) initial_scene: Option<String>,
    #[serde(default)]
    pub(crate) theme: Option<WebThemeV1>,
    pub(crate) scenes: Vec<TourSceneSpecV1>,
}

#[derive(serde::Deserialize, Debug, Clone)]
pub(crate) struct TourSceneSpecV1 {
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[serde(default)]
    pub(crate) title: Option<String>,
    /// Project path as provided in the spec (relative paths are resolved relative to the spec).
    pub(crate) project: String,
    #[serde(default)]
    pub(crate) mode: Option<String>,
    #[serde(default)]
    pub(crate) equirect_width: Option<u32>,
    #[serde(default)]
    pub(crate) cubemap_face_size: Option<u32>,
    #[serde(default)]
    pub(crate) jpeg_quality: Option<u8>,
    #[serde(default)]
    pub(crate) initial_view: Option<WebInitialViewV1>,
    #[serde(default)]
    pub(crate) hotspots: Vec<TourHotspotSpecV1>,
}

#[derive(serde::Deserialize, Debug, Clone)]
pub(crate) struct TourHotspotSpecV1 {
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[serde(default)]
    pub(crate) title: Option<String>,
    pub(crate) yaw_deg: f64,
    pub(crate) pitch_deg: f64,
    pub(crate) target_scene: String,
    #[serde(default)]
    pub(crate) target_view: Option<WebInitialViewV1>,
}

pub(crate) fn deterministic_id(prefix: &str, stable_key: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(prefix.as_bytes());
    h.update(b"\0");
    h.update(stable_key);
    let hex = hex::encode(h.finalize());
    format!("{prefix}_{}", &hex[..12])
}

pub(crate) fn sanitize_web_id(kind: &str, s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        tracing::warn!("{kind} id sanitized to empty; falling back to deterministic id");
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(crate) fn ensure_theme_defaults(mut theme: Option<WebThemeV1>) -> Option<WebThemeV1> {
    let mut t = theme.take().unwrap_or_else(|| WebThemeV1 {
        version: 1,
        vars: std::collections::BTreeMap::new(),
        css_path: Some("theme.css".to_string()),
    });
    if t.version == 0 {
        t.version = 1;
    }
    if t.css_path.is_none() {
        t.css_path = Some("theme.css".to_string());
    }
    Some(t)
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub(crate) fn export_web_scene_to_dir(
    project_path: &Path,
    out_dir: &Path,
    cache_dir_override: Option<PathBuf>,
    mode_req: &str,
    equirect_width: Option<u32>,
    cubemap_face_size: u32,
    jpeg_quality: u8,
    gpu_on: bool,
    metrics_on: bool,
    vram_cap_bytes: Option<u64>,
    scene_id: String,
    scene_title: Option<String>,
    scene_initial_view: Option<WebInitialViewV1>,
    theme: Option<WebThemeV1>,
) -> anyhow::Result<WebSceneConfigV2> {
    std::fs::create_dir_all(out_dir).with_context(|| format!("create {}", out_dir.display()))?;

    let assets_dir = out_dir.join("assets");
    std::fs::create_dir_all(&assets_dir)
        .with_context(|| format!("create {}", assets_dir.display()))?;

    let mut proj = aurastitch_project::AuraProjectV1::load_json(project_path)
        .map_err(|e| ExitCodeError::new(10, format!("project load failed: {e:#}")))?;
    proj.validate_basic()
        .map_err(|e| ExitCodeError::new(10, format!("project invalid: {e:#}")))?;

    let stereo_enabled = proj.stereo.as_ref().is_some_and(|s| s.enabled);

    let mode_req = mode_req.trim().to_ascii_lowercase();
    let mut mode = mode_req.clone();
    if mode != "equirect" && mode != "cubemap" && mode != "auto" {
        return Err(ExitCodeError::new(2, "--mode must be auto|equirect|cubemap").into());
    }

    // Choose output size for web viewer.
    if stereo_enabled {
        // Stereo web preview currently supports equirect only.
        if mode == "cubemap" {
            tracing::warn!(
                "export-web stereo: forcing equirect mode (cubemap stereo not supported)"
            );
            mode = "equirect".to_string();
        }
        if mode == "auto" {
            mode = "equirect".to_string();
        }
        let w = equirect_width.unwrap_or(4096).max(2);
        let h = (w / 2).max(1);
        proj.editor.output_width = w;
        proj.editor.output_height = h;
        proj.editor.projection = aurastitch_core::Projection::Spherical;
    } else if mode == "cubemap" {
        let fs = cubemap_face_size.max(1);
        proj.editor.output_width = fs * 4;
        proj.editor.output_height = fs * 2;
        proj.editor.projection = aurastitch_core::Projection::Spherical;
    } else {
        let w = equirect_width.unwrap_or_else(|| proj.editor.output_width.max(4096));
        let w = w.max(2);
        let h = (w / 2).max(1);
        proj.editor.output_width = w;
        proj.editor.output_height = h;
        proj.editor.projection = aurastitch_core::Projection::Spherical;
        if mode == "auto" {
            // Prefer equirect until it becomes too large for common GPU texture limits.
            if w > 8192 {
                mode = "cubemap".to_string();
                let fs = cubemap_face_size.max(1);
                proj.editor.output_width = fs * 4;
                proj.editor.output_height = fs * 2;
            } else {
                mode = "equirect".to_string();
            }
        }
    }

    let cache_dir = cache_dir_override.unwrap_or_else(|| {
        project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch-cache")
    });
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(gpu_on);
    pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes);
    pipeline.set_metrics_enabled(metrics_on);

    let (w, h) = proj.editor.output_size();
    if w == 0 || h == 0 {
        anyhow::bail!("export-web output size must be non-zero");
    }
    let approx_bytes = (w as u64).saturating_mul(h as u64).saturating_mul(4);
    let huge_equirect =
        !stereo_enabled && mode == "equirect" && approx_bytes > 512u64 * 1024 * 1024;

    // For large equirect outputs, avoid holding the full RGBA buffer in memory.
    // We render to a resumable raw RGBA8 file and export deep-zoom from that.
    let mut rgba: Option<image::RgbaImage> = None;
    let mut rgba_raw_path: Option<PathBuf> = None;
    let mut rgba_stereo: Option<(image::RgbaImage, image::RgbaImage)> = None;

    if stereo_enabled {
        let mut mem_l = aurastitch_core::render::InMemoryTiledOutput::default();
        let mut mem_r = aurastitch_core::render::InMemoryTiledOutput::default();
        let (_left_res, _right_res) = pipeline.render_final_stereo_to_outputs(
            project_path,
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
        // Keep a mono fallback image for deep-zoom + legacy consumers.
        rgba = Some(rgba_l.clone());
        rgba_stereo = Some((rgba_l, rgba_r));
    } else if huge_equirect {
        let raw_path = assets_dir.join("panorama_full.rgba8.raw");
        let ckpt_path = aurastitch_pipeline::render_checkpoint::checkpoint_path_for_raw(&raw_path);

        let job_key = checkpoint_job_key("export_web_final_rgba8_v1", &proj, w, h, gpu_on)?;

        let tile_size = 256u32;
        pipeline.set_final_render_tile_size(tile_size);
        let mut ckpt = aurastitch_pipeline::render_checkpoint::RenderCheckpointV1::new(
            job_key.clone(),
            w,
            h,
            tile_size,
        );
        if let Ok(Some(existing)) =
            aurastitch_pipeline::render_checkpoint::load_checkpoint(&ckpt_path)
        {
            if existing.version == 1
                && existing.job_key == job_key
                && existing.out_w == w
                && existing.out_h == h
                && existing.tile_size == tile_size
            {
                ckpt = existing;
                tracing::info!(
                    "resuming export-web render from checkpoint {} ({} tiles done)",
                    ckpt_path.display(),
                    ckpt.completed_tiles.len()
                );
            } else {
                tracing::warn!(
                    "ignoring incompatible checkpoint {}; starting new export-web render",
                    ckpt_path.display()
                );
                let _ = std::fs::remove_file(&ckpt_path);
                let _ = std::fs::remove_file(&raw_path);
            }
        }

        let resume_enabled = ckpt.prepare_resume(&raw_path, 4);
        let mut mem = if resume_enabled {
            aurastitch_core::render::MemmapTiledOutput::new_resumable(raw_path.clone())
        } else {
            aurastitch_core::render::MemmapTiledOutput::new(raw_path.clone())
        };

        let _ = {
            let mut out = aurastitch_pipeline::render_checkpoint::CheckpointingTiledOutput::new(
                &mut mem,
                ckpt_path.clone(),
                ckpt,
                8,
            );
            let done = out.completed_set().clone();
            let tiles_x = out.checkpoint().tiles_x();
            let tile_filter = move |x: u32, y: u32, _tw: u32, _th: u32| {
                let tx = x / tile_size.max(1);
                let ty = y / tile_size.max(1);
                let idx = ty.saturating_mul(tiles_x).saturating_add(tx);
                !done.contains(&idx)
            };
            let res = pipeline.render_final_to_output_filtered(
                project_path,
                &proj,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut out,
                tile_filter,
            )?;
            out.flush()?;
            res
        };
        mem.flush()?;
        rgba_raw_path = Some(raw_path);
    } else {
        let mut mem = aurastitch_core::render::InMemoryTiledOutput::default();
        let (_metrics, _cameras, _exposure, _seam, _stats, _run_report) = pipeline
            .render_final_to_output(
                project_path,
                &proj,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut mem,
            )?;
        rgba = Some(mem.into_image_rgba8().map_err(|e| anyhow::anyhow!("{e}"))?);
    }

    let mut meta = WebMeta::default();
    if let Some(g) = proj.metadata.gps.as_ref() {
        meta.gps = Some(WebGps {
            lat_deg: g.lat_deg,
            lon_deg: g.lon_deg,
            alt_m: g.alt_m,
        });
    }
    meta.heading_deg = proj.metadata.heading_deg;
    meta.pitch_deg = proj.metadata.pitch_deg;
    meta.roll_deg = proj.metadata.roll_deg;

    let mut assets = WebAssets::default();
    let mut stereo_cfg_out: Option<WebStereoV1> = None;
    let mut cubemap_face_size_out: Option<u32> = None;
    let mut deep_zoom_manifest_out: Option<String> = None;

    if mode == "equirect" {
        if stereo_enabled {
            let (rgba_l, rgba_r) = rgba_stereo
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("missing stereo render output"))?;

            let xmp = build_xmp_for_output(&proj, w, h, true).unwrap_or_else(|| {
                aurastitch_core::export::metadata::build_xmp_packet(
                    &aurastitch_core::export::metadata::OutputMetadata::default(),
                    w,
                    h,
                    true,
                )
            });

            // Mono fallback panorama.
            {
                let out_path = assets_dir.join("panorama.jpg");
                let rgb = rgba8_to_rgb8(rgba_l.as_raw());
                aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                    &out_path,
                    w,
                    h,
                    &rgb,
                    aurastitch_core::export::options::JpegOptions {
                        quality: jpeg_quality,
                        ..Default::default()
                    },
                    &xmp,
                )?;
            }

            // Per-eye panoramas.
            {
                let out_path = assets_dir.join("panorama_L.jpg");
                let rgb = rgba8_to_rgb8(rgba_l.as_raw());
                aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                    &out_path,
                    w,
                    h,
                    &rgb,
                    aurastitch_core::export::options::JpegOptions {
                        quality: jpeg_quality,
                        ..Default::default()
                    },
                    &xmp,
                )?;
            }
            {
                let out_path = assets_dir.join("panorama_R.jpg");
                let rgb = rgba8_to_rgb8(rgba_r.as_raw());
                aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                    &out_path,
                    w,
                    h,
                    &rgb,
                    aurastitch_core::export::options::JpegOptions {
                        quality: jpeg_quality,
                        ..Default::default()
                    },
                    &xmp,
                )?;
            }

            assets.equirect = Some("assets/panorama.jpg".to_string());
            stereo_cfg_out = Some(WebStereoV1 {
                enabled: true,
                layout: "separate".to_string(),
                left: Some("assets/panorama_L.jpg".to_string()),
                right: Some("assets/panorama_R.jpg".to_string()),
                combined: None,
            });
        } else if let Some(rgba) = rgba.as_ref() {
            let out_path = assets_dir.join("panorama.jpg");
            let rgb = rgba8_to_rgb8(rgba.as_raw());
            let xmp = build_xmp_for_output(&proj, w, h, true).unwrap_or_else(|| {
                aurastitch_core::export::metadata::build_xmp_packet(
                    &aurastitch_core::export::metadata::OutputMetadata::default(),
                    w,
                    h,
                    true,
                )
            });
            aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                &out_path,
                w,
                h,
                &rgb,
                aurastitch_core::export::options::JpegOptions {
                    quality: jpeg_quality,
                    ..Default::default()
                },
                &xmp,
            )?;
            assets.equirect = Some("assets/panorama.jpg".to_string());
        } else {
            tracing::warn!(
                approx_bytes = approx_bytes,
                "skipping full panorama.jpg for large export-web output (deep-zoom only)"
            );
        }

        // Deterministic deep-zoom tile pyramid export for web tooling.
        let dz_dir = assets_dir.join("deepzoom");
        let dz_opts = aurastitch_core::export::deepzoom::DeepZoomExportOptions {
            tile_size: 256,
            format: aurastitch_core::export::deepzoom::DeepZoomTileFormat::Jpeg,
            jpeg_quality,
            resume: true,
            checkpoint_every_tiles: 64,
            clean_on_mismatch: true,
        };
        let dz_res = if let Some(raw_path) = rgba_raw_path.as_ref() {
            aurastitch_core::export::deepzoom::export_deep_zoom_from_rgba8_raw(
                raw_path, w, h, &dz_dir, &dz_opts,
            )
        } else if let Some(rgba) = rgba.as_ref() {
            aurastitch_core::export::deepzoom::export_deep_zoom_from_image(
                &image::DynamicImage::ImageRgba8(rgba.clone()),
                &dz_dir,
                &dz_opts,
            )
        } else {
            Err(anyhow::anyhow!(
                "missing render output for deep-zoom export"
            ))
        };
        match dz_res {
            Ok(_manifest) => {
                deep_zoom_manifest_out = Some("assets/deepzoom/manifest.json".to_string());
                // If we rendered a large intermediate raw buffer, clean it up after deep-zoom completes.
                if huge_equirect {
                    if let Some(raw_path) = rgba_raw_path.as_ref() {
                        let ckpt = aurastitch_pipeline::render_checkpoint::checkpoint_path_for_raw(
                            raw_path,
                        );
                        let _ = std::fs::remove_file(raw_path);
                        let _ = std::fs::remove_file(ckpt);
                    }
                }
            }
            Err(e) => {
                tracing::warn!("deep-zoom export skipped: {e:#}");
            }
        }
    } else {
        let fs = cubemap_face_size.max(1);
        cubemap_face_size_out = Some(fs);
        let rgba = rgba
            .take()
            .ok_or_else(|| anyhow::anyhow!("missing render output for cubemap export"))?;
        let dyn_img = image::DynamicImage::ImageRgba8(rgba);
        let faces = aurastitch_core::export::vr360::equirect_to_cubemap_faces_rgba8(&dyn_img, fs)?;
        let mut map = std::collections::BTreeMap::new();
        for (name, img) in faces {
            let key = match name.as_str() {
                "px" => "right",
                "nx" => "left",
                "py" => "up",
                "ny" => "down",
                "pz" => "front",
                "nz" => "back",
                _ => name.as_str(),
            };
            let p = assets_dir.join(format!("cubemap_{key}.jpg"));
            let fw = img.width();
            let fh = img.height();
            let rgba = img.into_raw();
            let rgb = rgba8_to_rgb8(&rgba);
            aurastitch_core::export::formats::jpeg::write_rgb8_jpeg(
                &p,
                fw,
                fh,
                &rgb,
                aurastitch_core::export::options::JpegOptions {
                    quality: jpeg_quality,
                    ..Default::default()
                },
            )?;
            map.insert(key.to_string(), format!("assets/cubemap_{key}.jpg"));
        }
        assets.cubemap = Some(map);
    }

    let initial_view = scene_initial_view.or_else(|| {
        let yaw = proj.metadata.heading_deg.unwrap_or(0.0);
        Some(WebInitialViewV1 {
            yaw_deg: yaw,
            pitch_deg: 0.0,
            fov_deg: 75.0,
        })
    });

    let cfg = WebSceneConfigV2 {
        version: 2,
        mode: mode.clone(),
        width: w,
        height: h,
        cubemap_face_size: cubemap_face_size_out,
        deep_zoom_manifest: deep_zoom_manifest_out,
        assets,
        stereo: stereo_cfg_out,
        metadata: meta,
        scene: WebSceneInfoV1 {
            id: scene_id,
            title: scene_title,
            initial_view,
        },
        api: WebApiV1 { version: 1 },
        theme: ensure_theme_defaults(theme),
    };
    std::fs::write(
        out_dir.join("config.json"),
        serde_json::to_vec_pretty(&cfg)?,
    )
    .with_context(|| format!("write {}", out_dir.join("config.json").display()))?;
    Ok(cfg)
}

pub(crate) fn run_export_web(
    args: ExportWebArgs,
    gpu_on: bool,
    metrics_on: bool,
    vram_cap_bytes: Option<u64>,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(&args.out_dir)
        .with_context(|| format!("create {}", args.out_dir.display()))?;
    write_web_viewer_assets(&args.out_dir)?;

    let cfg = export_web_scene_to_dir(
        &args.project,
        &args.out_dir,
        args.cache_dir.clone(),
        &args.mode,
        args.equirect_width,
        args.cubemap_face_size,
        args.jpeg_quality,
        gpu_on,
        metrics_on,
        vram_cap_bytes,
        "scene".to_string(),
        None,
        None,
        ensure_theme_defaults(None),
    )?;

    // Also write a single-scene tour.json (viewer platform entrypoint).
    let init_view_val = serde_json::to_value(&cfg.scene.initial_view)?;
    let theme_val = serde_json::to_value(&cfg.theme)?;
    let tour = serde_json::json!({
        "version": 1,
        "title": null,
        "initial_scene": cfg.scene.id,
        "api": {"version": 1},
        "theme": theme_val,
        "scenes": [
            {
                "id": "scene",
                "title": null,
                "config": "config.json",
                "initial_view": init_view_val,
                "hotspots": []
            }
        ]
    });
    std::fs::write(
        args.out_dir.join("tour.json"),
        serde_json::to_vec_pretty(&tour)?,
    )?;

    let out = serde_json::json!({
        "out_dir": args.out_dir,
        "mode": cfg.mode,
        "config": "config.json",
        "tour": "tour.json",
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

pub(crate) fn run_export_tour(
    args: ExportTourArgs,
    gpu_on: bool,
    metrics_on: bool,
    vram_cap_bytes: Option<u64>,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(&args.out_dir)
        .with_context(|| format!("create {}", args.out_dir.display()))?;
    write_web_viewer_assets(&args.out_dir)?;

    let bytes =
        std::fs::read(&args.tour).with_context(|| format!("read {}", args.tour.display()))?;
    let spec: TourSpecV1 =
        serde_json::from_slice(&bytes).with_context(|| format!("parse {}", args.tour.display()))?;
    if spec.version != 1 {
        anyhow::bail!("unsupported tour spec version {}", spec.version);
    }
    if spec.scenes.is_empty() {
        anyhow::bail!("tour spec must include at least one scene");
    }

    let spec_dir = args
        .tour
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let scenes_root = args.out_dir.join("scenes");
    std::fs::create_dir_all(&scenes_root)
        .with_context(|| format!("create {}", scenes_root.display()))?;

    // IMPORTANT: default cache dir must not end up inside the published bundle.
    // Keep it next to the tour spec by default; users can override via --cache-dir.
    let cache_dir_global = args
        .cache_dir
        .clone()
        .unwrap_or_else(|| spec_dir.join(".aurastitch-cache"));

    let theme = ensure_theme_defaults(spec.theme.clone());

    // First pass: resolve deterministic scene IDs.
    let mut used_ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut scene_ids: Vec<String> = Vec::with_capacity(spec.scenes.len());
    let mut id_by_spec_key: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for s in &spec.scenes {
        let mut id = s.id.clone().unwrap_or_else(|| {
            let mut key = s.project.clone();
            if let Some(t) = s.title.as_ref() {
                key.push('\0');
                key.push_str(t);
            }
            deterministic_id("scene", key.as_bytes())
        });
        if id.trim().is_empty() {
            id = deterministic_id("scene", s.project.as_bytes());
        }

        // Prevent path traversal / absolute paths and keep IDs stable for filesystems.
        id = sanitize_web_id("scene", &id)
            .unwrap_or_else(|| deterministic_id("scene", s.project.as_bytes()));

        // Ensure uniqueness deterministically by appending a numeric suffix.
        if used_ids.contains(&id) {
            let base = id.clone();
            let mut n = 2u32;
            loop {
                let cand = format!("{base}_{n}");
                if !used_ids.contains(&cand) {
                    id = cand;
                    break;
                }
                n = n.saturating_add(1);
            }
        }
        used_ids.insert(id.clone());
        scene_ids.push(id.clone());
        if let Some(explicit) = s.id.as_ref() {
            id_by_spec_key.insert(explicit.clone(), id.clone());
        }
        id_by_spec_key.insert(s.project.clone(), id.clone());
    }

    let resolve_scene_ref =
        |s: &str, map: &std::collections::BTreeMap<String, String>| -> anyhow::Result<String> {
            if let Some(id) = map.get(s) {
                return Ok(id.clone());
            }
            anyhow::bail!("unknown scene reference: {s}");
        };

    // Second pass: export scenes and build tour config.
    let mut out_scenes: Vec<WebTourSceneV1> = Vec::with_capacity(spec.scenes.len());
    for (idx, s) in spec.scenes.iter().enumerate() {
        let scene_id = scene_ids[idx].clone();
        let project_path = spec_dir.join(&s.project);
        if !project_path.is_file() {
            anyhow::bail!(
                "missing project for scene {scene_id}: {}",
                project_path.display()
            );
        }

        let mode = s.mode.as_deref().unwrap_or("auto");
        let cubemap_fs = s.cubemap_face_size.unwrap_or(2048);
        let jpeg_q = s.jpeg_quality.unwrap_or(92);

        let scene_out_dir = scenes_root.join(&scene_id);
        let cfg = export_web_scene_to_dir(
            &project_path,
            &scene_out_dir,
            Some(cache_dir_global.clone()),
            mode,
            s.equirect_width,
            cubemap_fs,
            jpeg_q,
            gpu_on,
            metrics_on,
            vram_cap_bytes,
            scene_id.clone(),
            s.title.clone(),
            s.initial_view.clone(),
            theme.clone(),
        )?;

        let mut used_hotspot_ids: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        let mut hotspots_out: Vec<WebHotspotV1> = Vec::with_capacity(s.hotspots.len());
        for (hidx, hs) in s.hotspots.iter().enumerate() {
            let target_scene = resolve_scene_ref(&hs.target_scene, &id_by_spec_key)?;
            let mut hid = hs.id.clone().unwrap_or_else(|| {
                let key = format!(
                    "{scene_id}\0{target_scene}\0{:.6}\0{:.6}\0{}",
                    hs.yaw_deg, hs.pitch_deg, hidx
                );
                deterministic_id("hs", key.as_bytes())
            });
            hid = sanitize_web_id("hotspot", &hid).unwrap_or_else(|| {
                let key = format!(
                    "{scene_id}\0{target_scene}\0{:.6}\0{:.6}\0{}",
                    hs.yaw_deg, hs.pitch_deg, hidx
                );
                deterministic_id("hs", key.as_bytes())
            });
            if used_hotspot_ids.contains(&hid) {
                let base = hid.clone();
                let mut n = 2u32;
                loop {
                    let cand = format!("{base}_{n}");
                    if !used_hotspot_ids.contains(&cand) {
                        hid = cand;
                        break;
                    }
                    n = n.saturating_add(1);
                }
            }
            used_hotspot_ids.insert(hid.clone());
            hotspots_out.push(WebHotspotV1 {
                id: hid,
                title: hs.title.clone(),
                yaw_deg: hs.yaw_deg,
                pitch_deg: hs.pitch_deg,
                target_scene,
                target_view: hs.target_view.clone(),
            });
        }

        out_scenes.push(WebTourSceneV1 {
            id: scene_id.clone(),
            title: s.title.clone(),
            config: format!("scenes/{scene_id}/config.json"),
            initial_view: s
                .initial_view
                .clone()
                .or_else(|| cfg.scene.initial_view.clone()),
            hotspots: hotspots_out,
        });
    }

    let initial_scene = if let Some(init) = spec.initial_scene.as_deref() {
        resolve_scene_ref(init, &id_by_spec_key)?
    } else {
        out_scenes
            .first()
            .map(|s| s.id.clone())
            .unwrap_or_else(|| "scene".to_string())
    };

    let tour_cfg = WebTourConfigV1 {
        version: 1,
        title: spec.title.clone(),
        initial_scene,
        api: WebApiV1 { version: 1 },
        theme,
        scenes: out_scenes,
    };
    std::fs::write(
        args.out_dir.join("tour.json"),
        serde_json::to_vec_pretty(&tour_cfg)?,
    )?;

    let out = serde_json::json!({
        "out_dir": args.out_dir,
        "tour": "tour.json",
        "scenes": tour_cfg.scenes.len(),
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
