//! Project lifecycle commands: get/new/open/save, image add/remove/reorder,
//! append, align-to-reference, undo/redo, autosave restore, and the rolling
//! recovery-point timeline.

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ipc;
use crate::paths;
use crate::services::diag::diag_string;
use crate::services::preview::session_project_dir;
use crate::services::project::{load_global_camera_sensor_db, remap_project_indices};
use crate::services::session::{
    apply_edit, autosave_path_for_project, blank_project, maybe_autosave, record_recent_path,
    remove_untitled_autosave, session_response, session_response_handles,
    with_session_edit_response, ProjectStateResponse,
};
use crate::settings;
use crate::undo;
use crate::AppState;
use crate::SessionState;

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_get(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    session_response(&state)
}

/// The project a new session starts with: what "back to default" goes back to.
#[tauri::command]
pub(crate) fn project_defaults() -> panobella_project::PanobellaProjectV1 {
    blank_project()
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_new(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_new",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    session.project_path = None;
    session.project = blank_project();
    session.editor_preview_mode = session.project.editor_ui.post_process.preview_mode;
    session.dirty = false;
    session.undo.clear();
    drop(session);
    // The only route here is the frontend's confirm-discard flow, so the
    // discarded untitled session's autosave must not keep re-offering itself.
    remove_untitled_autosave();
    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_open(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    path: String,
    keep_autosave: Option<bool>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_open",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let p = paths::user_picked_existing_file(&path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let mut proj = panobella_project::PanobellaProjectV1::load_json(&p)
        .map_err(|e| diag_string("project_open", e))?;
    crate::services::project_sanitize::normalize_photometric_seam_state(&mut proj);
    if let Some(project_dir) = p.parent() {
        crate::services::project_sanitize::absolutize_image_paths(&mut proj, project_dir);
    }
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let preview_mode = proj.editor_ui.post_process.preview_mode;
    session.project_path = Some(p.clone());
    session.project = proj;
    session.editor_preview_mode = preview_mode;
    session.dirty = false;
    session.undo.clear();
    drop(session);

    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    record_recent_path(&mut settings, &p, settings::RecentFileKindV1::Project);
    settings.save().map_err(|e| e.to_string())?;
    drop(settings);

    // Reached only after the confirm-discard flow, same as project_new: drop
    // the discarded untitled session's autosave. A file opened at launch
    // discards nothing, so an autosave left by a crash stays.
    if keep_autosave != Some(true) {
        remove_untitled_autosave();
    }
    session_response(&state)
}

/// UX review F2 ingest guard: reject paths the engine cannot decode before
/// they become project rows. The extension gate mirrors the engine's own
/// format routing (standard raster, JXL, JPEG-2000, `.insp`, HEIF, RAW); the
/// dimension probe is the engine's cheap header/IFD read for the formats it
/// covers (JXL/JPEG-2000 dimensions have no extension-based probe in the
/// `image` crate — their dedicated decoders validate at render time).
fn probe_input_decodable(path: &Path) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let known_ext = matches!(
        ext.as_str(),
        "jpg"
            | "jpeg"
            | "jpe"
            | "png"
            | "tif"
            | "tiff"
            | "hdr"
            | "exr"
            | "pbm"
            | "pgm"
            | "ppm"
            | "pnm"
            | "jxl"
            | "jp2"
            | "j2k"
            | "j2c"
            | "jpc"
            | "jpx"
            | "insp"
    ) || panobella_core::input::is_heif_extension(&ext)
        || panobella_core::raw::RawProcessor::is_raw_extension(&ext);
    if !known_ext {
        return Err("unsupported image format".to_string());
    }
    if matches!(ext.as_str(), "jxl" | "jp2" | "j2k" | "j2c" | "jpc" | "jpx") {
        return Ok(());
    }
    panobella_core::input::load_image_dimensions(path)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// One validated, fully-profiled import candidate: everything that
/// needs file I/O (path intake, decodability probe, EXIF summary, 1 MiB
/// content hash) is computed OFF the session lock so the interactive edit
/// below only mutates in-memory state.
#[derive(Debug)]
struct PreparedImageImport {
    path: PathBuf,
    source_metadata: Option<panobella_core::exif::ExifSummary>,
    embedded_lens_profile: Option<panobella_core::raw::EmbeddedLensProfile>,
    content_hash: Option<String>,
    hash_mtime: Option<u64>,
}

/// Heavy import half: canonicalize the picked paths, probe decodability and
/// summarize/hash every file. Runs on spawn_blocking so a large
/// multi-file import (decode probes + EXIF + hashing) neither blocks the
/// main thread nor holds the session lock for its duration.
fn prepare_images_for_import(paths_in: Vec<String>) -> Result<Vec<PreparedImageImport>, String> {
    // Undecodable files used to land as silent dead rows (no
    // thumbnail, no dimensions). Validate everything up front and reject the
    // batch with the offending files listed instead; nothing is imported so
    // the caller can fix the selection. This also covers the paste-paths and
    // drag-drop flows — every import funnels through this command.
    let mut canonical: Vec<PathBuf> = Vec::with_capacity(paths_in.len());
    for p in paths_in {
        canonical.push(
            paths::user_picked_existing_file(&p)
                .map_err(|e| e.to_string())?
                .into_path_buf(),
        );
    }
    let mut undecodable: Vec<String> = Vec::new();
    for path in &canonical {
        if let Err(e) = probe_input_decodable(path) {
            undecodable.push(format!("{} ({e})", path.display()));
        }
    }
    if !undecodable.is_empty() {
        return Err(format!(
            "rejected {} file(s) that are not decodable images; nothing was imported: {}",
            undecodable.len(),
            undecodable.join("; ")
        ));
    }

    let mut prepared = Vec::with_capacity(canonical.len());
    for path in canonical {
        let (source_metadata, embedded_lens_profile) =
            panobella_core::input::summarize_input_metadata(path.as_path()).unwrap_or((None, None));
        let content_hash = panobella_project::compute_image_hash_first_1mb(path.as_path()).ok();
        let hash_mtime = std::fs::metadata(path.as_path())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        prepared.push(PreparedImageImport {
            path,
            source_metadata,
            embedded_lens_profile,
            content_hash,
            hash_mtime,
        });
    }
    Ok(prepared)
}

/// In-session import half: push the prepared images and resolve metadata.
fn apply_prepared_images_to_project(
    project: &mut panobella_project::PanobellaProjectV1,
    prepared: Vec<PreparedImageImport>,
) -> Result<(), String> {
    let start_id = project.images.len() as u32;
    for item in prepared {
        let id = project.images.len() as u32;
        let source_metadata = item.source_metadata;
        project.images.push(panobella_project::ProjectImageV1 {
            id,
            image: panobella_project::ImageRef {
                path: item.path,
                content_hash: item.content_hash,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: item.hash_mtime,
                hash_size: None,
            },
            exif: source_metadata.clone(),
            source_metadata,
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
            embedded_lens_profile: item.embedded_lens_profile,
            unplaced: None,
        });
    }
    let new_ids: Vec<u32> = (start_id..project.images.len() as u32).collect();
    panobella_project::resolve_project_camera_metadata(
        project,
        &load_global_camera_sensor_db()?,
        Some(&new_ids),
        panobella_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
    )
    .map_err(|e| e.to_string())?;
    panobella_project::refresh_project_metadata_placement(project, Some(&new_ids), true);
    Ok(())
}

const SAMPLE_REAL_BOAT_BASE_URL: &str =
    "https://raw.githubusercontent.com/fsx8/panobella/main/crates/panobella-tests/datasets/real-boat";

const SAMPLE_REAL_BOAT_FILES: &[(&str, &str)] = &[
    (
        "boat1.jpg",
        "5bafd1a8aa9dfc44d56fea55f4d186c781ae2c47df41260fbd3e3b272e6fa57f",
    ),
    (
        "boat2.jpg",
        "8315f0ae9bd97e0fa3414596c5dac716bd04cbae864abfad7c4f47e4533a8185",
    ),
    (
        "boat3.jpg",
        "5416ef9fc5c768733914779f0536c0bb328ad3939eddfabc9d84c6ffdabc88a6",
    ),
    (
        "boat4.jpg",
        "565b9e5e6bcfa6a2764f31739d074c658ec54f012fc7d129e03e99a53a9f9672",
    ),
    (
        "boat5.jpg",
        "1afb2f3fcffb7725c2cfd5f41ef090266023be3e28c25d7a626266a358d994a7",
    ),
    (
        "boat6.jpg",
        "430a3fcc36900b8ff3522ddc1341da0b23e719675880661b2a125545805553ad",
    ),
];

fn fetch_sample_photos_blocking() -> Result<Vec<String>, String> {
    let dir = paths::default_cache_dir()
        .map_err(|e| format!("could not resolve cache directory: {e}"))?
        .join("samples")
        .join("real-boat");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not create sample directory {}: {e}", dir.display()))?;

    let mut out = Vec::with_capacity(SAMPLE_REAL_BOAT_FILES.len());
    for &(name, expected_sha) in SAMPLE_REAL_BOAT_FILES {
        let dest = dir.join(name);
        if let Ok(bytes) = std::fs::read(&dest) {
            if crate::services::fs::compute_sha256_hex(&bytes) == expected_sha {
                out.push(dest.to_string_lossy().into_owned());
                continue;
            }
        }

        let url = format!("{SAMPLE_REAL_BOAT_BASE_URL}/{name}");
        let tmp = dir.join(format!(".{name}.part.{}", std::process::id()));
        let status = std::process::Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--max-time",
                "30",
                "--output",
            ])
            .arg(&tmp)
            .arg(&url)
            .output()
            .map_err(|e| format!("could not run curl to download sample photos: {e}"))?;
        if !status.status.success() {
            let _ = std::fs::remove_file(&tmp);
            let detail = String::from_utf8_lossy(&status.stderr).trim().to_string();
            return Err(format!(
                "Could not download sample photo {name} (check your internet connection): {detail}"
            ));
        }

        let bytes = std::fs::read(&tmp).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("could not read downloaded sample photo {name}: {e}")
        })?;
        let actual_sha = crate::services::fs::compute_sha256_hex(&bytes);
        if actual_sha != expected_sha {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "Sample photo {name} failed checksum verification (expected {expected_sha}, got {actual_sha})"
            ));
        }
        std::fs::rename(&tmp, &dest).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("could not save sample photo {name}: {e}")
        })?;
        out.push(dest.to_string_lossy().into_owned());
    }
    Ok(out)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_fetch_sample_photos(
    window: tauri::Window,
) -> Result<Vec<String>, String> {
    ipc::authorize_in_window(
        "project_fetch_sample_photos",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    tauri::async_runtime::spawn_blocking(fetch_sample_photos_blocking)
        .await
        .map_err(|e| format!("sample photo download task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_add_images(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    paths: Vec<String>,
    keep_existing_alignment: Option<bool>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_add_images",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // This sync command decode-probed and hashed every picked file on
    // the MAIN THREAD while holding the session lock. The heavy half now runs
    // on spawn_blocking without any session lock; only the in-memory apply
    // below takes the session lock (behavior-identical results, same error
    // messages).
    let prepared = tauri::async_runtime::spawn_blocking(move || prepare_images_for_import(paths))
        .await
        .map_err(|e| format!("image import task failed: {e}"))??;

    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let old_n = session.project.images.len() as u32;
    let keep_existing_alignment = keep_existing_alignment.unwrap_or(false);
    apply_edit(&mut session, |session| {
        apply_prepared_images_to_project(&mut session.project, prepared)?;
        if keep_existing_alignment {
            let opt = session
                .project
                .optimize
                .get_or_insert_with(Default::default);
            opt.fixed_images = (0..old_n).collect();
        }
        session.dirty = true;
        Ok(())
    })?;

    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}

#[derive(Debug, Serialize)]
pub(crate) struct AppendProjectResponse {
    report: panobella_project::append::AppendProjectReportV1,
    state: ProjectStateResponse,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_append_project(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    incoming_project_path: String,
    rename_id_conflicts: Option<bool>,
) -> Result<AppendProjectResponse, String> {
    ipc::authorize_in_window(
        "project_append_project",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // This sync command parsed the incoming project JSON and copied its
    // asset files on the MAIN THREAD while holding the session lock. The
    // load + append + undo push now run inside one spawn_blocking closure
    // (the session Arc moves in; the std session mutex is held on the
    // blocking thread exactly as before); only the cheap autosave/state
    // response runs back on the async worker.
    let session_arc = state.session.clone();
    let rename_id_conflicts_blocking = rename_id_conflicts;
    let (report, _local_path) = tauri::async_runtime::spawn_blocking(move || {
        let incoming_path = PathBuf::from(incoming_project_path);
        let incoming = panobella_project::PanobellaProjectV1::load_json(&incoming_path)
            .map_err(|e| diag_string("project_append_project", e))?;

        let mut session = session_arc
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let local_path = session
            .project_path
            .clone()
            .ok_or_else(|| "project must be saved before append".to_string())?;

        let mut report: Option<panobella_project::append::AppendProjectReportV1> = None;
        apply_edit(&mut session, |session| {
            let opts = panobella_project::append::AppendProjectOptions {
                id_conflict: if rename_id_conflicts_blocking.unwrap_or(true) {
                    panobella_project::append::IdConflictStrategy::RenameIncoming
                } else {
                    panobella_project::append::IdConflictStrategy::Fail
                },
                settings_conflict: panobella_project::append::SettingsConflictStrategy::KeepLocal,
                ..Default::default()
            };
            let rep = panobella_project::append::append_project_into(
                &local_path,
                &mut session.project,
                &incoming_path,
                &incoming,
                &opts,
            )
            .map_err(|e| diag_string("project_append_project", e))?;
            report = Some(rep);
            session.dirty = true;
            Ok(())
        })?;
        Ok::<_, String>((report, local_path))
    })
    .await
    .map_err(|e| format!("project append task failed: {e}"))??;

    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    maybe_autosave(&state, &mut session)?;
    drop(session);
    let state_resp = session_response(&state)?;
    Ok(AppendProjectResponse {
        report: report.unwrap_or_default(),
        state: state_resp,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_align_to_reference(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    reference_image_id: u32,
    lock_pose: Option<bool>,
    lock_exposure: Option<bool>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_align_to_reference",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let lock_pose = lock_pose.unwrap_or(true);
    let lock_exposure = lock_exposure.unwrap_or(false);
    with_session_edit_response(&state, |session| {
        let n = session.project.images.len() as u32;
        if reference_image_id >= n {
            return Err(format!("invalid reference_image_id: {reference_image_id}"));
        }
        if !session
            .project
            .images
            .get(reference_image_id as usize)
            .map(|i| i.enabled)
            .unwrap_or(false)
        {
            return Err(format!(
                "reference_image_id points to a disabled image: {reference_image_id}"
            ));
        }

        if session.project.stitch_mode == panobella_core::types::StitchMode::PlanarMosaic {
            session.project.planar.reference_image_id = Some(reference_image_id);
        }

        if lock_pose {
            let opt = session
                .project
                .optimize
                .get_or_insert_with(Default::default);
            let mut fixed = opt.fixed_images.clone();
            fixed.push(reference_image_id);
            fixed.sort();
            fixed.dedup();
            opt.fixed_images = fixed;
        }
        if lock_exposure {
            session.project.photometric.exposure_reference_id = Some(reference_image_id);
        }
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_remove_images(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_ids: Vec<u32>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_remove_images",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    with_session_edit_response(&state, |session| {
        let n = session.project.images.len() as u32;
        let mut remove = std::collections::BTreeSet::new();
        for id in image_ids {
            if id < n {
                remove.insert(id);
            }
        }
        let mut old_to_new = BTreeMap::new();
        let mut new_images = Vec::new();
        for old in 0..n {
            if remove.contains(&old) {
                continue;
            }
            let mut img = session.project.images[old as usize].clone();
            let new_id = new_images.len() as u32;
            old_to_new.insert(old, new_id);
            img.id = new_id;
            new_images.push(img);
        }
        session.project.images = new_images;
        remap_project_indices(&mut session.project, &old_to_new);
        session.dirty = true;
        Ok(())
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_reorder_images(
    state: tauri::State<'_, AppState>,
    new_order: Vec<u32>,
) -> Result<ProjectStateResponse, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let n = session.project.images.len() as u32;
    if new_order.len() != n as usize {
        return Err(format!(
            "invalid new_order length {} expected {}",
            new_order.len(),
            n
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for &id in &new_order {
        if id >= n || !seen.insert(id) {
            return Err("invalid new_order (must be a permutation of image ids)".to_string());
        }
    }
    apply_edit(&mut session, |session| {
        let mut old_to_new = BTreeMap::new();
        let mut new_images = Vec::with_capacity(new_order.len());
        for (new_id, &old_id) in new_order.iter().enumerate() {
            old_to_new.insert(old_id, new_id as u32);
            let mut img = session.project.images[old_id as usize].clone();
            img.id = new_id as u32;
            new_images.push(img);
        }
        session.project.images = new_images;
        remap_project_indices(&mut session.project, &old_to_new);
        session.dirty = true;
        Ok(())
    })?;

    maybe_autosave(&state, &mut session)?;
    drop(session);
    session_response(&state)
}

/// Copies the painted masks and seam marks of `project` from one project folder
/// to another, under the same relative names.
fn copy_project_assets(
    project: &panobella_project::PanobellaProjectV1,
    from_dir: &Path,
    to_dir: &Path,
) -> Result<(), String> {
    let painted = project
        .masks
        .values()
        .map(|mask| &mask.path)
        .chain(project.seam_constraints.iter().map(|seam| &seam.layer.path));
    for path in painted.filter(|path| path.is_relative()) {
        let (from, to) = (from_dir.join(path), to_dir.join(path));
        if from == to || !from.is_file() {
            continue;
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        std::fs::copy(&from, &to).map_err(|e| format!("copy {}: {e}", from.display()))?;
    }
    Ok(())
}

fn save_session_project(
    session: &mut crate::SessionState,
    project_path: &Path,
    options: &panobella_project::project_fs::ProjectSaveOptions,
) -> Result<(), String> {
    // Persist the pipeline's source-identity verification with the save:
    // the render pipeline refreshes image
    // hashes on an in-memory clone only, so without this the on-disk project
    // keeps its old digests and every open re-verifies/re-migrates. One stat
    // per image unless a source actually changed (then one re-hash — the
    // same cost the next render would pay anyway); a failed verification
    // drops the recorded digest instead of saving a stale identity. Image
    // paths resolve against the CURRENT project dir (Save As keeps them
    // relative to the old location), falling back to the save target for
    // the first save of an untitled session.
    let target_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let mut refresh_dir = session_project_dir(session);
    let mut saved_project = session.project.clone();
    if session.project_path.is_none() {
        // What was painted before the first save moves next to the project.
        // Older undo states keep pointing at where it was painted.
        copy_project_assets(&saved_project, &refresh_dir, target_dir)?;
        session.undo.rebase_asset_paths(&refresh_dir, target_dir);
        refresh_dir = target_dir.to_path_buf();
    }
    panobella_project::refresh_image_hash_identities(&refresh_dir, &mut saved_project);
    panobella_project::rebase_project_asset_paths(&mut saved_project, &refresh_dir, target_dir);
    saved_project
        .save_json_with_options(project_path, options)
        .map_err(|e| e.to_string())?;
    // Commit the new identity only after the write succeeds. In particular,
    // a failed Save As must leave future Save/Autosave targeting the old file.
    session.undo.rebase_asset_paths(&refresh_dir, target_dir);
    session.project = saved_project;
    session.project_path = Some(project_path.to_path_buf());
    session.undo.mark_saved();
    session.dirty = false;
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_save(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    path: Option<String>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_save",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // Was a sync command — the image-hash refresh, project JSON
    // write, backup rotation and settings write all ran on the main thread.
    // The same body now runs on spawn_blocking (see
    // `detail_view_save_snapshot` in commands/editor.rs): the session lock is
    // acquired inside the closure, never held across the await, and the
    // lock-order comment below still holds — the settings snapshot is read
    // BEFORE the session lock, exactly as before.
    let session_arc = state.session.clone();
    let settings_arc = state.settings.clone();
    tauri::async_runtime::spawn_blocking(move || {
        project_save_blocking(&session_arc, &settings_arc, path)
    })
    .await
    .map_err(|e| format!("project save task failed: {e}"))?
}

/// Blocking core of `project_save` over the session/settings handles (so a
/// spawn_blocking closure can own the cloned `Arc`s).
fn project_save_blocking(
    session_arc: &std::sync::Arc<std::sync::Mutex<SessionState>>,
    settings_arc: &std::sync::Arc<std::sync::Mutex<settings::UserSettingsV1>>,
    path: Option<String>,
) -> Result<ProjectStateResponse, String> {
    // Read the settings snapshot BEFORE taking the session lock: locking
    // settings while holding session inverts the settings->session order used
    // by every other command (e.g. editor_render_preview) and can deadlock
    // both locks when a preview render is in flight during a save.
    let backup_keep_n = {
        let settings = settings_arc
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        settings.preferences.project_backup_keep_n
    };

    let mut session = session_arc
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let project_path = match path {
        Some(p) => paths::user_picked_save_path(&p)
            .map_err(|e| e.to_string())?
            .into_path_buf(),
        None => session
            .project_path
            .clone()
            .ok_or_else(|| "no project path set".to_string())?,
    };

    let save_opts = panobella_project::project_fs::ProjectSaveOptions {
        backup_keep_n: backup_keep_n as usize,
        ..Default::default()
    };
    save_session_project(&mut session, &project_path, &save_opts)?;
    session.last_autosave_at = None;
    session.last_autosave_bytes = None;

    let autosave_path =
        autosave_path_for_project(Some(project_path.as_path())).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&autosave_path);
    // Save/Save As supersedes the untitled session's config-dir autosave:
    // the removal above only clears the sidecar for the NEW path, while the
    // untitled marker (written while the project was still unsaved) lives at
    // autosave_path_for_project(None) and survived until now.
    remove_untitled_autosave();
    drop(session);

    let mut settings = settings_arc
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    record_recent_path(
        &mut settings,
        &project_path,
        settings::RecentFileKindV1::Project,
    );
    settings.save().map_err(|e| e.to_string())?;
    drop(settings);
    session_response_handles(session_arc, settings_arc)
}

/// Project ▸ "Send Temporary Copy to Batch Stitcher": write the
/// current session project to a snapshot file WITHOUT changing the session's
/// project path or dirty state (temp-copy semantics — the working
/// project stays exactly where it is). The copy lives under the app config
/// dir's `temporary-copies/` so the async batch queue can still read it
/// minutes later. Snapshots remain until explicitly cleaned up: a later
/// enqueue must never delete the input of an older queued job.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_save_temporary_copy(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "project_save_temporary_copy",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;

    let dir = paths::config_dir()
        .map_err(|e| e.to_string())?
        .join("temporary-copies");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let copy_path = save_temporary_project_copy(&session, &dir)?;
    Ok(copy_path.display().to_string())
}

/// Reference-aware reclamation of the `temporary-copies/` directory: runs the
/// guard-bound `ReclaimSession` protocol — the whole scan+delete phase
/// holds the exclusive reclamation lock; every copy a readable state or a
/// live registration-index entry pins survives, EVERY potentially
/// referenced copy survives while any state file or the index is unreadable
/// (unknown references stay unknown, whatever their names), copies with no
/// durable registration are legacy-retained by policy (their reference
/// domain cannot be proven complete), and only registered, proven-
/// unreferenced copies older than the 24 h race-window floor are deleted —
/// after per-entry re-evaluation under the lock against the plan's original
/// retention policy and the file identity observed at plan time. Queue
/// files, rendered output directories, and the registration index are
/// deliberately retained (user-visible results + the ownership record).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn temporary_copies_cleanup(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<serde_json::Value, String> {
    ipc::authorize_in_window(
        "temporary_copies_cleanup",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // No session state needed; the _state binding keeps the managed handle.
    let _ = &state;

    let dir = paths::config_dir()
        .map_err(|e| e.to_string())?
        .join("temporary-copies");

    let report = panobella_batch::temp_copy_reclaim::ReclaimSession::acquire(&dir)
        .and_then(|session| {
            session.plan_and_execute(
                std::time::SystemTime::now(),
                std::time::Duration::from_secs(24 * 60 * 60),
            )
        })
        .map_err(|e| format!("{e:#}"))?;
    Ok(serde_json::json!({
        "removed_copies": report.removed_copies,
        "referenced_copies": report.summary.referenced_copies.len(),
        "uncertain_copies": report.summary.uncertain_copies.len(),
        // Copies with no durable registration whose
        // reference domain cannot be proven complete — retained by policy.
        "legacy_retained_copies": report.summary.legacy_retained_copies.len(),
        "stale_skipped": report.stale_skipped.len(),
        // Planned entries whose current file no
        // longer matches the identity observed at plan time (replacements
        // are preserved and reported, never deleted).
        "identity_skipped": report.identity_skipped.len(),
        "scanned_state_files": report.summary.scanned_state_files,
        "unreadable_state_files": report.summary.unreadable_state_files.len(),
        "failed_removals": report.failed_removals,
    }))
}

fn save_temporary_project_copy(
    session: &SessionState,
    dir: &Path,
) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let stem = session
        .project_path
        .as_ref()
        .and_then(|p| p.file_stem().and_then(|s| s.to_str()))
        .unwrap_or("untitled");
    let prefix = format!("{}-send-", crate::services::fs::sanitize_file_stem(stem));
    // Reserve a unique name even for simultaneous calls within one millisecond.
    let reserved = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".project.json")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?
        .into_temp_path();
    let mut copy = session.project.clone();
    let source_dir = session_project_dir(session);
    panobella_project::rebase_project_asset_paths(&mut copy, &source_dir, dir);
    copy.save_json_with_options(
        &reserved,
        &panobella_project::project_fs::ProjectSaveOptions {
            disable_backups: true,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    reserved.keep().map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_restore_autosave(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    which: Option<String>,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_restore_autosave",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // "untitled" restores the config-dir autosave of the last
    // unsaved (untitled) session — the one a crash during untitled work
    // leaves behind while a *saved* project gets auto-restored on top of it.
    // It reopens as an untitled, dirty project. The default restores the
    // current project's own autosave as before.
    let restore_untitled = which.as_deref() == Some("untitled");
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let autosave_path = if restore_untitled {
        autosave_path_for_project(None).map_err(|e| e.to_string())?
    } else {
        autosave_path_for_project(session.project_path.as_deref()).map_err(|e| e.to_string())?
    };
    if !autosave_path.is_file() {
        return Err("no autosave file found".to_string());
    }
    let mut proj = panobella_project::PanobellaProjectV1::load_json(&autosave_path)
        .map_err(|e| e.to_string())?;
    crate::services::project_sanitize::normalize_photometric_seam_state(&mut proj);
    if let Some(project_dir) = autosave_path.parent() {
        crate::services::project_sanitize::absolutize_image_paths(&mut proj, project_dir);
    }
    let preview_mode = proj.editor_ui.post_process.preview_mode;
    if restore_untitled {
        session.project_path = None;
    }
    session.project = proj;
    session.editor_preview_mode = preview_mode;
    session.dirty = true;
    session.undo.clear();
    drop(session);
    session_response(&state)
}

#[derive(Debug, Serialize)]
pub(crate) struct RecoveryPointResponse {
    kind: String,
    snapshot_path: String,
    created_at: Option<String>,
    bytes: u64,
    #[serde(default)]
    changed_fields: Vec<String>,
    #[serde(default)]
    diff_vs_current: Vec<String>,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_list_recovery_points(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<RecoveryPointResponse>, String> {
    let (project_path, current_bytes) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let Some(project_path) = session.project_path.clone() else {
            return Ok(Vec::new());
        };
        let mut p = session.project.clone();
        p.normalize_for_save();
        let bytes = serde_json::to_vec_pretty(&p).map_err(|e| e.to_string())?;
        (project_path, bytes)
    };

    let points = panobella_project::project_fs::list_recovery_points(&project_path)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for p in points {
        let snap_bytes = std::fs::read(&p.snapshot_path).ok();
        let diff_vs_current = snap_bytes
            .as_deref()
            .map(|b| {
                panobella_project::project_fs::summarize_changed_fields_json(&current_bytes, b)
            })
            .unwrap_or_default();
        let (created_at, bytes, changed_fields) = if let Some(meta) = p.meta {
            (meta.created_at, meta.bytes, meta.changed_fields)
        } else {
            let bytes = std::fs::metadata(&p.snapshot_path)
                .map(|m| m.len())
                .unwrap_or(0);
            (None, bytes, Vec::new())
        };
        let kind = match p.kind {
            panobella_project::project_fs::RecoveryPointKind::Backup => "backup",
            panobella_project::project_fs::RecoveryPointKind::Autosave => "autosave",
        };
        out.push(RecoveryPointResponse {
            kind: kind.to_string(),
            snapshot_path: p.snapshot_path.display().to_string(),
            created_at,
            bytes,
            changed_fields,
            diff_vs_current,
        });
    }
    Ok(out)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn project_restore_recovery_point_to_disk(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    snapshot_path: String,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_restore_recovery_point_to_disk",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let snapshot_path = PathBuf::from(snapshot_path);

    let backup_keep_n = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        settings.preferences.project_backup_keep_n
    };
    let save_opts = panobella_project::project_fs::ProjectSaveOptions {
        backup_keep_n: backup_keep_n as usize,
        ..Default::default()
    };
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let Some(project_path) = session.project_path.clone() else {
        return Err("no project path set".to_string());
    };

    let proj = panobella_project::PanobellaProjectV1::load_json(&snapshot_path)
        .map_err(|e| e.to_string())?;

    // Reversible restore: saving creates a new rolling backup of the current project.
    proj.save_json_with_options(&project_path, &save_opts)
        .map_err(|e| e.to_string())?;

    let preview_mode = proj.editor_ui.post_process.preview_mode;
    session.project = proj;
    session.editor_preview_mode = preview_mode;
    session.dirty = false;
    session.undo.clear();
    session.last_autosave_at = None;
    session.last_autosave_bytes = None;
    drop(session);

    // Best-effort: keep the legacy autosave file from being re-offered after a successful restore.
    let autosave_path =
        autosave_path_for_project(Some(project_path.as_path())).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&autosave_path);

    session_response(&state)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_undo(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    project_undo_inner(&state)
}

pub(crate) fn project_undo_inner(state: &AppState) -> Result<ProjectStateResponse, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;

    let current = undo::UndoEntry {
        project: session.project.clone(),
        dirty: session.dirty,
    };

    let Some(prev) = session.undo.undo(current) else {
        return Err("nothing to undo".to_string());
    };

    session.project = prev.project;
    session.dirty = prev.dirty;
    maybe_autosave(state, &mut session)?;
    drop(session);
    session_response(state)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_redo(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    project_redo_inner(&state)
}

pub(crate) fn project_redo_inner(state: &AppState) -> Result<ProjectStateResponse, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;

    let current = undo::UndoEntry {
        project: session.project.clone(),
        dirty: session.dirty,
    };

    let Some(next) = session.undo.redo(current) else {
        return Err("nothing to redo".to_string());
    };

    session.project = next.project;
    session.dirty = next.dirty;
    maybe_autosave(state, &mut session)?;
    drop(session);
    session_response(state)
}

/// "Save as Template…": serialize the current project as a template
/// document (everything except the images) to a user-picked path. The
/// conversion is shared with the CLI's `template new --from-project` via
/// `PanobellaProjectV1::to_template_json`.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_save_as_template(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    path: String,
    name: Option<String>,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "project_save_as_template",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    // The user explicitly picked this path in a save dialog — the typed
    // provenance wrapper marks it writable (same flow as project_save).
    let picked = paths::user_picked_save_path(&path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let project = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        session.project.clone()
    };
    let name = name.unwrap_or_else(|| {
        picked
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("template")
            .to_string()
    });
    let bytes = project
        .to_template_json(&name, None)
        .map_err(|e| e.to_string())?;
    // Templates are project-owned artifacts the user explicitly picked a
    // path for.
    std::fs::write(&picked, bytes).map_err(|e| e.to_string())?;
    Ok(picked.display().to_string())
}

/// File > "Export PTGui Project...": write the aligned project as a PTGui 12
/// project (`.pts`, schema v33) to a user-picked path — the same writer as
/// the CLI's `export-ptgui` (poses, lenses, control points, framing, source
/// masks). Needs a stored camera solution (align first).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_export_ptgui(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    path: String,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "project_export_ptgui",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let picked = paths::user_picked_save_path(&path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let (project, project_dir) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        (session.project.clone(), session_project_dir(&session))
    };
    if project.camera_solution.is_none() {
        return Err("align the project before exporting it to PTGui".to_string());
    }
    let report = panobella_project::ptgui_project_writer::write_ptgui_project(
        &project,
        &project_dir,
        &picked,
        &mut |p| Ok(panobella_core::input::load_image_dimensions(p)?),
        &Default::default(),
    )
    .map_err(|e| format!("{e:#}"))?;
    for note in &report.notes {
        tracing::info!("export PTGui: {note}");
    }
    Ok(picked.display().to_string())
}

/// Toolbar "Reset alignment": drop the stored camera solution so the
/// project returns to its pre-align placement. Control points are kept
/// (unlike Optimize's initialize, nothing is re-solved — Align Project is
/// the explicit next step). Undo participates.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_reset_alignment(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_reset_alignment",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let state_ref = &state;
    crate::services::session::with_session_edit_response(state_ref, |session| {
        if session.project.camera_solution.is_none() {
            return Err("nothing to reset — the project has no stored alignment".to_string());
        }
        session.project.reset_alignment();
        session.dirty = true;
        Ok(())
    })
}

/// Project Assistant "reload from disk": re-read the source images (pick up
/// re-shot/replaced files) while keeping the project's settings. The stored
/// per-image content hashes are dropped so the next solve re-hashes, the
/// solution is marked stale, and the preview cache is invalidated so the
/// panel thumbnails re-fetch.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_reload_images(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<ProjectStateResponse, String> {
    ipc::authorize_in_window(
        "project_reload_images",
        ipc::CommandCapability::ProjectEdit,
        window.label(),
    )?;
    let state_ref = &state;
    crate::services::session::with_session_edit_response(state_ref, |session| {
        let any = !session.project.images.is_empty();
        if !any {
            return Err("no images to reload".to_string());
        }
        for image in &mut session.project.images {
            image.image.content_hash = None;
            image.image.hash_mtime = None;
        }
        session.dirty = true;
        // solution_stale is derived: the cleared content hashes no longer
        // match the stored solution's inputs fingerprint, so the flag flips
        // on its own.
        state_ref
            .artifact_cache
            .lock()
            .map_err(|_| "preview cache lock poisoned".to_string())?
            .take();
        *state_ref
            .thumb_cache
            .lock()
            .map_err(|_| "thumb cache lock poisoned".to_string())? = Default::default();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes the config-dir env overrides in this module's tests (same
    /// pattern as the settings.rs tests).
    static SAVE_TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn save_as_and_undo_keep_original_source_references() {
        let dir = tempfile::tempdir().unwrap();
        let old_dir = dir.path().join("old");
        let new_dir = dir.path().join("new");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join("photo.png"), b"source bytes").unwrap();
        let image = serde_json::from_value(serde_json::json!({
            "id": 0, "image": { "path": "photo.png" }
        }))
        .unwrap();
        let project = panobella_project::fixture_project(vec![image]);
        let mut session = crate::SessionState {
            project_path: Some(old_dir.join("original.json")),
            project: project.clone(),
            editor_preview_mode: Default::default(),
            dirty: true,
            undo: Default::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        };
        session.undo.push_undo(crate::undo::UndoEntry {
            project,
            dirty: true,
        });
        let destination = new_dir.join("saved.json");
        save_session_project(&mut session, &destination, &Default::default()).unwrap();
        let loaded = panobella_project::PanobellaProjectV1::load_json(&destination).unwrap();
        for p in [&loaded, &session.project] {
            assert_eq!(
                std::fs::read(new_dir.join(&p.images[0].image.path)).unwrap(),
                b"source bytes"
            );
        }
        let prev = session
            .undo
            .undo(crate::undo::UndoEntry {
                project: session.project.clone(),
                dirty: false,
            })
            .unwrap();
        assert_eq!(
            std::fs::read(new_dir.join(&prev.project.images[0].image.path)).unwrap(),
            b"source bytes"
        );
        let copies_dir = dir.path().join("batch-copies");
        let copies: Vec<_> = (0..12)
            .map(|_| save_temporary_project_copy(&session, &copies_dir).unwrap())
            .collect();
        assert_eq!(
            copies
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            12
        );
        for path in copies {
            let copy = panobella_project::PanobellaProjectV1::load_json(&path).unwrap();
            assert_eq!(
                std::fs::read(copies_dir.join(&copy.images[0].image.path)).unwrap(),
                b"source bytes"
            );
        }
        assert_eq!(session.project_path, Some(destination));
        assert!(!session.dirty);
    }

    #[test]
    fn failed_save_as_preserves_session_path_and_dirty_flag() {
        let dir = tempfile::tempdir().unwrap();
        let old_path = dir.path().join("original.json");
        let blocked = dir.path().join("regular-file");
        std::fs::write(&blocked, b"keep").unwrap();
        let mut session = crate::SessionState {
            project_path: Some(old_path.clone()),
            project: crate::services::session::blank_project(),
            editor_preview_mode: Default::default(),
            dirty: true,
            undo: Default::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        };
        assert!(
            save_session_project(&mut session, &blocked.join("new.json"), &Default::default())
                .is_err()
        );
        assert_eq!(session.project_path, Some(old_path));
        assert!(session.dirty);
        assert_eq!(std::fs::read(blocked).unwrap(), b"keep");
    }

    /// Non-image files are refused by the ingest guard before
    /// they can become dead project rows (no thumbnail, no dimensions).
    #[test]
    fn probe_rejects_non_image_files() {
        let dir = tempfile::tempdir().unwrap();
        let readme = dir.path().join("README.md");
        std::fs::write(&readme, b"# not an image\n").unwrap();
        let err = probe_input_decodable(&readme).unwrap_err();
        assert!(err.contains("unsupported image format"), "{err}");

        let config = dir.path().join("quality_lab.json");
        std::fs::write(&config, b"{\n}").unwrap();
        assert!(probe_input_decodable(&config).is_err());
    }

    /// The guard accepts files the engine actually decodes (a real PNG is
    /// probed through the same header read the render path uses).
    #[test]
    fn probe_accepts_real_image_files() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("frame.png");
        crate::services::preview::write_png(&png, 4, 3, [255, 0, 0, 255]);
        assert!(probe_input_decodable(&png).is_ok());

        // Extension gate mirrors the engine's JXL/JPEG-2000/insp routing
        // (header-validated by their dedicated decoders at render time).
        let jxl = dir.path().join("frame.jxl");
        std::fs::write(&jxl, b"\xff\x0a").unwrap();
        assert!(probe_input_decodable(&jxl).is_ok());
    }

    /// A batch containing an undecodable file imports nothing and reports
    /// every rejected file, instead of adding silent dead rows.
    #[test]
    fn add_images_rejects_the_batch_when_any_file_is_undecodable() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("good.png");
        crate::services::preview::write_png(&png, 4, 3, [0, 255, 0, 255]);
        let readme = dir.path().join("README.md");
        std::fs::write(&readme, b"# not an image\n").unwrap();

        let mut project = crate::services::session::blank_project();
        let err = prepare_images_for_import(vec![
            png.display().to_string(),
            readme.display().to_string(),
        ])
        .unwrap_err();
        assert!(err.contains("not decodable images"), "{err}");
        assert!(
            err.contains("README.md"),
            "the rejected file is listed: {err}"
        );

        // The good file alone imports cleanly through the full path.
        let prepared = prepare_images_for_import(vec![png.display().to_string()]).unwrap();
        apply_prepared_images_to_project(&mut project, prepared).unwrap();
        assert_eq!(project.images.len(), 1);
    }

    #[test]
    fn what_was_painted_before_the_first_save_moves_with_the_project() {
        let _env_guard = SAVE_TEST_ENV_LOCK.lock().unwrap();
        let config_dir = tempfile::tempdir().unwrap();
        std::env::set_var("PANOBELLA_CONFIG_DIR", config_dir.path());
        let dir = tempfile::tempdir().unwrap();
        let mut session = crate::SessionState {
            project_path: None,
            project: crate::services::session::blank_project(),
            editor_preview_mode: Default::default(),
            dirty: true,
            undo: Default::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        };
        let png = dir.path().join("a.png");
        crate::services::preview::write_png(&png, 4, 3, [0, 255, 0, 255]);
        let prepared = prepare_images_for_import(vec![png.display().to_string()]).unwrap();
        apply_prepared_images_to_project(&mut session.project, prepared).unwrap();
        let painted_in = session_project_dir(&session);
        assert_eq!(painted_in, config_dir.path());
        let mask = panobella_core::render::MaskImage::new_empty(4, 3);
        let mask = panobella_project::write_mask_asset_png(&painted_in, 0, "h", &mask).unwrap();
        session.project.masks.insert(0, mask.clone());

        let saved = dir.path().join("saved.json");
        save_session_project(&mut session, &saved, &Default::default()).unwrap();
        std::env::remove_var("PANOBELLA_CONFIG_DIR");

        assert_eq!(session.project.masks[&0].path, mask.path);
        assert!(dir.path().join(&mask.path).is_file());
    }

    /// `project_save` is now an async command whose body runs on
    /// spawn_blocking (`project_save_blocking` over the session/settings
    /// handles). A save still round-trips end to end: the JSON lands, the
    /// session path/dirty state commit, the settings write goes to the
    /// (temp) config dir, and the file reloads as the same project.
    #[test]
    fn project_save_blocking_round_trips() {
        let _env_guard = SAVE_TEST_ENV_LOCK.lock().unwrap();
        let config_dir = tempfile::tempdir().unwrap();
        std::env::set_var("PANOBELLA_CONFIG_DIR", config_dir.path());

        let dir = tempfile::tempdir().unwrap();
        let saved_json = dir.path().join("saved.json");
        let session = std::sync::Arc::new(std::sync::Mutex::new(crate::SessionState {
            project_path: None,
            project: crate::services::session::blank_project(),
            editor_preview_mode: Default::default(),
            dirty: true,
            undo: Default::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        }));
        let settings = std::sync::Arc::new(std::sync::Mutex::new(
            crate::settings::UserSettingsV1::default(),
        ));

        // The command wraps this exact core in spawn_blocking; drive the same
        // async shape so the test fails if the core ever blocks the caller.
        let response = tauri::async_runtime::block_on(async {
            let session = session.clone();
            let settings = settings.clone();
            let path = saved_json.display().to_string();
            tauri::async_runtime::spawn_blocking(move || {
                project_save_blocking(&session, &settings, Some(path))
            })
            .await
            .expect("save task joins")
            .expect("save succeeds")
        });

        assert!(!response.dirty);
        assert_eq!(
            session.lock().unwrap().project_path,
            Some(saved_json.clone())
        );
        assert!(!session.lock().unwrap().dirty);
        assert!(saved_json.is_file());

        let reloaded = panobella_project::PanobellaProjectV1::load_json(&saved_json).unwrap();
        let stored = serde_json::to_value(&session.lock().unwrap().project).unwrap();
        let loaded = serde_json::to_value(&reloaded).unwrap();
        assert_eq!(loaded, stored);

        // The recent-project bookkeeping (settings write) landed in the temp
        // config dir, not just in memory.
        assert!(config_dir.path().join("settings.json").is_file());
    }
}
