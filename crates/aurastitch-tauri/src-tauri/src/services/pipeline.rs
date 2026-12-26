//! Pipeline preference plumbing shared by the startup glue, the settings
//! commands, and the batch runner, plus the last-render GPU diagnostics slot
//! surfaced in Preferences ▸ Advanced ▸ Hardware acceleration.

use std::sync::{Arc, Mutex};

use crate::settings;

pub(crate) fn apply_pipeline_runtime_settings(
    pipeline: &mut aurastitch_pipeline::Pipeline,
    prefs: &settings::PreferencesV1,
) {
    let (gpu_enabled, gpu_device_id) = prefs.resolved_gpu_runtime();
    pipeline.set_gpu_enabled(gpu_enabled);
    pipeline.set_gpu_device_id(gpu_device_id);
}

/// Error returned to the frontend when a UI-path pipeline consumer finds the
/// shared pipeline mutex held by a running job (try_lock policy). The
/// align/optimize/final-render jobs hold `AppState.pipeline` for the whole
/// solve/render; UI-path commands must report this instead of parking the
/// interaction thread (or a Tokio worker) behind the job-held lock.
pub(crate) const PIPELINE_BUSY_ERROR: &str =
    "pipeline busy: an alignment or render job is in progress; retry when it finishes";

/// `try_lock` acquisition for UI-path pipeline consumers. Fails fast with
/// `PIPELINE_BUSY_ERROR` when a job holds the mutex; a poisoned mutex keeps
/// its distinct error. Job/worker contexts that legitimately own the lock
/// keep plain `.lock()`.
/// Test-only seam for the busy-path policy pins: production call sites use
/// `state.pipeline.try_lock()` + `PIPELINE_BUSY_ERROR` inline (the policy is
/// two lines), so this wrapper exists to let the tests exercise the exact
/// error contract.
#[cfg(test)]
pub(crate) fn try_lock_pipeline(
    state: &crate::AppState,
) -> Result<std::sync::MutexGuard<'_, aurastitch_pipeline::Pipeline>, &'static str> {
    match state.pipeline.try_lock() {
        Ok(guard) => Ok(guard),
        Err(std::sync::TryLockError::WouldBlock) => Err(PIPELINE_BUSY_ERROR),
        Err(std::sync::TryLockError::Poisoned(_)) => Err("pipeline mutex poisoned"),
    }
}

/// Per-stage observation for one non-warp GPU render stage (blend / fill /
/// tonemap / dither / fused; the ADR-0029 telemetry addendum + ADR-0031
/// fused slot). A stage entry appears only when the render's run report
/// recorded it (requested, used, or a fallback/inapplicable reason), so its
/// absence means "no GPU story".
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct GpuStageSnapshot {
    pub(crate) stage: &'static str,
    pub(crate) used: bool,
    pub(crate) fallback_reason: Option<String>,
}

/// One completed desktop render's GPU-path observation. Sourced from the run
/// report's `GpuRunReport` telemetry (the gpu-parity fallback contract: the
/// renderer reports `requested`/`used`/`fallback_reason`/selected device for
/// every render it runs), so a CPU fallback is silent-but-observable here.
///
/// `used == false` means the CPU reference path rendered (GPU off in
/// preferences, no adapter, or the render tier has no GPU plumbing yet);
/// `fallback_reason` carries the renderer's own explanation when it wanted
/// the GPU and could not use it.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct GpuRenderDiagnosticsSnapshot {
    pub(crate) requested: bool,
    pub(crate) used: bool,
    pub(crate) supported: Option<bool>,
    pub(crate) fallback_reason: Option<String>,
    pub(crate) selected_device_id: Option<String>,
    pub(crate) selected_device_name: Option<String>,
    pub(crate) selected_backend: Option<String>,
    /// Non-warp stage observations (ADR-0029), in stage order. Empty when the
    /// render recorded none (GPU off, or a report that predates the fields).
    pub(crate) stages: Vec<GpuStageSnapshot>,
    pub(crate) recorded_at: String,
}

