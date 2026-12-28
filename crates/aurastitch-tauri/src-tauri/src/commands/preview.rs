//! Preview encoding commands: stitch preview, per-image and by-id image
//! previews, the standalone GPU preview launcher, and image dimension /
//! embedded-metadata summary queries.

use serde::Serialize;

use image::GenericImageView as _;
use std::path::{Path, PathBuf};

use crate::commands::metadata::{metadata_fix_summary, MetadataFixSummaryResponse};
use crate::ipc;
use crate::paths;
use crate::services::diag::diag_string;
use crate::services::preview::{
    encode_image_preview_frame_bytes, encode_png, StitchPreviewResponse,
};

#[derive(Debug, Serialize)]
pub(crate) struct ImageDimensionsResponse {
    width: u32,
    height: u32,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn load_image_preview_by_id(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    max_dimension: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    // Scope the guard: it must not live across the await below (Send bound).
    let path = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let img_info = session
            .project
            .images
            .get(image_id as usize)
            .ok_or_else(|| format!("invalid image_id: {image_id}"))?;
        img_info.image.path.clone()
    };
    load_image_preview(path.display().to_string(), max_dimension).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn stitch_preview(
    state: tauri::State<'_, AppState>,
    inputs: Vec<String>,
    preview_max_dimension: Option<u32>,
    control_points_json: Option<String>,
    allow_fisheye: Option<bool>,
) -> Result<StitchPreviewResponse, String> {
    let inputs: Vec<PathBuf> = inputs.into_iter().map(PathBuf::from).collect();
    // Build the cheap session params here, then run the heavy
    // stitch_images_mock_only + encode + persist half on spawn_blocking so a long
    // preview cannot park a Tokio worker (or the main thread).
    let params = crate::services::preview::build_stitch_preview_params(
        &state,
        preview_max_dimension,
        control_points_json,
        allow_fisheye.unwrap_or(false),
    )?;
    let legacy = state.legacy.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::services::preview::run_stitch_preview_blocking(legacy, inputs, params)
    })
    .await
    .map_err(|e| format!("stitch preview task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn load_image_preview(
    path: String,
    max_dimension: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    // Same intake contract as the other path-taking commands: reject
    // URL-like input and require an existing file (canonicalized).
    let path = paths::user_picked_existing_file(&path).map_err(|e| e.to_string())?;
    let path = path.into_path_buf();

    // RAW/JPEG decode + resize + PNG encode are long CPU/IO work — run
    // them on spawn_blocking so a burst of thumbnails cannot park every
    // Tokio worker.
    tauri::async_runtime::spawn_blocking(move || {
        // Display-ready decode: DNG/RAW sources come back as sRGB-encoded
        // thumbnails instead of being rejected by the raster-only loader.
        let img = aurastitch_core::input::load_display_image(&path)
            .map_err(|e| diag_string("load_image_preview", anyhow::Error::new(e)))?;
        let (original_width, original_height) = img.dimensions();

        // Bound the preview to a sane size band regardless of what the UI asks for.
        let max_dimension = max_dimension.unwrap_or(1024).clamp(16, 4096);
        let img = if original_width > max_dimension || original_height > max_dimension {
            img.resize(
                max_dimension,
                max_dimension,
                image::imageops::FilterType::Triangle,
            )
        } else {
            img
        };
        let (preview_width, preview_height) = img.dimensions();

        let png = encode_png(&img)?;

        Ok(tauri::ipc::Response::new(encode_image_preview_frame_bytes(
            &png,
            original_width,
            original_height,
            preview_width,
            preview_height,
        )))
    })
    .await
    .map_err(|e| format!("image preview task failed: {e}"))?
}

/// Warped per-image thumbnail (spike outcome (b)):
/// preview-only inverse warp of ONE source image at thumbnail size. The
/// output canvas spans the image's spherical footprint (lon/lat window
/// derived from the effective focal length), so the thumb shows the image as
/// it sits in the panorama — roll tilts it, wide lenses curve the frame, and
/// directions the source cannot see stay transparent (the UI draws the
/// checkerboard behind). No pipeline involvement, no final-render surface,
/// no render defaults touched.
///
/// Pose resolution: the solved `camera_solution` pose when one exists;
/// otherwise (pre-align, the Source Images / Project Assistant thumbnail
/// case) a deterministic fallback pose synthesized from the project's
/// current lens assumption — identity rotation plus the image's lens group
/// `LensParams` (or the FOV heuristic focal when the image has no lens
/// group). The rendered thumb is cached in-process, keyed on the source
/// path, its size and modification time, thumb size and the effective pose
/// (which embeds the lens state), so a lens edit or a replaced file
/// invalidates it by changing the key.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn image_render_warped_thumb(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    max_dimension: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    // Scope the guards: nothing project-owned lives across the decode below.
    let (path, pose) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let img_info = session
            .project
            .images
            .get(image_id as usize)
            .ok_or_else(|| format!("invalid image_id: {image_id}"))?;
        let path = img_info.image.path.clone();
        let pose = match session
            .project
            .camera_solution
            .as_ref()
            .and_then(|solution| solution.poses.get(&image_id))
        {
            Some(pose) => pose.clone(),
            None => {
                // Cheap header read for the footprint heuristic; the full
                // decode happens below only on a cache miss.
                // RAW-aware dimensions (image::image_dimensions rejects .dng).
                let (src_w, src_h) =
                    aurastitch_core::input::load_image_dimensions(&path).unwrap_or((0, 0));
                fallback_pose_for_image(&session.project, image_id, src_w, src_h)
            }
        };
        (path, pose)
    };

    let max_dimension = max_dimension.unwrap_or(160);
    let cache_key = format!(
        "{}|{:?}|{max_dimension}|{:?}|{:?}|{:?}",
        path.display(),
        aurastitch_project::file_stamp(&path),
        pose.rotation,
        pose.focal_length_px,
        pose.lens
    );
    if let Some(cached) = state
        .thumb_cache
        .lock()
        .map_err(|_| "thumb cache lock poisoned")?
        .get(&cache_key)
    {
        return Ok(tauri::ipc::Response::new(cached.clone()));
    }

    // On a cache miss this full-decodes the source (RAW included) and
    // inverse-warps it — long CPU/IO work on spawn_blocking so a 50-image
    // thumbnail grid cannot park every Tokio worker. The cache get/insert
    // stay on the async worker (cheap map ops).
    let frame = tauri::async_runtime::spawn_blocking(move || {
        let src = aurastitch_core::input::load_display_image(&path)
            .map_err(|e| diag_string("image_render_warped_thumb", anyhow::Error::new(e)))?;
        let src = src.to_rgba8();
        let out = render_warped_thumb_rgba(&pose, &src, max_dimension);

        let (thumb_w, thumb_h) = out.dimensions();
        let png = encode_png(&image::DynamicImage::ImageRgba8(out))?;
        Ok::<Vec<u8>, String>(encode_image_preview_frame_bytes(
            &png, thumb_w, thumb_h, thumb_w, thumb_h,
        ))
    })
    .await
    .map_err(|e| format!("warped thumbnail task failed: {e}"))??;
    state
        .thumb_cache
        .lock()
        .map_err(|_| "thumb cache lock poisoned")?
        .insert(cache_key, frame.clone());
    Ok(tauri::ipc::Response::new(frame))
}

