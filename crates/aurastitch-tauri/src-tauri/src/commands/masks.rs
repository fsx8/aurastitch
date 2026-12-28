//! Mask editing commands: overlay retrieval, brush/fill/clear/invert editing,
//! cross-image copy/paste, user-path PNG import/export, and semantic/deghost
//! mask suggestions (apply per image, per lens group, all).
//!
//! Paint undo granularity: one IPC call per POINTER STROKE —
//! `mask_draw_brush_stroke` batches a whole drag (the frontend accumulates
//! dabs locally with a live preview and commits once on pointer-up), so one
//! `apply_edit` snapshot (one undo entry) per stroke. This ports the
//! seam-constraint stroke batching (E2) to masks; masks were per-dab before
//! (one undo entry per pointermove dab — a UX change, documented: per-stroke
//! is what the seam tool already shipped and what paint tools conventionally
//! undo). `mask_draw_brush` remains as the single-dab primitive.
//!
//! Mask-panel affordances: `mask_fill` (flood-fill a
//! contiguous region in one channel), `mask_copy`/`mask_paste` (in-memory
//! clipboard between images), and `mask_save_png`/`mask_load_png` (user-picked
//! PNG export/import of the mask raster — the project-side asset path is the
//! same `write_mask_asset_png` sidecar the brush commands use).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::ipc;
use crate::paths;
use crate::services::diag::diag_string;
use crate::services::preview::{
    encode_preview_frame_bytes, get_cached_artifacts, mask_overlay_png,
};
use crate::services::project::project_enabled_only_with_mapping;
use crate::services::session::{
    apply_edit, maybe_autosave, maybe_autosave_handles, session_response, session_response_handles,
    ProjectStateResponse,
};
use crate::settings;
use crate::AppState;
use crate::SessionState;

/// Run one blocking mask edit core on spawn_blocking
/// (see `detail_view_save_snapshot` in commands/editor.rs). The
/// closure owns cloned session/settings handles and acquires the session
/// lock INSIDE the blocking task — a guard is never held across the await.
/// The cores' edit + autosave + response sequences are byte-identical to the
/// previous sync command bodies; they just run off the main thread (the mask
/// PNG decode, per-dab drawing, sidecar PNG encode + write are long).
async fn spawn_blocking_mask_edit<T: Send + 'static>(
    state: &AppState,
    task_error_label: &'static str,
    edit: impl FnOnce(
            &Arc<Mutex<SessionState>>,
            &Arc<Mutex<settings::UserSettingsV1>>,
        ) -> Result<T, String>
        + Send
        + 'static,
) -> Result<T, String> {
    let session_arc = state.session.clone();
    let settings_arc = state.settings.clone();
    tauri::async_runtime::spawn_blocking(move || edit(&session_arc, &settings_arc))
        .await
        .map_err(|e| format!("{task_error_label} task failed: {e}"))?
}

/// Sidecar metadata for the mask suggestion overlay frames.
#[derive(Debug, Serialize)]
struct MaskSuggestOverlayMeta {
    kind: String,
    source: String,
    plugin_id: Option<String>,
    mask_present: bool,
    width: u32,
    height: u32,
}

fn merge_mask_max(
    base: &mut aurastitch_core::render::MaskImage,
    add: &aurastitch_core::render::MaskImage,
) -> Result<(), String> {
    if base.width != add.width || base.height != add.height {
        return Err(format!(
            "mask size mismatch: base={}x{} add={}x{}",
            base.width, base.height, add.width, add.height
        ));
    }
    if base.values.len() != add.values.len() {
        return Err("mask values length mismatch".to_string());
    }
    for (a, b) in base.values.iter_mut().zip(add.values.iter()) {
        *a = (*a).max(*b);
    }
    Ok(())
}

fn mask_has_any_marks(mask: &aurastitch_core::render::MaskImage) -> bool {
    mask.values.iter().any(|v| *v != 0)
}

fn parse_apply_mode(mode: &str) -> Result<&'static str, String> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "" | "merge" | "merge_max" | "max" => Ok("merge_max"),
        "replace" => Ok("replace"),
        other => Err(format!(
            "unknown apply mode: {other} (expected merge_max|replace)"
        )),
    }
}

enum MaskImageSource {
    Mask(PathBuf),
    Image(PathBuf),
}

// Only resolve session-owned paths while holding the session lock. Decoding
// and probing dimensions can then run independently of the session.
fn mask_image_source(session: &SessionState, image_id: u32) -> Result<MaskImageSource, String> {
    let project_dir = session
        .project_path
        .as_ref()
        .and_then(|p| p.parent())
        .unwrap_or_else(|| Path::new("."));
    if let Some(m_ref) = session.project.masks.get(&image_id) {
        Ok(MaskImageSource::Mask(project_dir.join(&m_ref.path)))
    } else {
        let img_info = session
            .project
            .images
            .get(image_id as usize)
            .ok_or_else(|| format!("invalid image_id: {image_id}"))?;
        Ok(MaskImageSource::Image(
            project_dir.join(&img_info.image.path),
        ))
    }
}

fn load_mask_image(source: MaskImageSource) -> Result<aurastitch_core::render::MaskImage, String> {
    match source {
        MaskImageSource::Mask(p) => {
            let img = aurastitch_core::input_guard::open_image(&p)
                .map_err(|e| format!("failed to open mask {}: {e}", p.display()))?;
            Ok(aurastitch_core::render::MaskImage::from_image_rgb(&img))
        }
        MaskImageSource::Image(abs) => {
            let (w, h) = aurastitch_core::input::load_image_dimensions(&abs)
                .map_err(|e| format!("failed to get dimensions for {}: {e}", abs.display()))?;
            Ok(aurastitch_core::render::MaskImage::new_empty(w, h))
        }
    }
}

fn get_mask_image(
    session: &SessionState,
    image_id: u32,
) -> Result<aurastitch_core::render::MaskImage, String> {
    load_mask_image(mask_image_source(session, image_id)?)
}

