//! Batch list and batch queue commands: list CRUD/combine, queue lifecycle
//! (start/pause/resume/cancel), job retry/cancel and artifact readers, plus
//! the batch builder (template + grouping manifest -> batch list).

use anyhow::Context as _;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::ipc;
use crate::paths;
use crate::services::batch_list::{load_batch_list_detail, BatchListDetailResponse};
use crate::services::dirs::{resolved_cache_dir, resolved_scratch_dir};
use crate::services::fs::sanitize_file_stem;
use crate::services::project::project_enabled_only;
use crate::AppState;

#[derive(Default)]
pub(crate) struct BatchQueueRegistry {
    pub(crate) by_state_path: BTreeMap<String, BatchQueueHandle>,
}

pub(crate) struct BatchQueueHandle {
    pub(crate) job_id: Arc<Mutex<Option<String>>>,
    pub(crate) control: Arc<BatchQueueControl>,
}

pub(crate) struct BatchQueueControl {
    paused: std::sync::atomic::AtomicBool,
    cancel: std::sync::atomic::AtomicBool,
    cv: std::sync::Condvar,
    mu: Mutex<()>,
}

impl BatchQueueControl {
    pub(crate) fn new() -> Self {
        Self {
            paused: std::sync::atomic::AtomicBool::new(false),
            cancel: std::sync::atomic::AtomicBool::new(false),
            cv: std::sync::Condvar::new(),
            mu: Mutex::new(()),
        }
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        self.paused
            .store(paused, std::sync::atomic::Ordering::SeqCst);
        self.cv.notify_all();
    }