/// Deterministic pre-align pose: identity rotation + the image's lens-group
/// `LensParams` (the project's current lens assumption), or the FOV
/// heuristic focal when there is no group. Distortion params ride along so
/// strong-lens sources show their projected curvature before any solve.
fn fallback_pose_for_image(
    project: &aurastitch_project::AuraProjectV1,
    image_id: u32,
    src_w: u32,
    src_h: u32,
) -> aurastitch_core::types::CameraPose {
    let img = project.images.get(image_id as usize);
    let group = img.and_then(|img| {
        let gid = img.lens_group_id.as_ref()?;
        project.lens_groups.iter().find(|g| &g.id == gid)
    });
    let rotation = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    match group {
        Some(group) => {
            let mut pose = aurastitch_core::types::CameraPose {
                rotation,
                focal_length_px: group.params.fx,
                lens: Some(group.params),
                ca: None,
                translation: None,
            };
            if !(pose.focal_length_px.is_finite() && pose.focal_length_px > 0.0) {
                pose.focal_length_px = 1.0;
            }
            pose
        }
        None => {
            // FOV heuristic consistent with the solver's initial-focal seed
            // (max dimension * 0.8); exact size only scales the footprint.
            let focal = ((src_w.max(src_h) as f64) * 0.8).max(1.0);
            aurastitch_core::types::CameraPose {
                rotation,
                focal_length_px: focal,
                lens: None,
                ca: None,
                translation: None,
            }
        }
    }
}