fn save_mask_image(
    session: &mut SessionState,
    image_id: u32,
    mask: &aurastitch_core::render::MaskImage,
) -> Result<(), String> {
    let project_dir = session
        .project_path
        .as_ref()
        .and_then(|p| p.parent())
        .unwrap_or_else(|| Path::new("."));
    let img_info = session
        .project
        .images
        .get(image_id as usize)
        .ok_or_else(|| format!("invalid image_id: {image_id}"))?;
    let img_hash = img_info.image.content_hash.as_deref().unwrap_or("nohash");

    let m_ref = aurastitch_project::write_mask_asset_png(project_dir, image_id, img_hash, mask)
        .map_err(|e| e.to_string())?;
    session.project.masks.insert(image_id, m_ref);
    session.dirty = true;
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_get_overlay(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    opacity: f64,
) -> Result<tauri::ipc::Response, String> {
    let source = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        mask_image_source(&session, image_id)?
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mask = load_mask_image(source)?;
        let png_bytes = mask_overlay_png(&mask, opacity)?;
        // Binary IPC envelope: dims sidecar + the raw PNG payload.
        Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
            &serde_json::json!({ "width": mask.width, "height": mask.height }),
            &[&png_bytes],
        )?))
    })
    .await
    .map_err(|e| format!("mask overlay task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn mask_suggest_semantic_plugin_ids(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let guard = state
        .pipeline
        .lock()
        .map_err(|_| "pipeline lock poisoned".to_string())?;
    Ok(guard.plugins.semantic_ids())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_suggest_deghost_exclude_get_overlay(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    opacity: f64,
    ghost_threshold: f32,
    dev_threshold_ratio: f32,
) -> Result<tauri::ipc::Response, String> {
    let (project_path, project) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (proj_path, session.project.clone())
    };

    let (enabled_project, old_to_new, _new_to_old) = project_enabled_only_with_mapping(&project);
    let Some(&new_id) = old_to_new.get(&image_id) else {
        // Image is disabled; return an empty suggestion overlay with correct dimensions.
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let cur = get_mask_image(&session, image_id)?;
        let empty = aurastitch_core::render::MaskImage::new_empty(cur.width, cur.height);
        let png = mask_overlay_png(&empty, opacity)?;
        return Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
            &MaskSuggestOverlayMeta {
                kind: "deghost_exclude".to_string(),
                source: "heuristic".to_string(),
                plugin_id: None,
                mask_present: false,
                width: cur.width,
                height: cur.height,
            },
            &[&png],
        )?));
    };

    // The artifacts compute (full final-artifacts pipeline on a cache
    // miss) plus the per-image deghost suggestion are long CPU work — run on
    // spawn_blocking with the UI-path try_lock policy for the pipeline.
    let suggested = {
        let pipeline = state.pipeline.clone();
        let artifact_cache = state.artifact_cache.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let artifacts =
                get_cached_artifacts(&pipeline, &artifact_cache, &project_path, &enabled_project)?;
            let Some(bias) = artifacts.deghost.as_ref() else {
                return Err("deghost is disabled; set photometric.deghost=on".to_string());
            };
            let suggested = aurastitch_core::deghost::suggest_exclude_masks_from_bias(
                &artifacts.images,
                &artifacts.cameras,
                &artifacts.project.editor,
                artifacts.localwarp.as_ref(),
                bias,
                ghost_threshold,
                dev_threshold_ratio,
            )
            .map_err(|e| diag_string("mask_suggest_deghost", anyhow::Error::new(e)))?;
            Ok::<_, String>(suggested.get(&new_id).cloned())
        })
        .await
        .map_err(|e| format!("deghost suggestion task failed: {e}"))??
    };

    if let Some(mask) = suggested {
        let png = mask_overlay_png(&mask, opacity)?;
        Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
            &MaskSuggestOverlayMeta {
                kind: "deghost_exclude".to_string(),
                source: "heuristic".to_string(),
                plugin_id: None,
                mask_present: mask_has_any_marks(&mask),
                width: mask.width,
                height: mask.height,
            },
            &[&png],
        )?))
    } else {
        // No suggested mask for this image (e.g. no ghosty regions).
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let cur = get_mask_image(&session, image_id)?;
        let empty = aurastitch_core::render::MaskImage::new_empty(cur.width, cur.height);
        let png = mask_overlay_png(&empty, opacity)?;
        Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
            &MaskSuggestOverlayMeta {
                kind: "deghost_exclude".to_string(),
                source: "heuristic".to_string(),
                plugin_id: None,
                mask_present: false,
                width: cur.width,
                height: cur.height,
            },
            &[&png],
        )?))
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_suggest_semantic_get_overlay(
    state: tauri::State<'_, AppState>,
    image_id: u32,
    plugin_id: String,
    opacity: f64,
) -> Result<tauri::ipc::Response, String> {
    let (project_path, project) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (proj_path, session.project.clone())
    };
    let (enabled_project, old_to_new, _new_to_old) = project_enabled_only_with_mapping(&project);
    let Some(&new_id) = old_to_new.get(&image_id) else {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let cur = get_mask_image(&session, image_id)?;
        let empty = aurastitch_core::render::MaskImage::new_empty(cur.width, cur.height);
        let png = mask_overlay_png(&empty, opacity)?;
        return Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
            &MaskSuggestOverlayMeta {
                kind: "semantic".to_string(),
                source: "plugin".to_string(),
                plugin_id: Some(plugin_id),
                mask_present: false,
                width: cur.width,
                height: cur.height,
            },
            &[&png],
        )?));
    };

    // The semantic plugin suggestion runs under the shared pipeline
    // mutex (often an external process) — spawn_blocking + UI-path try_lock.
    let suggested = {
        let pipeline = state.pipeline.clone();
        let project_path = project_path.clone();
        let plugin_id_for_task = plugin_id.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let mut guard = pipeline
                .try_lock()
                .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
            let suggested = guard
                .suggest_semantic_masks(&project_path, &enabled_project, &plugin_id_for_task)
                .map_err(|e| diag_string("mask_suggest_semantic", e))?;
            Ok::<_, String>(suggested.get(&new_id).cloned())
        })
        .await
        .map_err(|e| format!("semantic suggestion task failed: {e}"))??
    };

    if let Some(mask) = suggested {
        let png = mask_overlay_png(&mask, opacity)?;
        Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
            &MaskSuggestOverlayMeta {
                kind: "semantic".to_string(),
                source: "plugin".to_string(),
                plugin_id: Some(plugin_id),
                mask_present: mask_has_any_marks(&mask),
                width: mask.width,
                height: mask.height,
            },
            &[&png],
        )?))
    } else {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let cur = get_mask_image(&session, image_id)?;
        let empty = aurastitch_core::render::MaskImage::new_empty(cur.width, cur.height);
        let png = mask_overlay_png(&empty, opacity)?;
        Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
            &MaskSuggestOverlayMeta {
                kind: "semantic".to_string(),
                source: "plugin".to_string(),
                plugin_id: Some(plugin_id),
                mask_present: false,
                width: cur.width,
                height: cur.height,
            },
            &[&png],
        )?))
    }
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) fn mask_suggest_apply_lens_group(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    kind: String,
    plugin_id: Option<String>,
    apply_mode: String,
    ghost_threshold: Option<f32>,
    dev_threshold_ratio: Option<f32>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_suggest_apply_lens_group",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let mode = parse_apply_mode(&apply_mode)?;

    let (project_path, project) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (proj_path, session.project.clone())
    };

    let (enabled_project, old_to_new, new_to_old) = project_enabled_only_with_mapping(&project);
    let Some(&base_new_id) = old_to_new.get(&image_id) else {
        return Err("image is disabled; enable it before applying suggestions".to_string());
    };

    let base_lens_group_id = enabled_project
        .images
        .get(base_new_id as usize)
        .and_then(|img| img.lens_group_id.as_deref())
        .map(|s| s.to_string());

    // Resolve which enabled images are in the same lens group.
    let mut target_new_ids: Vec<u32> = Vec::new();
    for (idx, img) in enabled_project.images.iter().enumerate() {
        let gid = img.lens_group_id.as_deref().map(|s| s.to_string());
        if gid == base_lens_group_id {
            target_new_ids.push(idx as u32);
        }
    }
    if target_new_ids.is_empty() {
        // Should not happen (base image should always match itself).
        target_new_ids.push(base_new_id);
    }

    let kind_norm = kind.trim().to_ascii_lowercase();
    let suggested: BTreeMap<u32, aurastitch_core::render::MaskImage> =
        if kind_norm == "deghost_exclude" {
            let artifacts = get_cached_artifacts(
                &state.pipeline,
                &state.artifact_cache,
                &project_path,
                &enabled_project,
            )?;
            let Some(bias) = artifacts.deghost.as_ref() else {
                return Err("deghost is disabled; set photometric.deghost=on".to_string());
            };
            aurastitch_core::deghost::suggest_exclude_masks_from_bias(
                &artifacts.images,
                &artifacts.cameras,
                &artifacts.project.editor,
                artifacts.localwarp.as_ref(),
                bias,
                ghost_threshold.unwrap_or(0.7),
                dev_threshold_ratio.unwrap_or(0.5),
            )
            .map_err(|e| diag_string("mask_suggest_deghost", anyhow::Error::new(e)))?
        } else if kind_norm == "semantic" {
            let pid = plugin_id
                .as_deref()
                .ok_or_else(|| "plugin_id is required for semantic suggestions".to_string())?;
            let mut guard = state
                .pipeline
                .lock()
                .map_err(|_| "pipeline lock poisoned".to_string())?;
            guard
                .suggest_semantic_masks(&project_path, &enabled_project, pid)
                .map_err(|e| diag_string("mask_suggest_semantic", e))?
        } else {
            return Err(format!("unknown suggestion kind: {kind}"));
        };

    // Filter to lens-group targets and to non-empty suggestions.
    let mut filtered: BTreeMap<u32, aurastitch_core::render::MaskImage> = BTreeMap::new();
    for new_id in target_new_ids {
        if let Some(m) = suggested.get(&new_id) {
            if mask_has_any_marks(m) {
                filtered.insert(new_id, m.clone());
            }
        }
    }
    if filtered.is_empty() {
        return session_response(&state);
    }

    let mut session = state.session.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        for (new_id, smask) in &filtered {
            let idx = *new_id as usize;
            let old_id = *new_to_old
                .get(idx)
                .ok_or_else(|| format!("internal id remap error for new_id={new_id}"))?;
            let mut cur = {
                let s: &SessionState = &*session;
                get_mask_image(s, old_id)
            }?;
            match mode {
                "replace" => {
                    cur = smask.clone();
                }
                _ => {
                    merge_mask_max(&mut cur, smask)?;
                }
            }
            save_mask_image(session, old_id, &cur)?;
        }
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) fn mask_suggest_apply(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    kind: String,
    plugin_id: Option<String>,
    apply_mode: String,
    ghost_threshold: Option<f32>,
    dev_threshold_ratio: Option<f32>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_suggest_apply",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let mode = parse_apply_mode(&apply_mode)?;

    let (project_path, project) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (proj_path, session.project.clone())
    };
    let (enabled_project, old_to_new, _new_to_old) = project_enabled_only_with_mapping(&project);
    let Some(&new_id) = old_to_new.get(&image_id) else {
        return Err("image is disabled; enable it before applying suggestions".to_string());
    };

    let kind_norm = kind.trim().to_ascii_lowercase();
    let suggested_mask: Option<aurastitch_core::render::MaskImage> =
        if kind_norm == "deghost_exclude" {
            let artifacts = get_cached_artifacts(
                &state.pipeline,
                &state.artifact_cache,
                &project_path,
                &enabled_project,
            )?;
            let Some(bias) = artifacts.deghost.as_ref() else {
                return Err("deghost is disabled; set photometric.deghost=on".to_string());
            };
            let suggested = aurastitch_core::deghost::suggest_exclude_masks_from_bias(
                &artifacts.images,
                &artifacts.cameras,
                &artifacts.project.editor,
                artifacts.localwarp.as_ref(),
                bias,
                ghost_threshold.unwrap_or(0.7),
                dev_threshold_ratio.unwrap_or(0.5),
            )
            .map_err(|e| diag_string("mask_suggest_deghost", anyhow::Error::new(e)))?;
            suggested.get(&new_id).cloned()
        } else if kind_norm == "semantic" {
            let pid = plugin_id
                .as_deref()
                .ok_or_else(|| "plugin_id is required for semantic suggestions".to_string())?;
            let mut guard = state
                .pipeline
                .lock()
                .map_err(|_| "pipeline lock poisoned".to_string())?;
            let suggested = guard
                .suggest_semantic_masks(&project_path, &enabled_project, pid)
                .map_err(|e| diag_string("mask_suggest_semantic", e))?;
            suggested.get(&new_id).cloned()
        } else {
            return Err(format!("unknown suggestion kind: {kind}"));
        };

    let Some(smask) = suggested_mask else {
        // Nothing to apply.
        return session_response(&state);
    };

    if !mask_has_any_marks(&smask) {
        return session_response(&state);
    }

    let mut session = state.session.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        let mut cur = {
            let s: &SessionState = &*session;
            get_mask_image(s, image_id)
        }?;
        match mode {
            "replace" => {
                cur = smask.clone();
            }
            _ => {
                merge_mask_max(&mut cur, &smask)?;
            }
        }
        save_mask_image(session, image_id, &cur)?;
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn mask_suggest_apply_all(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    kind: String,
    plugin_id: Option<String>,
    apply_mode: String,
    ghost_threshold: Option<f32>,
    dev_threshold_ratio: Option<f32>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_suggest_apply_all",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let mode = parse_apply_mode(&apply_mode)?;

    let (project_path, project) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        (proj_path, session.project.clone())
    };
    let (enabled_project, _old_to_new, new_to_old) = project_enabled_only_with_mapping(&project);

    let kind_norm = kind.trim().to_ascii_lowercase();
    let suggested: BTreeMap<u32, aurastitch_core::render::MaskImage> =
        if kind_norm == "deghost_exclude" {
            let artifacts = get_cached_artifacts(
                &state.pipeline,
                &state.artifact_cache,
                &project_path,
                &enabled_project,
            )?;
            let Some(bias) = artifacts.deghost.as_ref() else {
                return Err("deghost is disabled; set photometric.deghost=on".to_string());
            };
            aurastitch_core::deghost::suggest_exclude_masks_from_bias(
                &artifacts.images,
                &artifacts.cameras,
                &artifacts.project.editor,
                artifacts.localwarp.as_ref(),
                bias,
                ghost_threshold.unwrap_or(0.7),
                dev_threshold_ratio.unwrap_or(0.5),
            )
            .map_err(|e| diag_string("mask_suggest_deghost", anyhow::Error::new(e)))?
        } else if kind_norm == "semantic" {
            let pid = plugin_id
                .as_deref()
                .ok_or_else(|| "plugin_id is required for semantic suggestions".to_string())?;
            let mut guard = state
                .pipeline
                .lock()
                .map_err(|_| "pipeline lock poisoned".to_string())?;
            guard
                .suggest_semantic_masks(&project_path, &enabled_project, pid)
                .map_err(|e| diag_string("mask_suggest_semantic", e))?
        } else {
            return Err(format!("unknown suggestion kind: {kind}"));
        };

    if suggested.is_empty() {
        return session_response(&state);
    }

    let suggested: BTreeMap<u32, aurastitch_core::render::MaskImage> = suggested
        .into_iter()
        .filter(|(_id, m)| mask_has_any_marks(m))
        .collect();
    if suggested.is_empty() {
        return session_response(&state);
    }

    let mut session = state.session.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        for (new_id, smask) in &suggested {
            let idx = *new_id as usize;
            let old_id = *new_to_old
                .get(idx)
                .ok_or_else(|| format!("internal id remap error for new_id={new_id}"))?;
            let mut cur = {
                let s: &SessionState = &*session;
                get_mask_image(s, old_id)
            }?;
            match mode {
                "replace" => {
                    cur = smask.clone();
                }
                _ => {
                    merge_mask_max(&mut cur, smask)?;
                }
            }
            save_mask_image(session, old_id, &cur)?;
        }
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) fn mask_draw_brush(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    cx: u32,
    cy: u32,
    radius: u32,
    channel: usize,
    value: u8,
    hardness: f64,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_draw_brush",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let mut session = state.session.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        let mut mask = {
            let s: &SessionState = &*session;
            get_mask_image(s, image_id)
        }?;
        mask.draw_brush(cx, cy, radius, channel, value, hardness);
        save_mask_image(session, image_id, &mask)?;
        Ok(())
    })?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}

