//! Geometry query commands: coordinate conversions between editor output
//! space, base panorama space, world directions, and source-image pixels.

use crate::services::preview::get_cached_artifacts;
use crate::services::project::center_crop_rect;
use image::GenericImageView as _;

use crate::AppState;
use std::path::PathBuf;

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_detail_to_base_coord(
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
    dx: u32,
    dy: u32,
    patch_w: u32,
    patch_h: u32,
    mode: String,
    zoom: f32,
) -> Result<[f64; 2], String> {
    let mode = match mode.trim().to_ascii_lowercase().as_str() {
        "zoom" => aurastitch_project::DetailViewerModeV1::Zoom,
        "perspective" => aurastitch_project::DetailViewerModeV1::Perspective,
        other => return Err(format!("unknown mode: {other}")),
    };

    let (_project_path, project) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let project_path = session
            .project_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled.json"));
        (project_path, session.project.clone())
    };
    let (out_w, out_h) = project.editor.output_size();
    let out_w = out_w.max(1);
    let out_h = out_h.max(1);

    let x_out = u * ((out_w - 1) as f64);
    let y_out = v * ((out_h - 1) as f64);

    let focus_dir = aurastitch_core::render::world_direction_for_editor_output_f64(
        &project.editor,
        x_out,
        y_out,
    );

    let zoom_f = (zoom as f64).clamp(1.0, 64.0);
    let editor_for_patch = match mode {
        aurastitch_project::DetailViewerModeV1::Perspective => {
            let (yaw, pitch) = aurastitch_core::panorama::yaw_pitch_deg_for_world_dir(focus_dir);
            let hfov = (90.0 / zoom_f).clamp(5.0, 140.0);
            aurastitch_core::panorama::EditorState {
                global_yaw_deg: yaw,
                global_pitch_deg: pitch,
                global_roll_deg: project.editor.global_roll_deg,
                projection: aurastitch_core::types::Projection::Rectilinear,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: patch_w,
                output_height: patch_h,
                rectilinear_hfov_deg: Some(hfov),
            }
        }
        aurastitch_project::DetailViewerModeV1::Zoom => {
            let mut editor = project.editor.clone();
            let (base_w, base_h) = editor.base_size();
            let new_base_w = ((base_w as f64) * zoom_f).round().clamp(1.0, 16384.0) as u32;
            let new_base_h = ((base_h as f64) * zoom_f).round().clamp(1.0, 16384.0) as u32;

            let (off_x, off_y) = editor.crop_offset();
            let x_base = x_out + (off_x as f64);
            let y_base = y_out + (off_y as f64);
            let nx = if base_w <= 1 {
                0.0
            } else {
                (x_base / ((base_w - 1) as f64)).clamp(0.0, 1.0)
            };
            let ny = if base_h <= 1 {
                0.0
            } else {
                (y_base / ((base_h - 1) as f64)).clamp(0.0, 1.0)
            };

            editor.output_width = new_base_w;
            editor.output_height = new_base_h;
            let cx = (nx * ((new_base_w - 1) as f64)).round() as u32;
            let cy = (ny * ((new_base_h - 1) as f64)).round() as u32;

            editor.crop_rect = Some(center_crop_rect(
                cx, cy, patch_w, patch_h, new_base_w, new_base_h,
            ));
            editor
        }
    };

    let r_yaw = aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor_for_patch.global_yaw_deg,
        editor_for_patch.global_pitch_deg,
        editor_for_patch.global_roll_deg,
    );
    let rot_inv = r_yaw.transpose();

    let wdir = aurastitch_core::render::world_direction_for_output_with_editor(
        &editor_for_patch,
        &rot_inv,
        dx,
        dy,
    );

    // Map wdir to base pano coordinates.
    let r_base = aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        project.editor.global_yaw_deg,
        project.editor.global_pitch_deg,
        project.editor.global_roll_deg,
    );
    let wdir_view = r_base * wdir;
    let res =
        aurastitch_core::render::bearing_from_pixel_for_editor_base(&project.editor, wdir_view)
            .ok_or_else(|| "unsupported projection or point out of bounds".to_string())?;

    Ok([res.0, res.1])
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_get_wdir_at_uv(
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
) -> Result<[f64; 3], String> {
    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    let (out_w, out_h) = session.project.editor.output_size();
    let x_out = u * (out_w.max(1) - 1) as f64;
    let y_out = v * (out_h.max(1) - 1) as f64;
    let wdir = aurastitch_core::render::world_direction_for_editor_output_f64(
        &session.project.editor,
        x_out,
        y_out,
    );
    Ok(wdir)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_wdir_to_yaw_pitch(wdir: [f64; 3]) -> Result<[f64; 2], String> {
    let (yaw, pitch) = aurastitch_core::panorama::yaw_pitch_deg_for_world_dir(wdir);
    Ok([yaw, pitch])
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn project_get_source_pixel(
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
    dx: u32,
    dy: u32,
    patch_w: u32,
    patch_h: u32,
    mode: String,
    zoom: f32,
    source_id: u32,
) -> Result<[f64; 2], String> {
    let mode = match mode.trim().to_ascii_lowercase().as_str() {
        "zoom" => aurastitch_project::DetailViewerModeV1::Zoom,
        "perspective" => aurastitch_project::DetailViewerModeV1::Perspective,
        other => return Err(format!("unknown mode: {other}")),
    };

    let (project_path, project) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let project_path = session
            .project_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("untitled.json"));
        (project_path, session.project.clone())
    };
    let (out_w, out_h) = project.editor.output_size();
    let out_w = out_w.max(1);
    let out_h = out_h.max(1);

    let x_out = u * ((out_w - 1) as f64);
    let y_out = v * ((out_h - 1) as f64);

    let focus_dir = aurastitch_core::render::world_direction_for_editor_output_f64(
        &project.editor,
        x_out,
        y_out,
    );

    let zoom_f = (zoom as f64).clamp(1.0, 64.0);
    let editor_for_patch = match mode {
        aurastitch_project::DetailViewerModeV1::Perspective => {
            let (yaw, pitch) = aurastitch_core::panorama::yaw_pitch_deg_for_world_dir(focus_dir);
            let hfov = (90.0 / zoom_f).clamp(5.0, 140.0);
            aurastitch_core::panorama::EditorState {
                global_yaw_deg: yaw,
                global_pitch_deg: pitch,
                global_roll_deg: project.editor.global_roll_deg,
                projection: aurastitch_core::types::Projection::Rectilinear,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: patch_w,
                output_height: patch_h,
                rectilinear_hfov_deg: Some(hfov),
            }
        }
        aurastitch_project::DetailViewerModeV1::Zoom => {
            let mut editor = project.editor.clone();
            let (base_w, base_h) = editor.base_size();
            let new_base_w = ((base_w as f64) * zoom_f).round().clamp(1.0, 16384.0) as u32;
            let new_base_h = ((base_h as f64) * zoom_f).round().clamp(1.0, 16384.0) as u32;

            let (off_x, off_y) = editor.crop_offset();
            let x_base = x_out + (off_x as f64);
            let y_base = y_out + (off_y as f64);
            let nx = if base_w <= 1 {
                0.0
            } else {
                (x_base / ((base_w - 1) as f64)).clamp(0.0, 1.0)
            };
            let ny = if base_h <= 1 {
                0.0
            } else {
                (y_base / ((base_h - 1) as f64)).clamp(0.0, 1.0)
            };

            editor.output_width = new_base_w;
            editor.output_height = new_base_h;
            let cx = (nx * ((new_base_w - 1) as f64)).round() as u32;
            let cy = (ny * ((new_base_h - 1) as f64)).round() as u32;

            let half_pw = patch_w / 2;
            let half_ph = patch_h / 2;
            let mut x0 = cx.saturating_sub(half_pw);
            let mut y0 = cy.saturating_sub(half_ph);
            if x0 + patch_w > new_base_w {
                x0 = new_base_w.saturating_sub(patch_w);
            }
            if y0 + patch_h > new_base_h {
                y0 = new_base_h.saturating_sub(patch_h);
            }
            editor.crop_rect = Some(aurastitch_core::panorama::CropRect {
                x: x0,
                y: y0,
                width: patch_w,
                height: patch_h,
            });
            editor
        }
    };

    let r_yaw = aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor_for_patch.global_yaw_deg,
        editor_for_patch.global_pitch_deg,
        editor_for_patch.global_roll_deg,
    );
    let rot_inv = r_yaw.transpose();

    let wdir = aurastitch_core::render::world_direction_for_output_with_editor(
        &editor_for_patch,
        &rot_inv,
        dx,
        dy,
    );

    // The artifacts compute (full final-artifacts pipeline on a cache
    // miss) acquires the shared pipeline mutex and is long — spawn_blocking
    // with the UI-path try_lock policy. This was a sync command before, so
    // the whole body also left the main thread.
    let artifacts = {
        let pipeline = state.pipeline.clone();
        let artifact_cache = state.artifact_cache.clone();
        let project_path = project_path.clone();
        let project = project.clone();
        tauri::async_runtime::spawn_blocking(move || {
            get_cached_artifacts(&pipeline, &artifact_cache, &project_path, &project)
        })
        .await
        .map_err(|e| format!("geometry task failed: {e}"))??
    };

    let cam = artifacts
        .cameras
        .get(source_id as usize)
        .ok_or("invalid source_id")?;
    let img = artifacts
        .images
        .get(source_id as usize)
        .ok_or("invalid source_id")?;
    let (iw, ih) = img.dimensions();

    let r_wc = aurastitch_core::render::camera_rotation_matrix(cam);
    let plane_axis = project
        .optimize
        .as_ref()
        .map(|o| o.viewpoint_plane_axis.as_str())
        .unwrap_or("z");
    let res =
        aurastitch_core::render::project_world_dir_to_pixel(&r_wc, cam, iw, ih, wdir, plane_axis)
            .ok_or("point not visible in source image")?;

    Ok([res.0, res.1])
}
