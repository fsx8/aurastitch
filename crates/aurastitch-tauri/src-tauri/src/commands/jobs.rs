//! Long-running job commands: job list/detail/cancel plus the job starters
//! (align, final create/export, snapshot, bottom-face export, legacy QTVR
//! sidecars). Job bodies run on the `jobs::JobManager` background threads.

use anyhow::Context as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::ipc;
use crate::jobs;
use crate::paths;
use crate::services::dirs::{resolved_cache_dir, resolved_scratch_dir};
use crate::services::framing::SolvedSet;
use crate::services::fs::{compute_sha256_hex, next_free_numbered_path};
use crate::services::hooks::engine_hook_settings_from_preferences;
use crate::services::preview::persist_preview_png;
use crate::services::project::{apply_preview_preset, project_enabled_only};
use crate::sleep_inhibit;
use crate::AppState;
use crate::PreviewPathState;

fn output_metadata_from_project(
    proj: &aurastitch_project::AuraProjectV1,
) -> aurastitch_core::export::metadata::OutputMetadata {
    let mut out = aurastitch_core::export::metadata::OutputMetadata::default();
    // Metadata flags: `None` (projects that never
    // saved the panel) keeps the historical embed-when-present behavior, so
    // existing outputs stay byte-identical; `Some(false)` suppresses the tags.
    if proj.metadata.use_source_gps.unwrap_or(true) {
        if let Some(gps) = proj.metadata.gps.as_ref() {
            out.gps = Some(aurastitch_core::export::metadata::GpsMetadata {
                lat_deg: gps.lat_deg,
                lon_deg: gps.lon_deg,
                alt_m: gps.alt_m,
            });
        }
    }
    if proj.metadata.use_source_orientation.unwrap_or(true) {
        out.heading_deg = proj.metadata.heading_deg;
        out.pitch_deg = proj.metadata.pitch_deg;
        out.roll_deg = proj.metadata.roll_deg;
    }
    out
}

/// Get the job's copy of the project ready for a solve: match the photos that
/// have no points yet, keep the points in it, and drop a solution that was
/// made from other photos than the included ones, so that they are solved
/// again. Returns the decoded photos for the solve and those it left out.
fn match_before_solve(
    pipeline: &mut aurastitch_pipeline::Pipeline,
    project_path: &Path,
    edited: &mut aurastitch_project::AuraProjectV1,
    watch: &aurastitch_core::alignment::Watch,
) -> anyhow::Result<aurastitch_pipeline::MatchedPhotos> {
    let matched = if aurastitch_pipeline::keeps_matched_points(edited) {
        pipeline.match_new_photos(project_path, edited, watch)?
    } else {
        aurastitch_pipeline::MatchedPhotos::default()
    };
    if !aurastitch_project::camera_solution_covers_exactly_the_included(edited) {
        edited.camera_solution = None;
    }
    Ok(matched)
}

/// The solve's progress, in the second half of the bar after a matching.
fn solve_progress(ctx: &jobs::JobContext, matched: bool) -> impl FnMut(&'static str, f32) + '_ {
    let from = if matched { jobs::MATCHING_SHARE } else { 0.0 };
    move |stage, p| ctx.progress(stage, from + (1.0 - from) * p)
}

/// Say in the job's log which photos were left out.
fn log_unplaced(
    ctx: &jobs::JobContext,
    project: &aurastitch_project::AuraProjectV1,
    unplaced: &[aurastitch_pipeline::UnplacedPhoto],
) {
    for photo in unplaced {
        let name = project
            .images
            .iter()
            .find(|i| i.id == photo.image_id)
            .and_then(|i| i.image.path.file_name())
            .unwrap_or_default()
            .to_string_lossy();
        ctx.log_warn(&format!(
            "align: {name} does not connect and is left out ({:?}, {} shared points)",
            photo.reason, photo.points
        ));
    }
}

/// Persist a solve into the session project so the UI sees the alignment
/// result (Refine/Export workspaces unlock, Save persists it) and later
/// renders honor the stored solution instead of re-solving. `edited` is the
/// project the job started from (`expected_project`) with the points it
/// matched; `res` holds one camera per included photo. Mirrors what the CLI
/// `align` command writes into its output project (points, `camera_solution`,
/// materialized content hashes, the ADR-0004 align framing), as one undo
/// step. Skipped for dual-fisheye imports (inputs are split/renumbered) and
/// planar/mosaic projects (no panorama solve happens). Returns
/// `Ok(framing_applied)`.
fn persist_align_solution_to_session(
    session: &Arc<Mutex<crate::SessionState>>,
    project_path: &Path,
    expected_project: &aurastitch_project::AuraProjectV1,
    mut edited: aurastitch_project::AuraProjectV1,
    res: &aurastitch_pipeline::PreviewResult,
    dual_fisheye: bool,
) -> Result<bool, &'static str> {
    if dual_fisheye {
        return Err("dual-fisheye import");
    }
    let Some(mean_reprojection_error_px) = res.mean_reprojection_error_px else {
        return Err("preview produced no reprojection error (planar/placeholder solve)");
    };
    let Ok(mut session_guard) = session.lock() else {
        return Err("session lock poisoned");
    };
    if session_guard
        .project_path
        .as_deref()
        .is_some_and(|p| p != project_path)
        || serde_json::to_value(&session_guard.project).map_err(|_| "invalid current project")?
            != serde_json::to_value(expected_project).map_err(|_| "invalid starting project")?
    {
        return Err("project changed while alignment was running; result was not applied");
    }
    let project = &mut edited;
    if project.stitch_mode != aurastitch_core::types::StitchMode::Panorama {
        return Err("project is not in panorama mode");
    }
    if res.cameras.len() != project.images.iter().filter(|img| img.enabled).count() {
        return Err("pose count does not match enabled frame count");
    }
    // Content hashes must be materialized before the solution's inputs hash
    // is computed, otherwise the render pipeline's own hash refresh would
    // make the fresh solution look stale on the next render (same reason the
    // CLI align path hashes first). Hashes use the v2 full-content algorithm;
    // any image still carrying the legacy v1 prefix digest is
    // upgraded here too so the inputs hash covers exactly what the
    // pipeline's refresh will produce on the next load.
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    for img in &mut project.images {
        if img.image.content_hash.is_none()
            || img.image.hash_algorithm != aurastitch_project::HASH_ALGORITHM_FULL_V2
        {
            let abs = project_dir.join(&img.image.path);
            if let Ok(h) = aurastitch_project::compute_image_hash_v2(&abs) {
                // Record the stat of the bytes JUST hashed so the session
                // project takes the refresh's warm metadata-hint path (and
                // the save below persists it).
                let (mtime, size) = match std::fs::metadata(&abs) {
                    Ok(m) => (
                        m.modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| aurastitch_project::image_mtime_key(&d)),
                        Some(m.len()),
                    ),
                    Err(_) => (None, None),
                };
                aurastitch_project::record_image_hash_v2(&mut img.image, h, mtime, size);
            }
        }
    }
    if let Some(solution) = aurastitch_project::build_camera_solution_with_placement(
        project,
        &res.cameras,
        "align:preview",
        mean_reprojection_error_px,
        // The preview solve's metadata-placement provenance (seeded priors +
        // gravity auto-level outcome); the cameras are leveled the same way
        // the CLI `align` command levels them.
        res.placement.clone(),
    ) {
        project.camera_solution = Some(solution);
        let framing_applied = apply_align_framing_to_session(project, &res.cameras, project_dir);
        let session = &mut *session_guard;
        session.undo.push_undo(crate::undo::UndoEntry {
            project: std::mem::replace(&mut session.project, edited),
            dirty: std::mem::replace(&mut session.dirty, true),
        });
        session.undo.clear_redo();
        Ok(framing_applied)
    } else {
        Err("build_camera_solution rejected the solve (empty/counts)")
    }
}

const NO_CLOSER_SEARCH: &str =
    "This project does not support the closer search. Set points by hand.";

/// What a job needs to solve the session project and store the result in it.
struct SolveInputs {
    project_path: PathBuf,
    /// The project when the job started.
    project: aurastitch_project::AuraProjectV1,
    gpu_enabled: bool,
    gpu_device_id: Option<String>,
    cache_dir: PathBuf,
    session: Arc<Mutex<crate::SessionState>>,
    gpu_diagnostics: crate::services::pipeline::GpuDiagnosticsSlot,
}

fn solve_inputs(state: &AppState) -> Result<SolveInputs, String> {
    let settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?;
    let session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let project_path = session.project_path.clone().unwrap_or_else(|| {
        paths::config_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("unsaved.project.json")
    });
    let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
    Ok(SolveInputs {
        project_path,
        project: session.project.clone(),
        gpu_enabled,
        gpu_device_id,
        cache_dir: resolved_cache_dir(&settings.preferences),
        session: Arc::clone(&state.session),
        gpu_diagnostics: state.gpu_diagnostics.clone(),
    })
}

impl SolveInputs {
    fn set_up(&self, pipeline: &mut aurastitch_pipeline::Pipeline) {
        if pipeline.cache_dir() != self.cache_dir.as_path() {
            *pipeline = aurastitch_pipeline::Pipeline::new(self.cache_dir.clone());
        }
        pipeline.set_gpu_enabled(self.gpu_enabled);
        pipeline.set_gpu_device_id(self.gpu_device_id.clone());
    }

    /// Solve `edited` and store it in the session. The second value tells
    /// whether that worked, and whether the framing was set.
    fn solve(
        &self,
        ctx: &jobs::JobContext,
        pipeline: &mut aurastitch_pipeline::Pipeline,
        edited: aurastitch_project::AuraProjectV1,
        loaded: Option<aurastitch_pipeline::LoadedInputs>,
    ) -> anyhow::Result<(
        aurastitch_pipeline::PreviewResult,
        Result<bool, &'static str>,
    )> {
        let mut progress = solve_progress(ctx, loaded.is_some());
        let res = pipeline.stitch_preview_of_loaded(
            &self.project_path,
            &project_enabled_only(&edited),
            loaded,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            Some(ctx.cancel.as_ref()),
            Some(&mut progress),
            None,
            None,
        )?;
        crate::services::pipeline::record_gpu_render_diagnostics(
            &self.gpu_diagnostics,
            &res.run_report,
        );
        let applied = persist_align_solution_to_session(
            &self.session,
            &self.project_path,
            &self.project,
            edited,
            &res,
            false,
        );
        Ok((res, applied))
    }
}

