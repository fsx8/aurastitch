//! Cache administration commands: stats, prune, integrity check/repair over
//! the pipeline's on-disk artifact cache (`aurastitch-cache`).

use serde::Serialize;
use std::collections::BTreeMap;

use crate::ipc;
use crate::AppState;

#[derive(Debug, Serialize)]
pub(crate) struct CacheStatsResponse {
    cache_dir: String,
    total_bytes: u64,
    bytes_by_namespace: BTreeMap<String, u64>,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn cache_stats(
    state: tauri::State<'_, AppState>,
) -> Result<CacheStatsResponse, String> {
    // The stats walk touches every on-disk cache entry and must acquire
    // the pipeline mutex; run on spawn_blocking with the UI-path try_lock
    // policy (busy error while a job renders, never a parked worker).
    let pipeline = state.pipeline.clone();
    run_cache_blocking(move || {
        let pipeline = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        let store = &pipeline.cache;
        let cache_dir = store.root().display().to_string();
        let total = store.total_bytes().map_err(|e| e.to_string())?;
        let by_ns = store.usage_by_namespace().map_err(|e| e.to_string())?;
        Ok(CacheStatsResponse {
            cache_dir,
            total_bytes: total,
            bytes_by_namespace: by_ns,
        })
    })
    .await
}

/// Run a cache-admin body on spawn_blocking: the disk walks are I/O
/// work that must not occupy a Tokio worker inline nor the main thread.
async fn run_cache_blocking<T: Send + 'static>(
    body: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(body)
        .await
        .map_err(|e| format!("cache task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn cache_prune(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    max_mb: u64,
) -> Result<CacheStatsResponse, String> {
    ipc::authorize_in_window(
        "cache_prune",
        ipc::CommandCapability::CacheAdmin,
        window.label(),
    )?;
    let pipeline = state.pipeline.clone();
    run_cache_blocking(move || {
        let pipeline = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        let store = &pipeline.cache;
        let (_removed, _scratch) = store
            .prune_with_scratch(max_mb.saturating_mul(1024 * 1024))
            .map_err(|e| e.to_string())?;
        let cache_dir = store.root().display().to_string();
        let total = store.total_bytes().map_err(|e| e.to_string())?;
        let by_ns = store.usage_by_namespace().map_err(|e| e.to_string())?;
        Ok(CacheStatsResponse {
            cache_dir,
            total_bytes: total,
            bytes_by_namespace: by_ns,
        })
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn cache_check(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    fix: bool,
) -> Result<aurastitch_cache::CacheIntegrityReport, String> {
    ipc::authorize_in_window(
        "cache_check",
        ipc::CommandCapability::CacheAdmin,
        window.label(),
    )?;
    let pipeline = state.pipeline.clone();
    run_cache_blocking(move || {
        let pipeline = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        pipeline
            .cache
            .integrity_check(fix)
            .map_err(|e| e.to_string())
    })
    .await
}

#[derive(Debug, Serialize)]
pub(crate) struct CacheRepairResponse {
    report: aurastitch_cache::CacheIntegrityReport,
    recomputed_preview: bool,
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn cache_repair(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
) -> Result<CacheRepairResponse, String> {
    ipc::authorize_in_window(
        "cache_repair",
        ipc::CommandCapability::CacheAdmin,
        window.label(),
    )?;
    let (project_path, project) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        (session.project_path.clone(), session.project.clone())
    };

    let pipeline = state.pipeline.clone();
    run_cache_blocking(move || {
        // The integrity fix can rewrite cache entries and the best-effort
        // recompute runs a full stitch preview — both under the pipeline
        // mutex. try_lock reports the busy error while a job runs instead of
        // parking a worker behind it.
        let mut pipeline = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;

        let report = pipeline
            .cache
            .integrity_check(true)
            .map_err(|e| e.to_string())?;

        let mut recomputed_preview = false;
        if let Some(project_path) = project_path {
            // Best-effort recompute so missing/corrupt nodes are regenerated.
            let _ = pipeline.stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            );
            recomputed_preview = true;
        }

        Ok(CacheRepairResponse {
            report,
            recomputed_preview,
        })
    })
    .await
}
