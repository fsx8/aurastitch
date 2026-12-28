//! Editor view commands: projection/rotation/crop/overlay state, auto
//! center/crop, post-process preview mode, white-balance and HDR exposure
//! droppers, planar canvas fitting, and the editor/detail preview renders.

use image::GenericImageView as _;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ipc;
use crate::paths;
use crate::services::diag::diag_string;
use crate::services::dirs::resolved_cache_dir;
use crate::services::framing::{FramePart, SolvedSet};
use crate::services::preview::{
    detail_view_render_blocking, detail_view_render_inner, editor_render_preview_inner,
};
use crate::services::project::{
    alignment_cfg_from_project, apply_preview_preset, build_exclusion_rects_map, center_crop_rect,
    parse_projection, project_enabled_only, project_enabled_only_with_mapping,
};
use crate::services::session::{
    session_response, with_session_edit_response, ProjectStateResponse,
};
use crate::AppState;

fn image_id_map_from_project(project: &aurastitch_project::AuraProjectV1) -> BTreeMap<String, u32> {
    let mut out = BTreeMap::new();
    for img in &project.images {
        out.insert(img.image.path.display().to_string(), img.id);
        if let Some(name) = img.image.path.file_name().and_then(|s| s.to_str()) {
            out.insert(name.to_string(), img.id);
        }
    }
    out
}

/// Control points keyed by `(image_i, image_j)` with pixel-space point pairs.
type ControlPointsByPair = std::collections::BTreeMap<(u32, u32), Vec<([f64; 2], [f64; 2])>>;

fn collect_planar_correspondences_for_project(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    masks: &std::collections::BTreeMap<u32, aurastitch_core::render::MaskImage>,
) -> anyhow::Result<(Vec<aurastitch_core::mosaic::PairCorrespondencesV1>, bool)> {
    // Prefer manual control points if present.
    if let Some(cps) = project.control_points.as_ref() {
        if cps.validate_basic().is_ok() {
            let id_map = image_id_map_from_project(project);
            let mut by_pair = ControlPointsByPair::new();
            match cps {
                aurastitch_core::control_points::ControlPoints::V1(v1) => {
                    for cp in &v1.points {
                        if cp.enabled.unwrap_or(true) {
                            by_pair
                                .entry((cp.image_i, cp.image_j))
                                .or_default()
                                .push((cp.point_i, cp.point_j));
                        }
                    }
                }
                aurastitch_core::control_points::ControlPoints::V2(v2) => {
                    let mut idx_by_id: BTreeMap<&str, usize> = BTreeMap::new();
                    for (idx, p) in v2.points.iter().enumerate() {
                        idx_by_id.insert(p.id.as_str(), idx);
                    }
                    for p in &v2.points {
                        let Some(linked) = p.linked_to.as_deref() else {
                            continue;
                        };
                        let Some(&jdx) = idx_by_id.get(linked) else {
                            continue;
                        };
                        if !p.enabled.unwrap_or(true) {
                            continue;
                        }
                        let q = &v2.points[jdx];
                        if !q.enabled.unwrap_or(true) {
                            continue;
                        }
                        let Some(i_id) = p.image.resolve_index(Some(&id_map)) else {
                            continue;
                        };
                        let Some(j_id) = q.image.resolve_index(Some(&id_map)) else {
                            continue;
                        };
                        // Dedup: only accept one direction to avoid double-counting.
                        if p.id.as_str() > q.id.as_str() {
                            continue;
                        }
                        by_pair
                            .entry((i_id, j_id))
                            .or_default()
                            .push(([p.x, p.y], [q.x, q.y]));
                    }
                }
            }
            let pairs: Vec<aurastitch_core::mosaic::PairCorrespondencesV1> = by_pair
                .into_iter()
                .filter(|(_k, pts)| !pts.is_empty())
                .map(
                    |((i, j), pts)| aurastitch_core::mosaic::PairCorrespondencesV1 {
                        i,
                        j,
                        points: pts,
                    },
                )
                .collect();
            if !pairs.is_empty() {
                return Ok((pairs, true));
            }
        }
    }

    // Auto-detect correspondences using the deterministic alignment pipeline.
    let mut cfg = alignment_cfg_from_project(project, true);
    cfg.ransac_config.model_type = match project.planar.transform_model {
        aurastitch_core::types::PlanarTransformModel::Affine => {
            aurastitch_core::alignment::matching::GeometricModel::Affine
        }
        aurastitch_core::types::PlanarTransformModel::Homography => {
            aurastitch_core::alignment::matching::GeometricModel::Homography
        }
    };

    let rects = build_exclusion_rects_map(project);
    let pipe = aurastitch_core::alignment::AlignmentPipeline::new(cfg);
    let res = pipe.align_images_with_masks(images, None, Some(masks), Some(&rects))?;
    let mut by_pair = ControlPointsByPair::new();
    for cp in &res.control_points {
        by_pair.entry((cp.image_i, cp.image_j)).or_default().push((
            [cp.x_i as f64, cp.y_i as f64],
            [cp.x_j as f64, cp.y_j as f64],
        ));
    }
    let pairs: Vec<aurastitch_core::mosaic::PairCorrespondencesV1> = by_pair
        .into_iter()
        .filter(|(_k, pts)| !pts.is_empty())
        .map(|((i, j), pts)| aurastitch_core::mosaic::PairCorrespondencesV1 { i, j, points: pts })
        .collect();
    Ok((pairs, false))
}

const POST_PROCESS_SAMPLE_WINDOW: u32 = 9;

fn output_uv_to_base_pixel(
    editor: &aurastitch_core::panorama::EditorState,
    u: f64,
    v: f64,
) -> (u32, u32) {
    let (out_w, out_h) = editor.output_size();
    let out_w = out_w.max(1);
    let out_h = out_h.max(1);
    let (off_x, off_y) = editor.crop_offset();
    let (base_w, base_h) = editor.base_size();
    let x = if out_w <= 1 {
        0.0
    } else {
        u.clamp(0.0, 1.0) * ((out_w - 1) as f64)
    };
    let y = if out_h <= 1 {
        0.0
    } else {
        v.clamp(0.0, 1.0) * ((out_h - 1) as f64)
    };
    let x_base = (off_x as f64 + x)
        .round()
        .clamp(0.0, (base_w.max(1) - 1) as f64) as u32;
    let y_base = (off_y as f64 + y)
        .round()
        .clamp(0.0, (base_h.max(1) - 1) as f64) as u32;
    (x_base, y_base)
}