/// The default editor canvas a fresh session project starts on
/// ([`aurastitch_core::panorama::EditorState::default`]).
const DEFAULT_EDITOR_OUTPUT: (u32, u32) = (2048, 1024);

/// Apply the ADR-0004 align framing (`compute_optimal_output`) to the session
/// project — the app-side counterpart of what the CLI `align` writes, so
/// Create renders the framed content canvas instead of the 2048x1024 default
/// (the observed app gap: solved 1.557px but rendered a 654px-wide content
/// strip). Deliberate editor state wins: the framing is only applied while
/// the editor still sits at defaults (default canvas, no crop or view
/// transform, default projection) — the same guard style as the CLI's
/// `template_pins_output`, adapted to the app's always-set canvas.
fn apply_align_framing_to_session(
    project: &mut aurastitch_project::AuraProjectV1,
    cameras: &[aurastitch_core::types::CameraPose],
    project_dir: &Path,
) -> bool {
    let at_defaults = project.editor.crop_rect.is_none()
        && (project.editor.output_width, project.editor.output_height) == DEFAULT_EDITOR_OUTPUT
        && project.editor.global_yaw_deg == 0.0
        && project.editor.global_pitch_deg == 0.0
        && project.editor.global_roll_deg == 0.0
        && project.editor.view_offset_u == 0.0
        && project.editor.view_offset_v == 0.0
        && project.editor.projection == aurastitch_core::Projection::Spherical
        && project
            .editor
            .projection_settings
            .equirectangular_compression
            == 0.0;
    if !at_defaults || cameras.is_empty() {
        return false;
    }
    // Cannot frame without every source size.
    let Some(opt) = SolvedSet::new(project, cameras.to_vec(), project_dir)
        .and_then(|solved| solved.optimal_output())
    else {
        return false;
    };
    opt.apply_to(&mut project.editor);
    true
}

/// True when the pipeline's run report carries the rotation-only-solve
/// warning (a Panorama-mode solve that landed above 5px mean reprojection;
/// see the bundle_adjust stage in `aurastitch-pipeline`). The align job
/// surfaces it as a structured flag in the job result so the shell can raise
/// a dismissible PlanarMosaic suggestion banner instead of every frontend
/// string-matching run-report warnings.
fn suggest_planar_mosaic_from_run_report(
    project: &aurastitch_project::AuraProjectV1,
    run_report: &aurastitch_metrics::RunReport,
) -> bool {
    project.stitch_mode == aurastitch_core::types::StitchMode::Panorama
        && run_report
            .warnings
            .iter()
            .any(|warning| warning.contains(aurastitch_pipeline::PLANAR_SUGGESTION_WARNING_MARKER))
}