/// One brush dab in mask-raster (source-image) pixel coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct MaskStrokeDabV1 {
    pub x: u32,
    pub y: u32,
}

/// Stroke cap, shared with the seam tool (one bounded-stroke policy): a
/// single stroke can never ask for unbounded work (the frontend caps its own
/// drag samples; the backend re-checks).
pub(crate) const MAX_MASK_STROKE_DABS: usize = crate::commands::seam_constraints::MAX_STROKE_DABS;

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn mask_draw_brush_stroke(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    dabs: Vec<MaskStrokeDabV1>,
    radius: u32,
    channel: usize,
    value: u8,
    hardness: f64,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_draw_brush_stroke",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // Was a sync command — the mask PNG decode, per-dab drawing
    // and sidecar PNG encode + write ran on the main thread per stroke.
    spawn_blocking_mask_edit(&state, "mask stroke", move |session_arc, settings_arc| {
        mask_draw_brush_stroke_core(
            session_arc,
            settings_arc,
            image_id,
            dabs,
            radius,
            channel,
            value,
            hardness,
        )
    })
    .await
}

/// One stroke = one `apply_edit` snapshot = one undo entry. The mask is
/// loaded once, every dab is drawn into it, and the sidecar is written once
/// (the per-dab path wrote one PNG per dab).
#[cfg(test)] // Test-only entry: the IPC command now runs the core on spawn_blocking.
pub(crate) fn mask_draw_brush_stroke_inner(
    state: &AppState,
    image_id: u32,
    dabs: Vec<MaskStrokeDabV1>,
    radius: u32,
    channel: usize,
    value: u8,
    hardness: f64,
) -> Result<ProjectStateResponse, String> {
    mask_draw_brush_stroke_core(
        &state.session,
        &state.settings,
        image_id,
        dabs,
        radius,
        channel,
        value,
        hardness,
    )
}