fn build_post_process_sample_project(
    project: &aurastitch_project::AuraProjectV1,
    x_base: u32,
    y_base: u32,
    sample_window: u32,
) -> aurastitch_project::AuraProjectV1 {
    let mut sampled = project.clone();
    let (base_w, base_h) = sampled.editor.base_size();
    let sample_window = sample_window.max(1).min(base_w.max(1)).min(base_h.max(1));
    sampled.editor.crop_rect = Some(center_crop_rect(
        x_base,
        y_base,
        sample_window,
        sample_window,
        base_w.max(1),
        base_h.max(1),
    ));
    sampled.output.format = "exr".to_string();
    sampled.output.hdr_profile = Some("linear".to_string());
    sampled.output.ldr_profile = Some("linear".to_string());
    sampled
}

// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
fn sample_linear_output_rgb(
    pipeline: &std::sync::Mutex<aurastitch_pipeline::Pipeline>,
    project_path: &Path,
    project: &aurastitch_project::AuraProjectV1,
    u: f64,
    v: f64,
    sample_window: u32,
    cache_dir: &Path,
    gpu_enabled: bool,
    gpu_device_id: Option<String>,
) -> Result<[f32; 3], String> {
    let (x_base, y_base) = output_uv_to_base_pixel(&project.editor, u, v);
    let sampled_project = build_post_process_sample_project(project, x_base, y_base, sample_window);
    let mut out = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
    {
        // UI-path sample render — acquire the shared pipeline with the
        // try_lock policy instead of parking behind a job-held lock.
        let mut guard = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        if guard.cache_dir() != cache_dir {
            *guard = aurastitch_pipeline::Pipeline::new(cache_dir.to_path_buf());
        }
        guard.set_gpu_enabled(gpu_enabled);
        guard.set_gpu_device_id(gpu_device_id);
        let _ = guard
            .render_final_to_output_rgb_f32(
                project_path,
                &sampled_project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut out,
            )
            .map_err(|e| diag_string("post_process_sample", e))?;
    }
    let (_w, _h, rgb) = out
        .into_rgb_f32()
        .map_err(|e| format!("failed to collect sampled HDR output: {e}"))?;
    if rgb.is_empty() {
        return Err("sample window rendered no pixels".to_string());
    }
    let mut sum = [0.0f64; 3];
    let mut count = 0u64;
    for px in rgb.as_chunks::<3>().0 {
        if !px[0].is_finite() || !px[1].is_finite() || !px[2].is_finite() {
            continue;
        }
        sum[0] += px[0] as f64;
        sum[1] += px[1] as f64;
        sum[2] += px[2] as f64;
        count += 1;
    }
    if count == 0 {
        return Err("sample window contained no finite pixels".to_string());
    }
    Ok([
        (sum[0] / count as f64) as f32,
        (sum[1] / count as f64) as f32,
        (sum[2] / count as f64) as f32,
    ])
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_projection(
    state: tauri::State<'_, AppState>,
    projection: String,
) -> Result<ProjectStateResponse, String> {
    editor_set_projection_inner(&state, projection)
}

pub(crate) fn editor_set_projection_inner(
    state: &AppState,
    projection: String,
) -> Result<ProjectStateResponse, String> {
    let proj = parse_projection(&projection)?;
    with_session_edit_response(state, |session| {
        session.project.editor.projection = proj;
        if proj == aurastitch_core::types::Projection::Rectilinear
            && session.project.editor.rectilinear_hfov_deg.is_none()
        {
            session.project.editor.rectilinear_hfov_deg = Some(90.0);
        }
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_rotation(
    state: tauri::State<'_, AppState>,
    yaw_deg: f64,
    pitch_deg: f64,
    roll_deg: f64,
) -> Result<ProjectStateResponse, String> {
    editor_set_rotation_inner(&state, yaw_deg, pitch_deg, roll_deg)
}

pub(crate) fn editor_set_rotation_inner(
    state: &AppState,
    yaw_deg: f64,
    pitch_deg: f64,
    roll_deg: f64,
) -> Result<ProjectStateResponse, String> {
    if !yaw_deg.is_finite() || !pitch_deg.is_finite() || !roll_deg.is_finite() {
        return Err("rotation values must be finite".to_string());
    }

    // Keep the stored values in a predictable, UI-friendly range.
    let mut yaw = yaw_deg;
    while yaw <= -180.0 {
        yaw += 360.0;
    }
    while yaw > 180.0 {
        yaw -= 360.0;
    }
    let pitch = pitch_deg.clamp(-89.999, 89.999);
    let mut roll = roll_deg;
    while roll <= -180.0 {
        roll += 360.0;
    }
    while roll > 180.0 {
        roll -= 360.0;
    }

    with_session_edit_response(state, |session| {
        session.project.editor.global_yaw_deg = yaw;
        session.project.editor.global_pitch_deg = pitch;
        session.project.editor.global_roll_deg = roll;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_view_offset(
    state: tauri::State<'_, AppState>,
    view_offset_u: f64,
    view_offset_v: f64,
) -> Result<ProjectStateResponse, String> {
    if !view_offset_u.is_finite() || !view_offset_v.is_finite() {
        return Err("view offsets must be finite".to_string());
    }

    // UI-friendly clamp; wrap projections can still represent larger shifts via +/-1.
    let u = view_offset_u.clamp(-1.0, 1.0);
    let v = view_offset_v.clamp(-1.0, 1.0);

    with_session_edit_response(&state, |session| {
        session.project.editor.view_offset_u = u;
        session.project.editor.view_offset_v = v;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_reset_view(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.editor.global_yaw_deg = 0.0;
        session.project.editor.global_pitch_deg = 0.0;
        session.project.editor.global_roll_deg = 0.0;
        session.project.editor.view_offset_u = 0.0;
        session.project.editor.view_offset_v = 0.0;
        session.project.editor.rectilinear_hfov_deg = Some(90.0);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_rectilinear_hfov(
    state: tauri::State<'_, AppState>,
    hfov_deg: f64,
) -> Result<ProjectStateResponse, String> {
    editor_set_rectilinear_hfov_inner(&state, hfov_deg)
}

pub(crate) fn editor_set_rectilinear_hfov_inner(
    state: &AppState,
    hfov_deg: f64,
) -> Result<ProjectStateResponse, String> {
    if !hfov_deg.is_finite() {
        return Err("hfov_deg must be finite".to_string());
    }
    let hfov_deg = hfov_deg.clamp(1.0, 179.0);
    with_session_edit_response(state, |session| {
        session.project.editor.rectilinear_hfov_deg = Some(hfov_deg);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn editor_auto_center(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    let (project_path, mut project, prefs, cache_dir, gpu_enabled, gpu_device_id, orig_proj) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;

        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            proj_path,
            project_enabled_only(&session.project),
            settings.preferences.clone(),
            resolved_cache_dir(&settings.preferences),
            gpu_enabled,
            gpu_device_id,
            session.project.editor.projection,
        )
    };

    // Auto-center should analyze a stable, uncropped, unshifted base view.
    project.editor.crop_rect = None;
    project.editor.view_offset_u = 0.0;
    project.editor.view_offset_v = 0.0;
    project.editor.global_yaw_deg = 0.0;
    project.editor.global_pitch_deg = 0.0;
    project.editor.global_roll_deg = 0.0;
    // Auto-center is defined in the *uncompressed* spherical/equirectangular space.
    project.editor.projection_settings = Default::default();
    // Auto-center is defined in equirectangular space.
    project.editor.projection = aurastitch_core::types::Projection::Spherical;
    apply_preview_preset(&mut project, &prefs.preview_preset);

    // This used to be a sync command — a full stitch preview that parked
    // the MAIN THREAD on the job-held pipeline mutex (frozen window, no
    // menus). The preview runs on spawn_blocking and acquires the pipeline
    // with the UI-path try_lock policy instead.
    let pipeline = state.pipeline.clone();
    let gpu_diagnostics = state.gpu_diagnostics.clone();
    let yaw = tauri::async_runtime::spawn_blocking(move || {
        let mut guard = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        if guard.cache_dir() != cache_dir.as_path() {
            *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
        }
        guard.set_gpu_enabled(gpu_enabled);
        guard.set_gpu_device_id(gpu_device_id);
        let res = guard
            .stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .map_err(|e| diag_string("editor_auto_center", e))?;
        crate::services::pipeline::record_gpu_render_diagnostics(&gpu_diagnostics, &res.run_report);
        let img = image::load_from_memory(&res.preview_png).map_err(|e| e.to_string())?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        aurastitch_core::panorama::auto_center_yaw_deg_from_rgba8(&rgba, w, h, 1)
            .ok_or_else(|| "auto-center failed (no valid pixels)".to_string())
    })
    .await
    .map_err(|e| format!("auto-center task failed: {e}"))??;

    with_session_edit_response(&state, |session| {
        // Preserve the user's chosen projection; only adjust yaw.
        session.project.editor.projection = orig_proj;
        session.project.editor.global_yaw_deg = yaw;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_projection_compression(
    state: tauri::State<'_, AppState>,
    projection: String,
    compression: f64,
) -> Result<ProjectStateResponse, String> {
    editor_set_projection_compression_inner(&state, projection, compression)
}

pub(crate) fn editor_set_projection_compression_inner(
    state: &AppState,
    projection: String,
    compression: f64,
) -> Result<ProjectStateResponse, String> {
    if !compression.is_finite() {
        return Err("compression must be finite".to_string());
    }
    let proj = parse_projection(&projection)?;
    let c = compression.clamp(0.0, 1.0);

    with_session_edit_response(state, |session| {
        match proj {
            aurastitch_core::types::Projection::Spherical
            | aurastitch_core::types::Projection::TransverseEquirectangular => {
                session
                    .project
                    .editor
                    .projection_settings
                    .equirectangular_compression = c;
            }
            aurastitch_core::types::Projection::Cylindrical
            | aurastitch_core::types::Projection::TransverseCylindrical => {
                session
                    .project
                    .editor
                    .projection_settings
                    .cylindrical_compression = c;
            }
            aurastitch_core::types::Projection::Mercator
            | aurastitch_core::types::Projection::TransverseMercator => {
                session
                    .project
                    .editor
                    .projection_settings
                    .mercator_compression = c;
            }
            aurastitch_core::types::Projection::Vedutismo
            | aurastitch_core::types::Projection::TransverseVedutismo => {
                session
                    .project
                    .editor
                    .projection_settings
                    .vedutismo_compression = c;
            }
            _ => {
                return Err(format!(
                    "projection {} does not support compression",
                    proj.as_str()
                ));
            }
        }
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_crop_rect(
    state: tauri::State<'_, AppState>,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<ProjectStateResponse, String> {
    editor_set_crop_rect_inner(&state, x, y, width, height)
}

pub(crate) fn editor_set_crop_rect_inner(
    state: &AppState,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(state, |session| {
        let base_w = session.project.editor.output_width.max(1);
        let base_h = session.project.editor.output_height.max(1);
        let rect = aurastitch_core::panorama::CropRect {
            x,
            y,
            width,
            height,
        };
        session.project.editor.crop_rect =
            aurastitch_core::panorama::clamp_crop_rect_to_base(rect, base_w, base_h);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_reset_crop(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        session.project.editor.crop_rect = None;
        session.dirty = true;
        Ok(())
    })
}

/// Preview panel: the W×H fields write the editor
/// base output size by default. `cropped` interprets the requested dimensions
/// as the visible output, while preserving the crop's relative framing.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_output_size(
    state: tauri::State<'_, AppState>,
    width: u32,
    height: u32,
    cropped: Option<bool>,
) -> Result<ProjectStateResponse, String> {
    if width == 0 || height == 0 {
        return Err("width/height must be non-zero".to_string());
    }
    with_session_edit_response(&state, |session| {
        let base_w = session.project.editor.output_width.max(1);
        let base_h = session.project.editor.output_height.max(1);
        let (width, height, crop) = resized_output(
            base_w,
            base_h,
            session.project.editor.crop_rect,
            width,
            height,
            cropped.unwrap_or(false),
        );
        session.project.editor.crop_rect = crop;
        session.project.editor.output_width = width;
        session.project.editor.output_height = height;
        session.dirty = true;
        Ok(())
    })
}

fn resized_output(
    base_w: u32,
    base_h: u32,
    crop: Option<aurastitch_core::panorama::CropRect>,
    requested_w: u32,
    requested_h: u32,
    cropped: bool,
) -> (u32, u32, Option<aurastitch_core::panorama::CropRect>) {
    use aurastitch_core::panorama::{clamp_crop_rect_to_base, scale_crop_rect, CropRect};
    const MAX_BASE: u64 = 16_384;
    let valid_crop = crop.and_then(|rect| clamp_crop_rect_to_base(rect, base_w, base_h));
    if let (true, Some(rect)) = (cropped, valid_crop) {
        let fit_axis = |requested: u32, base: u32, offset: u32, length: u32| {
            let (requested, base, offset, length) = (
                u64::from(requested),
                u64::from(base),
                u64::from(offset),
                u64::from(length),
            );
            let new_base = ((requested * base + length / 2) / length).clamp(1, MAX_BASE);
            // Keep the requested crop size exactly unless the base canvas caps it.
            let new_length = if requested * base > MAX_BASE * length {
                ((length * new_base + base / 2) / base).max(1)
            } else {
                requested
            };
            let new_offset = ((offset * new_base + base / 2) / base).min(new_base - new_length);
            (new_base as u32, new_offset as u32, new_length as u32)
        };
        let (width, x, crop_width) = fit_axis(requested_w, base_w, rect.x, rect.width);
        let (height, y, crop_height) = fit_axis(requested_h, base_h, rect.y, rect.height);
        return (
            width,
            height,
            Some(CropRect {
                x,
                y,
                width: crop_width,
                height: crop_height,
            }),
        );
    }
    let width = requested_w.clamp(1, MAX_BASE as u32);
    let height = requested_h.clamp(1, MAX_BASE as u32);
    let scaled = crop.and_then(|rect| scale_crop_rect(rect, base_w, base_h, width, height));
    (width, height, scaled)
}

/// What an automatic crop keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CropFit {
    /// Everything the photos cover.
    All,
    /// The largest part without empty edges.
    Clean,
}

pub(crate) const NO_CLEAN_CROP: &str = "No area without empty edges was found.";

/// The crop on the base canvas, measured on the alpha of a preview.
fn fitted_crop(
    rgba: &[u8],
    preview: (u32, u32),
    base: (u32, u32),
    fit: CropFit,
    aspect: Option<[f64; 2]>,
) -> Result<Option<aurastitch_core::panorama::CropRect>, String> {
    use aurastitch_core::panorama as pano;
    let (w, h) = preview;
    Ok(match fit {
        CropFit::All => pano::auto_crop_rect_from_rgba8_alpha(rgba, w, h, 1)
            .and_then(|r| pano::scale_crop_rect(r, w, h, base.0, base.1))
            .map(|r| match aspect {
                Some(aspect) => pano::shape_around(r, aspect, base.0, base.1),
                None => r,
            }),
        CropFit::Clean => {
            // The shape on this canvas, whose pixels a preview can squeeze.
            let on_preview = aspect.map(|[a, b]| {
                let squeeze = |to: u32, from: u32| f64::from(to) / f64::from(from.max(1));
                [a * squeeze(w, base.0), b * squeeze(h, base.1)]
            });
            let clean = pano::clean_crop_rect_from_rgba8_alpha(rgba, w, h, on_preview)
                .and_then(|r| pano::scale_crop_rect_inwards(r, preview, base))
                .ok_or(NO_CLEAN_CROP)?;
            Some(match aspect {
                Some(aspect) => pano::shape_inside(clean, aspect),
                None => clean,
            })
        }
    })
}

pub(crate) const ALIGN_FIRST: &str = "Align the photos first.";
const PROJECT_CHANGED: &str = "The project changed in the meantime. Please try again.";

/// Set parts of the framing back to what an alignment would choose, from the
/// stored positions: one undo step.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn editor_reframe(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    parts: Vec<FramePart>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "editor_reframe",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let (project, project_dir) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let dir = session.project_path.as_deref().and_then(Path::parent);
        (
            session.project.clone(),
            dir.unwrap_or(Path::new(".")).to_path_buf(),
        )
    };
    let json = |editor: &aurastitch_core::panorama::EditorState| {
        serde_json::to_value(editor).map_err(|e| e.to_string())
    };
    let before = json(&project.editor)?;
    let editor = tauri::async_runtime::spawn_blocking(move || {
        let mut editor = project.editor.clone();
        SolvedSet::stored(&project, &project_dir)
            .and_then(|solved| solved.reframe(&mut editor, &parts))
            .map(|()| editor)
            .ok_or(ALIGN_FIRST)
    })
    .await
    .map_err(|e| format!("reframe task failed: {e}"))??;
    with_session_edit_response(&state, |session| {
        if json(&session.project.editor)? != before {
            return Err(PROJECT_CHANGED.to_string());
        }
        session.project.editor = editor;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn editor_auto_crop(
    state: tauri::State<'_, AppState>,
    fit: Option<CropFit>,
    aspect: Option<[f64; 2]>,
) -> Result<ProjectStateResponse, String> {
    let fit = fit.unwrap_or(CropFit::All);
    if aspect.is_some_and(|a| !a.iter().all(|v| v.is_finite() && (0.001..=1e6).contains(v))) {
        return Err("aspect must be two positive numbers".to_string());
    }
    let (
        project_path,
        mut project,
        prefs,
        cache_dir,
        gpu_enabled,
        gpu_device_id,
        orig_base_w,
        orig_base_h,
    ) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;

        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        let cache_dir = settings
            .preferences
            .cache_dir
            .clone()
            .or_else(|| paths::default_cache_dir().ok())
            .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            proj_path,
            project_enabled_only(&session.project),
            settings.preferences.clone(),
            cache_dir,
            gpu_enabled,
            gpu_device_id,
            session.project.editor.output_width.max(1),
            session.project.editor.output_height.max(1),
        )
    };

    // Auto-crop should ignore the current crop (analyze full base view).
    project.editor.crop_rect = None;
    apply_preview_preset(&mut project, &prefs.preview_preset);

    // Same treatment as editor_auto_center — the full stitch preview
    // runs on spawn_blocking with the UI-path try_lock policy.
    let pipeline = state.pipeline.clone();
    let gpu_diagnostics = state.gpu_diagnostics.clone();
    let bbox = tauri::async_runtime::spawn_blocking(move || {
        let mut guard = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        if guard.cache_dir() != cache_dir.as_path() {
            *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
        }
        guard.set_gpu_enabled(gpu_enabled);
        guard.set_gpu_device_id(gpu_device_id);
        let res = guard
            .stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .map_err(|e| diag_string("editor_auto_crop", e))?;
        crate::services::pipeline::record_gpu_render_diagnostics(&gpu_diagnostics, &res.run_report);
        let img = image::load_from_memory(&res.preview_png).map_err(|e| e.to_string())?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        fitted_crop(&rgba, (w, h), (orig_base_w, orig_base_h), fit, aspect)
    })
    .await
    .map_err(|e| format!("auto-crop task failed: {e}"))??;

    with_session_edit_response(&state, |session| {
        session.project.editor.crop_rect = bbox;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) fn editor_set_overlays(
    state: tauri::State<'_, AppState>,
    grid_enabled: bool,
    grid_density: u32,
    horizon_enabled: bool,
    seam_overlay_enabled: bool,
    seam_overlay_mode: String,
    mask_overlay_enabled: bool,
    exposure_overlay_enabled: bool,
    exposure_overlay_mode: String,
    ghost_overlay_enabled: bool,
    cost_overlay_enabled: bool,
    // Optional for backend compatibility with older frontends.
    parallax_overlay_enabled: Option<bool>,
    parallax_overlay_mode: Option<String>,
) -> Result<ProjectStateResponse, String> {
    let exposure_overlay_mode = match exposure_overlay_mode.trim().to_ascii_lowercase().as_str() {
        "" | "ev" => "ev".to_string(),
        "rgb" | "gain_rgb" => "rgb".to_string(),
        other => {
            tracing::warn!(
                "unknown exposure_overlay_mode='{}', defaulting to ev",
                other
            );
            "ev".to_string()
        }
    };

    let parallax_overlay_mode = match parallax_overlay_mode
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "" | "axis" => "axis".to_string(),
        "confidence" | "conf" => "confidence".to_string(),
        "stress" => "stress".to_string(),
        other => {
            tracing::warn!(
                "unknown parallax_overlay_mode='{}', defaulting to axis",
                other
            );
            "axis".to_string()
        }
    };

    with_session_edit_response(&state, |session| {
        session.project.editor_ui.overlays.grid_enabled = grid_enabled;
        session.project.editor_ui.overlays.grid_density = grid_density.max(1);
        session.project.editor_ui.overlays.horizon_enabled = horizon_enabled;
        session.project.editor_ui.overlays.seam_overlay_enabled = seam_overlay_enabled;
        session.project.editor_ui.overlays.seam_overlay_mode = seam_overlay_mode;
        session.project.editor_ui.overlays.mask_overlay_enabled = mask_overlay_enabled;
        session.project.editor_ui.overlays.exposure_overlay_enabled = exposure_overlay_enabled;
        session.project.editor_ui.overlays.exposure_overlay_mode = exposure_overlay_mode;
        session.project.editor_ui.overlays.ghost_overlay_enabled = ghost_overlay_enabled;
        session.project.editor_ui.overlays.cost_overlay_enabled = cost_overlay_enabled;
        session.project.editor_ui.overlays.parallax_overlay_enabled =
            parallax_overlay_enabled.unwrap_or(false);
        session.project.editor_ui.overlays.parallax_overlay_mode = parallax_overlay_mode;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_detail_viewer(
    state: tauri::State<'_, AppState>,
    mode: Option<String>,
    zoom: Option<f32>,
    source_image_id: Option<u32>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        if let Some(m) = mode {
            session.project.editor_ui.detail_viewer.mode =
                match m.trim().to_ascii_lowercase().as_str() {
                    "zoom" => aurastitch_project::DetailViewerModeV1::Zoom,
                    "perspective" => aurastitch_project::DetailViewerModeV1::Perspective,
                    other => return Err(format!("unknown detail viewer mode: {other}")),
                };
        }
        if let Some(z) = zoom {
            if !z.is_finite() || z <= 0.0 {
                return Err("zoom must be finite and > 0".to_string());
            }
            session.project.editor_ui.detail_viewer.zoom = z;
        }
        session.project.editor_ui.detail_viewer.source_image_id = source_image_id;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_set_post_process_preview_mode(
    state: tauri::State<'_, AppState>,
    preview_mode: String,
) -> Result<ProjectStateResponse, String> {
    let preview_mode = match preview_mode.trim().to_ascii_lowercase().as_str() {
        "display_referred" | "display" | "ldr" => {
            aurastitch_project::EditorPreviewModeV1::DisplayReferred
        }
        "true_hdr" | "hdr" => aurastitch_project::EditorPreviewModeV1::TrueHdr,
        other => return Err(format!("unknown editor preview mode: {other}")),
    };
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    session.editor_preview_mode = preview_mode;
    drop(session);
    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_apply_white_balance_dropper(
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
) -> Result<ProjectStateResponse, String> {
    let (project_path, project, cache_dir, gpu_enabled, gpu_device_id) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        let cache_dir = settings
            .preferences
            .cache_dir
            .clone()
            .or_else(|| paths::default_cache_dir().ok())
            .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            proj_path,
            project_enabled_only(&session.project),
            cache_dir,
            gpu_enabled,
            gpu_device_id,
        )
    };
    let sample = {
        // The sample render acquires the shared pipeline and runs a mini
        // final render, so it goes to spawn_blocking with the try_lock policy.
        let pipeline = state.pipeline.clone();
        let project_path = project_path.clone();
        let project = project.clone();
        let cache_dir = cache_dir.clone();
        tauri::async_runtime::spawn_blocking(move || {
            sample_linear_output_rgb(
                &pipeline,
                &project_path,
                &project,
                u,
                v,
                POST_PROCESS_SAMPLE_WINDOW,
                &cache_dir,
                gpu_enabled,
                gpu_device_id,
            )
        })
        .await
        .map_err(|e| format!("white balance sample task failed: {e}"))??
    };
    let current = aurastitch_core::photometric::white_balance::WhiteBalanceParams {
        kelvin: project.photometric.wb_kelvin,
        tint: project.photometric.wb_tint,
    };
    let estimated =
        aurastitch_core::photometric::white_balance::estimate_white_balance_from_neutral_sample(
            current, sample,
        )
        .ok_or_else(|| "unable to estimate white balance from sampled region".to_string())?;

    with_session_edit_response(&state, |session| {
        session.project.photometric.wb_kelvin = estimated.kelvin;
        session.project.photometric.wb_tint = estimated.tint;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_apply_hdr_exposure_dropper(
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
    target_mode: Option<String>,
    target_level: Option<f32>,
) -> Result<ProjectStateResponse, String> {
    let mode = match target_mode
        .as_deref()
        .unwrap_or("mid_gray")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "mid_gray" | "gray" | "grey" => aurastitch_core::hdr::HdrExposureDropperMode::MidGray,
        "highlight" | "max" => aurastitch_core::hdr::HdrExposureDropperMode::Highlight,
        other => return Err(format!("unknown hdr exposure dropper mode: {other}")),
    };
    let default_target = match mode {
        aurastitch_core::hdr::HdrExposureDropperMode::MidGray => 0.18,
        aurastitch_core::hdr::HdrExposureDropperMode::Highlight => 1.0,
    };
    let target_level = target_level.unwrap_or(default_target);

    let (project_path, project, cache_dir, gpu_enabled, gpu_device_id) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        let cache_dir = settings
            .preferences
            .cache_dir
            .clone()
            .or_else(|| paths::default_cache_dir().ok())
            .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            proj_path,
            project_enabled_only(&session.project),
            cache_dir,
            gpu_enabled,
            gpu_device_id,
        )
    };
    if project.photometric.hdr_workflow != aurastitch_core::hdr::HdrWorkflow::MergeToHdr {
        return Err("HDR exposure dropper requires Merge To HDR workflow".to_string());
    }
    let sample = {
        // Spawn_blocking + try_lock pipeline (see the WB dropper).
        let pipeline = state.pipeline.clone();
        let project_path = project_path.clone();
        let project = project.clone();
        let cache_dir = cache_dir.clone();
        tauri::async_runtime::spawn_blocking(move || {
            sample_linear_output_rgb(
                &pipeline,
                &project_path,
                &project,
                u,
                v,
                POST_PROCESS_SAMPLE_WINDOW,
                &cache_dir,
                gpu_enabled,
                gpu_device_id,
            )
        })
        .await
        .map_err(|e| format!("hdr exposure sample task failed: {e}"))??
    };
    let delta_ev = aurastitch_core::hdr::hdr_exposure_delta_for_target(sample, mode, target_level)
        .ok_or_else(|| "unable to compute HDR exposure from sampled region".to_string())?;
    let current_exposure = project.photometric.tonemap.sanitized().exposure;
    let new_exposure = (current_exposure + delta_ev).clamp(
        aurastitch_core::hdr::ToneMapParams::EXPOSURE_MIN,
        aurastitch_core::hdr::ToneMapParams::EXPOSURE_MAX,
    );

    with_session_edit_response(&state, |session| {
        session.project.photometric.tonemap.exposure = new_exposure;
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn planar_fit_canvas_to_bounds(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    let (project_path, project) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (proj_path, session.project.clone())
    };

    if project.stitch_mode != aurastitch_core::types::StitchMode::PlanarMosaic {
        return Err("planar_fit_canvas_to_bounds requires stitch_mode=planar_mosaic".to_string());
    }

    // Operate on enabled-only view (matches preview/final behavior).
    let (enabled_project, _old_to_new, _new_to_old) = project_enabled_only_with_mapping(&project);
    // Image loading + full correspondence detection (feature extraction
    // and matching) are long CPU/IO work — run them on spawn_blocking.
    let enabled_for_blocking = enabled_project.clone();
    let project_path_blocking = project_path.clone();
    let (out_w, out_h) = tauri::async_runtime::spawn_blocking(move || {
        let project_dir = project_path_blocking
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let (images, masks, _sensor_clip_levels) =
            aurastitch_pipeline::load_images_and_masks(&project_dir, &enabled_for_blocking)
                .map_err(|e| diag_string("planar_fit_canvas_to_bounds:load_images_and_masks", e))?;
        let sizes: Vec<(u32, u32)> = images.iter().map(|im| im.dimensions()).collect();

        let (pairs, used_manual) =
            collect_planar_correspondences_for_project(&enabled_for_blocking, &images, &masks)
                .map_err(|e| diag_string("planar_fit_canvas_to_bounds:correspondences", e))?;
        if pairs.is_empty() {
            return Err(
                "no correspondences available (add control points or run auto alignment)"
                    .to_string(),
            );
        }

        let mut ransac = aurastitch_core::mosaic::PlanarRansacConfigV1::default();
        if used_manual {
            ransac.min_inliers = match enabled_for_blocking.planar.transform_model {
                aurastitch_core::types::PlanarTransformModel::Affine => 3,
                aurastitch_core::types::PlanarTransformModel::Homography => 4,
            };
        }
        let pair_transforms = aurastitch_core::mosaic::estimate_planar_pair_transforms(
            enabled_for_blocking.planar.transform_model,
            &pairs,
            ransac,
        );

        let ref_id = enabled_for_blocking.planar.reference_image_id.unwrap_or(0);
        let sol = aurastitch_core::mosaic::solve_planar_mosaic_v1(&sizes, ref_id, &pair_transforms)
            .map_err(|e| format!("planar solve failed: {e}"))?;
        Ok::<_, String>((
            sol.bounds.width_ceil().max(1),
            sol.bounds.height_ceil().max(1),
        ))
    })
    .await
    .map_err(|e| format!("planar fit task failed: {e}"))??;

    with_session_edit_response(&state, |session| {
        // Keep this update scoped to planar mode only.
        if session.project.stitch_mode != aurastitch_core::types::StitchMode::PlanarMosaic {
            return Err("project is not in planar/mosaic mode".to_string());
        }
        session.project.editor.output_width = out_w;
        session.project.editor.output_height = out_h;
        session.project.editor.crop_rect = None;
        session.dirty = true;
        Ok(())
    })
}
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn editor_render_preview(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    max_dimension: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    editor_render_preview_inner(window, state, max_dimension).await
}

/// Read exposure: solved photometric gains + the SeamMap label
/// map from the last `editor_render_preview` run, each as long as the project
/// still is what it was solved for. Read-only; the live PE
/// renderer falls back to project overrides (gains) / footprint boundaries
/// (seams) when fields are absent — with documented fallbacks
/// §4/§7.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn editor_get_render_extras(
    state: tauri::State<'_, AppState>,
) -> Result<Option<crate::RenderExtrasSnapshot>, String> {
    editor_get_render_extras_inner(&state)
}

pub(crate) fn editor_get_render_extras_inner(
    state: &AppState,
) -> Result<Option<crate::RenderExtrasSnapshot>, String> {
    use crate::services::preview::{render_extras_keys, session_project_path};
    let extras = state
        .render_extras
        .lock()
        .map_err(|_| "render extras lock poisoned".to_string())?
        .clone();
    let Some(mut extras) = extras else {
        return Ok(None);
    };
    let keys = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        render_extras_keys(&session_project_path(&session), &session.project)
    };
    if extras.keys.gains != keys.gains {
        return Ok(None);
    }
    if extras.keys.seam != keys.seam {
        extras.seam = None;
    }
    Ok(Some(extras))
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn detail_view_render(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
    patch_w: u32,
    patch_h: u32,
    mode: String,
    zoom: f32,
    preferred_source_id: Option<u32>,
    stitched: Option<bool>,
) -> Result<tauri::ipc::Response, String> {
    detail_view_render_inner(
        window,
        state,
        u,
        v,
        patch_w,
        patch_h,
        mode,
        zoom,
        preferred_source_id,
        stitched,
    )
    .await
}

#[derive(Debug, Serialize)]
pub(crate) struct DetailViewSnapshotResponse {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) path: String,
}

/// `detail_view_save_snapshot` — write the Detail Viewer's current
/// native-resolution patch to a PNG. Same render core as the live
/// `detail_view_render` IPC (services::preview::detail_view_render_png) minus
/// the monitor-preview compensation: the snapshot is the render itself.
/// `out_path` comes from the frontend save dialog and is admitted through the
/// typed save-path intake (`paths::user_picked_save_path`), like the other
/// FilesystemExport commands.
#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn detail_view_save_snapshot(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
    patch_w: u32,
    patch_h: u32,
    mode: String,
    zoom: f32,
    preferred_source_id: Option<u32>,
    stitched: Option<bool>,
    out_path: String,
) -> Result<DetailViewSnapshotResponse, String> {
    ipc::authorize_in_window(
        "detail_view_save_snapshot",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let out_path = paths::user_picked_save_path(&out_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let mode = match mode.trim().to_ascii_lowercase().as_str() {
        "zoom" => aurastitch_project::DetailViewerModeV1::Zoom,
        "perspective" => aurastitch_project::DetailViewerModeV1::Perspective,
        other => return Err(format!("unknown mode: {other}")),
    };
    // Was a sync command — the detail render (pipeline mutex + source
    // decode) ran on the main thread. Same blocking core as the live IPC,
    // now on spawn_blocking with the UI-path try_lock policy.
    let pipeline = state.pipeline.clone();
    let settings = state.settings.clone();
    let session = state.session.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        detail_view_render_blocking(
            pipeline,
            settings,
            session,
            u,
            v,
            patch_w,
            patch_h,
            mode,
            zoom,
            preferred_source_id,
            stitched.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| format!("detail view snapshot task failed: {e}"))??;
    let out_path_display = out_path.display().to_string();
    let out_path_display_for_log = out_path_display.clone();
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::write(&out_path, &res.png)
            .map_err(|e| format!("write {out_path_display_for_log}: {e}"))
    })
    .await
    .map_err(|e| format!("detail view snapshot task failed: {e}"))??;
    Ok(DetailViewSnapshotResponse {
        width: res.width,
        height: res.height,
        path: out_path_display,
    })
}

#[derive(Debug, Serialize)]
pub(crate) struct PixelColorSampleResponse {
    /// 8-bit display values (the float sample clamped into 0..=255).
    pub(crate) rgb8: [u8; 3],
    /// Float32 sample in the render's own space — the same values the
    /// white-balance / HDR exposure droppers consume.
    pub(crate) rgb_f32: [f32; 3],
    /// Normalized output coordinates echoed back.
    pub(crate) u: f64,
    pub(crate) v: f64,
    /// Base-canvas pixel the sample window was centered on (the coordinate
    /// space of crop/canvas UI).
    pub(crate) x_base: u32,
    pub(crate) y_base: u32,
    /// Which preview the values refer to: "display_referred" or "true_hdr"
    /// (the session's current post-process preview mode).
    pub(crate) preview_mode: String,
}

/// `sample_pixel_color` — the Color sampler: report the pixel
/// values under a canvas point without mutating anything (unlike the WB/HDR
/// droppers, which apply and stay silent). Uses the droppers' rendered-output
/// sampling path (`sample_linear_output_rgb`) with the session's current
/// post-process preview mode applied, and labels the readout with that mode.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn sample_pixel_color(
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
) -> Result<PixelColorSampleResponse, String> {
    if !u.is_finite() || !v.is_finite() || !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return Err("u/v must be finite and within [0, 1]".to_string());
    }
    let (project_path, project, preview_mode, cache_dir, gpu_enabled, gpu_device_id) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        let cache_dir = settings
            .preferences
            .cache_dir
            .clone()
            .or_else(|| paths::default_cache_dir().ok())
            .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            proj_path,
            crate::services::preview::project_with_preview_mode(
                project_enabled_only(&session.project),
                session.editor_preview_mode,
            ),
            session.editor_preview_mode,
            cache_dir,
            gpu_enabled,
            gpu_device_id,
        )
    };
    let sample = {
        // Spawn_blocking + try_lock pipeline (see the WB dropper).
        let pipeline = state.pipeline.clone();
        let project_path = project_path.clone();
        let project = project.clone();
        let cache_dir = cache_dir.clone();
        tauri::async_runtime::spawn_blocking(move || {
            sample_linear_output_rgb(
                &pipeline,
                &project_path,
                &project,
                u,
                v,
                POST_PROCESS_SAMPLE_WINDOW,
                &cache_dir,
                gpu_enabled,
                gpu_device_id,
            )
        })
        .await
        .map_err(|e| format!("pixel sample task failed: {e}"))??
    };
    let (x_base, y_base) = output_uv_to_base_pixel(&project.editor, u, v);
    Ok(PixelColorSampleResponse {
        rgb8: [
            (sample[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (sample[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (sample[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        ],
        rgb_f32: sample,
        u,
        v,
        x_base,
        y_base,
        preview_mode: match preview_mode {
            aurastitch_project::EditorPreviewModeV1::TrueHdr => "true_hdr".to_string(),
            aurastitch_project::EditorPreviewModeV1::DisplayReferred => {
                "display_referred".to_string()
            }
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;

    #[test]
    fn an_automatic_crop_fits_everything_or_only_the_clean_part() {
        // Covered: columns 2..18 of 20, but the top row only from 10 on.
        let (w, h) = (20u32, 10u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in if y == 0 { 10..18 } else { 2..18 } {
                rgba[((y * w + x) * 4 + 3) as usize] = 255;
            }
        }
        let crop = |fit, aspect| fitted_crop(&rgba, (w, h), (200, 100), fit, aspect);
        let all = crop(CropFit::All, None).unwrap().unwrap();
        assert_eq!((all.x, all.y, all.width, all.height), (20, 0, 160, 100));
        let clean = crop(CropFit::Clean, None).unwrap().unwrap();
        // Row 1 on, a preview pixel inside the covered part.
        assert_eq!((clean.x, clean.width), (30, 140));
        assert_eq!((clean.y, clean.height), (20, 80));
        let square = crop(CropFit::Clean, Some([1.0, 1.0])).unwrap().unwrap();
        assert_eq!(square.width, square.height);
        assert!(square.x >= clean.x && square.x + square.width <= clean.x + clean.width);
        let empty = vec![0u8; rgba.len()];
        assert_eq!(
            fitted_crop(&empty, (w, h), (200, 100), CropFit::Clean, None),
            Err(NO_CLEAN_CROP.to_string())
        );
        assert_eq!(
            fitted_crop(&empty, (w, h), (200, 100), CropFit::All, None),
            Ok(None)
        );
    }

    #[test]
    fn cropped_output_resize_keeps_requested_dimensions_and_base_limit() {
        let crop = aurastitch_core::panorama::CropRect {
            x: 2000,
            y: 0,
            width: 5714,
            height: 5049,
        };
        let (w, h, result) = resized_output(10098, 5049, Some(crop), 2343, 2070, true);
        let result = result.unwrap();
        assert_eq!((result.width, result.height), (2343, 2070));
        assert_eq!((w, h), (4141, 2070));
        assert!(result.x + result.width <= w);
        let (w, _, result) = resized_output(10098, 5049, Some(crop), 10000, 2070, true);
        assert_eq!(w, 16384);
        assert!(result.unwrap().width < 10000);
        let (w, h, result) = resized_output(10098, 5049, Some(crop), 2343, 2070, false);
        assert_eq!((w, h), (2343, 2070));
        assert!(result.unwrap().width < 2343);
    }

    /// Regression: the color-sampler / dropper core (`sample_linear_output_rgb`,
    /// a mini final render under the pipeline mutex) reports the busy error
    /// instead of parking when a job holds the pipeline. The try_lock fires
    /// before any project work, so the blank project never reaches a render.
    #[test]
    fn sample_linear_output_rgb_reports_busy_while_pipeline_held() {
        let dir = tempfile::tempdir().unwrap();
        let pipeline = std::sync::Arc::new(std::sync::Mutex::new(
            aurastitch_pipeline::Pipeline::new(dir.path().join("cache")),
        ));
        let project = blank_project();
        let project_path = dir.path().join("p.json");

        let job_guard = pipeline.lock().unwrap();
        let err = sample_linear_output_rgb(
            &pipeline,
            &project_path,
            &project,
            0.5,
            0.5,
            POST_PROCESS_SAMPLE_WINDOW,
            &dir.path().join("cache"),
            false,
            None,
        )
        .expect_err("held pipeline must surface the busy error");
        drop(job_guard);
        assert_eq!(
            err,
            crate::services::pipeline::PIPELINE_BUSY_ERROR,
            "the dropper path must fail fast with the busy error"
        );

        // Released: the try_lock succeeds (the sample render then fails on
        // the empty project, proving the lock path is no longer the failure).
        let err_after = sample_linear_output_rgb(
            &pipeline,
            &project_path,
            &project,
            0.5,
            0.5,
            POST_PROCESS_SAMPLE_WINDOW,
            &dir.path().join("cache"),
            false,
            None,
        )
        .unwrap_err();
        assert_ne!(
            err_after,
            crate::services::pipeline::PIPELINE_BUSY_ERROR,
            "after release the busy error must be gone"
        );
    }

    /// Regression: the detail-view render core (used by the live IPC and
    /// the snapshot export) reports the busy error instead of parking when a
    /// job holds the pipeline mutex.
    #[test]
    fn detail_view_render_blocking_reports_busy_while_pipeline_held() {
        let dir = tempfile::tempdir().unwrap();
        let pipeline = std::sync::Arc::new(std::sync::Mutex::new(
            aurastitch_pipeline::Pipeline::new(dir.path().join("cache")),
        ));
        let settings = std::sync::Arc::new(std::sync::Mutex::new(
            crate::settings::UserSettingsV1::default(),
        ));
        let session = std::sync::Arc::new(std::sync::Mutex::new(crate::SessionState {
            project_path: None,
            project: blank_project(),
            editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
            dirty: false,
            undo: crate::undo::UndoStack::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        }));

        let job_guard = pipeline.lock().unwrap();
        let err = crate::services::preview::detail_view_render_blocking(
            pipeline.clone(),
            settings.clone(),
            session.clone(),
            0.5,
            0.5,
            32,
            32,
            aurastitch_project::DetailViewerModeV1::Zoom,
            1.0,
            None,
            false,
        )
        .expect_err("held pipeline must surface the busy error");
        drop(job_guard);
        assert_eq!(err, crate::services::pipeline::PIPELINE_BUSY_ERROR);
    }

    #[test]
    fn output_uv_to_base_pixel_honors_crop_offsets() {
        let mut editor = aurastitch_core::panorama::EditorState {
            output_width: 100,
            output_height: 50,
            ..Default::default()
        };
        editor.crop_rect = Some(aurastitch_core::panorama::CropRect {
            x: 10,
            y: 5,
            width: 20,
            height: 10,
        });
        assert_eq!(output_uv_to_base_pixel(&editor, 0.5, 0.5), (20, 10));
    }
    #[test]
    fn build_post_process_sample_project_clamps_window_to_editor_base() {
        let mut project = blank_project();
        project.editor.output_width = 8;
        project.editor.output_height = 6;
        let sampled = build_post_process_sample_project(&project, 7, 5, 9);
        let crop = sampled.editor.crop_rect.unwrap();
        assert!(crop.width > 0 && crop.width <= 6);
        assert!(crop.height > 0 && crop.height <= 6);
        assert!(crop.x + crop.width <= 8);
        assert!(crop.y + crop.height <= 6);
    }

    #[test]
    fn build_post_process_sample_project_forces_linear_hdr_sampling() {
        let sampled = build_post_process_sample_project(&blank_project(), 10, 12, 9);
        assert_eq!(sampled.output.format, "exr");
        assert_eq!(sampled.output.hdr_profile.as_deref(), Some("linear"));
        assert_eq!(sampled.output.ldr_profile.as_deref(), Some("linear"));
    }
}