fn write_legacy_qtvr_sidecars(
    project: &aurastitch_project::AuraProjectV1,
    out_path: &Path,
    image: &image::RgbaImage,
) -> anyhow::Result<(PathBuf, PathBuf)> {
    if project.editor.projection != aurastitch_core::Projection::Spherical {
        anyhow::bail!(
            "legacy QTVR export requires spherical projection output; got {}",
            project.editor.projection.as_str()
        );
    }

    let (width, height) = image.dimensions();
    aurastitch_core::export::vr360::validate_equirect_image_dimensions(width, height)
        .map_err(|e| anyhow::anyhow!("legacy QTVR export requires 2:1 equirect output: {e}"))?;

    let stem = out_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("panorama");
    let dir = out_path.parent().unwrap_or_else(|| Path::new("."));
    let equirect_path = dir.join(format!("{stem}.equirect.jpg"));
    let mov_path = dir.join(format!("{stem}.qtvr.mov"));

    let bytes = image.as_raw();
    let mut rgb = vec![0u8; (width as usize) * (height as usize) * 3];
    for p in 0..(width as usize) * (height as usize) {
        rgb[p * 3] = bytes[p * 4];
        rgb[p * 3 + 1] = bytes[p * 4 + 1];
        rgb[p * 3 + 2] = bytes[p * 4 + 2];
    }

    let xmp = aurastitch_core::export::metadata::build_xmp_packet(
        &output_metadata_from_project(project),
        width,
        height,
        true,
    );
    aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
        &equirect_path,
        width,
        height,
        &rgb,
        aurastitch_core::export::options::JpegOptions {
            quality: 95,
            ..Default::default()
        },
        &xmp,
    )?;
    let jpeg = std::fs::read(&equirect_path)
        .with_context(|| format!("read {}", equirect_path.display()))?;
    aurastitch_core::export::qtvr::write_legacy_qtvr_mov_jpeg(&mov_path, width, height, &jpeg)?;
    Ok((equirect_path, mov_path))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn job_start_snapshot(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    out_path: String,
    width: u32,
    height: u32,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "job_start_snapshot",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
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

    let out_path = paths::user_picked_save_path(&out_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    if width == 0 || height == 0 {
        return Err("width/height must be non-zero".to_string());
    }
    let pipeline = state.pipeline.clone();
    let gpu_diagnostics = state.gpu_diagnostics.clone();

    let job_id = state.jobs.start_job(app.clone(), "snapshot_export", move |ctx| {
        if ctx.is_canceled() {
            anyhow::bail!("cancelled");
        }
        ctx.log_info("snapshot: rendering");

        let mut project = project.clone();
        // Scale editor base dimensions so that the *current view* (post-crop) matches requested size.
        let (cur_out_w, cur_out_h) = project.editor.output_size();
        let cur_out_w = cur_out_w.max(1);
        let cur_out_h = cur_out_h.max(1);
        let sx = (width as f64) / (cur_out_w as f64);
        let sy = (height as f64) / (cur_out_h as f64);
        let base_w = project.editor.output_width.max(1);
        let base_h = project.editor.output_height.max(1);
        let new_base_w = ((base_w as f64) * sx).round().max(1.0) as u32;
        let new_base_h = ((base_h as f64) * sy).round().max(1.0) as u32;
        let new_crop = if let Some(r) = project.editor.crop_rect {
            // Preserve the crop's position and force output size to requested.
            let mut scaled = aurastitch_core::panorama::scale_crop_rect(
                r,
                base_w,
                base_h,
                new_base_w,
                new_base_h,
            )
            .ok_or_else(|| anyhow::anyhow!("failed to rescale crop rect"))?;
            scaled.width = width;
            scaled.height = height;
            aurastitch_core::panorama::clamp_crop_rect_to_base(scaled, new_base_w, new_base_h)
        } else {
            None
        };
        project.editor.output_width = new_base_w;
        project.editor.output_height = new_base_h;
        project.editor.crop_rect = new_crop;

        let mut guard = pipeline.lock().map_err(|_| anyhow::anyhow!("pipeline lock poisoned"))?;
        if guard.cache_dir() != cache_dir.as_path() {
            *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
        }
        guard.set_gpu_enabled(gpu_enabled);
        guard.set_gpu_device_id(gpu_device_id.clone());
        let res = guard.stitch_preview(&project_path, &project, aurastitch_core::ba_backend::BaBackend::InProcess)?;
        crate::services::pipeline::record_gpu_render_diagnostics(&gpu_diagnostics, &res.run_report);

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out_path, &res.preview_png)?;
        ctx.log_info(&format!("snapshot: wrote {}", out_path.display()));
        Ok(Some(
            serde_json::json!({ "out_path": out_path.display().to_string(), "width": width, "height": height })
                .to_string(),
        ))
    });

    Ok(job_id)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn jobs_list(state: tauri::State<'_, AppState>) -> Vec<jobs::JobSummary> {
    state.jobs.list()
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn job_get(
    state: tauri::State<'_, AppState>,
    job_id: String,
) -> Option<jobs::JobDetail> {
    state.jobs.get(&job_id)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn job_cancel(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    job_id: String,
) -> Result<bool, String> {
    ipc::authorize_in_window(
        "job_cancel",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    Ok(state.jobs.cancel(&job_id))
}

// The UI invokes this with snake_case keys (`dual_fisheye`/`fisheye_model`,
// pinned by App.source-images.test.tsx); without the rename Tauri only
// accepts camelCase and alignment refuses to start with
// "invalid args `dualFisheye`".
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn job_start_align(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    dual_fisheye: bool,
    fisheye_model: Option<String>,
    fresh: Option<bool>,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "job_start_align",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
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

    let (prefs, gpu_enabled, gpu_device_id, cache_dir) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            settings.preferences.clone(),
            gpu_enabled,
            gpu_device_id,
            resolved_cache_dir(&settings.preferences),
        )
    };

    let pipeline = state.pipeline.clone();
    let gpu_diagnostics = state.gpu_diagnostics.clone();
    // Shared with the job thread so the solve can be persisted into the
    // session project when the preview completes.
    let session = Arc::clone(&state.session);

    let job_id = state.jobs.start_job(app.clone(), "align_images", move |ctx| {
        if ctx.is_canceled() {
            anyhow::bail!("cancelled");
        }
        ctx.log_info("align: starting preview pipeline");

        let expected_project = project.clone();
        let mut edited = project;
        if fresh.unwrap_or(false) {
            // Start again: only what somebody placed by hand stays.
            aurastitch_pipeline::forget_auto_points(&mut edited);
            edited.camera_solution = None;
        }
        if !dual_fisheye && aurastitch_pipeline::keeps_matched_points(&edited) {
            aurastitch_pipeline::include_unplaced(&mut edited);
        }
        let mut project = project_enabled_only(&edited);
        if dual_fisheye {
            if project.images.is_empty() {
                ctx.log_error("align: enable one valid dual-fisheye source before alignment");
                anyhow::bail!("enable one valid dual-fisheye source before alignment");
            }
        } else if project.images.len() < 2 {
            ctx.log_error("align: need at least 2 enabled images");
            anyhow::bail!("need at least 2 enabled images");
        }
        apply_preview_preset(&mut project, &prefs.preview_preset);

        let pre = aurastitch_pipeline::preflight::run_preflight(
            aurastitch_pipeline::preflight::PreflightOperation::RenderPreview,
            &project_path,
            &project,
            gpu_enabled,
        );
        for issue in &pre.issues {
            match issue.severity {
                aurastitch_pipeline::preflight::PreflightSeverity::Error => {
                    ctx.log_error(&format!(
                        "preflight error: {} ({})",
                        issue.message, issue.remediation
                    ));
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Warning => {
                    ctx.log_warn(&format!(
                        "preflight warning: {} ({})",
                        issue.message, issue.remediation
                    ));
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Info => {
                    ctx.log_info(&format!("preflight: {}", issue.message));
                }
            }
        }
        if pre.has_errors() && !dual_fisheye {
            if let Some(first) = pre.issues.iter().find(|i| matches!(i.severity, aurastitch_pipeline::preflight::PreflightSeverity::Error)) {
                if first.id == "not_enough_inputs" {
                    return Err(anyhow::Error::new(aurastitch_core::Error::NotEnoughInputs));
                }
                if let Some(id_s) = first.id.strip_prefix("missing_input:") {
                    if let Ok(id) = id_s.parse::<u32>() {
                        if let Some(img) = project.images.get(id as usize) {
                            let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
                            let abs = if img.image.path.is_absolute() {
                                img.image.path.clone()
                            } else {
                                project_dir.join(&img.image.path)
                            };
                            return Err(anyhow::Error::new(aurastitch_core::Error::ReadFile {
                                path: abs,
                                source: std::io::Error::new(std::io::ErrorKind::NotFound, "missing input"),
                            }));
                        }
                    }
                }
            }
            anyhow::bail!("preflight failed");
        }

        // Ensure pipeline cache dir matches preferences (best-effort).
        if let Ok(mut guard) = pipeline.lock() {
            if guard.cache_dir() != cache_dir.as_path() {
                *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
            }
            guard.set_gpu_enabled(gpu_enabled);
            guard.set_gpu_device_id(gpu_device_id.clone());

            // Handle Dual Fisheye Import if enabled
            if dual_fisheye {
                ctx.log_info("align: processing dual-fisheye input");
                let inputs: Vec<PathBuf> = project.images.iter().map(|i| i.image.path.clone()).collect();
                let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
                let assets_dir = project_dir.join("assets");
                std::fs::create_dir_all(&assets_dir)?;

                let base_params = match fisheye_model.as_deref().unwrap_or("ricoh_theta") {
                    "insta360" => aurastitch_core::alignment::dual_fisheye::Oneshot360Config::insta360().params,
                    "gopro_max" => aurastitch_core::alignment::dual_fisheye::Oneshot360Config::gopro_max().params,
                    _ => aurastitch_core::alignment::dual_fisheye::Oneshot360Config::ricoh_theta().params,
                };

                let make_project_image = |id: u32, p: &PathBuf| {
                    let source_metadata = aurastitch_core::input::summarize_input_metadata(p)
                        .ok()
                        .and_then(|(summary, _lens_profile)| summary);
                    aurastitch_project::ProjectImageV1 {
                        id,
                        image: aurastitch_project::ImageRef {
                            path: p.clone(),
                            content_hash: None,
                            hash_algorithm: "sha256-first-1mb".to_string(),
                            hash_mtime: None,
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
                        embedded_lens_profile: None,
                        unplaced: None,
                    }
                };

                let mut new_images = Vec::new();
                let mut new_masks = BTreeMap::new();
                // Sequential ids: splitting inputs produce front/back pairs
                // (preserving the historical 2i/2i+1 numbering); .insp
                // sources that pass through occupy one slot instead of two.
                let mut next_id = 0u32;

                for (i, path) in inputs.iter().enumerate() {
                    if aurastitch_core::insp::is_insp_path(path) {
                        // .insp 360-photo ingest (read
                        // directly, no extension renaming). The detected
                        // variant decides between splitting and
                        // pass-through; recognized rig quirks adjust the
                        // split params (eye centering, rotation fix).
                        match aurastitch_core::insp::plan_insp_ingest(path, &base_params) {
                            Ok(aurastitch_core::insp::InspIngestDecision::SplitDualFisheye(params)) => {
                                ctx.log_info(&format!(
                                    "dual-fisheye: {} split (front yaw {}, back yaw {}, rotate_180={})",
                                    path.display(),
                                    params.front_yaw_offset_deg,
                                    params.back_yaw_offset_deg,
                                    params.rotate_180
                                ));
                                let import = aurastitch_core::alignment::dual_fisheye::DualFisheyeProcessor::process(path, &params)
                                    .map_err(|e| anyhow::anyhow!("dual fisheye import failed: {}", e))?;

                                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
                                let front_path = assets_dir.join(format!("{}_front_{i}.png", stem));
                                let back_path = assets_dir.join(format!("{}_back_{i}.png", stem));

                                import.front_image.save(&front_path)?;
                                import.back_image.save(&back_path)?;

                                let front_id = next_id;
                                let back_id = next_id + 1;
                                next_id += 2;

                                new_images.push(make_project_image(front_id, &front_path));
                                new_images.push(make_project_image(back_id, &back_path));

                                if let Some(mask) = &import.front_mask {
                                    let m_ref = aurastitch_project::write_mask_asset_png(project_dir, front_id, "dual_import", &aurastitch_core::render::MaskImage::from_image_rgb(&image::DynamicImage::ImageLuma8(mask.clone())))?;
                                    new_masks.insert(front_id, m_ref);
                                }
                                if let Some(mask) = &import.back_mask {
                                    let m_ref = aurastitch_project::write_mask_asset_png(project_dir, back_id, "dual_import", &aurastitch_core::render::MaskImage::from_image_rgb(&image::DynamicImage::ImageLuma8(mask.clone())))?;
                                    new_masks.insert(back_id, m_ref);
                                }
                            }
                            Ok(aurastitch_core::insp::InspIngestDecision::PassThrough { reason }) => {
                                ctx.log_info(&format!(
                                    "dual-fisheye: {} passes through ({reason})",
                                    path.display()
                                ));
                                let id = next_id;
                                next_id += 1;
                                new_images.push(make_project_image(id, path));
                            }
                            Err(e) => {
                                // Actionable unsupported-layout error: the
                                // source chain names what was found.
                                let detail = format!("{e:#}");
                                ctx.log_error(&format!(
                                    "dual-fisheye: {} rejected: {detail}",
                                    path.display()
                                ));
                                return Err(anyhow::anyhow!(detail));
                            }
                        }
                        continue;
                    }

                    let import = aurastitch_core::alignment::dual_fisheye::DualFisheyeProcessor::process(path, &base_params)
                        .map_err(|e| anyhow::anyhow!("dual fisheye import failed: {}", e))?;

                    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
                    let front_path = assets_dir.join(format!("{}_front_{i}.png", stem));
                    let back_path = assets_dir.join(format!("{}_back_{i}.png", stem));

                    import.front_image.save(&front_path)?;
                    import.back_image.save(&back_path)?;

                    let front_id = next_id;
                    let back_id = next_id + 1;
                    next_id += 2;

                    new_images.push(make_project_image(front_id, &front_path));
                    new_images.push(make_project_image(back_id, &back_path));

                    if let Some(mask) = &import.front_mask {
                        let m_ref = aurastitch_project::write_mask_asset_png(project_dir, front_id, "dual_import", &aurastitch_core::render::MaskImage::from_image_rgb(&image::DynamicImage::ImageLuma8(mask.clone())))?;
                        new_masks.insert(front_id, m_ref);
                    }
                    if let Some(mask) = &import.back_mask {
                        let m_ref = aurastitch_project::write_mask_asset_png(project_dir, back_id, "dual_import", &aurastitch_core::render::MaskImage::from_image_rgb(&image::DynamicImage::ImageLuma8(mask.clone())))?;
                        new_masks.insert(back_id, m_ref);
                    }
                }

                project.images = new_images;
                project.masks = new_masks;
            }

            let mut matched = aurastitch_pipeline::MatchedPhotos::default();
            if !dual_fisheye {
                matched = match_before_solve(&mut guard, &project_path, &mut edited, &ctx.watch_matching())?;
                project = project_enabled_only(&edited);
                apply_preview_preset(&mut project, &prefs.preview_preset);
                log_unplaced(&ctx, &edited, &matched.unplaced);
            }

            let mut progress_cb = solve_progress(&ctx, matched.loaded.is_some());
            let res = guard.stitch_preview_of_loaded(
                &project_path,
                &project,
                matched.loaded,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                Some(ctx.cancel.as_ref()),
                Some(&mut progress_cb),
                None,
                None,
            )?;
            if ctx.is_canceled() {
                anyhow::bail!("cancelled");
            }
            crate::services::pipeline::record_gpu_render_diagnostics(&gpu_diagnostics, &res.run_report);

            let preview_path = persist_preview_png(&PreviewPathState::default(), &res.preview_png)
                .map_err(|e| anyhow::anyhow!(e))?;
            let mut unplaced = matched.unplaced;
            match persist_align_solution_to_session(&session, &project_path, &expected_project, edited, &res, dual_fisheye) {
                Ok(true) => {
                    let (w, h) = {
                        let s = session.lock().unwrap_or_else(|p| p.into_inner());
                        (s.project.editor.output_width, s.project.editor.output_height)
                    };
                    ctx.log_info(&format!("align: solution persisted to session project (framing applied: {w}x{h})"));
                }
                Ok(false) => ctx.log_info("align: solution persisted to session project"),
                Err(reason) => {
                    // Nothing was left out of the project either.
                    unplaced.clear();
                    ctx.log_info(&format!("align: solution not persisted ({reason})"));
                }
            }

            let out = serde_json::json!({
                "preview_path": preview_path.display().to_string(),
                "metrics_json": serde_json::to_string_pretty(&res.run_report).unwrap_or_default(),
                "time_to_first_preview_ms": res.run_report.timings_ms.stages.get("total_ms").copied().unwrap_or(0),
                // Structured PlanarMosaic suggestion (the pipeline's poor
                // rotation-only-solve warning) + the error value for the
                // banner copy.
                "suggest_planar_mosaic": suggest_planar_mosaic_from_run_report(&project, &res.run_report),
                "mean_reprojection_error_px": res.mean_reprojection_error_px,
                "unplaced": unplaced,
            });
            Ok(Some(out.to_string()))
        } else {
            ctx.log_error("align: pipeline lock poisoned");
            anyhow::bail!("pipeline lock poisoned");
        }
    });

    Ok(job_id)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn optimizer_run(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    initialize: Option<bool>,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "optimizer_run",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let inputs = solve_inputs(&state)?;

    let pipeline = state.pipeline.clone();
    let initialize = initialize.unwrap_or(false);

    let job_id = state.jobs.start_job(app.clone(), "optimize", move |ctx| {
        if ctx.is_canceled() {
            anyhow::bail!("cancelled");
        }
        ctx.log_info("optimize: starting bundle adjustment from stored control points");

        let SolveInputs {
            project_path,
            project: expected_project,
            gpu_enabled,
            ..
        } = &inputs;
        let mut edited = expected_project.clone();
        let project = project_enabled_only(&edited);
        if project.images.len() < 2 {
            ctx.log_error("optimize: need at least 2 enabled images");
            anyhow::bail!("need at least 2 enabled images");
        }
        if project.control_points.is_none() {
            ctx.log_info(
                "optimize: project has no stored control points; matching the photos first",
            );
        }
        if initialize {
            // "Initialize and Optimize": drop the stored solution so the solve
            // starts from default poses instead of the previous result. The
            // session copy keeps the old solution until the new solve
            // persists, so a failed run changes nothing.
            edited.camera_solution = None;
            ctx.log_info("optimize: initialize requested; stored solution reset for this solve");
        }

        let pre = aurastitch_pipeline::preflight::run_preflight(
            aurastitch_pipeline::preflight::PreflightOperation::RenderPreview,
            project_path,
            &project,
            *gpu_enabled,
        );
        for issue in &pre.issues {
            match issue.severity {
                aurastitch_pipeline::preflight::PreflightSeverity::Error => {
                    ctx.log_error(&format!(
                        "preflight error: {} ({})",
                        issue.message, issue.remediation
                    ));
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Warning => {
                    ctx.log_warn(&format!(
                        "preflight warning: {} ({})",
                        issue.message, issue.remediation
                    ));
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Info => {
                    ctx.log_info(&format!("preflight: {}", issue.message));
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
            }
            anyhow::bail!("preflight failed");
        }

        if let Ok(mut guard) = pipeline.lock() {
            inputs.set_up(&mut guard);

            let mut matched = aurastitch_pipeline::MatchedPhotos::default();
            if edited.control_points.is_none() {
                matched = match_before_solve(
                    &mut guard,
                    project_path,
                    &mut edited,
                    &ctx.watch_matching(),
                )?;
                log_unplaced(&ctx, &edited, &matched.unplaced);
            } else if !aurastitch_project::camera_solution_covers_exactly_the_included(&edited) {
                edited.camera_solution = None;
            }
            // Honors `project.optimize` (incl. the `excluded_images`
            // merge into the BA fixed set); stored CPs drive the solve
            // without re-detection. With a fresh stored solution and no
            // re-solve triggers this reuses it — an already-optimal project
            // re-persists unchanged: it converges at once.
            let (res, applied) = inputs.solve(&ctx, &mut guard, edited, matched.loaded)?;
            match applied {
                Ok(framing_applied) => ctx.log_info(&format!(
                    "optimize: solution persisted (mean reprojection {:.3}px{})",
                    res.mean_reprojection_error_px.unwrap_or(f64::NAN),
                    if framing_applied {
                        "; align framing applied"
                    } else {
                        ""
                    }
                )),
                Err(reason) => {
                    ctx.log_info(&format!("optimize: solution not persisted ({reason})"))
                }
            }

            Ok(Some(
                serde_json::json!({
                    "mean_reprojection_error_px": res.mean_reprojection_error_px,
                })
                .to_string(),
            ))
        } else {
            ctx.log_error("optimize: pipeline lock poisoned");
            anyhow::bail!("pipeline lock poisoned");
        }
    });

    Ok(job_id)
}

/// Search more closely for a photo that did not connect. When it connects, it
/// is included, solved with the others and stored as one undo step; otherwise
/// the project stays as it is. The result has `connected`, the number of
/// `points` found and the photo they are shared with (`best_pair`).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn job_start_closer_search(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    image_id: u32,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "job_start_closer_search",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let inputs = solve_inputs(&state)?;
    if !inputs.project.images.iter().any(|i| i.id == image_id) {
        return Err(format!("image_id out of range: {image_id}"));
    }
    if !aurastitch_pipeline::keeps_matched_points(&inputs.project) {
        return Err(NO_CLOSER_SEARCH.to_string());
    }
    let pipeline = state.pipeline.clone();
    let job_id = state.jobs.start_job(app, "closer_search", move |ctx| {
        let mut guard = pipeline
            .lock()
            .map_err(|_| anyhow::anyhow!("pipeline lock poisoned"))?;
        inputs.set_up(&mut guard);
        let mut edited = inputs.project.clone();
        let found = guard.search_closer(
            &inputs.project_path,
            &mut edited,
            image_id,
            &ctx.watch_matching(),
        )?;
        ctx.log_info(&format!(
            "closer search: photo {image_id} shares {} points, connected: {}",
            found.points, found.connected
        ));
        let mut error_px = None;
        if found.connected {
            edited.camera_solution = None;
            let (res, applied) = inputs.solve(&ctx, &mut guard, edited, found.loaded)?;
            applied.map_err(|reason| anyhow::anyhow!(reason))?;
            error_px = res.mean_reprojection_error_px;
        }
        Ok(Some(
            serde_json::json!({
                "connected": found.connected,
                "points": found.points,
                "best_pair": found.best_pair,
                "mean_reprojection_error_px": error_px,
            })
            .to_string(),
        ))
    });
    Ok(job_id)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn job_start_export_bottom_face(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    out_path: String,
    size: u32,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "job_start_export_bottom_face",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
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

    let (gpu_enabled, gpu_device_id, cache_dir) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let cache_dir = settings
            .preferences
            .cache_dir
            .clone()
            .or_else(|| paths::default_cache_dir().ok())
            .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (gpu_enabled, gpu_device_id, cache_dir)
    };

    let pipeline = state.pipeline.clone();
    let gpu_diagnostics = state.gpu_diagnostics.clone();
    let out_path = paths::user_picked_save_path(&out_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();

    let job_id = state
        .jobs
        .start_job(app.clone(), "export_bottom_face", move |ctx| {
            if ctx.is_canceled() {
                anyhow::bail!("cancelled");
            }
            ctx.log_info("export: starting render for bottom face");

            if let Ok(mut guard) = pipeline.lock() {
                if guard.cache_dir() != cache_dir.as_path() {
                    *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
                }
                guard.set_gpu_enabled(gpu_enabled);
                guard.set_gpu_device_id(gpu_device_id.clone());

                let mut out_mem = aurastitch_core::render::InMemoryTiledOutput::default();
                let mut progress_cb = |stage: &'static str, p: f32| {
                    ctx.progress(stage, p);
                };

                let (_m, _c, _e, _s, _st, run_report) = guard.render_final_to_output_with_job(
                    &project_path,
                    &project,
                    aurastitch_core::ba_backend::BaBackend::InProcess,
                    &mut out_mem,
                    Some(ctx.cancel.as_ref()),
                    Some(&mut progress_cb),
                )?;
                crate::services::pipeline::record_gpu_render_diagnostics(
                    &gpu_diagnostics,
                    &run_report,
                );

                let rgba = out_mem
                    .into_image_rgba8()
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let dyn_img = image::DynamicImage::ImageRgba8(rgba);

                ctx.log_info("extracting bottom face");
                let face = aurastitch_core::three60::extract_cube_face(
                    &dyn_img,
                    aurastitch_core::three60::CubeFace::Down,
                    size,
                );

                face.save(&out_path)
                    .map_err(|e| anyhow::anyhow!("failed to save: {e}"))?;

                Ok(Some(
                    serde_json::json!({ "out_path": out_path.display().to_string() }).to_string(),
                ))
            } else {
                anyhow::bail!("pipeline lock poisoned");
            }
        });
    Ok(job_id)
}

use super::create_output::{
    canonicalize_create_output_path, resolve_create_output_format,
    write_create_output_jxl16_with_xmp, write_create_output_png16_with_xmp,
    write_create_output_rgb16_with_xmp, write_create_output_rgb_f32_with_xmp,
    write_create_output_with_xmp, CreateFormatOptions, CreateOutputFormat,
};

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) fn job_start_create(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    out_path: Option<String>,
    qtvr_legacy: Option<bool>,
    format: Option<String>,
    individual_layers: Option<bool>,
    format_options: Option<CreateFormatOptions>,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "job_start_create",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let (
        project_path,
        project,
        gpu_enabled,
        gpu_device_id,
        cache_dir,
        scratch_dir,
        hooks_requested,
        hooks_acknowledged,
        hook_settings,
        out_path,
        qtvr_legacy,
        output_format,
        individual_layers,
        format_options,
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

        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();

        // Resolve the format FIRST (explicit parameter > picked extension >
        // PNG default), canonicalize the picked extension, and only then
        // bump the default path to the first free sibling — otherwise the
        // free-number check runs on a `.png` candidate and a canonicalized
        // `.jpg`/`.tif` target could clobber a previous default export
        // (review finding, 2026-10-01).
        let picked_path = out_path
            .map(|p| paths::user_picked_save_path(&p).map(|p| p.into_path_buf()))
            .transpose()
            .map_err(|e| e.to_string())?;
        let output_format = resolve_create_output_format(
            format.as_deref(),
            picked_path.as_deref().unwrap_or(Path::new("x.png")),
        )?;
        let out_path = match picked_path {
            Some(p) => canonicalize_create_output_path(p, output_format),
            None => {
                // The default path was never explicitly picked by the user,
                // so never silently overwrite a previous default export:
                // bump to the first free `<stem>.pano.N.<ext>` sibling instead.
                let ext = output_format.extension();
                if let Some(p) = session.project_path.as_ref() {
                    let dir = p.parent().unwrap_or_else(|| Path::new("."));
                    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("panorama");
                    let candidate =
                        paths::project_owned_path(dir.join(format!("{stem}.pano.{ext}")))
                            .into_path_buf();
                    next_free_numbered_path(candidate)
                } else {
                    let candidate = paths::config_dir()
                        .unwrap_or_else(|_| PathBuf::from("."))
                        .join(format!("panorama.pano.{ext}"));
                    next_free_numbered_path(candidate)
                }
            }
        };
        (
            proj_path,
            session.project.clone(),
            gpu_enabled,
            gpu_device_id,
            resolved_cache_dir(&settings.preferences),
            resolved_scratch_dir(&settings.preferences),
            settings.preferences.hooks.enabled,
            settings.preferences.hooks.acknowledged_risks,
            engine_hook_settings_from_preferences(&settings.preferences),
            out_path,
            qtvr_legacy.unwrap_or(false),
            output_format,
            individual_layers.unwrap_or(false),
            {
                let opts = format_options.unwrap_or_default();
                opts.validate()?;
                opts
            },
        )
    };

    let pipeline = state.pipeline.clone();
    let gpu_diagnostics = state.gpu_diagnostics.clone();

    let job_id = state.jobs.start_job(app.clone(), "create_panorama", move |ctx| {
        if ctx.is_canceled() {
            anyhow::bail!("cancelled");
        }
        ctx.log_info("create: starting final render pipeline");

        let project = project_enabled_only(&project);
        if project.images.len() < 2 {
            ctx.log_error("create: need at least 2 enabled images");
            return Err(anyhow::Error::new(aurastitch_core::Error::NotEnoughInputs));
        }

        // Blend planes are not available for DNG output. Project validation
        // also guards the persisted field; this check covers the create flow
        // before any render starts. The HDR flag shares the gate: it names the
        // SAME `<stem>_exposure_<n>.tif` files in float form.
        if project.output.format.eq_ignore_ascii_case("dng")
            && (project.output.blend_planes || project.output.hdr_blend_planes)
        {
            return Err(anyhow::anyhow!(
                "blend planes output is not available for DNG output; use a TIFF-family output format instead"
            ));
        }
        // the Patch tool requires a single
        // blend plane. Surface the failure here — before any render time is
        // spent — when the exposure grouping would emit >1 plane alongside
        // patches (the shared helper's message tells the user how to fix it).
        if project.output.blend_planes || project.output.hdr_blend_planes {
            aurastitch_pipeline::blend_planes::validate_patches_single_plane_precondition(
                &project,
            )?;
        }

        let pre = aurastitch_pipeline::preflight::run_preflight(
            aurastitch_pipeline::preflight::PreflightOperation::RenderFinal,
            &project_path,
            &project,
            gpu_enabled,
        );
        for issue in &pre.issues {
            match issue.severity {
                aurastitch_pipeline::preflight::PreflightSeverity::Error => {
                    ctx.log_error(&format!(
                        "preflight error: {} ({})",
                        issue.message, issue.remediation
                    ));
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Warning => {
                    ctx.log_warn(&format!(
                        "preflight warning: {} ({})",
                        issue.message, issue.remediation
                    ));
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Info => {
                    ctx.log_info(&format!("preflight: {}", issue.message));
                }
            }
        }
        if pre.has_errors() {
            if let Some(first) = pre.issues.iter().find(|i| matches!(i.severity, aurastitch_pipeline::preflight::PreflightSeverity::Error)) {
                if first.id == "not_enough_inputs" {
                    return Err(anyhow::Error::new(aurastitch_core::Error::NotEnoughInputs));
                }
                if let Some(id_s) = first.id.strip_prefix("missing_input:") {
                    if let Ok(id) = id_s.parse::<u32>() {
                        if let Some(img) = project.images.get(id as usize) {
                            let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
                            let abs = if img.image.path.is_absolute() {
                                img.image.path.clone()
                            } else {
                                project_dir.join(&img.image.path)
                            };
                            return Err(anyhow::Error::new(aurastitch_core::Error::ReadFile {
                                path: abs,
                                source: std::io::Error::new(std::io::ErrorKind::NotFound, "missing input"),
                            }));
                        }
                    }
                }
            }
            anyhow::bail!("preflight failed");
        }

        if let Some(parent) = out_path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                ctx.log_warn(&format!("create: failed to create output dir: {e}"));
            }
        }
        if let Err(e) = std::fs::create_dir_all(&scratch_dir) {
            ctx.log_warn(&format!(
                "create: failed to create scratch dir {}: {e}",
                scratch_dir.display()
            ));
        }

        let est = aurastitch_pipeline::preflight::estimate_output_bytes(&project);
        for issue in aurastitch_pipeline::preflight::final_render_storage_issues(
            aurastitch_pipeline::preflight::FinalRenderStoragePaths {
                output_path: &out_path,
                cache_dir: Some(&cache_dir),
                scratch_dir: Some(&scratch_dir),
            },
            est,
        ) {
            match issue.severity {
                aurastitch_pipeline::preflight::PreflightSeverity::Error => {
                    ctx.log_error(&format!("preflight error: {} ({})", issue.message, issue.remediation));
                    anyhow::bail!("{}", issue.message);
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Warning => {
                    ctx.log_warn(&format!("preflight warning: {} ({})", issue.message, issue.remediation));
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Info => {
                    ctx.log_info(&format!("preflight: {}", issue.message));
                }
            }
        }

        // Optional external hooks. Run after preflight so we fail fast on
        // missing inputs.
        let hooks_artifacts_dir = out_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch")
            .join("jobs")
            .join(format!("create_panorama_{}", ctx.id));
        if hook_settings.enabled {
            if let Err(e) = std::fs::create_dir_all(&hooks_artifacts_dir) {
                ctx.log_warn(&format!(
                    "hooks: failed to create artifacts dir {}: {e}",
                    hooks_artifacts_dir.display()
                ));
            }
            let loaded_hooks = aurastitch_engine::hooks::load_hooks_for_job(
                &hook_settings,
                &project_path,
            )?;
            if !hook_settings.allow_project_config
                && aurastitch_project::hooks::default_project_hooks_config_path(&project_path)
                    .is_file()
            {
                ctx.log_warn(
                    "hooks: the hooks.json of this project is ignored; \
                     allow project hooks in Preferences to run it",
                );
            }
            if loaded_hooks.has_any_enabled_hooks_for(aurastitch_engine::hooks::HookStage::Pre) {
                ctx.log_info("hooks: running pre stage");
                aurastitch_engine::hooks::run_hook_stage(
                    &loaded_hooks,
                    aurastitch_engine::hooks::HookStage::Pre,
                    &project_path,
                    &hooks_artifacts_dir,
                    &out_path,
                    None,
                    None,
                    None,
                    None,
                )?;
            }
        } else if hooks_requested && !hooks_acknowledged {
            // If user toggled hooks but has not acknowledged risks, keep behavior safe.
            ctx.log_warn("hooks: enabled in preferences but risks not acknowledged; hooks will not run");
        }

        if let Ok(mut guard) = pipeline.lock() {
            if guard.cache_dir() != cache_dir.as_path() {
                *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
            }
            guard.set_gpu_enabled(gpu_enabled);
            guard.set_gpu_device_id(gpu_device_id.clone());
            let _sleep_inhibitor =
                sleep_inhibit::SleepInhibitor::acquire_best_effort("AuraStitch final render");

            let mut progress_cb = |stage: &'static str, p: f32| {
                ctx.progress(stage, p);
            };

            // Render depth follows the format options: 16-bit TIFF renders
            // through the pipeline's rgb16 output, EXR through the float
            // output; everything else stays on the memory-mapped rgba8 path
            // (out-of-core scratch). The wide formats have no out-of-core
            // spill, so a canvas beyond the in-memory envelope would abort
            // mid-render (OOM) instead of failing cleanly — reject up front
            // with an actionable error (the 8-bit path renders the same
            // panorama within a bounded scratch budget).
            const IN_MEMORY_OUTPUT_CAP_BYTES: u64 = 8 * 1024 * 1024 * 1024;
            {
                let (out_w, out_h) = project.editor.output_size();
                let bytes_per_px: u64 = if output_format == CreateOutputFormat::Exr {
                    12 // rgb f32
                } else if output_format == CreateOutputFormat::Png16
                    || output_format == CreateOutputFormat::Jxl16
                    || (output_format == CreateOutputFormat::Tiff
                        && format_options.tiff_is_16_bit())
                {
                    6 // rgb 16-bit
                } else {
                    4
                };
                let output_buffer_bytes = (out_w as u64)
                    .saturating_mul(out_h as u64)
                    .saturating_mul(bytes_per_px);
                if output_buffer_bytes > IN_MEMORY_OUTPUT_CAP_BYTES {
                    let buffer_label = if output_format == CreateOutputFormat::Exr {
                        "EXR f32"
                    } else if output_format == CreateOutputFormat::Png16 {
                        "16-bit PNG"
                    } else if output_format == CreateOutputFormat::Jxl16 {
                        "16-bit JPEG XL"
                    } else {
                        "16-bit TIFF"
                    };
                    return Err(anyhow::anyhow!(
                        "output {}x{} needs {:.1} GiB for the in-memory {} render buffer \
                         (cap {:.0} GiB); render 8-bit instead (out-of-core) or lower the \
                         output size",
                        out_w,
                        out_h,
                        output_buffer_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                        buffer_label,
                        IN_MEMORY_OUTPUT_CAP_BYTES as f64 / (1024.0 * 1024.0 * 1024.0)
                    ));
                }
            }
            let mut img: Option<image::DynamicImage> = None;
            // Create exposes the run report and GPU telemetry, but discards
            // StitchMetrics (including generated-track diagnostics) for every
            // output depth. Scope the optimization to this render so other
            // users of the shared pipeline keep their full diagnostics.
            let (_metrics, _cameras, _exposure, _seam, _run_stats, run_report) =
                guard.with_omitted_generated_render_tracks(|guard| -> anyhow::Result<_> {
                    Ok(if output_format == CreateOutputFormat::Exr {
                        let mut out_f32 = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
                        let result = guard.render_final_to_output_rgb_f32_with_job(
                            &project_path,
                            &project,
                            aurastitch_core::ba_backend::BaBackend::InProcess,
                            &mut out_f32,
                            Some(ctx.cancel.as_ref()),
                            Some(&mut progress_cb),
                        )?;
                        let (width, height, rgb_f32) = out_f32
                            .into_rgb_f32()
                            .map_err(|e| anyhow::anyhow!("{e}"))?;
                        // Unified output-XMP gate (engine `build_xmp_for_output`
                        // parity — metadata-presence OR photosphere 2:1); the
                        // same rule is applied in every create branch below.
                        // Desktop Create embeds XMP/GPano right away
                        // instead of leaving it to Fix-Output-Metadata.
                        let xmp = aurastitch_engine::build_xmp_for_output(&project, width, height);
                        write_create_output_rgb_f32_with_xmp(
                            &out_path,
                            width,
                            height,
                            &rgb_f32,
                            xmp.as_deref(),
                        )?;
                        result
                    } else if output_format == CreateOutputFormat::Tiff && format_options.tiff_is_16_bit()
                    {
                        let mut out16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
                        let result = guard.render_final_to_output_rgb16_with_job(
                            &project_path,
                            &project,
                            aurastitch_core::ba_backend::BaBackend::InProcess,
                            &mut out16,
                            Some(ctx.cancel.as_ref()),
                            Some(&mut progress_cb),
                        )?;
                        let (width, height, rgb16) =
                            out16.into_rgb16().map_err(|e| anyhow::anyhow!("{e}"))?;
                        let xmp = aurastitch_engine::build_xmp_for_output(&project, width, height);
                        write_create_output_rgb16_with_xmp(
                            &out_path,
                            width,
                            height,
                            &rgb16,
                            format_options.tiff_options(),
                            xmp.as_deref(),
                        )?;
                        result
                    } else if output_format == CreateOutputFormat::Png16 {
                        let mut out16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
                        let result = guard.render_final_to_output_rgb16_with_job(
                            &project_path,
                            &project,
                            aurastitch_core::ba_backend::BaBackend::InProcess,
                            &mut out16,
                            Some(ctx.cancel.as_ref()),
                            Some(&mut progress_cb),
                        )?;
                        let (width, height, rgb16) =
                            out16.into_rgb16().map_err(|e| anyhow::anyhow!("{e}"))?;
                        let xmp = aurastitch_engine::build_xmp_for_output(&project, width, height);
                        write_create_output_png16_with_xmp(
                            &out_path,
                            width,
                            height,
                            &rgb16,
                            xmp.as_deref(),
                        )?;
                        result
                    } else if output_format == CreateOutputFormat::Jxl16 {
                        // 16-bit JPEG XL (Png16 naming precedent): the same
                        // native rgb16 render route, no dither, verbatim samples.
                        // Requires the optional jxl-encode feature; the writer
                        // errors actionably without it.
                        let mut out16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
                        let result = guard.render_final_to_output_rgb16_with_job(
                            &project_path,
                            &project,
                            aurastitch_core::ba_backend::BaBackend::InProcess,
                            &mut out16,
                            Some(ctx.cancel.as_ref()),
                            Some(&mut progress_cb),
                        )?;
                        let (width, height, rgb16) =
                            out16.into_rgb16().map_err(|e| anyhow::anyhow!("{e}"))?;
                        let xmp = aurastitch_engine::build_xmp_for_output(&project, width, height);
                        write_create_output_jxl16_with_xmp(
                            &out_path,
                            width,
                            height,
                            &rgb16,
                            xmp.as_deref(),
                        )?;
                        result
                    } else {
                        let scratch_file = tempfile::Builder::new()
                            .prefix("final-render-")
                            .suffix(".rgba")
                            .tempfile_in(&scratch_dir)?;
                        let scratch_path = scratch_file.into_temp_path();
                        let mut out_mem =
                            aurastitch_core::render::MemmapTiledOutput::new(scratch_path.to_path_buf());
                        // format_options.dither overrides project.output.dither for
                        // this 8-bit render (16-bit TIFF / EXR never dither).
                        // Clone: the outer `project` is still used after the render
                        // (QTVR sidecars, layers export, color doc).
                        let mut render_project = project.clone();
                        if let Some(mode) = format_options.dither_mode() {
                            render_project.output.dither = mode;
                        }
                        let result = guard.render_final_to_output_with_job(
                            &project_path,
                            &render_project,
                            aurastitch_core::ba_backend::BaBackend::InProcess,
                            &mut out_mem,
                            Some(ctx.cancel.as_ref()),
                            Some(&mut progress_cb),
                        )?;

                        let (width, height) = aurastitch_core::render::TiledOutput::dimensions(&out_mem)
                            .ok_or_else(|| anyhow::anyhow!("render output not initialized"))?;
                        let rgba = out_mem.read_to_vec_rgba8().map_err(|e| anyhow::anyhow!("{e}"))?;
                        drop(out_mem);
                        let rgba_img = image::RgbaImage::from_raw(width, height, rgba)
                            .ok_or_else(|| anyhow::anyhow!("render output size mismatch"))?;
                        img = Some(image::DynamicImage::ImageRgba8(rgba_img));

                        // Same unified gate as the wide branches above; `None`
                        // keeps every 8-bit arm byte-identical to the historical
                        // writers.
                        let xmp = aurastitch_engine::build_xmp_for_output(&project, width, height);
                        write_create_output_with_xmp(
                            img.as_ref().expect("8-bit render"),
                            &out_path,
                            output_format,
                            &format_options,
                            xmp.as_deref(),
                        )?;
                        result
                    })
            })?;
            crate::services::pipeline::record_gpu_render_diagnostics(&gpu_diagnostics, &run_report);
            ctx.log_info(&format!(
                "create: wrote {} ({})",
                out_path.display(),
                output_format.label()
            ));
            // Source camera EXIF (make, model, capture date, aperture
            // and ISO); JPEG/PNG/TIFF only.
            if aurastitch_engine::embed_output_exif(&project, &out_path)? {
                ctx.log_info("create: embedded source EXIF");
            }

            if qtvr_legacy {
                if let Some(rgba_img) = img.as_ref().and_then(|i| i.as_rgba8().map(|b| b.to_owned())) {
                    let (jpg_path, mov_path) = write_legacy_qtvr_sidecars(&project, &out_path, &rgba_img)?;
                    ctx.log_info(&format!(
                        "create: wrote legacy QTVR sidecars {} and {}",
                        jpg_path.display(),
                        mov_path.display()
                    ));
                } else {
                    ctx.log_warn(
                        "create: legacy QTVR sidecars require the 8-bit render path; skipped for 16-bit/EXR output",
                    );
                }
            }

            // Optional blend planes:
            // one full-canvas plane TIFF per exposure group next to the main
            // output (`<stem>_exposure_<n>.tif`). Only runs when the project
            // enables `output.blend_planes` (RGBA 8-bit LZW LDR planes) or
            // `output.hdr_blend_planes` (blend-then-merge remnant: the SAME
            // names in scene-linear 32-bit-float radiance, normalized by each
            // group's exposure scale) — off = nothing extra is rendered or
            // written. LDR planes render once: when the individual-layers
            // bundle is also requested, the same planes additionally land in
            // the bundle as named "Exposure N" layers
            // instead of being re-composited. HDR
            // planes stay standalone (float radiance has no 8-bit layer
            // form); with `photometric.hdr_merge_using` set, the merged
            // panorama replaces the main output below.
            let mut rendered_blend_planes: Vec<
                aurastitch_roundtrip::layers_export::BlendPlaneLayerInput,
            > = Vec::new();
            if project.output.blend_planes || project.output.hdr_blend_planes {
                ctx.progress("blend_planes", 0.0);
                let artifacts = guard.compute_final_artifacts(
                    &project_path,
                    &project,
                    aurastitch_core::ba_backend::BaBackend::InProcess,
                )?;
                if project.output.hdr_blend_planes {
                    ctx.log_info("create: rendering HDR blend planes");
                    let planes = aurastitch_pipeline::blend_planes::render_hdr_blend_planes(
                        &artifacts,
                    )?;
                    let plane_paths =
                        aurastitch_pipeline::blend_planes::write_rendered_hdr_blend_planes(
                            &out_path,
                            &planes,
                        )?;
                    ctx.log_info(&format!(
                        "create: wrote {} HDR blend plane(s) (32-bit float radiance) next to {}",
                        plane_paths.len(),
                        out_path.display()
                    ));
                    if individual_layers {
                        ctx.log_warn(
                            "create: HDR blend planes are not added to the layers bundle \
                             (float radiance planes have no 8-bit layer form); only the \
                             standalone _b_N.tif files are written",
                        );
                    }

                    // Merge-using consumption ("Merge the blend
                    // planes using:"): the merged panorama REPLACES the main
                    // output just written (blend, then merge:
                    // the planes are intermediates, the panorama is the
                    // merge). True HDR writes a scene-linear float container
                    // (EXR for `exr`, IEEEFP/Deflate 32-bit-float TIFF
                    // otherwise — validated/preflighted to be float-capable);
                    // exposure fusion writes the tone-mapped LDR result in
                    // the resolved output format. The standard render above
                    // still runs (it feeds the job record/QTVR sidecars);
                    // this overwrite is the documented cost of the remnant
                    // arm.
                    if let Some(mode) = project.photometric.hdr_merge_using {
                        ctx.progress("merge_blend_planes", 0.5);
                        ctx.log_info(&format!(
                            "create: merging {} HDR blend plane(s) using {:?}",
                            planes.planes.len(),
                            mode
                        ));
                        let merged = aurastitch_pipeline::blend_planes::merge_hdr_blend_planes(
                            &planes,
                            mode,
                        )?;
                        let (w, h) = project.editor.output_size();
                        let xmp = aurastitch_engine::build_xmp_for_output(&project, w, h);
                        match merged {
                            aurastitch_pipeline::blend_planes::MergedBlendPlanes::Radiance(
                                radiance,
                            ) => {
                                let radiance = radiance.into_raw();
                                if output_format == CreateOutputFormat::Exr {
                                    write_create_output_rgb_f32_with_xmp(
                                        &out_path,
                                        w,
                                        h,
                                        &radiance,
                                        xmp.as_deref(),
                                    )?;
                                } else {
                                    aurastitch_core::export::formats::tiff::
                                        write_rgb32f_tiff_with_icc_and_xmp(
                                            &out_path,
                                            w,
                                            h,
                                            &radiance,
                                            aurastitch_core::export::options::TiffOptions {
                                                compression:
                                                    aurastitch_core::export::options::TiffCompression::Deflate,
                                                hdr_sample_format:
                                                    aurastitch_core::export::options::HdrSampleFormat::Float32,
                                                ..Default::default()
                                            },
                                            None,
                                            xmp.as_deref(),
                                        )?;
                                }
                                ctx.log_info(&format!(
                                    "create: merged HDR panorama (true HDR) replaced the main output at {}",
                                    out_path.display()
                                ));
                            }
                            aurastitch_pipeline::blend_planes::MergedBlendPlanes::Ldr(fused) => {
                                let fused_img = image::DynamicImage::ImageRgba8(fused);
                                write_create_output_with_xmp(
                                    &fused_img,
                                    &out_path,
                                    output_format,
                                    &format_options,
                                    xmp.as_deref(),
                                )?;
                                ctx.log_info(&format!(
                                    "create: exposure-fused panorama replaced the main output at {}",
                                    out_path.display()
                                ));
                            }
                        }
                    }
                } else {
                    ctx.log_info("create: rendering blend planes");
                    let planes =
                        aurastitch_pipeline::blend_planes::render_blend_planes(&artifacts)?;
                    let plane_paths =
                        aurastitch_pipeline::blend_planes::write_rendered_blend_planes(
                            &out_path,
                            &planes,
                        )?;
                    ctx.log_info(&format!(
                        "create: wrote {} blend plane(s) next to {}",
                        plane_paths.len(),
                        out_path.display()
                    ));
                    if individual_layers {
                        rendered_blend_planes = planes
                            .groups
                            .iter()
                            .zip(&planes.planes)
                            .enumerate()
                            .map(|(plane_index, (group, rgba))| {
                                aurastitch_roundtrip::layers_export::BlendPlaneLayerInput {
                                    plane_index: plane_index as u32,
                                    hdr: false,
                                    source_image_ids: group
                                        .iter()
                                        .filter_map(|&i| {
                                            artifacts.project.images.get(i).map(|im| im.id)
                                        })
                                        .collect(),
                                    rgba: rgba.clone(),
                                }
                            })
                            .collect();
                        ctx.log_info(&format!(
                            "create: adding {} blend plane layer(s) to the layers bundle",
                            rendered_blend_planes.len()
                        ));
                    }
                }
            }

            // Optional individual-layers bundle (main
            // file + per-image layers). Rendered through the same shared
            // writer the CLI `export-layers` command uses, into a
            // `<stem>_layers/` sibling of the main output (numbered free like
            // the default output path — never overwrites a previous bundle).
            // With blend planes enabled (see above) the bundle also carries
            // the per-group planes as named template layers.
            let mut layers_dir_json: Option<String> = None;
            if individual_layers {
                let layers_dir = {
                    let parent = out_path.parent().unwrap_or_else(|| Path::new("."));
                    let stem = out_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("panorama")
                        .to_string();
                    next_free_numbered_path(
                        paths::project_owned_path(parent.join(format!("{stem}_layers")))
                            .into_path_buf(),
                    )
                };
                ctx.progress("layers", 0.0);
                ctx.log_info(&format!(
                    "create: rendering individual layers to {}",
                    layers_dir.display()
                ));
                let artifacts = guard.compute_final_artifacts(
                    &project_path,
                    &project,
                    aurastitch_core::ba_backend::BaBackend::InProcess,
                )?;
                let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
                let manifest = aurastitch_roundtrip::layers_export::write_layers_export(
                    &aurastitch_roundtrip::layers_export::LayersExportInputs {
                        project: &artifacts.project,
                        rendered_images: &artifacts.images,
                        cameras: &artifacts.cameras,
                        masks: &artifacts.masks,
                        gains: &artifacts.exposure.gains,
                        vignetting: artifacts.vignetting.as_ref(),
                        localwarp: artifacts.localwarp.as_ref(),
                        seam: artifacts.seam.as_ref(),
                        blend_planes: &rendered_blend_planes,
                        // A PSD/PSB main output is the 8-bit render: it goes
                        // on top of the layered document ("blended
                        // panorama and individual layers").
                        blended: if matches!(
                            output_format,
                            CreateOutputFormat::Psd | CreateOutputFormat::Psb
                        ) {
                            img.as_ref().and_then(|i| i.as_rgba8())
                        } else {
                            None
                        },
                        project_dir,
                        out_dir: &layers_dir,
                    },
                    &aurastitch_roundtrip::layers_export::LayersExportOptions {
                        format:
                            aurastitch_roundtrip::layers_export::LayersExportFileFormat::Tiff16,
                        mode: aurastitch_roundtrip::layers_export::LayersExportMode::RgbAlpha,
                        downscale: 1,
                        include_masks: true,
                        include_seam: false,
                        tiff: aurastitch_core::export::options::TiffOptions::default(),
                        // A PSD/PSB main output also gets the layers as one
                        // layered document.
                        layered_psd: match output_format {
                            CreateOutputFormat::Psd => Some(
                                aurastitch_core::export::formats::psd::PsdVersion::Psd,
                            ),
                            CreateOutputFormat::Psb => Some(
                                aurastitch_core::export::formats::psd::PsdVersion::Psb,
                            ),
                            _ => None,
                        },
                    },
                )?;
                ctx.log_info(&format!(
                    "create: wrote {} layer files + manifest.json ({}x{})",
                    manifest.layers.len(),
                    manifest.output_width,
                    manifest.output_height
                ));
                layers_dir_json = Some(layers_dir.display().to_string());
            }

            // Optional external hooks (post stage).
            let mut hooks_info: serde_json::Value = serde_json::Value::Null;
            if hook_settings.enabled {
                let out_bytes = std::fs::read(&out_path)
                    .with_context(|| format!("read output {}", out_path.display()))?;
                let out_sha256 = compute_sha256_hex(&out_bytes);
                let loaded_hooks = aurastitch_engine::hooks::load_hooks_for_job(
                    &hook_settings,
                    &project_path,
                )?;
                if loaded_hooks.has_any_enabled_hooks_for(aurastitch_engine::hooks::HookStage::Post)
                {
                    ctx.log_info("hooks: running post stage");
                    aurastitch_engine::hooks::run_hook_stage(
                        &loaded_hooks,
                        aurastitch_engine::hooks::HookStage::Post,
                        &project_path,
                        &hooks_artifacts_dir,
                        &out_path,
                        None,
                        Some(&out_sha256),
                        Some("done"),
                        None,
                    )?;
                }
                let sources: Vec<serde_json::Value> = [loaded_hooks.user.as_ref(), loaded_hooks.project.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(|(path, cfg)| serde_json::json!({
                        "path": path.display().to_string(),
                        "enabled": cfg.enabled,
                        "pre_hooks": cfg.pre.len(),
                        "post_hooks": cfg.post.len(),
                    }))
                    .collect();
                hooks_info = serde_json::json!({
                    "version": 1,
                    "artifacts_dir": hooks_artifacts_dir.display().to_string(),
                    "events": hooks_artifacts_dir.join("hooks/hook_events.jsonl").display().to_string(),
                    "output_sha256": out_sha256,
                    "sources": sources,
                });
            }

            // Document color info next to the export.
            let mut color_path = out_path.clone();
            color_path.set_extension("color.json");
            let color_doc = serde_json::json!({
                "schema_version": 1,
                "working_space": "linear-srgb",
                "output_encoding": "srgb",
                "view_transform_enabled": project.color_management.enabled,
                "ocio_config": project.color_management.ocio_config,
                "display": project.color_management.display,
                "view": project.color_management.view,
            });
            if let Some(parent) = color_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(
                &color_path,
                serde_json::to_vec_pretty(&color_doc).unwrap_or_default(),
            );

            let out = serde_json::json!({
                 "output_path": out_path.display().to_string(),
                 "run_report_json": serde_json::to_string_pretty(&run_report).unwrap_or_default(),
                 "hooks": hooks_info,
                 "layers_dir": layers_dir_json,
             });
            Ok(Some(out.to_string()))
        } else {
            ctx.log_error("create: pipeline lock poisoned");
            anyhow::bail!("pipeline lock poisoned");
        }
    });

    Ok(job_id)
}

#[cfg(test)]
mod align_framing_tests {
    use super::*;
    use aurastitch_core::types::CameraPose;
    use std::sync::Arc;

    fn camera_at_yaw(yaw_deg: f64, focal_px: f64) -> CameraPose {
        let r =
            aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg, 0.0, 0.0);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: focal_px,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    fn camera_at_pitch(pitch_deg: f64, focal_px: f64) -> CameraPose {
        let r =
            aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(0.0, pitch_deg, 0.0);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: focal_px,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    fn preview_result(cameras: Vec<CameraPose>) -> aurastitch_pipeline::PreviewResult {
        aurastitch_pipeline::PreviewResult {
            preview_png: Vec::new(),
            cameras,
            mean_reprojection_error_px: Some(1.0),
            exposure: aurastitch_core::photometric::exposure::ExposureResult {
                gains: Vec::new(),
                warnings: Vec::new(),
                edges_used: Vec::new(),
            },
            deghost: None,
            seam: None,
            stats: Default::default(),
            run_report: Default::default(),
            placement: None,
        }
    }

    /// Two-frame session project over real (tiny) PNG files, editor at the
    /// app defaults.
    fn session_with_two_images(dir: &Path, output: (u32, u32)) -> Arc<Mutex<crate::SessionState>> {
        for (name, color) in [("01.png", [200u8, 30, 30]), ("02.png", [30, 200u8, 30])] {
            let mut im = image::RgbImage::new(640, 480);
            for p in im.pixels_mut() {
                *p = image::Rgb(color);
            }
            im.save(dir.join(name)).unwrap();
        }
        let images: Vec<aurastitch_project::ProjectImageV1> = (0..2)
            .map(|i| aurastitch_project::ProjectImageV1 {
                id: i,
                image: aurastitch_project::ImageRef {
                    path: std::path::PathBuf::from(format!("{:02}.png", i + 1)),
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
            })
            .collect();
        let mut project = aurastitch_project::samples::fixture_project(images);
        project.editor.output_width = output.0;
        project.editor.output_height = output.1;
        Arc::new(Mutex::new(crate::SessionState {
            project_path: Some(dir.join("project.json")),
            project,
            editor_preview_mode: Default::default(),
            dirty: false,
            undo: Default::default(),
            last_autosave_at: None,
            last_autosave_bytes: None,
        }))
    }

    /// ADR-0004 app wiring: after a successful align solve the session
    /// project must carry the align framing (content-sized canvas + crop +
    /// solution), not the 2048x1024 default — Create previously rendered the
    /// default canvas and shrank the content into it.
    #[test]
    fn align_persist_applies_framing_to_default_editor() {
        let tmp = tempfile::tempdir().unwrap();
        let session = session_with_two_images(tmp.path(), DEFAULT_EDITOR_OUTPUT);
        let res = preview_result(vec![
            camera_at_yaw(-20.0, 1600.0),
            camera_at_yaw(20.0, 1600.0),
        ]);

        let expected_project = session.lock().unwrap().project.clone();
        let applied = persist_align_solution_to_session(
            &session,
            &tmp.path().join("project.json"),
            &expected_project,
            expected_project.clone(),
            &res,
            false,
        )
        .expect("persist must succeed");
        assert!(applied, "framing must apply to a default editor");

        let s = session.lock().unwrap();
        assert!(s.project.camera_solution.is_some(), "solution persisted");
        assert!(s.dirty, "session marked dirty");
        assert_eq!(s.undo.undo_len(), 1, "alignment must be undoable");
        assert!(
            s.project.editor.output_width != DEFAULT_EDITOR_OUTPUT.0
                && s.project.editor.output_height != DEFAULT_EDITOR_OUTPUT.1,
            "editor canvas must leave the default: {}x{}",
            s.project.editor.output_width,
            s.project.editor.output_height
        );
        let crop = s.project.editor.crop_rect.expect("align crop written");
        assert!(crop.width > 100 && crop.height > 100, "sane crop: {crop:?}");
        // The framed canvas must actually fit the crop.
        assert!(crop.x + crop.width <= s.project.editor.output_width);
        assert!(crop.y + crop.height <= s.project.editor.output_height);
        // A compact set (up to 120 degrees each way) frames rectilinear (ADR-0040).
        assert_eq!(
            s.project.editor.projection,
            aurastitch_core::Projection::Rectilinear,
            "compact horizontal layout frames Rectilinear"
        );
    }

    /// A tall sweep still frames automatically. Its crop must be upright in the
    /// projection the footprint was measured in (rectilinear for a compact
    /// portrait sweep, ADR-0040).
    #[test]
    fn align_persist_keeps_vertical_crop_in_its_measured_projection() {
        let tmp = tempfile::tempdir().unwrap();
        let session = session_with_two_images(tmp.path(), DEFAULT_EDITOR_OUTPUT);
        let res = preview_result(vec![
            camera_at_pitch(-45.0, 1600.0),
            camera_at_pitch(45.0, 1600.0),
        ]);

        let expected_project = session.lock().unwrap().project.clone();
        let applied = persist_align_solution_to_session(
            &session,
            &tmp.path().join("project.json"),
            &expected_project,
            expected_project.clone(),
            &res,
            false,
        )
        .expect("persist must succeed");
        assert!(applied, "framing must apply to a default editor");

        let s = session.lock().unwrap();
        assert_eq!(
            s.project.editor.projection,
            aurastitch_core::Projection::Rectilinear,
            "a compact portrait sweep frames Rectilinear"
        );
        let crop = s.project.editor.crop_rect.expect("align crop written");
        assert!(crop.height > crop.width, "upright crop: {crop:?}");
        assert!(crop.width > 100 && crop.height > 100, "sane crop: {crop:?}");
    }

    /// A user's deliberate editor state wins: no framing overwrite.
    #[test]
    fn align_does_not_apply_results_to_a_project_edited_during_the_job() {
        let tmp = tempfile::tempdir().unwrap();
        let session = session_with_two_images(tmp.path(), DEFAULT_EDITOR_OUTPUT);
        let expected = session.lock().unwrap().project.clone();
        session.lock().unwrap().project.images.swap(0, 1);
        let res = preview_result(vec![
            camera_at_yaw(-20.0, 1600.0),
            camera_at_yaw(20.0, 1600.0),
        ]);
        let error = persist_align_solution_to_session(
            &session,
            &tmp.path().join("project.json"),
            &expected,
            expected.clone(),
            &res,
            false,
        )
        .unwrap_err();
        assert!(error.contains("project changed"));
        let current = session.lock().unwrap();
        assert!(current.project.camera_solution.is_none());
        assert_eq!(current.undo.undo_len(), 0);
    }

    #[test]
    fn align_persist_respects_user_editor_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let session = session_with_two_images(tmp.path(), (4000, 2000));
        let res = preview_result(vec![
            camera_at_yaw(-20.0, 1600.0),
            camera_at_yaw(20.0, 1600.0),
        ]);

        let expected_project = session.lock().unwrap().project.clone();
        let applied = persist_align_solution_to_session(
            &session,
            &tmp.path().join("project.json"),
            &expected_project,
            expected_project.clone(),
            &res,
            false,
        )
        .expect("persist must succeed");
        assert!(
            !applied,
            "framing must not overwrite deliberate editor state"
        );

        let s = session.lock().unwrap();
        assert!(
            s.project.camera_solution.is_some(),
            "solution still persisted"
        );
        assert_eq!(
            (
                s.project.editor.output_width,
                s.project.editor.output_height
            ),
            (4000, 2000),
            "user canvas preserved"
        );
        assert!(s.project.editor.crop_rect.is_none(), "no crop injected");
    }

    /// With a photo left out the solve has one camera less; its points and the
    /// positions are one undo step.
    #[test]
    fn align_persists_with_a_photo_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let session = session_with_two_images(tmp.path(), DEFAULT_EDITOR_OUTPUT);
        let expected = {
            let mut s = session.lock().unwrap();
            let mut third = s.project.images[1].clone();
            third.id = 2;
            s.project.images.push(third);
            s.project.images[1].enabled = false;
            s.project.clone()
        };
        let mut edited = expected.clone();
        edited.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: Some("auto_0".into()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [600.0, 200.0],
                    point_j: [30.0, 200.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        ));
        let res = preview_result(vec![
            camera_at_yaw(-20.0, 1600.0),
            camera_at_yaw(20.0, 1600.0),
        ]);
        persist_align_solution_to_session(
            &session,
            &tmp.path().join("project.json"),
            &expected,
            edited,
            &res,
            false,
        )
        .unwrap();
        let mut s = session.lock().unwrap();
        let poses = &s.project.camera_solution.as_ref().unwrap().poses;
        assert_eq!(poses.keys().copied().collect::<Vec<_>>(), [0, 2]);
        assert!(s.project.control_points.is_some());
        assert!(!crate::services::session::solution_stale_flag(&s.project));
        let crate::SessionState { undo, project, .. } = &mut *s;
        assert_eq!(undo.undo_len(), 1);
        let now = crate::undo::UndoEntry {
            project: project.clone(),
            dirty: true,
        };
        let before = undo.undo(now).expect("one step");
        assert!(before.project.control_points.is_none());
        assert!(before.project.camera_solution.is_none());
    }

    /// The structured PlanarMosaic suggestion mirrors the pipeline's poor
    /// rotation-only-solve warning (same marker), and never fires when the
    /// project is already in PlanarMosaic mode.
    #[test]
    fn planar_suggestion_tracks_pipeline_warning() {
        let project = aurastitch_project::samples::fixture_project(Vec::new());
        let mut report = aurastitch_metrics::RunReport::default();
        assert!(
            !suggest_planar_mosaic_from_run_report(&project, &report),
            "a clean run report suggests nothing"
        );

        report.warnings.push(format!(
            "panorama alignment converged to 6.27px mean reprojection (rotation-only model). \
             If this is a scanned document / planar mosaic or the camera translated between \
             shots, {} (or enable viewpoint correction); the rotation-only model cannot fit it.",
            aurastitch_pipeline::PLANAR_SUGGESTION_WARNING_MARKER
        ));
        assert!(
            suggest_planar_mosaic_from_run_report(&project, &report),
            "the pipeline warning must raise the suggestion"
        );
        // Unrelated warnings never do.
        let mut other = aurastitch_metrics::RunReport::default();
        other
            .warnings
            .push("straightening failed; rendered without straightening rotation".to_string());
        assert!(!suggest_planar_mosaic_from_run_report(&project, &other));

        let mut planar = aurastitch_project::samples::fixture_project(Vec::new());
        planar.stitch_mode = aurastitch_core::types::StitchMode::PlanarMosaic;
        assert!(
            !suggest_planar_mosaic_from_run_report(&planar, &report),
            "already-planar projects need no suggestion"
        );
    }
}
