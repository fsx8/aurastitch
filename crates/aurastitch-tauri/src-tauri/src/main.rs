#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_runtime;
mod atomic_fs;
mod commands;
mod dialog_picks;
mod ipc;
mod jobs;
#[cfg(target_os = "macos")]
mod macos_terminate;
mod monitor_preview;
mod paths;
mod services;
mod settings;
mod sleep_inhibit;
mod undo;
mod updater;

// NOTE: several of these bindings (OpenTargetKind, ArtifactCache, ...) are
// resolved through the crate root by other modules (`use crate::X`), so this
// import block is load-bearing beyond main.rs itself.
use serde::Serialize;
use services::launch::{LaunchContext, OpenTargetKind};
use services::preview::ArtifactCache;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
pub(crate) struct PreviewPathState {
    pub(crate) last_preview_path: Mutex<Option<PathBuf>>,
}

/// Read exposure: solved photometric gains + the SeamMap label
/// map from the last preview run — read-only inputs for the live PE renderer,
/// with documented frontend fallbacks (project overrides / footprint seams).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RenderExtrasSnapshot {
    pub(crate) gains: BTreeMap<String, [f64; 3]>,
    pub(crate) seam: Option<SeamLabelMapSnapshot>,
    /// The project state the two were solved for.
    #[serde(skip)]
    pub(crate) keys: services::preview::RenderExtrasKeys,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SeamLabelMapSnapshot {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) labels: Vec<u16>,
}

/// Shared-state fields are `Arc`-wrapped: heavy command bodies run on
/// `tauri::async_runtime::spawn_blocking` closures, which need `'static`
/// data, so UI-path commands clone the handles instead of borrowing
/// `AppState`. Locking behavior is unchanged (`Arc<Mutex<T>>` derefs to the
/// same mutex).
pub(crate) struct AppState {
    pub(crate) legacy: Arc<PreviewPathState>,
    pub(crate) settings: Arc<Mutex<settings::UserSettingsV1>>,
    /// Shared with long-running job threads: the align job persists the solved
    /// camera solution into the session project on completion.
    pub(crate) session: Arc<Mutex<SessionState>>,
    pub(crate) launch_context: LaunchContext,
    pub(crate) jobs: jobs::JobManager,
    pub(crate) pipeline: Arc<Mutex<aurastitch_pipeline::Pipeline>>,
    pub(crate) batch_queues: Arc<Mutex<commands::batch::BatchQueueRegistry>>,
    /// Cached artifacts from the last intensive operation (e.g. preview render).
    /// Used to speed up detail viewer and patch editing.
    pub(crate) artifact_cache: Arc<Mutex<Option<ArtifactCache>>>,
    /// Rendered warped thumbnails (image_render_warped_thumb), keyed on
    /// source + size + effective pose. Bounded; see services::preview.
    pub(crate) thumb_cache: Mutex<services::preview::ThumbCache>,
    /// Read exposure: extras from the last `editor_render_preview` run
    /// (empty until the first preview; the frontend falls back gracefully).
    pub(crate) render_extras: Arc<Mutex<Option<RenderExtrasSnapshot>>>,
    /// Last desktop render's GPU-path observation (Preferences ▸ Advanced
    /// diagnostics readout). Shared with job threads; see
    /// `services::pipeline::record_gpu_render_diagnostics`.
    pub(crate) gpu_diagnostics: services::pipeline::GpuDiagnosticsSlot,
}

#[derive(Debug, Clone)]
pub(crate) struct SessionState {
    pub(crate) project_path: Option<PathBuf>,
    pub(crate) project: aurastitch_project::AuraProjectV1,
    pub(crate) editor_preview_mode: aurastitch_project::EditorPreviewModeV1,
    pub(crate) dirty: bool,
    pub(crate) undo: undo::UndoStack,
    pub(crate) last_autosave_at: Option<std::time::Instant>,
    pub(crate) last_autosave_bytes: Option<Vec<u8>>,
}

fn main() {
    app_runtime::run();
}