/// Blocking edit core over the session/settings handles (so a
/// spawn_blocking closure can own the cloned `Arc`s). Same lock
/// acquisitions as the original sync body.
#[allow(clippy::too_many_arguments)]
fn mask_draw_brush_stroke_core(
    session_arc: &Arc<Mutex<SessionState>>,
    settings_arc: &Arc<Mutex<settings::UserSettingsV1>>,
    image_id: u32,
    dabs: Vec<MaskStrokeDabV1>,
    radius: u32,
    channel: usize,
    value: u8,
    hardness: f64,
) -> Result<ProjectStateResponse, String> {
    // A stray pointerup with no drag is not an edit: skip the undo entry
    // entirely (the frontend only commits non-empty strokes; re-checked here).
    if dabs.is_empty() {
        return session_response_handles(session_arc, settings_arc);
    }
    let mut session = session_arc.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        if dabs.len() > MAX_MASK_STROKE_DABS {
            return Err(format!(
                "stroke too long: {} dabs (max {MAX_MASK_STROKE_DABS})",
                dabs.len()
            ));
        }
        let mut mask = {
            let s: &SessionState = &*session;
            get_mask_image(s, image_id)
        }?;
        for dab in &dabs {
            mask.draw_brush(dab.x, dab.y, radius, channel, value, hardness);
        }
        save_mask_image(session, image_id, &mask)?;
        Ok(())
    })?;
    maybe_autosave_handles(settings_arc, &mut session)?;
    drop(session);
    session_response_handles(session_arc, settings_arc)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_clear(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_clear",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // Was a sync command — the mask PNG decode + sidecar
    // encode + write ran on the main thread.
    spawn_blocking_mask_edit(&state, "mask clear", move |session_arc, settings_arc| {
        let mut session = session_arc.lock().map_err(|_| "session lock poisoned")?;
        apply_edit(&mut session, |session| {
            let mut mask = {
                let s: &SessionState = &*session;
                get_mask_image(s, image_id)
            }?;
            mask.clear();
            save_mask_image(session, image_id, &mask)?;
            Ok(())
        })?;
        maybe_autosave_handles(settings_arc, &mut session)?;
        drop(session);
        session_response_handles(session_arc, settings_arc)
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_invert_exclude(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_invert_exclude",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // Was a sync command — the mask PNG decode + sidecar
    // encode + write ran on the main thread.
    spawn_blocking_mask_edit(&state, "mask invert", move |session_arc, settings_arc| {
        let mut session = session_arc.lock().map_err(|_| "session lock poisoned")?;
        apply_edit(&mut session, |session| {
            let mut mask = {
                let s: &SessionState = &*session;
                get_mask_image(s, image_id)
            }?;
            mask.invert_exclude();
            save_mask_image(session, image_id, &mask)?;
            Ok(())
        })?;
        maybe_autosave_handles(settings_arc, &mut session)?;
        drop(session);
        session_response_handles(session_arc, settings_arc)
    })
    .await
}

/// Flood-fill one contiguous region of the mask raster into a channel
/// (Mask-panel Fill). The region is the 4-connected span of pixels
/// whose channel byte equals the seed pixel's channel byte (classic paint
/// bucket semantics); every pixel of it is set to `value`, shaped by the
/// panel's Hardness slider (`hardness` 0..1: the region is the same flood
/// for every hardness, the rim fades over `20 * (1 - hardness)` pixels via
/// the shared brush profile — see
/// [`aurastitch_core::render::MaskImage::flood_fill_region`]; 1 = the
/// historical hard flood). One `apply_edit` snapshot = one undo entry, like
/// a committed brush stroke.
#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn mask_fill(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    cx: u32,
    cy: u32,
    channel: usize,
    value: u8,
    hardness: f64,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_fill",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // Was a sync command — the mask PNG decode, flood fill and
    // sidecar encode + write ran on the main thread.
    spawn_blocking_mask_edit(&state, "mask fill", move |session_arc, settings_arc| {
        mask_fill_core(
            session_arc,
            settings_arc,
            image_id,
            cx,
            cy,
            channel,
            value,
            hardness,
        )
    })
    .await
}

#[cfg(test)] // Test-only entry: the IPC command now runs the core on spawn_blocking.
pub(crate) fn mask_fill_inner(
    state: &AppState,
    image_id: u32,
    cx: u32,
    cy: u32,
    channel: usize,
    value: u8,
    hardness: f64,
) -> Result<ProjectStateResponse, String> {
    mask_fill_core(
        &state.session,
        &state.settings,
        image_id,
        cx,
        cy,
        channel,
        value,
        hardness,
    )
}

/// Blocking edit core over the session/settings handles (see
/// `mask_draw_brush_stroke_core`).
#[allow(clippy::too_many_arguments)]
fn mask_fill_core(
    session_arc: &Arc<Mutex<SessionState>>,
    settings_arc: &Arc<Mutex<settings::UserSettingsV1>>,
    image_id: u32,
    cx: u32,
    cy: u32,
    channel: usize,
    value: u8,
    hardness: f64,
) -> Result<ProjectStateResponse, String> {
    let mut session = session_arc.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        let mut mask = {
            let s: &SessionState = &*session;
            get_mask_image(s, image_id)
        }?;
        mask.flood_fill_region(cx, cy, channel, value, hardness)
            .map_err(|e| e.to_string())?;
        save_mask_image(session, image_id, &mask)?;
        Ok(())
    })?;
    maybe_autosave_handles(settings_arc, &mut session)?;
    drop(session);
    session_response_handles(session_arc, settings_arc)
}