pub(crate) type GpuDiagnosticsSlot = Arc<Mutex<Option<GpuRenderDiagnosticsSnapshot>>>;

pub(crate) fn new_gpu_diagnostics_slot() -> GpuDiagnosticsSlot {
    Arc::new(Mutex::new(None))
}

fn now_rfc3339_utc() -> String {
    aurastitch_metrics::now_rfc3339_utc().unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

/// Record the GPU path of a completed render into the shared slot. Best
/// effort: a poisoned lock never fails the render.
pub(crate) fn record_gpu_render_diagnostics(
    slot: &GpuDiagnosticsSlot,
    run_report: &aurastitch_metrics::RunReport,
) {
    let (
        requested,
        used,
        supported,
        fallback_reason,
        selected_device_id,
        selected_device_name,
        selected_backend,
    ) = match run_report
        .gpu
        .as_ref()
        .and_then(|gpu| gpu.warp_sampling.as_ref())
    {
        Some(ws) => (
            ws.requested,
            ws.used,
            Some(ws.supported),
            ws.fallback_reason.clone(),
            ws.selected_device_id.clone(),
            ws.selected_device_name.clone(),
            ws.selected_backend.clone(),
        ),
        // No GPU section on the run report: the render ran the CPU path
        // (GPU acceleration off, or a render tier without GPU plumbing).
        None => (false, false, None, None, None, None, None),
    };
    // Non-warp stages: every entry the report carries is one the render
    // wanted to talk about, so they pass through verbatim in stage order.
    let mut stages = Vec::new();
    if let Some(gpu) = run_report.gpu.as_ref() {
        for (stage, entry) in [
            ("blend", gpu.blend.as_ref()),
            ("fill", gpu.fill.as_ref()),
            ("tonemap", gpu.tonemap.as_ref()),
            ("dither", gpu.dither.as_ref()),
            ("fused", gpu.fused.as_ref()),
        ] {
            if let Some(entry) = entry {
                stages.push(GpuStageSnapshot {
                    stage,
                    used: entry.used,
                    fallback_reason: entry.fallback_reason.clone(),
                });
            }
        }
    }
    let snapshot = GpuRenderDiagnosticsSnapshot {
        requested,
        used,
        supported,
        fallback_reason,
        selected_device_id,
        selected_device_name,
        selected_backend,
        stages,
        recorded_at: now_rfc3339_utc(),
    };
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurastitch_metrics::{GpuRunReport, GpuStageReport, GpuWarpSamplingReport, RunReport};

    /// Busy-path test state: a minimal AppState with a controllable
    /// pipeline mutex (same shape as the other command-test constructors).
    fn busy_test_state(cache_dir: std::path::PathBuf) -> crate::AppState {
        crate::AppState {
            legacy: Arc::new(crate::PreviewPathState::default()),
            settings: Arc::new(Mutex::new(crate::settings::UserSettingsV1::default())),
            session: Arc::new(Mutex::new(crate::SessionState {
                project_path: None,
                project: crate::services::session::blank_project(),
                editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
                dirty: false,
                undo: crate::undo::UndoStack::default(),
                last_autosave_at: None,
                last_autosave_bytes: None,
            })),
            launch_context: crate::services::launch::LaunchContext {
                kind: crate::services::launch::OpenTargetKind::None,
                path: None,
                message: None,
                restored_session: false,
            },
            jobs: crate::jobs::JobManager::default(),
            pipeline: Arc::new(Mutex::new(aurastitch_pipeline::Pipeline::new(cache_dir))),
            batch_queues: Arc::new(Mutex::new(
                crate::commands::batch::BatchQueueRegistry::default(),
            )),
            artifact_cache: Arc::new(Mutex::new(None)),
            thumb_cache: Mutex::new(crate::services::preview::ThumbCache::default()),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: new_gpu_diagnostics_slot(),
        }
    }

    /// Regression: a UI-path pipeline consumer reports the busy error
    /// instead of parking when a job holds the pipeline mutex, and succeeds
    /// unchanged when the mutex is free.
    #[test]
    fn try_lock_pipeline_reports_busy_while_held_and_succeeds_when_free() {
        let dir = tempfile::tempdir().unwrap();
        let state = busy_test_state(dir.path().join("cache"));

        // Free: the guard acquires immediately (behavior-identical to the old
        // blocking lock when no job runs).
        {
            let _guard =
                try_lock_pipeline(&state).expect("try_lock must succeed when the pipeline is free");
        }

        // Held (the job scenario): try_lock fails fast with the busy
        // error instead of blocking the calling thread.
        let job_guard = state.pipeline.lock().unwrap();
        let err = try_lock_pipeline(&state).expect_err("held pipeline must be busy");
        drop(job_guard);
        assert_eq!(err, PIPELINE_BUSY_ERROR);
        assert!(
            err.contains("retry when it finishes"),
            "the busy error must tell the user what to do: {err}"
        );

        // After the job releases, the UI path works again.
        let _guard = try_lock_pipeline(&state).expect("released pipeline is acquirable again");
    }

    /// Regression: `get_cached_artifacts` (the heavy final-artifacts
    /// compute behind the detail viewer, patches and geometry queries) hits
    /// the same try_lock policy on a cache miss.
    #[test]
    fn get_cached_artifacts_reports_busy_while_pipeline_held() {
        let dir = tempfile::tempdir().unwrap();
        let state = busy_test_state(dir.path().join("cache"));
        let project_path = dir.path().join("p.json");
        let project = crate::services::session::blank_project();

        // Job holds the pipeline -> the UI-path artifacts fetch must return
        // the busy error instead of blocking (previously it parked until the
        // job finished).
        let job_guard = state.pipeline.lock().unwrap();
        let err = crate::services::preview::get_cached_artifacts(
            &state.pipeline,
            &state.artifact_cache,
            &project_path,
            &project,
        )
        .expect_err("held pipeline must surface the busy error");
        drop(job_guard);
        assert_eq!(err, PIPELINE_BUSY_ERROR);
    }

    #[test]
    fn cpu_render_without_gpu_section_records_cpu_observation() {
        let slot = new_gpu_diagnostics_slot();
        let report = RunReport::default();
        record_gpu_render_diagnostics(&slot, &report);

        let snap = slot.lock().unwrap().clone().expect("snapshot recorded");
        assert!(!snap.requested);
        assert!(!snap.used);
        assert_eq!(snap.supported, None);
        assert_eq!(snap.fallback_reason, None);
        assert_eq!(snap.selected_device_name, None);
        assert!(snap.stages.is_empty());
        assert!(!snap.recorded_at.is_empty());
    }

    #[test]
    fn gpu_fallback_telemetry_is_surfaced_verbatim() {
        // The renderer's own fallback contract (gpu-parity work): requested
        // but not used, with the reason and the absence of a selected device.
        let slot = new_gpu_diagnostics_slot();
        let report = RunReport {
            gpu: Some(GpuRunReport {
                warp_sampling: Some(GpuWarpSamplingReport {
                    requested: true,
                    supported: true,
                    enabled: true,
                    used: false,
                    fallback_reason: Some("gpu warp init failed".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        record_gpu_render_diagnostics(&slot, &report);

        let snap = slot.lock().unwrap().clone().expect("snapshot recorded");
        assert!(snap.requested);
        assert!(snap.supported == Some(true));
        assert!(!snap.used, "CPU fallback must be observable");
        assert_eq!(
            snap.fallback_reason.as_deref(),
            Some("gpu warp init failed")
        );
        assert!(snap.stages.is_empty());
    }

    #[test]
    fn genuine_gpu_run_records_selected_device() {
        let slot = new_gpu_diagnostics_slot();
        let report = RunReport {
            gpu: Some(GpuRunReport {
                warp_sampling: Some(GpuWarpSamplingReport {
                    requested: true,
                    supported: true,
                    enabled: true,
                    used: true,
                    selected_device_id: Some("metal:106b:0000:Apple M2".to_string()),
                    selected_device_name: Some("Apple M2".to_string()),
                    selected_backend: Some("Metal".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        record_gpu_render_diagnostics(&slot, &report);

        let snap = slot.lock().unwrap().clone().expect("snapshot recorded");
        assert!(snap.used);
        assert_eq!(snap.fallback_reason, None);
        assert_eq!(snap.selected_device_name.as_deref(), Some("Apple M2"));
        assert_eq!(snap.selected_backend.as_deref(), Some("Metal"));
    }

    #[test]
    fn non_warp_stage_entries_pass_through_in_stage_order() {
        // ADR-0029 telemetry: the report's blend/fill/tonemap/dither entries
        // (present only when the render recorded them) surface verbatim, in
        // stage order, with used + fallback_reason.
        let slot = new_gpu_diagnostics_slot();
        let report = RunReport {
            gpu: Some(GpuRunReport {
                warp_sampling: Some(GpuWarpSamplingReport {
                    requested: true,
                    used: true,
                    ..Default::default()
                }),
                blend: Some(GpuStageReport {
                    requested: true,
                    supported: true,
                    enabled: true,
                    used: true,
                    ..Default::default()
                }),
                fill: Some(GpuStageReport {
                    requested: true,
                    supported: true,
                    enabled: false,
                    used: false,
                    fallback_reason: Some("gpu fill init failed".to_string()),
                    ..Default::default()
                }),
                // tonemap absent on purpose (no work by configuration).
                dither: Some(GpuStageReport {
                    requested: true,
                    supported: false,
                    used: false,
                    fallback_reason: Some(
                        "gpu dither unsupported: dither mode is not OrderedBayer8".to_string(),
                    ),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        record_gpu_render_diagnostics(&slot, &report);

        let snap = slot.lock().unwrap().clone().expect("snapshot recorded");
        let stages: Vec<&str> = snap.stages.iter().map(|s| s.stage).collect();
        assert_eq!(stages, vec!["blend", "fill", "dither"]);
        assert!(snap.stages[0].used);
        assert_eq!(snap.stages[0].fallback_reason, None);
        assert!(!snap.stages[1].used);
        assert_eq!(
            snap.stages[1].fallback_reason.as_deref(),
            Some("gpu fill init failed")
        );
        assert_eq!(
            snap.stages[2].fallback_reason.as_deref(),
            Some("gpu dither unsupported: dither mode is not OrderedBayer8")
        );
    }

    #[test]
    fn fused_stage_entry_passes_through_in_stage_order() {
        // ADR-0031: the dedicated fused slot (the default render's encode
        // stage — no separable tonemap/dither stage carries it then)
        // surfaces like any other stage entry, ordered after dither.
        let slot = new_gpu_diagnostics_slot();
        let report = RunReport {
            gpu: Some(GpuRunReport {
                warp_sampling: Some(GpuWarpSamplingReport {
                    requested: true,
                    used: true,
                    ..Default::default()
                }),
                fused: Some(GpuStageReport {
                    requested: true,
                    supported: true,
                    enabled: true,
                    used: true,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        record_gpu_render_diagnostics(&slot, &report);

        let snap = slot.lock().unwrap().clone().expect("snapshot recorded");
        let stages: Vec<&str> = snap.stages.iter().map(|s| s.stage).collect();
        assert_eq!(stages, vec!["fused"]);
        assert!(snap.stages[0].used);
        assert_eq!(snap.stages[0].fallback_reason, None);
    }
}
