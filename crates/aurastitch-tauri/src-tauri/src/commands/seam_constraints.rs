//! Seam-constraint painting commands (ADR-0032): the PE Seam tool
//! paints per-image ownership strokes on the output-canvas constraint raster.
//! Strokes are HARD label pins honored by the optimum seam finder (E1) and
//! persist through the project sidecar (content-addressed PNG under
//! `assets/`, same pattern as mask assets).
//!
//! Undo granularity: one IPC call per POINTER STROKE, so one `apply_edit`
//! snapshot (one undo entry) per stroke — dab-level entries would flood the
//! 50-step stack. The frontend batches the drag locally (live feedback) and
//! commits once on pointer-up. The same batching was ported to the mask
//! painting flow (`mask_draw_brush_stroke`), which shares this module's
//! `MAX_STROKE_DABS` cap.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::ipc;
use crate::services::preview::{encode_preview_frame_bytes, seam_constraint_overlay_png};
use crate::services::session::{
    apply_edit, maybe_autosave, maybe_autosave_handles, session_response, session_response_handles,
    ProjectStateResponse,
};
use crate::AppState;
use crate::SessionState;

/// One brush dab in authored-raster (base canvas) pixel coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct SeamStrokeDabV1 {
    pub x: f64,
    pub y: f64,
}

/// Bounded-stroke guards: a single stroke can never ask for unbounded work
/// (the frontend caps its own drag samples; the backend re-checks).
pub(crate) const MAX_STROKE_DABS: usize = 8192;
pub(crate) const MAX_BRUSH_RADIUS: u32 = 512;
/// New rasters are authored at no more than this: the pipeline scales the pins
/// to the render anyway, and a canvas can have hundreds of megapixels.
const MAX_NEW_RASTER_PIXELS: u64 = 16_000_000;

/// Async so the overlay PNG encode runs on the async runtime instead of the
/// main thread: sync commands execute inside the `ipc://` protocol handler on
/// the main run loop (a restored PE window issuing this at
/// boot pinned the whole app at 100% CPU and the webview never finished
/// loading). The PE fetch treats an Err as "no overlay" (the constraint layer
/// is optional, and with no pins there is nothing to draw either way).
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn seam_constraint_get_overlay(
    state: tauri::State<'_, AppState>,
    opacity: f64,
) -> Result<tauri::ipc::Response, String> {
    seam_constraint_get_overlay_inner(&state, opacity).await
}

pub(crate) async fn seam_constraint_get_overlay_inner(
    state: &AppState,
    opacity: f64,
) -> Result<tauri::ipc::Response, String> {
    // Cheap refusals first, under a brief session lock.
    let has_constraints = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        session.project.seam_constraints.is_some()
    };
    // Constraint-free projects must not pay the full base-canvas raster: the
    // all-free fallback used to allocate a pin buffer plus an RGBA frame at
    // the full output size (177 MP on the review's fixture — ~1 GB) just to
    // encode a fully transparent PNG. Nothing is drawn when no pins exist, so
    // the cheap refusal is behavior-identical for the frontend.
    if !has_constraints {
        return Err("no seam constraints authored".to_string());
    }
    // The raster decode (16-bit label PNG at base-canvas size) plus the
    // overlay encode are long — snapshot the session and run on
    // spawn_blocking instead of holding the session lock for the decode.
    let (raster, base) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let raster = load_constraint_raster(&session)?.ok_or("no seam constraints authored")?;
        (raster, session.project.editor.base_size())
    };
    let response = tauri::async_runtime::spawn_blocking(move || {
        let png = seam_constraint_overlay_png(&raster, opacity)?;
        let present = raster.pins.iter().any(|v| *v != 0);
        Ok::<_, String>((present, png))
    })
    .await
    .map_err(|e| format!("seam constraint overlay task failed: {e}"))??;
    let (present, png) = response;
    // The picture is drawn over the whole base canvas, whose size it is given
    // here; the raster itself may be smaller.
    Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
        &serde_json::json!({
            "width": base.0,
            "height": base.1,
            "constraints_present": present,
        }),
        &[&png],
    )?))
}