/// In-memory mask clipboard (`mask_copy` -> `mask_paste`, affordance):
/// process-global, holds the full raster of the last copied image. Never
/// persisted; the copy is lost when the app exits.
static MASK_CLIPBOARD: std::sync::OnceLock<
    std::sync::Mutex<Option<aurastitch_core::render::MaskImage>>,
> = std::sync::OnceLock::new();

fn mask_clipboard() -> &'static std::sync::Mutex<Option<aurastitch_core::render::MaskImage>> {
    MASK_CLIPBOARD.get_or_init(|| std::sync::Mutex::new(None))
}

/// Copy an image's mask raster into the internal clipboard. Like `mask_paste`
/// this is an undo-tracked edit (one `apply_edit` snapshot each) so the
/// clipboard operations participate in the same undo history as painting.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_copy(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    source_image_id: u32,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_copy",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // Was a sync command — the mask PNG decode ran on the main
    // thread.
    spawn_blocking_mask_edit(&state, "mask copy", move |session_arc, settings_arc| {
        mask_copy_core(session_arc, settings_arc, source_image_id)
    })
    .await
}

#[cfg(test)] // Test-only entry: the IPC command now runs the core on spawn_blocking.
pub(crate) fn mask_copy_inner(
    state: &AppState,
    source_image_id: u32,
) -> Result<ProjectStateResponse, String> {
    mask_copy_core(&state.session, &state.settings, source_image_id)
}

/// Blocking edit core over the session/settings handles (see
/// `mask_draw_brush_stroke_core`).
fn mask_copy_core(
    session_arc: &Arc<Mutex<SessionState>>,
    settings_arc: &Arc<Mutex<settings::UserSettingsV1>>,
    source_image_id: u32,
) -> Result<ProjectStateResponse, String> {
    let mut session = session_arc.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        let mask = {
            let s: &SessionState = &*session;
            get_mask_image(s, source_image_id)
        }?;
        let mut clipboard = mask_clipboard()
            .lock()
            .map_err(|_| "mask clipboard lock poisoned")?;
        *clipboard = Some(mask);
        Ok(())
    })?;
    drop(session);
    session_response_handles(session_arc, settings_arc)
}

/// Replace the target image's mask raster with the clipboard content (one
/// undo entry). The pasted raster is stored through the normal content-
/// addressed sidecar path, so the target keeps its own mask asset.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_paste(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_paste",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // Was a sync command — the mask PNG decode + sidecar
    // encode + write ran on the main thread.
    spawn_blocking_mask_edit(&state, "mask paste", move |session_arc, settings_arc| {
        mask_paste_core(session_arc, settings_arc, image_id)
    })
    .await
}

#[cfg(test)] // Test-only entry: the IPC command now runs the core on spawn_blocking.
pub(crate) fn mask_paste_inner(
    state: &AppState,
    image_id: u32,
) -> Result<ProjectStateResponse, String> {
    mask_paste_core(&state.session, &state.settings, image_id)
}

/// Blocking edit core over the session/settings handles (see
/// `mask_draw_brush_stroke_core`).
fn mask_paste_core(
    session_arc: &Arc<Mutex<SessionState>>,
    settings_arc: &Arc<Mutex<settings::UserSettingsV1>>,
    image_id: u32,
) -> Result<ProjectStateResponse, String> {
    let clipboard_mask = {
        let clipboard = mask_clipboard()
            .lock()
            .map_err(|_| "mask clipboard lock poisoned")?;
        clipboard
            .as_ref()
            .cloned()
            .ok_or_else(|| "mask clipboard is empty; copy a mask first".to_string())?
    };
    let mut session = session_arc.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        // The clipboard must match the target raster (source-image dims),
        // same contract as the brush coordinate space.
        let target = {
            let s: &SessionState = &*session;
            get_mask_image(s, image_id)
        }?;
        if clipboard_mask.width != target.width || clipboard_mask.height != target.height {
            return Err(format!(
                "mask size mismatch: clipboard={}x{} target={}x{}",
                clipboard_mask.width, clipboard_mask.height, target.width, target.height
            ));
        }
        save_mask_image(session, image_id, &clipboard_mask)?;
        Ok(())
    })?;
    maybe_autosave_handles(settings_arc, &mut session)?;
    drop(session);
    session_response_handles(session_arc, settings_arc)
}