    pub(crate) fn request_cancel(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        self.cv.notify_all();
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.paused.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn is_canceled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn wait_if_paused(&self) {
        if !self.is_paused() {
            return;
        }
        let Ok(mut guard) = self.mu.lock() else {
            return;
        };
        while self.is_paused() && !self.is_canceled() {
            match self
                .cv
                .wait_timeout(guard, std::time::Duration::from_millis(200))
            {
                Ok((g2, _)) => guard = g2,
                Err(_) => return,
            }
        }
    }
}

fn normalize_state_path_key(path: &str) -> String {
    let pb = PathBuf::from(path);
    let abs = if pb.is_absolute() {
        pb
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(pb)
    } else {
        pb
    };
    std::fs::canonicalize(&abs)
        .unwrap_or(abs)
        .display()
        .to_string()
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn batch_list_get(path: String) -> Result<BatchListDetailResponse, String> {
    load_batch_list_detail(Path::new(&path))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_list_create(
    window: tauri::Window,
    path: String,
) -> Result<BatchListDetailResponse, String> {
    ipc::authorize_in_window(
        "batch_list_create",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let p = PathBuf::from(&path);
    if p.exists() {
        return Err(format!("batch list already exists: {}", p.display()));
    }
    let st = aurastitch_batch::BatchState::new(Vec::new());
    aurastitch_batch::save_state_atomic(&p, &st)
        .map_err(|e| format!("write {}: {e:#}", p.display()))?;
    load_batch_list_detail(&p)
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchListCombineStepResponse {
    from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    append: Option<aurastitch_batch::AppendJobsReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    merge: Option<aurastitch_batch::MergeReport>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchListCombineResponse {
    into: String,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<String>,
    steps: Vec<BatchListCombineStepResponse>,
    detail: BatchListDetailResponse,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_list_combine(
    window: tauri::Window,
    into: String,
    from_paths: Vec<String>,
    mode: String,
    policy: Option<String>,
) -> Result<BatchListCombineResponse, String> {
    ipc::authorize_in_window(
        "batch_list_combine",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let into_path = PathBuf::from(&into);
    let _lock = aurastitch_batch::acquire_batch_state_lock(&into_path).map_err(|e| {
        let msg = format!("{e:#}");
        if msg.contains("E_BATCH_STATE_LOCKED") {
            let _ =
                aurastitch_batch::write_batch_lock_conflict_record_v1(&into_path, "combine", &msg);
        }
        msg
    })?;

    let mut dst = aurastitch_batch::load_state_detailed(&into_path)
        .map_err(|e| format!("read {}: {e:#}", into_path.display()))?
        .state;

    let mut steps: Vec<BatchListCombineStepResponse> = Vec::new();
    let mode_norm = mode.trim().to_ascii_lowercase();
    let policy_norm = policy.clone().unwrap_or_else(|| "keep".to_string());
    let merge_policy = aurastitch_batch::MergePolicy::parse(&policy_norm)
        .map_err(|e| format!("parse policy: {e:#}"))?;
    let policy_out = (mode_norm == "merge").then_some(policy_norm);

    for from in &from_paths {
        let from_path = PathBuf::from(from);
        let other = aurastitch_batch::load_state_detailed(&from_path)
            .map_err(|e| format!("read {}: {e:#}", from_path.display()))?
            .state;
        if mode_norm == "append" {
            let rep = dst.append_from(&other);
            steps.push(BatchListCombineStepResponse {
                from: from.clone(),
                append: Some(rep),
                merge: None,
            });
        } else if mode_norm == "merge" {
            let rep = dst.merge_from(&other, merge_policy);
            steps.push(BatchListCombineStepResponse {
                from: from.clone(),
                append: None,
                merge: Some(rep),
            });
        } else {
            return Err(format!(
                "unsupported combine mode '{mode}' (supported: append|merge)"
            ));
        }
    }

    aurastitch_batch::save_state_atomic(&into_path, &dst)
        .map_err(|e| format!("write {}: {e:#}", into_path.display()))?;
    let detail = load_batch_list_detail(&into_path)?;
    Ok(BatchListCombineResponse {
        into,
        mode: mode_norm,
        policy: policy_out,
        steps,
        detail,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_lock_info(
    state_path: String,
) -> Option<aurastitch_batch::BatchStateLockInfoV1> {
    aurastitch_batch::batch_state_lock_info_v1(Path::new(&state_path))
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchQueueStatusResponse {
    state_path: String,
    running: bool,
    paused: bool,
    cancel_requested: bool,
    job_id: Option<String>,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_queue_status(
    state: tauri::State<'_, AppState>,
    state_path: String,
) -> BatchQueueStatusResponse {
    let state_key = normalize_state_path_key(&state_path);
    let (running, paused, cancel_requested, job_id) = {
        let guard = state.batch_queues.lock();
        if let Ok(guard) = guard {
            if let Some(h) = guard.by_state_path.get(&state_key) {
                (
                    true,
                    h.control.is_paused(),
                    h.control.is_canceled(),
                    h.job_id.lock().ok().and_then(|id| id.clone()),
                )
            } else {
                (false, false, false, None)
            }
        } else {
            (false, false, false, None)
        }
    };
    BatchQueueStatusResponse {
        state_path: state_key,
        running,
        paused,
        cancel_requested,
        job_id,
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_queue_pause(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    state_path: String,
) -> Result<bool, String> {
    ipc::authorize_in_window(
        "batch_queue_pause",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let state_key = normalize_state_path_key(&state_path);
    let Ok(guard) = state.batch_queues.lock() else {
        return Ok(false);
    };
    let Some(h) = guard.by_state_path.get(&state_key) else {
        return Ok(false);
    };
    h.control.set_paused(true);
    Ok(true)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_queue_resume(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    state_path: String,
) -> Result<bool, String> {
    ipc::authorize_in_window(
        "batch_queue_resume",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let state_key = normalize_state_path_key(&state_path);
    let Ok(guard) = state.batch_queues.lock() else {
        return Ok(false);
    };
    let Some(h) = guard.by_state_path.get(&state_key) else {
        return Ok(false);
    };
    h.control.set_paused(false);
    Ok(true)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_queue_cancel(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    state_path: String,
) -> Result<bool, String> {
    ipc::authorize_in_window(
        "batch_queue_cancel",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let state_key = normalize_state_path_key(&state_path);
    let Ok(guard) = state.batch_queues.lock() else {
        return Ok(false);
    };
    let Some(h) = guard.by_state_path.get(&state_key) else {
        return Ok(false);
    };
    h.control.request_cancel();
    Ok(true)
}

#[derive(Clone)]
struct UiBatchRunner {
    pipeline: Arc<Mutex<aurastitch_pipeline::Pipeline>>,
    cache_dir: PathBuf,
    scratch_dir: PathBuf,
    gpu_enabled: bool,
    gpu_device_id: Option<String>,
    control: Arc<BatchQueueControl>,
    /// Preferences ▸ Advanced GPU diagnostics slot: the queue's final renders
    /// record their GPU/CPU path here (same telemetry contract as the other
    /// desktop render jobs).
    gpu_diagnostics: crate::services::pipeline::GpuDiagnosticsSlot,
}

impl aurastitch_batch::JobRunner for UiBatchRunner {
    fn run(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
        self.control.wait_if_paused();
        if self.control.is_canceled() {
            anyhow::bail!("E_CANCELLED: cancelled by user");
        }

        std::fs::create_dir_all(&job.output_dir)
            .with_context(|| format!("create {}", job.output_dir.display()))?;

        let project_bytes = aurastitch_core::input_guard::read_regular_file(&job.project_path)
            .with_context(|| format!("read {}", job.project_path.display()))?;
        let project: aurastitch_project::AuraProjectV1 =
            serde_json::from_slice(&project_bytes).context("parse project json")?;
        project.validate_basic().context("validate project")?;
        let project = project_enabled_only(&project);

        let out_stem =
            if let Some(name) = job.output_name.as_deref().filter(|s| !s.trim().is_empty()) {
                sanitize_file_stem(name)
            } else if !job.name.trim().is_empty() {
                sanitize_file_stem(&job.name)
            } else if !job.id.trim().is_empty() {
                sanitize_file_stem(&job.id)
            } else {
                let stem = job
                    .project_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("panorama");
                sanitize_file_stem(stem)
            };
        // Honor the job's main-output format (PNG default for legacy lists);
        // unknown values are an error, never a silent fallback.
        let job_format = crate::commands::create_output::resolve_create_output_format(
            job.format.as_deref(),
            std::path::Path::new(&format!(
                "{out_stem}.pano.{}",
                job.format.as_deref().unwrap_or("png")
            )),
        )
        .map_err(anyhow::Error::msg)?;
        let out_path = job
            .output_dir
            .join(format!("{out_stem}.pano.{}", job_format.extension()));

        let pre = aurastitch_pipeline::preflight::run_preflight(
            aurastitch_pipeline::preflight::PreflightOperation::RenderFinal,
            &job.project_path,
            &project,
            self.gpu_enabled,
        );
        if pre.has_errors() {
            anyhow::bail!("preflight failed");
        }

        let started_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());

        let pipeline = self.pipeline.clone();
        let cache_dir = self.cache_dir.clone();
        let gpu_device_id = self.gpu_device_id.clone();
        let scratch_dir = self.scratch_dir.clone();
        let gpu_enabled = self.gpu_enabled;

        let run_report = if let Ok(mut guard) = pipeline.lock() {
            if guard.cache_dir() != cache_dir.as_path() {
                *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
            }
            guard.set_gpu_enabled(gpu_enabled);
            guard.set_gpu_device_id(gpu_device_id);

            if let Err(e) = std::fs::create_dir_all(&scratch_dir) {
                tracing::warn!(
                    "batch job: failed to create scratch dir {}: {e}",
                    scratch_dir.display()
                );
            }

            let scratch_file = tempfile::Builder::new()
                .prefix("batch-final-render-")
                .suffix(".rgba")
                .tempfile_in(&scratch_dir)?;
            let scratch_path = scratch_file.into_temp_path();
            let mut out_mem =
                aurastitch_core::render::MemmapTiledOutput::new(scratch_path.to_path_buf());

            let (_metrics, _cameras, _exposure, _seam, _run_stats, run_report) = guard
                .render_final_to_output_with_job(
                    &job.project_path,
                    &project,
                    aurastitch_core::ba_backend::BaBackend::InProcess,
                    &mut out_mem,
                    Some(&self.control.cancel),
                    None,
                )?;

            let (width, height) = aurastitch_core::render::TiledOutput::dimensions(&out_mem)
                .ok_or_else(|| anyhow::anyhow!("render output not initialized"))?;
            let rgba = out_mem
                .read_to_vec_rgba8()
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            drop(out_mem);
            let img = image::RgbaImage::from_raw(width, height, rgba)
                .ok_or_else(|| anyhow::anyhow!("render output size mismatch"))?;
            let img = image::DynamicImage::ImageRgba8(img);

            // Batch writes keep the per-format defaults (format options are
            // a Create-flow concern for now), including no XMP — the Create
            // flow owns the unified output-XMP gate.
            crate::commands::create_output::write_create_output_with_xmp(
                &img,
                &out_path,
                job_format,
                &crate::commands::create_output::CreateFormatOptions::default(),
                None,
            )?;

            run_report
        } else {
            anyhow::bail!("pipeline lock poisoned");
        };
        crate::services::pipeline::record_gpu_render_diagnostics(
            &self.gpu_diagnostics,
            &run_report,
        );

        let finished_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());

        // Best-effort run report envelope (for UI and support bundles).
        let report_path = job.output_dir.join("report.json");
        let report = serde_json::json!({
            "version": 1,
            "kind": "batch_job_run_report",
            "job_id": job.id,
            "job_name": job.name,
            "project_path": job.project_path.display().to_string(),
            "output_dir": job.output_dir.display().to_string(),
            "output_path": out_path.display().to_string(),
            "started_at": started_at,
            "finished_at": finished_at,
            "run_report": serde_json::to_value(&run_report).unwrap_or(serde_json::Value::Null),
        });
        let _ = std::fs::write(
            &report_path,
            serde_json::to_vec_pretty(&report).unwrap_or_default(),
        );

        Ok(())
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_queue_start(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    state_path: String,
    max_attempts: Option<u32>,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "batch_queue_start",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let state_key = normalize_state_path_key(&state_path);
    // If already running, return the existing job id. An empty slot means the
    // job id has not been assigned yet — return an error rather than a fake
    // id string that job_get/job_cancel cannot parse.
    if let Ok(guard) = state.batch_queues.lock() {
        if let Some(h) = guard.by_state_path.get(&state_key) {
            return h
                .job_id
                .lock()
                .ok()
                .and_then(|id| id.clone())
                .map(Ok)
                .unwrap_or_else(|| {
                    Err("batch queue for this state file is starting; retry shortly".to_string())
                });
        }
    }

    let (cache_dir, scratch_dir, gpu_enabled, gpu_device_id) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            resolved_cache_dir(&settings.preferences),
            resolved_scratch_dir(&settings.preferences),
            gpu_enabled,
            gpu_device_id,
        )
    };

    let control = Arc::new(BatchQueueControl::new());
    let control_for_job = control.clone();
    let job_id_slot = Arc::new(Mutex::new(None::<String>));
    let pipeline = state.pipeline.clone();
    let gpu_diagnostics_for_job = state.gpu_diagnostics.clone();
    let registry = state.batch_queues.clone();
    let state_key_for_job = state_key.clone();
    let state_path_for_job = state_key.clone();

    if let Ok(mut guard) = state.batch_queues.lock() {
        guard.by_state_path.insert(
            state_key.clone(),
            BatchQueueHandle {
                job_id: job_id_slot.clone(),
                control: control.clone(),
            },
        );
    }

    let job_id = state
        .jobs
        .start_job(app.clone(), "batch_queue_run", move |ctx| {
            // Tie the queue cancel to the job cancel too.
            if ctx.is_canceled() {
                control_for_job.request_cancel();
                anyhow::bail!("E_CANCELLED: cancelled by user");
            }

            // Mirror job cancellation into the batch cancel token (best-effort).
            // The mirror thread exits when the queue is canceled OR when the
            // job closure finishes (never leaks for paused/idle queues).
            {
                let control = control_for_job.clone();
                let cancel_flag = ctx.cancel.clone();
                let job_finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let job_finished_for_thread = job_finished.clone();
                std::thread::spawn(move || {
                    while !control.is_canceled()
                        && !job_finished_for_thread.load(std::sync::atomic::Ordering::Relaxed)
                    {
                        if cancel_flag.load(std::sync::atomic::Ordering::Relaxed) {
                            control.request_cancel();
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                });
                struct SignalOnDrop(Arc<std::sync::atomic::AtomicBool>);
                impl Drop for SignalOnDrop {
                    fn drop(&mut self) {
                        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                let _job_finished_guard = SignalOnDrop(job_finished);
            }

            let max_attempts = max_attempts.unwrap_or(2).max(1);

            // When the queue is canceled (via UI), propagate into render cancellation.
            if control_for_job.is_canceled() {
                anyhow::bail!("E_CANCELLED: cancelled by user");
            }

            let mut runner = UiBatchRunner {
                pipeline,
                cache_dir,
                scratch_dir,
                gpu_enabled,
                gpu_device_id,
                control: control_for_job.clone(),
                gpu_diagnostics: gpu_diagnostics_for_job.clone(),
            };
            let state_path_pb = PathBuf::from(&state_path_for_job);
            let loaded = aurastitch_batch::load_state_detailed(&state_path_pb)
                .with_context(|| format!("read {}", state_path_pb.display()))?;
            let state0 = loaded.state;
            let res =
                aurastitch_batch::run_batch(&state_path_pb, state0, &mut runner, max_attempts);
            match &res {
                Ok(_) => {}
                Err(e) => {
                    let msg = format!("{e:#}");
                    if msg.contains("E_BATCH_STATE_LOCKED") {
                        let _ = aurastitch_batch::write_batch_lock_conflict_record_v1(
                            &state_path_pb,
                            "run",
                            &msg,
                        );
                    }
                }
            }

            // Remove from registry.
            if let Ok(mut guard) = registry.lock() {
                guard.by_state_path.remove(&state_key_for_job);
            }

            // Surface the latest batch state as the job result (best-effort).
            let detail = load_batch_list_detail(&state_path_pb)
                .map(|d| serde_json::to_string_pretty(&d).unwrap_or_default())
                .unwrap_or_default();
            res.map(|_st| {
                Some(
                    serde_json::json!({
                        "state_path": state_path_for_job,
                        "batch_detail_json": detail,
                    })
                    .to_string(),
                )
            })
        });

    if let Ok(mut guard) = job_id_slot.lock() {
        *guard = Some(job_id.clone());
    }

    Ok(job_id)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_job_retry(
    window: tauri::Window,
    state_path: String,
    job_id: String,
) -> Result<BatchListDetailResponse, String> {
    ipc::authorize_in_window(
        "batch_job_retry",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let state_path_pb = PathBuf::from(&state_path);
    let _lock = aurastitch_batch::acquire_batch_state_lock(&state_path_pb).map_err(|e| {
        let msg = format!("{e:#}");
        if msg.contains("E_BATCH_STATE_LOCKED") {
            let _ = aurastitch_batch::write_batch_lock_conflict_record_v1(
                &state_path_pb,
                "retry",
                &msg,
            );
        }
        msg
    })?;
    let mut st = aurastitch_batch::load_state(&state_path_pb)
        .map_err(|e| format!("read {}: {e:#}", state_path_pb.display()))?;
    let mut found = false;
    for js in &mut st.jobs {
        if js.job.id == job_id {
            js.status = aurastitch_batch::JobStatus::Pending;
            js.attempts = 0;
            js.last_error = None;
            js.last_error_code = None;
            js.started_at = None;
            js.finished_at = None;
            found = true;
            break;
        }
    }
    if !found {
        return Err(format!("unknown job id '{job_id}'"));
    }
    aurastitch_batch::save_state_atomic(&state_path_pb, &st)
        .map_err(|e| format!("write {}: {e:#}", state_path_pb.display()))?;
    load_batch_list_detail(&state_path_pb)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_job_cancel(
    window: tauri::Window,
    state_path: String,
    job_id: String,
) -> Result<BatchListDetailResponse, String> {
    ipc::authorize_in_window(
        "batch_job_cancel",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let state_path_pb = PathBuf::from(&state_path);
    let _lock = aurastitch_batch::acquire_batch_state_lock(&state_path_pb).map_err(|e| {
        let msg = format!("{e:#}");
        if msg.contains("E_BATCH_STATE_LOCKED") {
            let _ = aurastitch_batch::write_batch_lock_conflict_record_v1(
                &state_path_pb,
                "cancel_job",
                &msg,
            );
        }
        msg
    })?;
    let mut st = aurastitch_batch::load_state(&state_path_pb)
        .map_err(|e| format!("read {}: {e:#}", state_path_pb.display()))?;
    let mut found = false;
    for js in &mut st.jobs {
        if js.job.id == job_id {
            js.status = aurastitch_batch::JobStatus::Failed;
            js.last_error = Some("cancelled".to_string());
            js.last_error_code = Some("E_CANCELLED".to_string());
            js.finished_at = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .ok();
            found = true;
            break;
        }
    }
    if !found {
        return Err(format!("unknown job id '{job_id}'"));
    }
    aurastitch_batch::save_state_atomic(&state_path_pb, &st)
        .map_err(|e| format!("write {}: {e:#}", state_path_pb.display()))?;
    load_batch_list_detail(&state_path_pb)
}

const BATCH_JOB_READ_MAX_BYTES: u64 = 8 * 1024 * 1024;

fn read_batch_job_artifact(output_dir: &str, file_name: &str) -> Result<Option<String>, String> {
    paths::reject_url_like_path(output_dir).map_err(|e| e.to_string())?;
    let path = PathBuf::from(output_dir).join(file_name);
    if !path.is_file() {
        return Ok(None);
    }
    let mut f = std::fs::File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    use std::io::{Read as _, Seek as _, SeekFrom};
    let len = f
        .metadata()
        .map_err(|e| format!("stat {}: {e}", path.display()))?
        .len();
    // Bound the read to the tail so a runaway log cannot exhaust memory.
    let start = len.saturating_sub(BATCH_JOB_READ_MAX_BYTES);
    f.seek(SeekFrom::Start(start))
        .map_err(|e| format!("seek {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(Some(String::from_utf8_lossy(&bytes).to_string()))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_job_read_log(
    output_dir: String,
    max_lines: Option<usize>,
) -> Result<String, String> {
    let s = read_batch_job_artifact(&output_dir, "job.log.jsonl")?.unwrap_or_default();
    let max = max_lines.unwrap_or(200).max(1);
    let lines: Vec<&str> = s.lines().collect();
    let start = lines.len().saturating_sub(max);
    Ok(lines[start..].join("\n"))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_job_read_report_json(output_dir: String) -> Result<Option<String>, String> {
    read_batch_job_artifact(&output_dir, "batch_job_report.json")
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_job_read_run_report_json(output_dir: String) -> Result<Option<String>, String> {
    read_batch_job_artifact(&output_dir, "report.json")
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchBuilderJobPlanResponse {
    group_id: String,
    name_hint: String,
    inputs_abs: Vec<String>,
    #[serde(default)]
    bracket_ids_by_rel: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchBuilderPlanResponse {
    input_dir: String,
    pattern: String,
    recursive: bool,
    manifest: aurastitch_batch::grouping::GroupingManifestV1,
    diagnostics: aurastitch_batch::grouping::GroupingDiagnosticsV1,
    jobs: Vec<BatchBuilderJobPlanResponse>,
}

fn jobs_for_builder_response(
    jobs: Vec<aurastitch_batch::grouping::JobPlanV1>,
) -> Vec<BatchBuilderJobPlanResponse> {
    jobs.into_iter()
        .map(|j| BatchBuilderJobPlanResponse {
            group_id: j.group_id,
            name_hint: j.name_hint,
            inputs_abs: j
                .inputs_abs
                .into_iter()
                .map(|p| p.display().to_string())
                .collect(),
            bracket_ids_by_rel: j.bracket_ids_by_rel,
        })
        .collect()
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn batch_builder_plan(
    input_dir: String,
    pattern: String,
    recursive: bool,
    config: aurastitch_batch::grouping::GroupingConfigV1,
) -> Result<BatchBuilderPlanResponse, String> {
    // Was a sync command — the discovery walk reads every file's EXIF on
    // the main thread. The whole body is stateless, so it moves wholesale to
    // spawn_blocking.
    tauri::async_runtime::spawn_blocking(move || {
        let root = PathBuf::from(&input_dir);
        let paths =
            aurastitch_batch::grouping::discover_images_under_dir(&root, &pattern, recursive)
                .map_err(|e| format!("discover images: {e:#}"))?;
        let records =
            aurastitch_batch::grouping::collect_image_records_from_paths_v1(&root, paths, &config);
        let plan = aurastitch_batch::grouping::plan_grouping_from_inputs_v1(config, records);
        let jobs = aurastitch_batch::grouping::jobs_from_manifest_v1(&plan.manifest, &root)
            .map_err(|e| format!("jobs_from_manifest: {e:#}"))?;
        Ok(BatchBuilderPlanResponse {
            input_dir,
            pattern,
            recursive,
            manifest: plan.manifest,
            diagnostics: plan.diagnostics,
            jobs: jobs_for_builder_response(jobs),
        })
    })
    .await
    .map_err(|e| format!("batch builder plan task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_builder_manifest_read(
    window: tauri::Window,
    manifest_path: String,
    input_dir: String,
) -> Result<BatchBuilderPlanResponse, String> {
    ipc::authorize_in_window(
        "batch_builder_manifest_read",
        ipc::CommandCapability::AppRead,
        window.label(),
    )?;
    // Threat model F2: this command reads a user-picked manifest and hands a
    // projection of its contents back to the renderer, so the path must have
    // been picked through a file dialog this session (the "Import manifest"
    // flow stamps it via `dialog_open_files`).
    let mp = paths::user_picked_existing_file(&manifest_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    if !crate::dialog_picks::is_dialog_picked(window.label(), &mp) {
        return Err(format!(
            "batch_builder_manifest_read refused: {} was not picked through a file dialog \
             in this session; import the manifest through the file dialog",
            mp.display()
        ));
    }
    let bytes = std::fs::read(&mp).map_err(|e| format!("read {}: {e}", mp.display()))?;
    let manifest: aurastitch_batch::grouping::GroupingManifestV1 =
        serde_json::from_slice(&bytes).map_err(|e| format!("parse {}: {e}", mp.display()))?;
    if manifest.version != 1 {
        return Err(format!(
            "unsupported grouping manifest version {}",
            manifest.version
        ));
    }
    let root = PathBuf::from(&input_dir);
    let jobs = aurastitch_batch::grouping::jobs_from_manifest_v1(&manifest, &root)
        .map_err(|e| format!("jobs_from_manifest: {e:#}"))?;
    let diagnostics = aurastitch_batch::grouping::diagnostics_from_manifest_v1(&manifest);
    Ok(BatchBuilderPlanResponse {
        input_dir,
        pattern: "".to_string(),
        recursive: true,
        manifest,
        diagnostics,
        jobs: jobs_for_builder_response(jobs),
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_builder_manifest_write(
    window: tauri::Window,
    manifest_path: String,
    manifest: aurastitch_batch::grouping::GroupingManifestV1,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "batch_builder_manifest_write",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let mp = PathBuf::from(&manifest_path);
    if manifest.version != 1 {
        return Err(format!(
            "unsupported grouping manifest version {}",
            manifest.version
        ));
    }
    let bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|e| format!("serialize manifest: {e}"))?;
    if let Some(parent) = mp.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&mp, bytes).map_err(|e| format!("write {}: {e}", mp.display()))?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchBuilderCreateResponse {
    version: u32,
    state_path: String,
    output_dir: String,
    jobs: usize,
    summary_path: String,
}

fn relative_path_or_abs(base: &Path, target: &Path) -> PathBuf {
    target.strip_prefix(base).unwrap_or(target).to_path_buf()
}

fn common_parent_dir(inputs: &[PathBuf]) -> Option<PathBuf> {
    let mut it = inputs.iter();
    let first = it.next()?;
    let parent = first.parent()?.to_path_buf();
    for p in it {
        if p.parent().map(|x| x.to_path_buf()) != Some(parent.clone()) {
            return None;
        }
    }
    Some(parent)
}

fn build_rig_project_from_template_single_instance(
    rig: &aurastitch_project::RigTemplateV1,
    inputs: &[PathBuf],
    input_dir: Option<&Path>,
) -> anyhow::Result<(Vec<PathBuf>, aurastitch_project::ProjectRigV1)> {
    use anyhow::Context as _;

    if rig.version != 1 {
        anyhow::bail!("unsupported rig template version {}", rig.version);
    }
    if rig.slots.is_empty() {
        anyhow::bail!("rig template slots must be non-empty");
    }

    // Resolve by manifest if present.
    let mut desired: Vec<(String, PathBuf)> = Vec::new();
    if let Some(dir) = input_dir {
        let manifest_path = dir.join(&rig.manifest_filename);
        if manifest_path.is_file() {
            let bytes = std::fs::read(&manifest_path)
                .with_context(|| format!("read {}", manifest_path.display()))?;
            let map: std::collections::BTreeMap<String, String> = serde_json::from_slice(&bytes)
                .with_context(|| format!("parse {}", manifest_path.display()))?;
            for s in &rig.slots {
                if let Some(name) = map.get(&s.id) {
                    let want = std::path::Path::new(name)
                        .file_name()
                        .and_then(|x| x.to_str())
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "invalid rig manifest filename for slot '{}': {}",
                                s.id,
                                name
                            )
                        })?;
                    let found = inputs
                        .iter()
                        .find(|p| p.file_name().and_then(|x| x.to_str()) == Some(want))
                        .cloned()
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "rig manifest slot '{}' references missing input filename '{}'",
                                s.id,
                                want
                            )
                        })?;
                    desired.push((s.id.clone(), found));
                } else if !rig.allow_partial {
                    anyhow::bail!(
                        "rig manifest missing slot '{}' (set allow_partial=true to allow)",
                        s.id
                    );
                }
            }
        }
    }

    if desired.is_empty() {
        // Fallback to per-slot glob matching on filenames.
        let mut used: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
        for s in &rig.slots {
            let Some(pat) = s.match_glob.as_deref() else {
                if rig.allow_partial {
                    continue;
                }
                anyhow::bail!(
                    "rig template slot '{}' is missing match_glob and no manifest was found",
                    s.id
                );
            };
            let matcher = globset::Glob::new(pat)
                .with_context(|| format!("invalid rig slot '{}' glob '{}'", s.id, pat))?
                .compile_matcher();
            let mut matches: Vec<PathBuf> = inputs
                .iter()
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|_| matcher.is_match(p.file_name().unwrap_or_default()))
                })
                .cloned()
                .collect();
            matches.sort();
            matches.retain(|p| !used.contains(p));
            if matches.is_empty() {
                if rig.allow_partial {
                    continue;
                }
                anyhow::bail!("no input matched rig slot '{}' (glob='{}')", s.id, pat);
            }
            if matches.len() > 1 {
                anyhow::bail!(
                    "rig slot '{}' glob='{}' matched multiple inputs: {:?}",
                    s.id,
                    pat,
                    matches
                        .iter()
                        .map(|p| p.file_name().and_then(|x| x.to_str()).unwrap_or("?"))
                        .collect::<Vec<_>>()
                );
            }
            let p = matches[0].clone();
            used.insert(p.clone());
            desired.push((s.id.clone(), p));
        }
    }

    // Build deterministic input ordering: slot order first, then any leftover inputs.
    let mut ordered: Vec<PathBuf> = Vec::new();
    let mut slot_to_path: std::collections::BTreeMap<String, PathBuf> =
        std::collections::BTreeMap::new();
    for (slot_id, p) in desired {
        slot_to_path.insert(slot_id, p);
    }

    if !rig.allow_partial {
        for s in &rig.slots {
            if !slot_to_path.contains_key(&s.id) {
                anyhow::bail!("rig template missing assignment for slot '{}'", s.id);
            }
        }
    }
    for s in &rig.slots {
        if let Some(p) = slot_to_path.get(&s.id).cloned() {
            ordered.push(p);
        }
    }
    let mut leftover: Vec<PathBuf> = inputs
        .iter()
        .filter(|p| !ordered.contains(p))
        .cloned()
        .collect();
    leftover.sort();

    if !rig.allow_partial && !leftover.is_empty() {
        anyhow::bail!(
            "rig template did not match all inputs (unmatched: {:?})",
            leftover
                .iter()
                .map(|p| p.file_name().and_then(|x| x.to_str()).unwrap_or("?"))
                .collect::<Vec<_>>()
        );
    }
    ordered.extend(leftover);

    // Build project rig with a single instance.
    let mut slots = Vec::with_capacity(rig.slots.len());
    for s in &rig.slots {
        slots.push(aurastitch_project::RigSlotV1 {
            id: s.id.clone(),
            label: s.label.clone(),
            rotation_rig_from_cam: s.rotation_rig_from_cam,
            translation_rig: s.translation_rig,
            lock_rotation: true,
            lock_translation: true,
        });
    }
    let mut inst = aurastitch_project::RigInstanceV1 {
        id: "capture0".to_string(),
        slots: std::collections::BTreeMap::new(),
    };
    for (slot_idx, s) in rig.slots.iter().enumerate() {
        let Some(p) = slot_to_path.get(&s.id) else {
            continue;
        };
        let Some(img_idx) = ordered.iter().position(|x| x == p) else {
            continue;
        };
        let _ = slot_idx;
        inst.slots.insert(s.id.clone(), img_idx as u32);
    }
    let proj_rig = aurastitch_project::ProjectRigV1 {
        version: 1,
        name: rig.name.clone(),
        slots,
        instances: vec![inst],
    };
    proj_rig.validate_basic(ordered.len())?;
    Ok((ordered, proj_rig))
}

/// shared with the wizard's generate command
/// (`commands/batch_builder.rs`) — one project per group from a template.
pub(crate) fn build_project_from_template(
    template: &aurastitch_project::TemplateV1,
    inputs_abs: &[PathBuf],
    bracket_abs_to_id: &BTreeMap<PathBuf, String>,
    project_path: &Path,
) -> anyhow::Result<()> {
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));

    let (inputs_abs, rig) = if let Some(rig) = template.settings.rig.as_ref() {
        let input_dir = common_parent_dir(inputs_abs);
        let (ordered, proj_rig) =
            build_rig_project_from_template_single_instance(rig, inputs_abs, input_dir.as_deref())
                .context("apply rig template")?;
        (ordered, Some(proj_rig))
    } else {
        (inputs_abs.to_vec(), None)
    };

    let mut images: Vec<aurastitch_project::ProjectImageV1> = Vec::with_capacity(inputs_abs.len());
    for (i, p) in inputs_abs.iter().enumerate() {
        let rel = relative_path_or_abs(project_dir, p);
        let content_hash = aurastitch_project::compute_image_hash_first_1mb(p.as_path()).ok();
        let hash_mtime = std::fs::metadata(p.as_path())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        let key = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        let bracket_id = bracket_abs_to_id.get(&key).cloned();
        images.push(aurastitch_project::ProjectImageV1 {
            id: i as u32,
            image: aurastitch_project::ImageRef {
                path: rel,
                content_hash,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime,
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
            bracket_id,
            exposure_value: None,
            embedded_lens_profile: None,
            unplaced: None,
        });
    }

    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: template.settings.stitch_mode,
        planar: template.settings.planar.clone(),
        images,
        lens_groups: template.settings.lens_groups.clone(),
        lens_group_camera_overrides: template.settings.lens_group_camera_overrides.clone(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: template.settings.response_curves.clone(),
        lens_group_response_curves: template.settings.lens_group_response_curves.clone(),
        image_response_curves: template.settings.image_response_curves.clone(),
        optimize: template.settings.optimize.clone(),
        sequence: template.settings.sequence.clone(),
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: template.settings.control_point_assistant.clone(),
        patches: Vec::new(),
        rig,
        stereo: template.settings.stereo.clone(),
        photometric: template.settings.photometric.clone(),
        output: template.settings.output.clone(),
        color_management: template.settings.color_management.clone(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: template.settings.editor.clone(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    project.validate_basic().context("validate project")?;
    project
        .save_json(project_path)
        .context("save project json")?;
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_builder_create_batch_list(
    window: tauri::Window,
    input_dir: String,
    template_path: String,
    output_dir: String,
    state_path: String,
    manifest: aurastitch_batch::grouping::GroupingManifestV1,
) -> Result<BatchBuilderCreateResponse, String> {
    ipc::authorize_in_window(
        "batch_builder_create_batch_list",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let input_root = PathBuf::from(&input_dir);
    let out_root = PathBuf::from(&output_dir);
    let state_path_pb = PathBuf::from(&state_path);
    let template_pb = PathBuf::from(&template_path);

    let template = aurastitch_project::TemplateV1::load_json(&template_pb)
        .map_err(|e| format!("load template {}: {e:#}", template_pb.display()))?;
    let jobs = aurastitch_batch::grouping::jobs_from_manifest_v1(&manifest, &input_root)
        .map_err(|e| format!("jobs_from_manifest: {e:#}"))?;

    std::fs::create_dir_all(&out_root)
        .map_err(|e| format!("create {}: {e}", out_root.display()))?;
    if let Some(parent) = state_path_pb.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let state_dir = state_path_pb.parent().unwrap_or_else(|| Path::new("."));
    let template_rel = relative_path_or_abs(state_dir, &template_pb);

    let mut used_dirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut batch_jobs: Vec<aurastitch_batch::BatchJob> = Vec::new();
    for j in jobs.into_iter() {
        let base = sanitize_file_stem(&j.name_hint);
        let mut dir_name = base.clone();
        if used_dirs.contains(&dir_name) {
            let mut n = 2u32;
            loop {
                let cand = format!("{base}__{n}");
                if !used_dirs.contains(&cand) {
                    dir_name = cand;
                    break;
                }
                n += 1;
            }
        }
        used_dirs.insert(dir_name.clone());
        let job_out = out_root.join(&dir_name);
        std::fs::create_dir_all(&job_out)
            .map_err(|e| format!("create {}: {e}", job_out.display()))?;

        let project_out = job_out.join("project.json");

        // Bracket mapping: abs(canonical input) -> bracket id.
        let mut bracket_abs_to_id: BTreeMap<PathBuf, String> = BTreeMap::new();
        for (rel, bid) in &j.bracket_ids_by_rel {
            let abs = input_root.join(rel);
            let key = std::fs::canonicalize(&abs).unwrap_or(abs);
            bracket_abs_to_id.insert(key, bid.clone());
        }
        let inputs_abs: Vec<PathBuf> = j.inputs_abs;

        build_project_from_template(&template, &inputs_abs, &bracket_abs_to_id, &project_out)
            .map_err(|e| format!("build project {}: {e:#}", project_out.display()))?;

        let mut inputs_for_id: Vec<PathBuf> = Vec::new();
        for p in &inputs_abs {
            inputs_for_id.push(relative_path_or_abs(&job_out, p));
        }

        batch_jobs.push(aurastitch_batch::BatchJob {
            id: "".to_string(),
            name: dir_name,
            project_path: project_out,
            output_dir: job_out,
            template_path: Some(template_rel.clone()),
            inputs: inputs_for_id,
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        });
    }

    let state = aurastitch_batch::BatchState::new(batch_jobs);
    aurastitch_batch::save_state_atomic(&state_path_pb, &state)
        .map_err(|e| format!("write {}: {e:#}", state_path_pb.display()))?;

    let summary_path = out_root.join("batch_builder_summary.json");
    let summary = serde_json::json!({
        "version": 1,
        "kind": "batch_builder_summary",
        "input_dir": input_dir,
        "template": template_path,
        "state": state_path,
        "jobs": state.jobs.len(),
        "manifest_warnings": manifest.warnings,
        "unassigned": manifest.unassigned.len(),
    });
    let _ = std::fs::write(
        &summary_path,
        serde_json::to_vec_pretty(&summary).unwrap_or_default(),
    );

    Ok(BatchBuilderCreateResponse {
        version: 1,
        state_path,
        output_dir,
        jobs: state.jobs.len(),
        summary_path: summary_path.display().to_string(),
    })
}

/// "Save and send to Batch Stitcher": append the current
/// session project as one pending job of the given batch list. Creates the
/// list when missing (the same atomic save `batch_list_create` uses) and
/// de-duplicates through `aurastitch_batch::add_jobs_dedup`, so sending the
/// same project twice never doubles the job.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn batch_list_add_project_job(
    window: tauri::Window,
    state_path: String,
    project_path: String,
    output_dir: String,
    name: Option<String>,
    format: Option<String>,
) -> Result<BatchListDetailResponse, String> {
    ipc::authorize_in_window(
        "batch_list_add_project_job",
        ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    add_project_job_to_batch_file(
        Path::new(&state_path),
        Path::new(&project_path),
        Path::new(&output_dir),
        name,
        format,
    )
}

/// Command body of `batch_list_add_project_job` (separated from the IPC
/// authorization so the composition over the batch store is unit-testable):
/// creates-or-loads the list, appends one de-duplicated pending job, saves
/// atomically, and returns the refreshed detail.
fn add_project_job_to_batch_file(
    list_path: &Path,
    project_path: &Path,
    output_dir: &Path,
    name: Option<String>,
    format: Option<String>,
) -> Result<BatchListDetailResponse, String> {
    add_project_job_to_batch_file_with_options(
        list_path,
        project_path,
        output_dir,
        name,
        format,
        DEFAULT_RECLAIM_LOCK_RETRIES,
        EnqueueTestHooks::default(),
    )
}

/// Deterministic test seams for the enqueue critical section (production
/// callers pass `None`s). Each hook runs on the enqueue thread at the named
/// point; tests use them as barriers to interleave a cleanup at the exact
/// race window instead of sleeping.
#[derive(Default)]
struct EnqueueTestHooks<'a> {
    /// Invoked after the fast-fail source check, BEFORE the reclamation
    /// lock acquisition/retry loop.
    before_lock_wait: Option<&'a mut dyn FnMut()>,
    /// Invoked while both locks are held, just before the durable
    /// publication.
    before_publish: Option<&'a mut dyn FnMut()>,
}

/// Default retry budget for the enqueue critical section: reclamation
/// phases are short (a bounded scan+delete), so 50 x 100 ms bounds the UI
/// wait at ~5 s before the caller gets a retryable error.
const DEFAULT_RECLAIM_LOCK_RETRIES: u32 = 50;
const RECLAIM_LOCK_RETRY_SLEEP: std::time::Duration = std::time::Duration::from_millis(100);

/// The full enqueue protocol with injected knobs for tests
/// (`reclaim_lock_retries`, `before_publish` — invoked while the
/// reclamation lock is held, after source validation and before the queue
/// state is published, so tests can interleave a cleanup attempt at
/// precisely the critical window).
///
/// No protected enqueue proceeds without
/// successful reclamation-lock ownership. For the temporary-copy flow shape
/// (project and queue in the same directory — the ONLY supported reference
/// form for a copy, enforced here) the reclamation lock is acquired with a
/// bounded retry budget; contention past the budget returns the retryable
/// `E_RECLAIM_LOCKED` error instead of falling through unprotected. The
/// source is validated under the lock (a cleanup that ran during the wait
/// may have deleted the copy), and ownership is held through the durable
/// publication of the queue reference (release is by RAII, covering error
/// and cancellation paths). Lock order: reclamation lock, then the batch
/// state lock; no path acquires them in the opposite order.
fn add_project_job_to_batch_file_with_options(
    list_path: &Path,
    project_path: &Path,
    output_dir: &Path,
    name: Option<String>,
    format: Option<String>,
    reclaim_lock_retries: u32,
    mut hooks: EnqueueTestHooks<'_>,
) -> Result<BatchListDetailResponse, String> {
    // Fast-fail for the common missing-source case (a cleanup cannot run
    // yet — no lock is held); the authoritative revalidation happens under
    // the reclamation lock below.
    if !project_path.is_file() {
        return Err(format!(
            "project file not found: {} (save the project before sending it to the Batch Stitcher)",
            project_path.display()
        ));
    }

    // Reference-domain policy: a temporary copy may only be
    // enqueued into a queue in its own directory — the reclamation scan's
    // reference domain. Unsupported forms are rejected explicitly instead
    // of silently escaping the scan.
    aurastitch_batch::temp_copy_reclaim::ensure_queue_location_supported(project_path, list_path)
        .map_err(|e| format!("{e:#}"))?;

    // Test seam: before the lock wait (the cleanup may now interleave).
    if let Some(cb) = hooks.before_lock_wait.as_deref_mut() {
        cb();
    }

    // Mandatory enqueue critical section: when the queue references a
    // copy in the temporary-copies flow shape (same directory), hold the
    // reclamation lock from BEFORE the authoritative source validation
    // through the durable publication of the queue reference. A cleanup
    // running during the wait can neither delete the source under a held
    // lock nor leave the enqueue publishing a reference to a deleted file
    // (the source is revalidated under the lock). Contention past the
    // retry budget is a retryable error — never an unprotected fall-through.
    let _reclaim_lock = if list_path.parent() == project_path.parent() {
        let mut guard = None;
        for attempt in 0..=reclaim_lock_retries {
            match aurastitch_batch::temp_copy_reclaim::try_acquire_reclaim_lock(
                project_path.parent().unwrap_or(Path::new(".")),
            ) {
                Ok(g) => {
                    guard = Some(g);
                    break;
                }
                Err(e) => {
                    if e.to_string().contains("E_RECLAIM_LOCKED") && attempt < reclaim_lock_retries
                    {
                        std::thread::sleep(RECLAIM_LOCK_RETRY_SLEEP);
                    } else {
                        return Err(format!(
                            "{e:#} — temporary-copies cleanup is active; retry sending \
                             '{name}' to the Batch Stitcher in a moment (the enqueue \
                             must hold the reclamation lock, it cannot proceed \
                             unprotected)",
                            name = project_path.display()
                        ));
                    }
                }
            }
        }
        guard
    } else {
        None
    };

    // Authoritative revalidation under the lock: a cleanup may have deleted
    // the copy while this enqueue waited for ownership; publishing a
    // reference to a missing source would create an unrunnable job.
    if !project_path.is_file() {
        return Err(format!(
            "project file disappeared during enqueue: {} (a cleanup may have removed \
             the temporary copy; re-send the copy)",
            project_path.display()
        ));
    }

    let _lock = aurastitch_batch::acquire_batch_state_lock(list_path).map_err(|e| {
        let msg = format!("{e:#}");
        if msg.contains("E_BATCH_STATE_LOCKED") {
            let _ = aurastitch_batch::write_batch_lock_conflict_record_v1(
                list_path,
                "add_project_job",
                &msg,
            );
        }
        msg
    })?;

    let mut state = if list_path.exists() {
        aurastitch_batch::load_state_detailed(list_path)
            .map_err(|e| format!("read {}: {e:#}", list_path.display()))?
            .state
    } else {
        if let Some(parent) = list_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))
                .map_err(|e| format!("{e:#}"))?;
        }
        aurastitch_batch::BatchState::new(Vec::new())
    };

    let report = aurastitch_batch::add_jobs_dedup(
        &mut state,
        vec![aurastitch_batch::BatchJob {
            id: String::new(),
            name: name.unwrap_or_default(),
            project_path: project_path.to_path_buf(),
            output_dir: output_dir.to_path_buf(),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: format.clone(),
            run_align_before: None,
            delete_project_after: None,
        }],
    );
    if report.added == 0 {
        return Err("this project is already queued in the batch list".to_string());
    }
    // Durable ownership registration: BEFORE the queue
    // is published, record the {copy, queue} pair in the copies directory's
    // persistent `references-v1.json` so the reference domain survives
    // queue moves/deletes and later reclamation can prove eligibility.
    // Runs INSIDE the same critical section (the reclamation lock is held),
    // so registration and publication are atomic with respect to any
    // reclamation; a crash between them leaves an entry whose queue never
    // appears — over-protection (the safe direction), cleared by the
    // documented grace window. Registration failure fails the enqueue
    // (nothing is published without its ownership record).
    aurastitch_batch::temp_copy_reclaim::register_temporary_copy_reference(
        project_path,
        list_path,
        std::time::SystemTime::now(),
    )
    .map_err(|e| format!("{e:#}"))?;
    // Test seam: pause with both locks held, just before the durable
    // publication.
    if let Some(cb) = hooks.before_publish.as_deref_mut() {
        cb();
    }
    aurastitch_batch::save_state_atomic(list_path, &state)
        .map_err(|e| format!("write {}: {e:#}", list_path.display()))?;
    load_batch_list_detail(list_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_project_job_creates_list_dedups_and_persists() {
        // Contract coverage for the
        // "Save and send to Batch Stitcher" command body — creation, dedup,
        // and persistence over the real batch store.
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("demo.aurastitch.json");
        std::fs::write(&project, b"{\"version\":1}").expect("write project file");
        let list_path = dir.path().join("queued").join("demo.batch.json");
        let output_dir = dir.path().join("out");

        // First send creates the list (and its parent dir) with one pending job.
        let detail = super::add_project_job_to_batch_file(
            &list_path,
            &project,
            &output_dir,
            Some("demo".to_string()),
            None,
        )
        .expect("first add succeeds");
        assert_eq!(detail.path, list_path.display().to_string());
        assert_eq!(detail.total_jobs, 1);
        assert_eq!(detail.pending_jobs, 1);
        assert_eq!(detail.jobs[0].project_path, project.display().to_string());
        assert_eq!(detail.jobs[0].output_dir, output_dir.display().to_string());
        assert_eq!(detail.jobs[0].name, "demo");

        // The job is durably persisted (reloaded from disk, not just the
        // in-memory response).
        let reloaded = super::load_batch_list_detail(&list_path).expect("reload persisted list");
        assert_eq!(reloaded.total_jobs, 1);
        assert_eq!(reloaded.jobs[0].id, detail.jobs[0].id);

        // Sending the same project again is a de-dup error, not a double job.
        let err =
            super::add_project_job_to_batch_file(&list_path, &project, &output_dir, None, None)
                .expect_err("duplicate send is rejected");
        assert!(err.contains("already queued"), "unexpected error: {err}");
        let unchanged = super::load_batch_list_detail(&list_path).expect("reload after dedup");
        assert_eq!(unchanged.total_jobs, 1);

        // A different project appends alongside the first job.
        let other = dir.path().join("other.aurastitch.json");
        std::fs::write(&other, b"{\"version\":1}").expect("write second project file");
        let second =
            super::add_project_job_to_batch_file(&list_path, &other, &output_dir, None, None)
                .expect("second project appends");
        assert_eq!(second.total_jobs, 2);
        assert_eq!(second.pending_jobs, 2);
    }

    #[test]
    fn add_project_job_persists_format_for_the_runner() {
        // Review follow-up (2026-10-01): the Create panel's chosen main-output
        // format must reach the batch list so the runner renders the picked
        // file type instead of silently writing PNG.
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("demo.aurastitch.json");
        std::fs::write(&project, b"{\"version\":1}").expect("write project file");
        let list_path = dir.path().join("demo.batch.json");
        let output_dir = dir.path().join("out");

        let detail = super::add_project_job_to_batch_file(
            &list_path,
            &project,
            &output_dir,
            None,
            Some("tiff".to_string()),
        )
        .expect("send with format succeeds");
        // The detail response mirrors the persisted job (shape contract with
        // the surface).
        assert_eq!(detail.jobs[0].project_path, project.display().to_string());

        let reloaded = super::load_batch_list_detail(&list_path).expect("reload");
        // The raw file carries the format for the runner.
        let raw = std::fs::read_to_string(&list_path).expect("read list");
        assert!(raw.contains("\"format\": \"tiff\""), "raw list: {raw}");
        let _ = reloaded;
    }

    #[test]
    fn add_project_job_rejects_missing_project_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = super::add_project_job_to_batch_file(
            &dir.path().join("list.batch.json"),
            &dir.path().join("missing.aurastitch.json"),
            &dir.path().join("out"),
            None,
            None,
        )
        .expect_err("missing project file is rejected");
        assert!(
            err.contains("project file not found"),
            "unexpected error: {err}"
        );
        // Nothing was created for the rejected send.
        assert!(!dir.path().join("list.batch.json").exists());
    }

    #[test]
    fn normalize_state_path_key_collapses_relative_aliases() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state_path = dir.path().join("batch_state.json");
        std::fs::write(&state_path, b"{}").expect("write state");
        let cwd = std::env::current_dir().expect("cwd");
        std::env::set_current_dir(dir.path()).expect("chdir");
        let rel = normalize_state_path_key("batch_state.json");
        let abs = normalize_state_path_key(state_path.to_str().expect("utf8 path"));
        std::env::set_current_dir(cwd).expect("restore cwd");
        assert_eq!(rel, abs);
    }

    /// The Batch Stitcher surface shipped against the
    /// browser-mock harness, so its real-backend path was exercised only at
    /// the helper level. This drives the machinery `batch_queue_start`
    /// actually runs — real `UiBatchRunner` + `run_batch` + pipeline final
    /// render over a real batch-list file — end to end, no mocks.
    #[test]
    fn real_queue_renders_projects_end_to_end_through_ui_batch_runner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (w, h): (u32, u32) = (256, 160);
        let focal = (w.max(h) as f64) * 0.8;
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        image::RgbaImage::from_pixel(w, h, image::Rgba([180u8, 40, 40, 255]))
            .save(&a)
            .unwrap();
        image::RgbaImage::from_pixel(w, h, image::Rgba([40u8, 180, 90, 255]))
            .save(&b)
            .unwrap();

        // A project whose stored camera solution is honored by the render
        // path (inputs hash matches), so the job renders without re-solving:
        // deterministic and fast.
        let mut project = crate::services::session::blank_project();
        for (id, path) in [(0u32, a.clone()), (1u32, b.clone())] {
            project.images.push(aurastitch_project::ProjectImageV1 {
                id,
                image: aurastitch_project::ImageRef {
                    path,
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".into(),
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
            });
        }
        let identity = || aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        };
        let poses: std::collections::BTreeMap<u32, aurastitch_core::types::CameraPose> =
            [(0u32, identity()), (1u32, identity())]
                .into_iter()
                .collect();
        let mut solution = aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
            version: 2, // solver world y-up (ADR-0011)
            poses,
            inputs_hash: String::new(),
            mean_reprojection_error_px: 0.0,
            solver: "test:batch-fixture".to_string(),
            placement: None,
        };
        solution.inputs_hash = aurastitch_project::camera_solution_inputs_hash(&project);
        // Small authored canvas so the final render stays fast (the default
        // full-sphere canvas costs ~25s for no test benefit).
        project.editor.output_width = 512;
        project.editor.output_height = 256;
        project.camera_solution = Some(solution);
        let project_path = dir.path().join("fixture.aurastitch.json");
        project
            .save_json(&project_path)
            .expect("save fixture project");

        // "Save and send to Batch Stitcher" body: creates the list + job.
        let list_path = dir.path().join("demo.batch.json");
        let output_dir = dir.path().join("out");
        let detail = add_project_job_to_batch_file(
            &list_path,
            &project_path,
            &output_dir,
            Some("fixture".to_string()),
            None,
        )
        .expect("send to batch stitcher");
        assert_eq!(detail.total_jobs, 1);
        assert_eq!(detail.pending_jobs, 1);

        // The exact runner `batch_queue_start` constructs, over the real queue.
        let cache_dir = dir.path().join("cache");
        let scratch_dir = dir.path().join("scratch");
        let mut runner = UiBatchRunner {
            pipeline: Arc::new(Mutex::new(aurastitch_pipeline::Pipeline::new(
                cache_dir.clone(),
            ))),
            cache_dir,
            scratch_dir,
            gpu_enabled: false,
            gpu_device_id: None,
            control: Arc::new(BatchQueueControl::new()),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        };
        let loaded = aurastitch_batch::load_state_detailed(&list_path).expect("load list");
        let final_state = aurastitch_batch::run_batch(&list_path, loaded.state, &mut runner, 2)
            .expect("queue run succeeds");
        assert_eq!(final_state.jobs.len(), 1);
        assert_eq!(
            final_state.jobs[0].status,
            aurastitch_batch::JobStatus::Done,
            "job must succeed through the real runner"
        );

        // Job artifacts: rendered panorama, run report, structured log.
        let out_png = output_dir.join("fixture.pano.png");
        assert!(out_png.is_file(), "{} missing", out_png.display());
        let img = image::open(&out_png).expect("output is a real image");
        assert!(img.width() > 0 && img.height() > 0);
        let report_path = output_dir.join("report.json");
        let report = std::fs::read_to_string(&report_path).expect("run report written");
        assert!(report.contains("batch_job_run_report"), "{report}");
        assert!(report.contains("fixture"), "{report}");
        let listing: Vec<String> = std::fs::read_dir(&output_dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            output_dir.join("job.log.jsonl").is_file(),
            "job log written; dir listing = {listing:?}"
        );

        // What `batch_queue_status` / the surface serve afterwards.
        let detail = load_batch_list_detail(&list_path).expect("detail after run");
        assert_eq!(detail.total_jobs, 1);
        assert_eq!(detail.done_jobs, 1);
        assert_eq!(detail.pending_jobs, 0);
        assert_eq!(detail.failed_jobs, 0);
    }

    /// Hold the cleanup (reclamation) lock beyond the
    /// enqueue retry budget for an aged temporary copy — the real enqueue
    /// helper must NOT publish a job without ownership and must return the
    /// retryable `E_RECLAIM_LOCKED` outcome.
    #[test]
    fn enqueue_cannot_publish_without_reclamation_ownership() {
        let dir = tempfile::tempdir().unwrap();
        // The temporary-copy flow shape: copy + queue in the SAME dir.
        let copy = dir.path().join("proj-send-aaaa.project.json");
        std::fs::write(&copy, b"{\"version\":1}").unwrap();
        // Age the copy so the age floor would NOT protect it (the lock is
        // the only protection — exactly the case the old fall-through got
        // wrong).
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 3600);
        std::fs::File::options()
            .write(true)
            .open(&copy)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let list_path = dir.path().join("proj-send-aaaa.batch.json");

        // Hold the cleanup lock beyond the (zeroed) retry budget.
        let held = aurastitch_batch::temp_copy_reclaim::try_acquire_reclaim_lock(dir.path())
            .expect("outer cleanup lock");

        let res = super::add_project_job_to_batch_file_with_options(
            &list_path,
            &copy,
            &dir.path().join("proj-send-aaaa"),
            None,
            None,
            0, // no retries: the contention surfaces immediately
            super::EnqueueTestHooks::default(),
        );
        drop(held);
        let err = res.expect_err("enqueue must fail without ownership");
        assert!(
            err.contains("E_RECLAIM_LOCKED"),
            "the error must be the retryable contention outcome: {err}"
        );
        assert!(
            !list_path.exists(),
            "no queue may be published without ownership"
        );
        assert!(
            copy.exists(),
            "the source must be untouched by the failed enqueue"
        );

        // After ownership is released the same enqueue succeeds.
        let detail = super::add_project_job_to_batch_file_with_options(
            &list_path,
            &copy,
            &dir.path().join("proj-send-aaaa"),
            None,
            None,
            0,
            super::EnqueueTestHooks::default(),
        )
        .expect("enqueue succeeds once the lock is free");
        assert_eq!(detail.total_jobs, 1);
    }

    /// The source is deleted under cleanup ownership while
    /// the enqueue is waiting for the lock (deterministic: the enqueue
    /// thread signals from the `before_lock_wait` seam); when ownership is
    /// released the enqueue acquires the lock, revalidates, fails cleanly,
    /// and leaves no runnable job referencing the missing source.
    #[test]
    fn enqueue_revalidates_the_source_under_the_lock() {
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("proj-send-bbbb.project.json");
        std::fs::write(&copy, b"{\"version\":1}").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 3600);
        std::fs::File::options()
            .write(true)
            .open(&copy)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let list_path = dir.path().join("proj-send-bbbb.batch.json");

        // Cleanup owns the lock BEFORE the enqueue starts.
        let held = aurastitch_batch::temp_copy_reclaim::try_acquire_reclaim_lock(dir.path())
            .expect("cleanup lock");

        let (waiting_tx, waiting_rx) = mpsc::channel::<()>();
        let (deleted_tx, deleted_rx) = mpsc::channel::<()>();
        // Keep the closure CONCRETE here (coercing to `&mut dyn FnMut()` on
        // this thread would make the hooks non-Send); the trait object is
        // created on the enqueue thread.
        let mut before_lock_wait = move || {
            // The enqueue is at the lock wait: the test may now delete the
            // source under the cleanup's ownership.
            waiting_tx.send(()).unwrap();
            deleted_rx
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("the test deletes the source while the enqueue waits");
        };

        let enqueue_handle = {
            let list_path = list_path.clone();
            let copy = copy.clone();
            let dir = dir.path().to_path_buf();
            std::thread::spawn(move || {
                let hooks = super::EnqueueTestHooks {
                    before_lock_wait: Some(&mut before_lock_wait),
                    before_publish: None,
                };
                super::add_project_job_to_batch_file_with_options(
                    &list_path,
                    &copy,
                    &dir.join("proj-send-bbbb"),
                    None,
                    None,
                    0,
                    hooks,
                )
            })
        };
        waiting_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("enqueue reached the lock wait");
        std::fs::remove_file(&copy).expect("cleanup deletes the copy under ownership");
        drop(held);
        deleted_tx.send(()).unwrap(); // The enqueue can now acquire the lock.

        let res = enqueue_handle.join().unwrap();
        let err = res.expect_err("the missing source must fail the enqueue cleanly");
        assert!(
            err.contains("disappeared during enqueue"),
            "expected the under-lock revalidation error, got: {err}"
        );
        assert!(
            !list_path.exists(),
            "no runnable job may reference a missing source"
        );
    }

    /// Pause the enqueue (via the production helper's
    /// `before_publish` seam) while it holds the lock; a cleanup start must
    /// be REJECTED for as long as ownership is held, and once the durable
    /// reference is visible the cleanup preserves the source.
    #[test]
    fn cleanup_cannot_delete_while_the_enqueue_holds_the_critical_section() {
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("proj-send-cccc.project.json");
        std::fs::write(&copy, b"{\"version\":1}").unwrap();
        let list_path = dir.path().join("proj-send-cccc.batch.json");

        let (enqueue_started_tx, enqueue_started_rx) = mpsc::channel::<()>();
        let (cleanup_attempted_tx, cleanup_attempted_rx) = mpsc::channel::<bool>();
        // The enqueue thread pauses here: BOTH locks held, the durable
        // index registration ALREADY visible, nothing published yet.
        let hook_dir = dir.path().to_path_buf();
        let mut before_publish = move || {
            enqueue_started_tx.send(()).unwrap();
            // The durable {copy, queue} registration must be on
            // disk BEFORE the queue file is published (crash between the
            // two = over-protection, the safe direction).
            let index_bytes = std::fs::read(
                aurastitch_batch::temp_copy_reclaim::references_index_path(&hook_dir),
            )
            .expect("the registration index must exist before publication");
            let index: aurastitch_batch::temp_copy_reclaim::CopyReferenceIndexV1 =
                serde_json::from_slice(&index_bytes).expect("readable index");
            assert_eq!(
                index.entries.len(),
                1,
                "the copy is registered pre-publication"
            );
            assert!(
                index.entries[0]
                    .copy
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains("proj-send-cccc"),
                "the entry names the copy"
            );
            // The test now attempts a cleanup start and reports back whether
            // it was rejected. This callback returns only after that
            // observation — a barrier, not a sleep guess.
            let cleanup_was_rejected = cleanup_attempted_rx.recv().unwrap();
            assert!(
                cleanup_was_rejected,
                "cleanup must not be able to start while the enqueue owns the lock"
            );
        };

        let enqueue_handle = {
            let list_path = list_path.clone();
            let copy = copy.clone();
            let dir = dir.path().to_path_buf();
            std::thread::spawn(move || {
                super::add_project_job_to_batch_file_with_options(
                    &list_path,
                    &copy,
                    &dir.join("proj-send-cccc"),
                    None,
                    None,
                    0,
                    super::EnqueueTestHooks {
                        before_publish: Some(&mut before_publish),
                        ..Default::default()
                    },
                )
                .expect("enqueue succeeds after the barrier")
            })
        };

        enqueue_started_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("enqueue reached the critical section");

        // Cleanup start must be rejected: the enqueue owns the lock.
        let cleanup_was_rejected =
            aurastitch_batch::temp_copy_reclaim::ReclaimSession::acquire(dir.path()).is_err();
        assert!(
            cleanup_was_rejected,
            "the cleanup lock must be unavailable while the enqueue holds it"
        );
        assert!(
            !list_path.exists(),
            "the durable reference is not yet visible before publication"
        );
        cleanup_attempted_tx.send(cleanup_was_rejected).unwrap();

        enqueue_handle.join().unwrap();
        assert!(list_path.exists(), "the enqueue published under ownership");

        // Now a cleanup runs and must PRESERVE the referenced copy.
        let report = aurastitch_batch::temp_copy_reclaim::ReclaimSession::acquire(dir.path())
            .unwrap()
            .plan_and_execute(
                std::time::SystemTime::now(),
                std::time::Duration::from_secs(0),
            )
            .unwrap();
        assert_eq!(report.removed_copies, 0);
        assert_eq!(report.summary.referenced_copies.len(), 1);
        assert!(copy.exists(), "the referenced source survives cleanup");
    }

    /// Failed queue persistence releases both locks and
    /// preserves recoverability — a subsequent enqueue succeeds.
    #[test]
    fn failed_persistence_releases_locks_and_a_later_enqueue_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("proj-send-dddd.project.json");
        std::fs::write(&copy, b"{\"version\":1}").unwrap();
        let list_path = dir.path().join("proj-send-dddd.batch.json");

        // Make the atomic save fail: the state lock target path's parent is
        // fine, but the save writes into a directory that becomes
        // read-only mid-flight is platform-fragile — instead make the LIST
        // path a DIRECTORY so `save_state_atomic` fails writing it.
        std::fs::create_dir(&list_path).unwrap();

        let res = super::add_project_job_to_batch_file_with_options(
            &list_path,
            &copy,
            &dir.path().join("proj-send-dddd"),
            None,
            None,
            0,
            super::EnqueueTestHooks::default(),
        );
        assert!(res.is_err(), "persistence must fail");
        assert!(copy.exists());

        // Recoverability: remove the obstacle; the next enqueue succeeds
        // (all locks were released by the error path — a leaked reclamation
        // lock would make this hang/fail on contention).
        std::fs::remove_dir(&list_path).unwrap();
        let detail = super::add_project_job_to_batch_file_with_options(
            &list_path,
            &copy,
            &dir.path().join("proj-send-dddd"),
            None,
            None,
            0,
            super::EnqueueTestHooks::default(),
        )
        .expect("the subsequent enqueue succeeds");
        assert_eq!(detail.total_jobs, 1);

        // And the copy is now referenced, so cleanup preserves it.
        let report = aurastitch_batch::temp_copy_reclaim::ReclaimSession::acquire(dir.path())
            .unwrap()
            .plan_and_execute(
                std::time::SystemTime::now(),
                std::time::Duration::from_secs(0),
            )
            .unwrap();
        assert_eq!(report.removed_copies, 0);
        assert!(copy.exists());
    }

    /// The cross-directory reference form is rejected explicitly.
    #[test]
    fn enqueue_rejects_cross_directory_copy_references() {
        let copies = tempfile::tempdir().unwrap();
        let queues = tempfile::tempdir().unwrap();
        let copy = copies.path().join("proj-send-eeee.project.json");
        std::fs::write(&copy, "{}").unwrap();
        let res = super::add_project_job_to_batch_file_with_options(
            &queues.path().join("outside.batch.json"),
            &copy,
            &queues.path().join("out"),
            None,
            None,
            0,
            super::EnqueueTestHooks::default(),
        );
        let err = res.expect_err("cross-directory copy references are unsupported");
        assert!(err.contains("E_CROSS_DIRECTORY_QUEUE_REFERENCE"), "{err}");
        assert!(!queues.path().join("outside.batch.json").exists());
        // The rejected form must not have registered anything either.
        assert!(
            !aurastitch_batch::temp_copy_reclaim::references_index_path(copies.path()).exists(),
            "no durable registration without a supported enqueue"
        );
    }

    /// The production enqueue registers a durable {copy, queue}
    /// ownership record BEFORE publication, and a reclamation session then
    /// classifies the copy as REFERENCED (readable queue naming it), never
    /// reclaimable — while an unregistered copy in the same directory is
    /// legacy-retained by policy (its reference domain cannot be proven).
    #[test]
    fn enqueue_registers_a_durable_reference_before_publication() {
        let dir = tempfile::tempdir().unwrap();
        let registered_copy = dir.path().join("proj-send-r1r1.project.json");
        std::fs::write(&registered_copy, b"{\"version\":1}").unwrap();
        // Age the copy beyond any age floor so ONLY the reference keeps it.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 3600);
        std::fs::File::options()
            .write(true)
            .open(&registered_copy)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let list_path = dir.path().join("proj-send-r1r1.batch.json");

        super::add_project_job_to_batch_file_with_options(
            &list_path,
            &registered_copy,
            &dir.path().join("proj-send-r1r1"),
            None,
            None,
            0,
            super::EnqueueTestHooks::default(),
        )
        .expect("enqueue succeeds");
        assert!(list_path.exists(), "the queue was published");

        // The durable registration record exists and names the pair.
        let index_bytes = std::fs::read(
            aurastitch_batch::temp_copy_reclaim::references_index_path(dir.path()),
        )
        .expect("registration index written");
        let index: aurastitch_batch::temp_copy_reclaim::CopyReferenceIndexV1 =
            serde_json::from_slice(&index_bytes).unwrap();
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.entries[0].queue, list_path);
        assert_eq!(index.entries[0].copy, registered_copy);

        // A reclamation run with a ZERO age floor: the registered copy is
        // referenced (the readable queue names it) and survives.
        let report = aurastitch_batch::temp_copy_reclaim::ReclaimSession::acquire(dir.path())
            .unwrap()
            .plan_and_execute(std::time::SystemTime::now(), std::time::Duration::ZERO)
            .unwrap();
        assert_eq!(report.removed_copies, 0);
        assert_eq!(report.summary.referenced_copies.len(), 1);
        assert!(
            registered_copy.exists(),
            "the registered+queued copy survives cleanup"
        );
    }
}