/// Inverse-warp `src` into its spherical footprint at thumbnail size
/// (pure function over the pose + source pixels; unit-tested below).
fn render_warped_thumb_rgba(
    pose: &aurastitch_core::types::CameraPose,
    src: &image::RgbaImage,
    max_dimension: u32,
) -> image::RgbaImage {
    let (src_w, src_h) = src.dimensions();

    // Effective pinhole focal the warp projection will read (lens.fx when a
    // lens is attached, mirroring project_world_dir_to_pixel).
    let focal_px = pose
        .lens
        .as_ref()
        .map(|l| l.fx)
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(pose.focal_length_px);
    let focal_px = if focal_px.is_finite() && focal_px > 0.0 {
        focal_px
    } else {
        // Degenerate pose data: fall back to a flat copy-shaped footprint.
        ((src_w.max(src_h) as f64) * 0.8).max(1.0)
    };

    // Spherical window spanning the image's angular footprint, padded 6% so
    // the frame sits inset on the checkerboard as in the finished output (and
    // edge bearings never land exactly on the projection boundary).
    const FOOTPRINT_MARGIN: f64 = 1.06;
    let hfov = FOOTPRINT_MARGIN * 2.0 * ((src_w.max(2) - 1) as f64 / 2.0 / focal_px).atan();
    let vfov = FOOTPRINT_MARGIN * 2.0 * ((src_h.max(2) - 1) as f64 / 2.0 / focal_px).atan();

    let thumb_w = max_dimension.clamp(16, 512);
    let thumb_h = if hfov <= 1e-9 {
        8
    } else {
        ((thumb_w as f64) * (vfov / hfov)).round().clamp(8.0, 512.0) as u32
    };

    let rot = aurastitch_core::render::camera_rotation_matrix(pose);
    let mut out = image::RgbaImage::new(thumb_w, thumb_h);
    for y in 0..thumb_h {
        let lat = (0.5 - (y as f64) / ((thumb_h.max(2) - 1) as f64)) * vfov;
        let (sin_lat, cos_lat) = lat.sin_cos();
        for x in 0..thumb_w {
            let lon = ((x as f64) / ((thumb_w.max(2) - 1) as f64) - 0.5) * hfov;
            let (sin_lon, cos_lon) = lon.sin_cos();
            // Camera-local bearing for this canvas pixel, rotated into world
            // by the pose (source_pixel_for_world_dir maps world -> image).
            let local = [cos_lat * sin_lon, sin_lat, cos_lat * cos_lon];
            let wdir: [f64; 3] = {
                let (lx, ly, lz) = (local[0], local[1], local[2]);
                [
                    rot[(0, 0)] * lx + rot[(0, 1)] * ly + rot[(0, 2)] * lz,
                    rot[(1, 0)] * lx + rot[(1, 1)] * ly + rot[(1, 2)] * lz,
                    rot[(2, 0)] * lx + rot[(2, 1)] * ly + rot[(2, 2)] * lz,
                ]
            };
            let pixel = match aurastitch_core::render::source_pixel_for_world_dir(
                pose, src_w, src_h, wdir, "z",
            ) {
                Some((sx, sy)) => {
                    let [r, g, b] = aurastitch_core::render::sample_bilinear_rgba8(src, sx, sy);
                    image::Rgba([r as u8, g as u8, b as u8, 255])
                }
                None => image::Rgba([0, 0, 0, 0]),
            };
            out.put_pixel(x, y, pixel);
        }
    }
    out
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn open_gpu_preview(window: tauri::Window, preview_path: String) -> Result<(), String> {
    ipc::authorize_in_window(
        "open_gpu_preview",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let preview_path = PathBuf::from(preview_path);
    open_gpu_preview_inner(&preview_path)
}

fn open_gpu_preview_inner(preview_path: &Path) -> Result<(), String> {
    if !preview_path.is_file() {
        return Err(format!(
            "preview file not found: {}",
            preview_path.display()
        ));
    }
    let bin = resolve_wgpu_preview_binary()?;
    spawn_wgpu_preview(&bin, preview_path)
}

fn resolve_wgpu_preview_binary() -> Result<PathBuf, String> {
    if let Ok(p) = std::env::var("AURASTITCH_WGPU_PREVIEW_BIN") {
        let bin = PathBuf::from(p);
        if bin.is_file() {
            return Ok(bin);
        }
        return Err(format!(
            "AURASTITCH_WGPU_PREVIEW_BIN is not a file: {}",
            bin.display()
        ));
    }

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let Some(dir) = exe.parent() else {
        return Err("cannot resolve current executable directory".to_string());
    };

    let mut candidate = dir.join("aurastitch-wgpu-preview");
    if cfg!(windows) {
        candidate.set_extension("exe");
    }
    if candidate.is_file() {
        return Ok(candidate);
    }

    Err("could not find aurastitch-wgpu-preview; build it with `cargo build -p aurastitch-wgpu-preview --features wgpu` or set AURASTITCH_WGPU_PREVIEW_BIN".to_string())
}

fn spawn_wgpu_preview(bin: &Path, preview_path: &Path) -> Result<(), String> {
    let mut child = std::process::Command::new(bin)
        .arg("preview")
        .arg("--image")
        .arg(preview_path)
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", bin.display()))?;

    // Avoid leaving zombies on Unix by reaping the child in a background thread.
    std::thread::spawn(move || {
        let _ = child.wait();
    });

    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn image_dimensions(
    window: tauri::Window,
    path: String,
) -> Result<ImageDimensionsResponse, String> {
    ipc::authorize_in_window(
        "image_dimensions",
        ipc::CommandCapability::AppRead,
        window.label(),
    )?;
    let path = PathBuf::from(path);
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }
    let (w, h) = aurastitch_core::input::load_image_dimensions(&path).map_err(|e| e.to_string())?;
    Ok(ImageDimensionsResponse {
        width: w,
        height: h,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn image_embedded_metadata_summary(
    window: tauri::Window,
    path: String,
) -> Result<MetadataFixSummaryResponse, String> {
    ipc::authorize_in_window(
        "image_embedded_metadata_summary",
        ipc::CommandCapability::AppRead,
        window.label(),
    )?;
    let path = PathBuf::from(path);
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }

    match aurastitch_core::export::metadata::read_embedded_metadata(&path) {
        Ok(meta) => Ok(metadata_fix_summary(&meta, meta.photosphere_equirect())),
        Err(_) => {
            let (width, height) =
                aurastitch_core::input::load_image_dimensions(&path).map_err(|e| e.to_string())?;
            Ok(MetadataFixSummaryResponse {
                format: "unknown".to_string(),
                image_width: Some(width),
                image_height: Some(height),
                photosphere_equirect: false,
                gps: None,
                heading_deg: None,
                pitch_deg: None,
                roll_deg: None,
            })
        }
    }
}
use crate::AppState;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_wgpu_preview_binary_honors_env_var() {
        let tmp = tempfile::Builder::new()
            .prefix("fake-preview-bin-")
            .tempfile()
            .unwrap();
        let (_f, path) = tmp.keep().unwrap();
        std::env::set_var(
            "AURASTITCH_WGPU_PREVIEW_BIN",
            path.to_string_lossy().to_string(),
        );
        let resolved = resolve_wgpu_preview_binary().unwrap();
        assert_eq!(resolved, path);
        std::env::remove_var("AURASTITCH_WGPU_PREVIEW_BIN");
    }
    #[test]
    fn open_gpu_preview_requires_existing_preview_file() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.png");
        let err = open_gpu_preview_inner(&missing).unwrap_err();
        assert!(err.contains("preview file not found"), "err={err}");
    }

    fn flat_pose(focal: f64) -> aurastitch_core::types::CameraPose {
        aurastitch_core::types::CameraPose {
            rotation: aurastitch_core::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                0.0, 0.0, 0.0,
            ),
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    #[test]
    fn warped_thumb_identity_pose_is_fully_covered() {
        // Identity pose + the canvas spanning exactly the image footprint:
        // every thumb pixel samples the source (gradient proves it).
        let mut src = image::RgbaImage::new(80, 60);
        for (x, y, px) in src.enumerate_pixels_mut() {
            *px = image::Rgba([(x * 3) as u8, (y * 4) as u8, 128, 255]);
        }
        let pose = flat_pose(100.0);
        let thumb = render_warped_thumb_rgba(&pose, &src, 64);
        assert!(thumb.width() >= 16 && thumb.height() >= 8);
        assert_eq!(thumb.width(), 64);
        let covered = thumb.pixels().filter(|p| p.0[3] == 255).count();
        let total = (thumb.width() * thumb.height()) as usize;
        // The 6% footprint margin leaves a transparent checker border; the
        // interior must be fully covered.
        assert!(
            covered * 100 / total >= 80 && covered < total,
            "identity pose must cover the interior (covered {covered}/{total})"
        );
        // Gradient survives the warp. The engine's pixel convention is y-up
        // world (ADR-0011): for an IDENTITY pose, image TOP maps to world-up,
        // so the thumbnail's top rows carry the source's top rows. (Pre-fix
        // this asserted the inverted mapping — the engine-wide vertical flip.)
        // Sample inside the covered interior (outer rows are the margin).
        let row_top = thumb.height() / 4;
        let row_bottom = thumb.height() * 3 / 4;
        let top = thumb.get_pixel(thumb.width() / 2, row_top).0[1];
        let bottom = thumb.get_pixel(thumb.width() / 2, row_bottom).0[1];
        assert!(bottom > top, "identity-pose v gradient must map world-up to source top (top_g={top} bottom_g={bottom})");
    }

    #[test]
    fn fallback_pose_uses_lens_group_then_heuristic() {
        use aurastitch_core::lens::{LensGroup, LensParams};

        let mut project = test_project_with_images(2);
        let group = LensGroup {
            id: "g0".to_string(),
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: LensParams {
                fx: 800.0,
                fy: 800.0,
                cx: 40.0,
                cy: 30.0,
                k1: 0.0,
                k2: 0.0,
                k3: 0.0,
                p1: 0.0,
                p2: 0.0,
                ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
            },
            locks: Default::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };
        project.lens_groups.push(group);
        project.images[0].lens_group_id = Some("g0".to_string());

        // Image 0 has a lens group: fallback pose carries its params (the
        // project's current lens assumption).
        let pose = fallback_pose_for_image(&project, 0, 80, 60);
        assert!(pose.lens.is_some());
        assert!((pose.focal_length_px - 800.0).abs() < 1e-9);

        // Image 1 has no group: FOV-heuristic focal (max dim * 0.8 = 64),
        // no lens.
        let pose = fallback_pose_for_image(&project, 1, 80, 60);
        assert!(pose.lens.is_none());
        assert!((pose.focal_length_px - 64.0).abs() < 1e-9);

        // A project without lens groups: heuristic focal regardless.
        let bare = test_project_with_images(1);
        let pose = fallback_pose_for_image(&bare, 0, 80, 60);
        assert!(pose.lens.is_none());
        assert!((pose.focal_length_px - 64.0).abs() < 1e-9);
    }

    fn test_image(id: u32) -> aurastitch_project::ProjectImageV1 {
        aurastitch_project::ProjectImageV1 {
            id,
            image: aurastitch_project::ImageRef {
                path: std::path::PathBuf::from(format!("img{id}.png")),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: None,
            exposure_group_id: None,
            wb_group_id: None,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0.0,
            enabled: true,
            viewpoint_correction: false,
            priority: 0,
            blend_priority: 100,
            exposure_gain_rgb: None,
            bracket_id: None,
            exposure_value: None,
            embedded_lens_profile: None,
            unplaced: None,
        }
    }

    fn test_project_with_images(n: usize) -> aurastitch_project::AuraProjectV1 {
        let mut project = crate::services::session::blank_project();
        for i in 0..n {
            project.images.push(test_image(i as u32));
        }
        project
    }

    #[test]
    fn warped_thumb_fallback_pose_is_fully_covered() {
        // Pre-align: identity rotation + heuristic focal renders a fully
        // covered thumb (no solution required).
        let mut src = image::RgbaImage::new(80, 60);
        for (x, y, px) in src.enumerate_pixels_mut() {
            *px = image::Rgba([(x * 3) as u8, (y * 4) as u8, 128, 255]);
        }
        let project = test_project_with_images(1);
        let pose = fallback_pose_for_image(&project, 0, 80, 60);
        let thumb = render_warped_thumb_rgba(&pose, &src, 64);
        let covered = thumb.pixels().filter(|p| p.0[3] == 255).count();
        let total = (thumb.width() * thumb.height()) as usize;
        assert!(
            covered * 100 / total >= 80 && covered < total,
            "fallback pose must cover the interior (covered {covered}/{total})"
        );
    }

    #[test]
    fn warped_thumb_rotated_pose_shows_transparent_margin() {
        // Roll the pose by 45 degrees: the source no longer covers the canvas
        // corners, which must stay transparent for the checkerboard.
        let src = image::RgbaImage::new(80, 60);
        let mut pose = flat_pose(100.0);
        pose.rotation =
            aurastitch_core::euler::rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 45.0);
        let thumb = render_warped_thumb_rgba(&pose, &src, 64);
        let transparent = thumb.pixels().filter(|p| p.0[3] == 0).count();
        assert!(
            transparent > 0,
            "45-degree roll must leave uncovered (transparent) pixels"
        );
        let covered = (thumb.width() * thumb.height()) as usize - transparent;
        assert!(covered > 0, "the center must remain covered");
    }
}