#[derive(Debug, Serialize)]
pub(crate) struct MaskPngResponse {
    pub path: String,
    pub width: u32,
    pub height: u32,
}

/// Write the image's current mask raster as an RGB PNG to a user-picked save
/// path ("Save mask"). `out_path` comes from the frontend save dialog
/// and is admitted through the typed save-path intake, like the other
/// FilesystemExport commands.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_save_png(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    out_path: String,
) -> Result<MaskPngResponse, String> {
    ipc::authorize_in_window(
        "mask_save_png",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let out_path = paths::user_picked_save_path(&out_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    mask_save_png_inner(&state, image_id, &out_path).await
}

pub(crate) async fn mask_save_png_inner(
    state: &AppState,
    image_id: u32,
    out_path: &Path,
) -> Result<MaskPngResponse, String> {
    let (mask, out_path) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        let mask = get_mask_image(&session, image_id)?;
        (mask, out_path.to_path_buf())
    };
    // Full-canvas PNG encode + file write are long — spawn_blocking.
    tauri::async_runtime::spawn_blocking(move || {
        let img = image::RgbImage::from_raw(mask.width, mask.height, mask.values.clone())
            .ok_or_else(|| "mask buffer size mismatch".to_string())?;
        image::DynamicImage::ImageRgb8(img)
            .save(&out_path)
            .map_err(|e| format!("write {}: {e}", out_path.display()))?;
        Ok::<_, String>(MaskPngResponse {
            path: out_path.display().to_string(),
            width: mask.width,
            height: mask.height,
        })
    })
    .await
    .map_err(|e| format!("mask save task failed: {e}"))?
}

/// Load a user-picked mask PNG and store it as the image's project mask
/// asset ("Load mask"; one undo entry through the normal sidecar
/// write). The PNG must match the source image's dimensions — the mask
/// raster shares the brush coordinate space.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn mask_load_png(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
    path: String,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "mask_load_png",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let path = paths::user_picked_existing_file(&path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    mask_load_png_inner(&state, image_id, &path).await
}

pub(crate) async fn mask_load_png_inner(
    state: &AppState,
    image_id: u32,
    path: &Path,
) -> Result<ProjectStateResponse, String> {
    // Full-size mask PNG decode is long — spawn_blocking, then the
    // in-memory session edit below.
    let path = path.to_path_buf();
    let loaded = tauri::async_runtime::spawn_blocking(move || {
        let img = aurastitch_core::input_guard::open_image(&path)
            .map_err(|e| format!("failed to open mask {}: {e}", path.display()))?;
        Ok::<_, String>(aurastitch_core::render::MaskImage::from_image_rgb(&img))
    })
    .await
    .map_err(|e| format!("mask load task failed: {e}"))??;

    let mut session = state.session.lock().map_err(|_| "session lock poisoned")?;
    apply_edit(&mut session, |session| {
        let target = {
            let s: &SessionState = &*session;
            get_mask_image(s, image_id)
        }?;
        if loaded.width != target.width || loaded.height != target.height {
            return Err(format!(
                "mask size mismatch: png={}x{} image={}x{}",
                loaded.width, loaded.height, target.width, target.height
            ));
        }
        save_mask_image(session, image_id, &loaded)?;
        Ok(())
    })?;
    maybe_autosave(state, &mut session)?;
    drop(session);
    session_response(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;
    use crate::undo;
    use crate::{PreviewPathState, SessionState};
    use std::sync::{Arc, Mutex};

    fn session_in(dir: &tempfile::TempDir) -> SessionState {
        let mut project = blank_project();
        project.images = test_images();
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

    fn app_state(dir: &tempfile::TempDir) -> AppState {
        AppState {
            legacy: Arc::new(PreviewPathState::default()),
            thumb_cache: Mutex::new(crate::services::preview::ThumbCache::default()),
            settings: Arc::new(Mutex::new(crate::settings::UserSettingsV1::default())),
            session: Arc::new(Mutex::new(session_in(dir))),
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
        }
    }

    fn dab(x: u32, y: u32) -> MaskStrokeDabV1 {
        MaskStrokeDabV1 { x, y }
    }

    fn mask_ref(session: &SessionState, image_id: u32) -> aurastitch_project::MaskRefV1 {
        session
            .project
            .masks
            .get(&image_id)
            .cloned()
            .expect("mask ref stored")
    }

    #[test]
    fn overlay_source_snapshot_preserves_empty_and_saved_masks() {
        let dir = tempfile::tempdir().unwrap();
        image::RgbImage::new(4, 3)
            .save(dir.path().join("img0.png"))
            .unwrap();
        let mut session = session_in(&dir);
        let empty_source = mask_image_source(&session, 0).unwrap();
        let mut marked = aurastitch_core::render::MaskImage::new_empty(4, 3);
        marked.values[0] = 255;
        save_mask_image(&mut session, 0, &marked).unwrap();
        let saved_source = mask_image_source(&session, 0).unwrap();

        // A later session edit cannot change the selected source of an
        // already-dispatched overlay request.
        let empty = load_mask_image(empty_source).unwrap();
        assert_eq!((empty.width, empty.height), (4, 3));
        assert!(empty.values.iter().all(|value| *value == 0));
        let loaded = load_mask_image(saved_source).unwrap();
        assert_eq!(loaded.values, marked.values);
        assert_eq!(
            mask_overlay_png(&loaded, 0.5).unwrap(),
            mask_overlay_png(&marked, 0.5).unwrap()
        );
        assert!(mask_image_source(&session, 99).is_err());
    }

    /// One stroke = one undo entry: N dabs land in a single `apply_edit`
    /// snapshot, the sidecar is written once, and every dab is painted.
    #[test]
    fn stroke_coalesces_to_one_undo_entry() {
        let dir = tempfile::tempdir().unwrap();
        // The source image backing the fresh mask raster.
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        let state = app_state(&dir);

        mask_draw_brush_stroke_inner(
            &state,
            0,
            vec![dab(3, 3), dab(8, 4), dab(12, 9)],
            1,
            0,   // red channel (exclude)
            255, // full strength
            1.0,
        )
        .unwrap();

        let session = state.session.lock().unwrap();
        assert_eq!(session.undo.undo_len(), 1, "one undo entry per stroke");
        assert!(!session.undo.can_redo());
        assert!(session.dirty);
        let m_ref = session.project.masks.get(&0).expect("mask stored");
        assert!(m_ref.path.to_string_lossy().starts_with("assets/mask_0_"));
        let mask_path = dir.path().join(&m_ref.path);
        assert!(mask_path.is_file());
        // Every dab landed: load the sidecar back and check the centers.
        let img = image::open(&mask_path).unwrap();
        let mask = aurastitch_core::render::MaskImage::from_image_rgb(&img);
        for d in [dab(3, 3), dab(8, 4), dab(12, 9)] {
            let i = (d.y as usize * mask.width as usize + d.x as usize) * 3;
            assert_eq!(
                mask.values[i], 255,
                "red channel painted at {},{}",
                d.x, d.y
            );
        }
        // The green channel is untouched.
        let i = (4 * mask.width as usize + 8) * 3;
        assert_eq!(mask.values[i + 1], 0);
    }

    /// An empty stroke (stray pointerup) is not an edit: no undo entry, no
    /// sidecar, no mask ref.
    #[test]
    fn empty_stroke_is_a_no_edit() {
        let dir = tempfile::tempdir().unwrap();
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        let state = app_state(&dir);

        mask_draw_brush_stroke_inner(&state, 0, Vec::new(), 1, 0, 255, 1.0).unwrap();

        let session = state.session.lock().unwrap();
        assert_eq!(session.undo.undo_len(), 0);
        assert!(session.project.masks.is_empty());
        assert!(!session.dirty);
    }

    /// The backend re-checks the shared 8192-dab cap: an oversized stroke is
    /// rejected, `apply_edit` rolls back, and no undo entry is pushed.
    #[test]
    fn oversized_stroke_is_rejected() {
        assert_eq!(MAX_MASK_STROKE_DABS, 8192, "shared seam-tool cap");
        let dir = tempfile::tempdir().unwrap();
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        let state = app_state(&dir);

        let dabs: Vec<MaskStrokeDabV1> = (0..=MAX_MASK_STROKE_DABS)
            .map(|i| dab((i % 16) as u32, (i / 16 % 16) as u32))
            .collect();
        let err = mask_draw_brush_stroke_inner(&state, 0, dabs, 1, 0, 255, 1.0).unwrap_err();
        assert!(err.contains("stroke too long"), "{err}");

        let session = state.session.lock().unwrap();
        assert_eq!(
            session.undo.undo_len(),
            0,
            "no undo entry for a rejected stroke"
        );
        assert!(session.project.masks.is_empty());
    }

    /// The E3-style undo contract through the real command path: stroke A,
    /// stroke B, undo restores A's content-addressed sidecar ref, redo
    /// restores B's.
    #[test]
    fn stroke_undo_and_redo_restore_mask_refs() {
        let dir = tempfile::tempdir().unwrap();
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        let state = app_state(&dir);

        mask_draw_brush_stroke_inner(&state, 0, vec![dab(2, 2)], 1, 0, 255, 1.0).unwrap();
        let after_a = {
            let session = state.session.lock().unwrap();
            mask_ref(&session, 0)
        };
        mask_draw_brush_stroke_inner(&state, 0, vec![dab(10, 10)], 1, 0, 255, 1.0).unwrap();
        let after_b = {
            let session = state.session.lock().unwrap();
            mask_ref(&session, 0)
        };
        assert_ne!(
            after_a.path, after_b.path,
            "different strokes hash to different content-addressed sidecars"
        );

        let after_undo = crate::commands::project_lifecycle::project_undo_inner(&state).unwrap();
        assert_eq!(
            after_undo.project.masks.get(&0).map(|m| m.path.clone()),
            Some(after_a.path.clone()),
            "undo restores the stroke-A sidecar ref"
        );
        let after_redo = crate::commands::project_lifecycle::project_redo_inner(&state).unwrap();
        assert_eq!(
            after_redo.project.masks.get(&0).map(|m| m.path.clone()),
            Some(after_b.path.clone()),
            "redo restores the stroke-B sidecar ref"
        );
        // Content-addressed sidecars are never deleted by edits.
        assert!(dir.path().join(&after_a.path).is_file());
        assert!(dir.path().join(&after_b.path).is_file());
    }

    fn mask_channel_value(mask_path: &Path, x: u32, y: u32, channel: usize) -> u8 {
        let img = image::open(mask_path).unwrap();
        let mask = aurastitch_core::render::MaskImage::from_image_rgb(&img);
        mask.values[((y as usize * mask.width as usize + x as usize) * 3) + channel]
    }

    /// Fill: a 4-connected scanline flood fills the background run
    /// around a painted blob without crossing it; the blob's own value is
    /// untouched. One undo entry.
    #[test]
    fn fill_floods_the_connected_region() {
        let dir = tempfile::tempdir().unwrap();
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        let state = app_state(&dir);

        // A red blob in the top-left quadrant.
        mask_draw_brush_stroke_inner(&state, 0, vec![dab(3, 3)], 2, 0, 255, 1.0).unwrap();
        mask_fill_inner(&state, 0, 12, 12, 0, 128, 1.0).unwrap();

        let session = state.session.lock().unwrap();
        assert_eq!(
            session.undo.undo_len(),
            2,
            "stroke + fill = two undo entries"
        );
        let m_ref = session.project.masks.get(&0).expect("mask stored");
        let mask_path = dir.path().join(&m_ref.path);
        assert_eq!(
            mask_channel_value(&mask_path, 3, 3, 0),
            255,
            "the blob keeps its painted value"
        );
        assert_eq!(
            mask_channel_value(&mask_path, 12, 12, 0),
            128,
            "the background flood carries the fill value"
        );
        assert_eq!(
            mask_channel_value(&mask_path, 6, 3, 0),
            128,
            "a background pixel adjacent to the blob edge is filled (not part of the blob)"
        );
    }

    /// Fill hardness plumbing: the command threads the panel's Hardness
    /// slider into the core rim falloff. h=1 is the hard flood (every region
    /// pixel carries the value); h=0 fades from the region boundary (the
    /// boundary pixel itself untouched, interior rising monotonically);
    /// h=0.5 sits between them at a fixed distance. One undo entry per fill.
    #[test]
    fn fill_hardness_shapes_the_rim_falloff() {
        let hard_state = {
            let dir = tempfile::tempdir().unwrap();
            crate::services::preview::write_png(
                &dir.path().join("img0.png"),
                16,
                16,
                [40, 40, 40, 255],
            );
            let state = app_state(&dir);
            mask_draw_brush_stroke_inner(&state, 0, vec![dab(3, 3)], 2, 0, 255, 1.0).unwrap();
            mask_fill_inner(&state, 0, 12, 12, 0, 128, 1.0).unwrap();
            let session = state.session.lock().unwrap();
            let m_ref = session.project.masks.get(&0).expect("mask stored");
            (
                mask_channel_value(&dir.path().join(&m_ref.path), 12, 12, 0),
                mask_channel_value(&dir.path().join(&m_ref.path), 15, 15, 0),
            )
        };
        assert_eq!(hard_state.0, 128, "h=1: the interior carries the value");
        assert_eq!(hard_state.1, 128, "h=1: the whole region is hard-filled");

        let soft_at = |hardness: f64, x: u32, y: u32| {
            let dir = tempfile::tempdir().unwrap();
            crate::services::preview::write_png(
                &dir.path().join("img0.png"),
                16,
                16,
                [40, 40, 40, 255],
            );
            let state = app_state(&dir);
            mask_draw_brush_stroke_inner(&state, 0, vec![dab(3, 3)], 2, 0, 255, 1.0).unwrap();
            mask_fill_inner(&state, 0, 12, 12, 0, 128, hardness).unwrap();
            let session = state.session.lock().unwrap();
            let m_ref = session.project.masks.get(&0).expect("mask stored");
            mask_channel_value(&dir.path().join(&m_ref.path), x, y, 0)
        };

        // h=0 (widest rim): the boundary pixel (raster corner) is untouched;
        // the seed's city-block distance to the boundary is 3
        // (alpha = soft_brush_alpha(1 - 3/20, 0) = 0.85 → round(128*0.85)),
        // rising monotonically toward the interior.
        assert_eq!(soft_at(0.0, 15, 15), 0, "h=0: rim pixel untouched");
        assert_eq!(
            soft_at(0.0, 12, 12),
            (128.0 * aurastitch_core::render::soft_brush_alpha(1.0 - 3.0 / 20.0, 0.0)).round()
                as u8,
            "h=0: exact profile value at depth 3"
        );
        assert!(
            soft_at(0.0, 12, 12) > soft_at(0.0, 14, 14),
            "h=0: further from the boundary (depth 3 vs 1) = higher value"
        );
        assert!(
            soft_at(0.0, 12, 12) < 128,
            "h=0: the interior rim has not saturated at depth 3"
        );
        // h=0.5 (10px rim): a strictly larger alpha at the same depth than
        // the widest rim (higher hardness = more solid), but still faded
        // (below the hard value).
        assert!(
            soft_at(0.5, 12, 12) > soft_at(0.0, 12, 12),
            "higher hardness = more alpha at a fixed depth"
        );
        assert!(soft_at(0.5, 12, 12) < 128);
    }

    /// Fill validation: bad channel and out-of-bounds seeds are rejected
    /// before any edit, `apply_edit` rolls back, and no undo entry is pushed.
    #[test]
    fn fill_rejects_bad_channel_and_seed() {
        let dir = tempfile::tempdir().unwrap();
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        let state = app_state(&dir);

        let err = mask_fill_inner(&state, 0, 0, 0, 2, 255, 1.0).unwrap_err();
        assert!(err.contains("invalid mask channel"), "{err}");
        let err = mask_fill_inner(&state, 0, 16, 0, 0, 255, 1.0).unwrap_err();
        assert!(err.contains("out of bounds"), "{err}");

        let session = state.session.lock().unwrap();
        assert_eq!(session.undo.undo_len(), 0);
        assert!(session.project.masks.is_empty());
    }

    /// Copy/paste roundtrip: copy carries the source raster to the target
    /// through its own content-addressed sidecar; copy and paste each push
    /// one undo entry; paste before any copy is an error.
    #[test]
    fn copy_paste_roundtrip_one_undo_entry_each() {
        let dir = tempfile::tempdir().unwrap();
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        crate::services::preview::write_png(
            &dir.path().join("img1.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        let state = app_state(&dir);

        // Paste with an empty clipboard fails without any edit.
        let err = mask_paste_inner(&state, 1).unwrap_err();
        assert!(err.contains("clipboard is empty"), "{err}");

        mask_draw_brush_stroke_inner(&state, 0, vec![dab(3, 3)], 2, 0, 255, 1.0).unwrap();
        let source_ref = {
            let session = state.session.lock().unwrap();
            mask_ref(&session, 0)
        };
        mask_copy_inner(&state, 0).unwrap();
        mask_paste_inner(&state, 1).unwrap();

        let session = state.session.lock().unwrap();
        assert_eq!(
            session.undo.undo_len(),
            3,
            "stroke + copy + paste = three undo entries"
        );
        assert!(session.dirty);
        let target_ref = session.project.masks.get(&1).expect("pasted mask stored");
        assert_ne!(
            source_ref.path, target_ref.path,
            "the paste writes its own content-addressed sidecar"
        );
        assert_eq!(
            mask_channel_value(&dir.path().join(&target_ref.path), 3, 3, 0),
            255,
            "the pasted raster matches the copied blob"
        );
        assert_eq!(
            mask_channel_value(&dir.path().join(&target_ref.path), 12, 12, 0),
            0,
            "the pasted raster background stays unpainted"
        );
    }

    /// A clipboard raster from a different-sized image cannot be pasted
    /// (the mask raster shares the source-image coordinate space).
    #[test]
    fn paste_rejects_size_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        crate::services::preview::write_png(&dir.path().join("img1.png"), 8, 8, [40, 40, 40, 255]);
        let state = app_state(&dir);

        mask_copy_inner(&state, 0).unwrap();
        let err = mask_paste_inner(&state, 1).unwrap_err();
        assert!(err.contains("mask size mismatch"), "{err}");

        let session = state.session.lock().unwrap();
        assert_eq!(
            session.undo.undo_len(),
            1,
            "only the copy pushed an undo entry"
        );
        assert!(!session.project.masks.contains_key(&1));
    }

    /// Save/load PNG roundtrip: the exported PNG equals the stored mask
    /// raster, and importing it back through `mask_load_png` keeps the same
    /// content (a fresh sidecar for the same raster bytes) with one undo
    /// entry.
    #[test]
    fn save_and_load_png_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        crate::services::preview::write_png(
            &dir.path().join("img0.png"),
            16,
            16,
            [40, 40, 40, 255],
        );
        let state = app_state(&dir);
        mask_draw_brush_stroke_inner(&state, 0, vec![dab(3, 3)], 2, 1, 255, 1.0).unwrap();

        let out_path = dir.path().join("exported_mask.png");
        let response =
            tauri::async_runtime::block_on(mask_save_png_inner(&state, 0, &out_path)).unwrap();
        assert_eq!((response.width, response.height), (16, 16));
        assert_eq!(response.path, out_path.display().to_string());

        tauri::async_runtime::block_on(mask_load_png_inner(&state, 0, &out_path)).unwrap();
        let session = state.session.lock().unwrap();
        let m_ref = session.project.masks.get(&0).expect("mask stored");
        assert_eq!(
            mask_channel_value(&dir.path().join(&m_ref.path), 3, 3, 1),
            255,
            "the reimported mask keeps the painted green blob"
        );
    }
}