#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn seam_constraint_apply_stroke(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    dabs: Vec<SeamStrokeDabV1>,
    radius: u32,
    erase: bool,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "seam_constraint_apply_stroke",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // Was a sync command — the full-canvas 16-bit constraint
    // raster decode, possible resample, pin paint and sidecar PNG encode +
    // write ran on the main thread (inside the `ipc://` protocol handler on
    // the main run loop) for every stroke. The same blocking core now runs
    // on spawn_blocking (see `detail_view_save_snapshot`): the
    // session lock is acquired inside the closure, never held across the
    // await, and the edit + autosave + response sequence is unchanged.
    let session_arc = state.session.clone();
    let settings_arc = state.settings.clone();
    tauri::async_runtime::spawn_blocking(move || {
        seam_constraint_apply_stroke_core(
            &session_arc,
            &settings_arc,
            image_id,
            dabs,
            radius,
            erase,
            canvas_width,
            canvas_height,
        )
    })
    .await
    .map_err(|e| format!("seam constraint stroke task failed: {e}"))?
}

#[cfg(test)] // Test-only entry: the IPC command now runs the core on spawn_blocking.
pub(crate) fn seam_constraint_apply_stroke_inner(
    state: &AppState,
    image_id: u32,
    dabs: Vec<SeamStrokeDabV1>,
    radius: u32,
    erase: bool,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<ProjectStateResponse, String> {
    seam_constraint_apply_stroke_core(
        &state.session,
        &state.settings,
        image_id,
        dabs,
        radius,
        erase,
        canvas_width,
        canvas_height,
    )
}

/// Blocking edit core over the session/settings handles (so a
/// spawn_blocking closure can own the cloned `Arc`s). Same lock
/// acquisitions as the original sync body: one session lock covering the
/// edit and the autosave, then the state response.
#[allow(clippy::too_many_arguments)]
fn seam_constraint_apply_stroke_core(
    session_arc: &Arc<Mutex<SessionState>>,
    settings_arc: &Arc<Mutex<crate::settings::UserSettingsV1>>,
    image_id: u32,
    dabs: Vec<SeamStrokeDabV1>,
    radius: u32,
    erase: bool,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<ProjectStateResponse, String> {
    // A stray pointerup with no drag is not an edit: skip the undo entry
    // entirely (the frontend only commits non-empty strokes; re-checked here).
    if dabs.is_empty() {
        return session_response_handles(session_arc, settings_arc);
    }
    let mut session = session_arc
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    apply_edit(&mut session, |session| {
        apply_constraint_stroke_edit(
            session,
            image_id,
            &dabs,
            radius,
            erase,
            canvas_width,
            canvas_height,
        )
    })?;
    maybe_autosave_handles(settings_arc, &mut session)?;
    drop(session);
    session_response_handles(session_arc, settings_arc)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn seam_constraint_clear(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "seam_constraint_clear",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    seam_constraint_clear_inner(&state)
}

pub(crate) fn seam_constraint_clear_inner(
    state: &AppState,
) -> Result<ProjectStateResponse, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    apply_edit(&mut session, |session| {
        if session.project.seam_constraints.is_some() {
            session.project.seam_constraints = None;
            session.dirty = true;
        }
        Ok(())
    })?;
    maybe_autosave(state, &mut session)?;
    drop(session);
    session_response(state)
}

/// Load the currently-authored constraint raster for editing: the stored
/// sidecar, or `None` when nothing is painted. A stored-but-unreadable layer is a loud error with recovery
/// guidance (the pipeline drops missing sidecars cleanly, but the editing
/// surface must never silently paint over lost pins).
pub(crate) fn load_constraint_raster(
    session: &SessionState,
) -> Result<Option<aurastitch_project::SeamConstraintRasterV1>, String> {
    if let Some(sc) = session.project.seam_constraints.as_ref() {
        let project_dir = session
            .project_path
            .as_ref()
            .and_then(|p| p.parent())
            .unwrap_or_else(|| Path::new("."));
        if !project_dir.join(&sc.layer.path).exists() {
            return Err(
                "seam constraint layer file is missing; clear the constraints to recover"
                    .to_string(),
            );
        }
        return aurastitch_project::read_seam_constraint_asset_png(project_dir, sc)
            .map(Some)
            .map_err(|e| format!("seam constraint layer unreadable: {e}"));
    }
    Ok(None)
}

/// The raster a stroke on a canvas of `canvas` pixels is painted into: the
/// canvas itself, or a smaller one of its shape. A larger `stored` raster of
/// that shape keeps its size, so nothing painted before loses detail.
fn raster_size_for(canvas: (u32, u32), stored: Option<(u32, u32)>) -> (u32, u32) {
    let pixels = |(w, h): (u32, u32)| u64::from(w) * u64::from(h);
    if pixels(canvas) <= MAX_NEW_RASTER_PIXELS {
        return canvas;
    }
    let scale = (MAX_NEW_RASTER_PIXELS as f64 / pixels(canvas) as f64).sqrt();
    let side = |length: u32| ((f64::from(length) * scale) as u32).max(1);
    let capped = (side(canvas.0), side(canvas.1));
    let same_shape = |(w, h): (u32, u32)| {
        let height = f64::from(w) * f64::from(canvas.1) / f64::from(canvas.0);
        (height - f64::from(h)).abs() <= 1.0
    };
    stored
        .filter(|&size| same_shape(size) && size.0 >= capped.0 && size.0 <= canvas.0)
        .unwrap_or(capped)
}

/// E2 stroke edit (inside `apply_edit`, one undo entry per stroke):
/// validate → load/author the raster → rescale on canvas-size change →
/// paint → persist the sidecar.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_constraint_stroke_edit(
    session: &mut SessionState,
    image_id: u32,
    dabs: &[SeamStrokeDabV1],
    radius: u32,
    erase: bool,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<(), String> {
    if dabs.len() > MAX_STROKE_DABS {
        return Err(format!(
            "stroke too long: {} dabs (max {MAX_STROKE_DABS})",
            dabs.len()
        ));
    }
    if !erase && image_id as usize >= session.project.images.len() {
        return Err(format!("invalid image_id: {image_id}"));
    }
    // Pin code: 0 = free, v >= 1 pins to image v - 1 (the +1 offset keeps
    // image 0 from colliding with "unconstrained").
    let pin: u16 = if erase { 0 } else { (image_id + 1) as u16 };

    // The stroke lands on the canvas the frontend saw. When that differs from
    // the authored canvas (a canvas-size change since the last stroke), the
    // documented v1 semantics apply: existing strokes rescale proportionally.
    let (base_w, base_h) = session.project.editor.base_size();
    let canvas_w = if canvas_width > 0 {
        canvas_width
    } else {
        base_w
    };
    let canvas_h = if canvas_height > 0 {
        canvas_height
    } else {
        base_h
    };
    if canvas_w == 0 || canvas_h == 0 {
        return Err("canvas size is zero; add images and align first".to_string());
    }

    let stored = load_constraint_raster(session)?;
    let size = raster_size_for(
        (canvas_w, canvas_h),
        stored.as_ref().map(|r| (r.canvas_width, r.canvas_height)),
    );
    let scale = [
        f64::from(size.0) / f64::from(canvas_w),
        f64::from(size.1) / f64::from(canvas_h),
    ];
    let radius = f64::from(radius) * scale[0];
    if radius > f64::from(MAX_BRUSH_RADIUS) {
        return Err(format!("invalid brush radius: {radius}"));
    }
    let mut raster = match stored {
        Some(stored) if (stored.canvas_width, stored.canvas_height) == size => stored,
        Some(stored) => {
            aurastitch_project::resample_seam_constraint_raster(&stored, size.0, size.1)
        }
        None if erase => return Ok(()),
        None => aurastitch_project::SeamConstraintRasterV1 {
            canvas_width: size.0,
            canvas_height: size.1,
            pins: vec![0u16; size.0 as usize * size.1 as usize],
        },
    };
    let dabs: Vec<_> = dabs
        .iter()
        .map(|dab| SeamStrokeDabV1 {
            x: (dab.x + 0.5) * scale[0] - 0.5,
            y: (dab.y + 0.5) * scale[1] - 0.5,
        })
        .collect();
    paint_stroke(&mut raster, &dabs, radius, pin);
    save_constraint_raster(session, &raster)
}

/// Circular brush over the pin raster. Binary fill by design: a constraint is
/// a hard pin, so a partially-covered cell is still pinned (the UI's hardness
/// slider is accepted for tool parity but the raster stays binary — soft pins
/// have no solver meaning). Radius 0 is a legitimate single-cell dab.
fn paint_stroke(
    raster: &mut aurastitch_project::SeamConstraintRasterV1,
    dabs: &[SeamStrokeDabV1],
    radius: f64,
    pin: u16,
) {
    if raster.canvas_width == 0 || raster.canvas_height == 0 {
        return;
    }
    let w = raster.canvas_width as i64;
    let h = raster.canvas_height as i64;
    let r = radius.floor() as i64;
    let r_sq = (radius * radius) as u64;
    for dab in dabs {
        if !dab.x.is_finite() || !dab.y.is_finite() {
            continue;
        }
        let cx = dab.x.round() as i64;
        let cy = dab.y.round() as i64;
        let y0 = (cy - r).max(0);
        let y1 = (cy + r).min(h - 1);
        let x0 = (cx - r).max(0);
        let x1 = (cx + r).min(w - 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = (x - cx).unsigned_abs();
                let dy = (y - cy).unsigned_abs();
                if dx * dx + dy * dy <= r_sq {
                    raster.pins[(y as usize) * (w as usize) + (x as usize)] = pin;
                }
            }
        }
    }
}

/// Persist the raster: an all-free raster drops the field entirely
/// (constraint-free projects keep the omitted-field byte identity), a pinned
/// raster is content-addressed under `assets/`.
fn save_constraint_raster(
    session: &mut SessionState,
    raster: &aurastitch_project::SeamConstraintRasterV1,
) -> Result<(), String> {
    let has_pins = raster.pins.iter().any(|v| *v != 0);
    if !has_pins {
        if session.project.seam_constraints.is_some() {
            session.project.seam_constraints = None;
            session.dirty = true;
        }
        return Ok(());
    }
    let project_dir = session
        .project_path
        .as_ref()
        .and_then(|p| p.parent())
        .unwrap_or_else(|| Path::new("."));
    let sc = aurastitch_project::write_seam_constraint_asset_png(project_dir, raster)
        .map_err(|e| e.to_string())?;
    session.project.seam_constraints = Some(sc);
    session.dirty = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;
    use crate::undo;
    use crate::{PreviewPathState, SessionState};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    fn session_in(dir: &tempfile::TempDir) -> SessionState {
        let mut project = blank_project();
        project.images = test_images();
        project.editor.output_width = 8;
        project.editor.output_height = 4;
        SessionState {
            project_path: Some(dir.path().join("p.json")),
            project,
            editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
            dirty: false,
            undo: undo::UndoStack::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        }
    }

    fn test_images() -> Vec<aurastitch_project::ProjectImageV1> {
        [0u32, 1]
            .map(|id| aurastitch_project::ProjectImageV1 {
                id,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from(format!("img{id}.png")),
                    content_hash: Some(format!("h{id}")),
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
            })
            .to_vec()
    }

    fn dab(x: f64, y: f64) -> SeamStrokeDabV1 {
        SeamStrokeDabV1 { x, y }
    }

    /// A paint stroke persists the sidecar, references it from the project,
    /// and marks the session dirty.
    #[test]
    fn paint_stroke_persists_sidecar_and_project_ref() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session_in(&dir);
        apply_constraint_stroke_edit(&mut session, 1, &[dab(3.0, 1.0)], 1, false, 8, 4).unwrap();
        let sc = session
            .project
            .seam_constraints
            .clone()
            .expect("constraints stored");
        assert_eq!((sc.canvas_width, sc.canvas_height), (8, 4));
        assert!(sc
            .layer
            .path
            .to_string_lossy()
            .starts_with("assets/seam_constraints_"));
        assert!(dir.path().join(&sc.layer.path).is_file());
        assert!(session.dirty);

        // Pin (3,1) is image 1's pin code (2) inside the r=1 brush disc:
        // the dab plus its 4 neighbors (row 1 = cells 8..16).
        let back = aurastitch_project::read_seam_constraint_asset_png(dir.path(), &sc).unwrap();
        assert_eq!(back.pins[8 + 3], 2);
        assert_eq!(back.pins[8 + 2], 2);
        assert_eq!(back.pins[8 + 4], 2);
        assert_eq!(back.pins[3], 2);
        assert_eq!(back.pins[2 * 8 + 3], 2);
        // Corners of the bounding box are outside the disc.
        assert_eq!(back.pins[0], 0);
        // A dab at the canvas corner clips to the canvas (no wraparound).
        apply_constraint_stroke_edit(&mut session, 0, &[dab(0.0, 0.0)], 2, false, 8, 4).unwrap();
        let sc = session.project.seam_constraints.clone().unwrap();
        let back = aurastitch_project::read_seam_constraint_asset_png(dir.path(), &sc).unwrap();
        assert_eq!(back.pins[0], 1, "clipped corner dab paints the corner cell");
        assert_eq!(back.pins[1], 1);
        assert_eq!(back.pins[8], 1);
        assert_eq!(
            back.pins[8 * 4 - 1],
            0,
            "no wraparound to the last row cell"
        );
    }

    /// Eraser strokes write pin code 0; erasing the last pin drops the field
    /// entirely (constraint-free byte identity, no empty sidecar ref).
    #[test]
    fn erase_stroke_clears_pins_and_drops_field_when_all_free() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session_in(&dir);
        apply_constraint_stroke_edit(&mut session, 0, &[dab(2.0, 1.0)], 1, false, 8, 4).unwrap();
        assert!(session.project.seam_constraints.is_some());

        // Erase a different spot first: the field survives (other pins left).
        apply_constraint_stroke_edit(&mut session, 0, &[dab(6.0, 3.0)], 1, true, 8, 4).unwrap();
        let sc = session.project.seam_constraints.clone().unwrap();
        let back = aurastitch_project::read_seam_constraint_asset_png(dir.path(), &sc).unwrap();
        assert_eq!(back.pins[8 + 2], 1, "unrelated pin survives the erase");

        // Erase the pinned spot: everything free → field dropped.
        apply_constraint_stroke_edit(&mut session, 0, &[dab(2.0, 1.0)], 1, true, 8, 4).unwrap();
        assert!(
            session.project.seam_constraints.is_none(),
            "all-free raster must drop the constraint field"
        );
    }

    /// One undo entry per stroke: two strokes → two entries; undo restores
    /// the previous raster; redo re-applies (the whole E3 undo contract,
    /// driven through the real command path so `apply_edit` snapshots apply).
    #[test]
    fn strokes_coalesce_to_one_undo_entry_per_stroke() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState {
            legacy: Arc::new(PreviewPathState::default()),
            thumb_cache: Mutex::new(crate::services::preview::ThumbCache::default()),
            settings: Arc::new(Mutex::new(crate::settings::UserSettingsV1::default())),
            session: Arc::new(Mutex::new(session_in(&dir))),
            launch_context: crate::services::launch::LaunchContext {
                kind: crate::services::launch::OpenTargetKind::None,
                path: None,
                message: None,
                restored_session: false,
            },
            jobs: crate::jobs::JobManager::default(),
            pipeline: Arc::new(Mutex::new(aurastitch_pipeline::Pipeline::new(
                dir.path().join("cache"),
            ))),
            batch_queues: Arc::new(Mutex::new(
                crate::commands::batch::BatchQueueRegistry::default(),
            )),
            artifact_cache: Arc::new(Mutex::new(None)),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        };

        seam_constraint_apply_stroke_inner(&state, 0, vec![dab(1.0, 1.0)], 1, false, 8, 4).unwrap();
        let raster_after_stroke1 = state
            .session
            .lock()
            .unwrap()
            .project
            .seam_constraints
            .clone()
            .expect("stroke 1 stored");
        assert!(state.session.lock().unwrap().undo.can_undo());

        seam_constraint_apply_stroke_inner(&state, 1, vec![dab(5.0, 2.0)], 1, false, 8, 4).unwrap();
        {
            let session = state.session.lock().unwrap();
            assert_eq!(session.undo.undo_len(), 2, "one undo entry per stroke");
            assert!(!session.undo.can_redo());
        }

        // Undo stroke 2 → the stroke-1 sidecar ref is live again.
        let after_undo = crate::commands::project_lifecycle::project_undo_inner(&state).unwrap();
        assert_eq!(
            after_undo
                .project
                .seam_constraints
                .as_ref()
                .map(|s| s.layer.path.clone()),
            Some(raster_after_stroke1.layer.path.clone()),
            "undo restores the stroke-1 sidecar ref"
        );
        // Redo re-applies stroke 2.
        let after_redo = crate::commands::project_lifecycle::project_redo_inner(&state).unwrap();
        assert!(after_redo.project.seam_constraints.is_some());
        assert_ne!(
            after_redo
                .project
                .seam_constraints
                .as_ref()
                .unwrap()
                .layer
                .path,
            raster_after_stroke1.layer.path,
            "redo restores stroke 2 (a different content hash, hence a different file)"
        );
    }

    /// A canvas-size change between strokes rescales the authored raster
    /// proportionally (documented canvas-pinned v1 behavior) before the new
    /// stroke lands on the current canvas.
    #[test]
    fn canvas_size_change_rescales_authored_strokes() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session_in(&dir);
        apply_constraint_stroke_edit(&mut session, 0, &[dab(1.0, 1.0)], 0, false, 8, 4).unwrap();

        // The user resizes the canvas to 16x8 (2x) and paints again on the
        // new canvas: the old stroke rescales with it.
        session.project.editor.output_width = 16;
        session.project.editor.output_height = 8;
        apply_constraint_stroke_edit(&mut session, 1, &[dab(12.0, 6.0)], 0, false, 16, 8).unwrap();
        let sc = session.project.seam_constraints.clone().unwrap();
        assert_eq!((sc.canvas_width, sc.canvas_height), (16, 8));
        let back = aurastitch_project::read_seam_constraint_asset_png(dir.path(), &sc).unwrap();
        // The authored (1,1) pin now covers base (2..4, 2..4).
        assert_eq!(back.pins[2 * 16 + 2], 1);
        assert_eq!(back.pins[3 * 16 + 3], 1);
        // The new stroke is image 1's pin at its requested dab.
        assert_eq!(back.pins[6 * 16 + 12], 2);
    }

    /// Invalid strokes are rejected before any state mutation (and
    /// `apply_edit` rolls back, so no undo entry is pushed).
    #[test]
    fn invalid_strokes_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session_in(&dir);

        // image_id out of range for a paint stroke.
        let err = apply_constraint_stroke_edit(&mut session, 7, &[dab(1.0, 1.0)], 2, false, 8, 4)
            .unwrap_err();
        assert!(err.contains("invalid image_id"), "{err}");
        assert!(session.project.seam_constraints.is_none());
        assert_eq!(session.undo.undo_len(), 0);

        // Oversized brush radius.
        assert!(apply_constraint_stroke_edit(
            &mut session,
            0,
            &[dab(1.0, 1.0)],
            MAX_BRUSH_RADIUS + 1,
            false,
            8,
            4
        )
        .is_err());

        // Too many dabs.
        let dabs: Vec<SeamStrokeDabV1> = (0..MAX_STROKE_DABS + 1)
            .map(|i| dab(i as f64, 1.0))
            .collect();
        assert!(apply_constraint_stroke_edit(&mut session, 0, &dabs, 2, false, 8, 4).is_err());
        assert_eq!(session.undo.undo_len(), 0);
    }

    /// Missing sidecar on the editing surface is a loud error (never a
    /// silent empty raster that could paint over lost pins).
    #[test]
    fn missing_sidecar_is_a_loud_edit_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session_in(&dir);
        session.project.seam_constraints = Some(aurastitch_project::SeamConstraintsV1 {
            canvas_width: 8,
            canvas_height: 4,
            layer: aurastitch_project::SeamConstraintLayerRefV1 {
                path: PathBuf::from("assets/seam_constraints_gone.png"),
                content_hash: Some("deadbeef".to_string()),
                width: Some(8),
                height: Some(4),
            },
            image_map: None,
        });
        let err = load_constraint_raster(&session).unwrap_err();
        assert!(err.contains("missing"), "{err}");
    }

    /// Clear drops the field with an undo entry; undo brings the constraints
    /// (and their sidecar ref) back.
    #[test]
    fn clear_drops_field_and_is_undoable() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState {
            legacy: Arc::new(PreviewPathState::default()),
            thumb_cache: Mutex::new(crate::services::preview::ThumbCache::default()),
            settings: Arc::new(Mutex::new(crate::settings::UserSettingsV1::default())),
            session: Arc::new(Mutex::new(session_in(&dir))),
            launch_context: crate::services::launch::LaunchContext {
                kind: crate::services::launch::OpenTargetKind::None,
                path: None,
                message: None,
                restored_session: false,
            },
            jobs: crate::jobs::JobManager::default(),
            pipeline: Arc::new(Mutex::new(aurastitch_pipeline::Pipeline::new(
                dir.path().join("cache"),
            ))),
            batch_queues: Arc::new(Mutex::new(
                crate::commands::batch::BatchQueueRegistry::default(),
            )),
            artifact_cache: Arc::new(Mutex::new(None)),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        };

        {
            let mut session = state.session.lock().unwrap();
            apply_constraint_stroke_edit(&mut session, 0, &[dab(2.0, 2.0)], 2, false, 8, 4)
                .unwrap();
        }
        seam_constraint_clear_inner(&state).unwrap();
        {
            let session = state.session.lock().unwrap();
            assert!(session.project.seam_constraints.is_none());
            assert!(session.undo.can_undo());
        }

        // Undo restores the constraint ref (and the file is still on disk —
        // content-addressed sidecars are never deleted by edits).
        let response = crate::commands::project_lifecycle::project_undo_inner(&state).unwrap();
        assert!(response.project.seam_constraints.is_some());
        let sc = response.project.seam_constraints.unwrap();
        assert!(dir.path().join(&sc.layer.path).is_file());
    }

    /// A constraint-free project refuses the overlay cheaply
    /// instead of allocating a full base-canvas pin raster plus RGBA frame and
    /// PNG-encoding it (the boot-hang runaway: ~177 MP on the review fixture
    /// was ~1 GB of encode per request); with constraints authored the
    /// overlay still renders.
    #[test]
    fn overlay_refuses_constraint_free_project_without_raster_work() {
        let dir = tempfile::tempdir().unwrap();
        let app_state = |session: SessionState| AppState {
            legacy: Arc::new(PreviewPathState::default()),
            thumb_cache: Mutex::new(crate::services::preview::ThumbCache::default()),
            settings: Arc::new(Mutex::new(crate::settings::UserSettingsV1::default())),
            session: Arc::new(Mutex::new(session)),
            launch_context: crate::services::launch::LaunchContext {
                kind: crate::services::launch::OpenTargetKind::None,
                path: None,
                message: None,
                restored_session: false,
            },
            jobs: crate::jobs::JobManager::default(),
            pipeline: Arc::new(Mutex::new(aurastitch_pipeline::Pipeline::new(
                dir.path().join("cache"),
            ))),
            batch_queues: Arc::new(Mutex::new(
                crate::commands::batch::BatchQueueRegistry::default(),
            )),
            artifact_cache: Arc::new(Mutex::new(None)),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        };

        let mut session = session_in(&dir);
        // `unwrap_err` is unusable here: the Ok side is `tauri::ipc::Response`,
        // which does not implement Debug.
        let err = match tauri::async_runtime::block_on(seam_constraint_get_overlay_inner(
            &app_state(session.clone()),
            0.55,
        )) {
            Err(err) => err,
            Ok(_) => panic!("constraint-free project must refuse the overlay cheaply"),
        };
        assert!(err.contains("no seam constraints"), "{err}");

        apply_constraint_stroke_edit(&mut session, 0, &[dab(4.0, 2.0)], 2, false, 8, 4).unwrap();
        let response = tauri::async_runtime::block_on(seam_constraint_get_overlay_inner(
            &app_state(session),
            0.55,
        ));
        assert!(response.is_ok(), "authored constraints must still render");
    }

    /// A canvas of more than 16 megapixels is painted on a smaller raster of
    /// its shape, and the pins land where they were painted.
    #[test]
    fn a_large_canvas_is_painted_on_a_smaller_raster() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session_in(&dir);
        let (w, h) = (20_000u32, 10_000u32);
        session.project.editor.output_width = w;
        session.project.editor.output_height = h;
        // Nothing to erase yet.
        apply_constraint_stroke_edit(&mut session, 0, &[dab(5.0, 5.0)], 9, true, w, h).unwrap();
        assert!(session.project.seam_constraints.is_none());

        let spot = [dab(15_000.0, 2_500.0)];
        apply_constraint_stroke_edit(&mut session, 1, &spot, 800, false, w, h).unwrap();
        let sc = session.project.seam_constraints.clone().unwrap();
        assert!(u64::from(sc.canvas_width) * u64::from(sc.canvas_height) <= MAX_NEW_RASTER_PIXELS);
        let raster = load_constraint_raster(&session).unwrap().unwrap();
        let scale = f64::from(sc.canvas_width) / f64::from(w);
        let at = |x: f64, y: f64| {
            let (x, y) = ((x * scale) as usize, (y * scale) as usize);
            raster.pins[y * sc.canvas_width as usize + x]
        };
        assert_eq!(at(15_000.0, 2_500.0), 2);
        assert_eq!((at(15_780.0, 2_500.0), at(15_820.0, 2_500.0)), (2, 0));
        assert_eq!((at(15_000.0, 1_720.0), at(15_000.0, 1_680.0)), (2, 0));
    }

    #[test]
    fn a_stored_raster_keeps_its_size_only_where_it_holds_more() {
        assert_eq!(raster_size_for((4000, 3000), None), (4000, 3000));
        let capped = raster_size_for((20_000, 10_000), None);
        assert_eq!(capped, (5656, 2828));
        assert_eq!(raster_size_for((20_000, 10_000), Some(capped)), capped);
        let old = (8000, 4000);
        assert_eq!(raster_size_for((8000, 4000), Some(old)), old);
        assert_eq!(raster_size_for((20_000, 10_000), Some(old)), old);
        assert_eq!(raster_size_for((20_000, 10_000), Some((800, 400))), capped);
        assert_eq!(
            raster_size_for((20_000, 10_000), Some((8000, 5000))),
            capped
        );
    }

    /// E3 persistence round-trip: save the project to disk, reload it in a
    /// fresh session, and the constraint raster is byte-identical.
    #[test]
    fn save_load_roundtrip_preserves_constraints() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session_in(&dir);
        apply_constraint_stroke_edit(&mut session, 0, &[dab(4.0, 2.0)], 3, false, 8, 4).unwrap();
        let original = session.project.seam_constraints.clone().unwrap();

        let project_path = dir.path().join("p.json");
        session.project.save_json(&project_path).unwrap();

        let reloaded = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        assert_eq!(reloaded.seam_constraints, Some(original.clone()));
        let back = aurastitch_project::read_seam_constraint_asset_png(
            dir.path(),
            reloaded.seam_constraints.as_ref().unwrap(),
        )
        .unwrap();
        let want =
            aurastitch_project::read_seam_constraint_asset_png(dir.path(), &original).unwrap();
        assert_eq!(back, want);
    }
}
