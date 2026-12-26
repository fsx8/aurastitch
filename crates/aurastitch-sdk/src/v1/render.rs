use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::v1::{project::Project, Error, Result};

/// Clonable, shared progress callback handle.
#[derive(Clone)]
pub(crate) struct ProgressCallback(
    Arc<Mutex<dyn FnMut(aurastitch_engine::EngineProgressEvent) + Send>>,
);

impl std::fmt::Debug for ProgressCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProgressCallback").finish()
    }
}

/// Render configuration.
#[derive(Debug, Clone)]
pub struct RenderConfig {
    out_dir: PathBuf,
    pub shared_cache: bool,
    pub resume: bool,
    pub checkpoint_every_tiles: u32,
    pub tile_size: u32,
    pub ram_budget_bytes: Option<u64>,
    pub gpu: bool,
    pub vram_cap_bytes: Option<u64>,
    pub tiff_opts: aurastitch_core::export::options::TiffOptions,
    pub ba_backend: aurastitch_core::ba_backend::BaBackend,
    pub stop_after_tiles: Option<u32>,
    /// Cancellation flag observed by the render at tile boundaries.
    pub(crate) cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Optional progress sink receiving engine progress events.
    pub(crate) on_progress: Option<ProgressCallback>,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            out_dir: PathBuf::from("./out"),
            shared_cache: false,
            resume: true,
            // Match the engine/CLI/batch defaults: embedders must not get
            // smaller tiles or more frequent checkpointing than first-party
            // entry points.
            checkpoint_every_tiles: 32,
            tile_size: 512,
            ram_budget_bytes: None,
            gpu: false,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            // Default to the real in-process solver: `Noop` silently returned
            // unoptimized poses, producing visibly worse alignment than the
            // CLI for the same project. Callers can still opt into Noop.
            ba_backend: aurastitch_core::ba_backend::BaBackend::InProcess,
            stop_after_tiles: None,
            cancel: None,
            on_progress: None,
        }
    }
}

impl RenderConfig {
    /// Set the output directory.
    pub fn out_dir(mut self, out_dir: impl AsRef<Path>) -> Self {
        self.out_dir = out_dir.as_ref().to_path_buf();
        self
    }
    pub fn out_dir_path(&self) -> &Path {
        &self.out_dir
    }

    /// Register a progress callback receiving coarse engine progress events
    /// (stage plus percent in [0,1]). Mirrors
    /// `aurastitch_engine::run_project_with_progress_and_cancel`.
    pub fn with_progress<F>(mut self, on_progress: F) -> Self
    where
        F: FnMut(aurastitch_engine::EngineProgressEvent) + Send + 'static,
    {
        self.on_progress = Some(ProgressCallback(Arc::new(Mutex::new(on_progress))));
        self
    }

    /// Observe the given cancellation flag at tile boundaries. On cancellation
    /// the render persists a resumable checkpoint and the SDK returns
    /// [`Error::Cancelled`].
    pub fn with_cancel(mut self, cancel: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }
}

pub(crate) fn render_project(
    cache_dir: &Path,
    shared_cache: bool,
    project: &Project,
    mut cfg: RenderConfig,
) -> Result<aurastitch_engine::EngineReportV1> {
    // The Sdk-level shared_cache flag overrides any per-call value.
    cfg.shared_cache = shared_cache;
    let mut progress_sink = cfg.on_progress.take().map(|cb| {
        Box::new(move |event: aurastitch_engine::EngineProgressEvent| {
            if let Ok(mut guard) = cb.0.lock() {
                guard(event);
            }
        }) as Box<dyn FnMut(aurastitch_engine::EngineProgressEvent) + Send>
    });
    let engine_cfg = aurastitch_engine::EngineRunConfig {
        project_path: project.path().to_path_buf(),
        out_dir: cfg.out_dir,
        cache_dir: cache_dir.to_path_buf(),
        scratch_dir: None,
        shared_cache: cfg.shared_cache,
        resume: cfg.resume,
        checkpoint_every_tiles: cfg.checkpoint_every_tiles,
        tile_size: cfg.tile_size,
        ram_budget_bytes: cfg.ram_budget_bytes,
        gpu: cfg.gpu,
        gpu_device_id: None,
        vram_cap_bytes: cfg.vram_cap_bytes,
        tiff_opts: cfg.tiff_opts,
        ba_backend: cfg.ba_backend,
        stop_after_tiles: cfg.stop_after_tiles,
        hooks: aurastitch_engine::EngineHookSettings::default(),
    };
    let result = match progress_sink.as_mut() {
        Some(cb) => {
            let dyn_ref: &mut (dyn FnMut(aurastitch_engine::EngineProgressEvent) + Send) =
                &mut **cb;
            aurastitch_engine::run_project_with_progress_and_cancel(
                engine_cfg,
                cfg.cancel,
                Some(dyn_ref),
            )
        }
        None => {
            aurastitch_engine::run_project_with_progress_and_cancel(engine_cfg, cfg.cancel, None)
        }
    };
    result.map_err(Error::from_anyhow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v1::Sdk;

    #[test]
    fn render_fixture_project_smoke() {
        let cache = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("aurastitch-tests/datasets/rig-preview-2x2");
        let project = Project::open(fixture_dir.join("project.json")).unwrap();
        let sdk = Sdk::new(cache.path().to_path_buf());
        let report = sdk
            .render(&project, RenderConfig::default().out_dir(out.path()))
            .unwrap();
        assert!(std::path::Path::new(&report.output_path).exists());
        assert!(!report.render_stopped_early);
        assert!(report.output_sha256.is_some());
    }

    #[test]
    fn render_progress_callback_receives_stage_events() {
        let cache = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("aurastitch-tests/datasets/rig-preview-2x2");
        let project = Project::open(fixture_dir.join("project.json")).unwrap();
        let sdk = Sdk::new(cache.path().to_path_buf());

        let events: Arc<Mutex<Vec<(String, f32)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let report = sdk
            .render(
                &project,
                RenderConfig::default()
                    .out_dir(out.path())
                    .with_progress(move |event| {
                        sink.lock()
                            .unwrap()
                            .push((event.stage.clone(), event.progress));
                    }),
            )
            .unwrap();
        assert!(!report.cancelled);
        let events = events.lock().unwrap();
        assert!(
            events.iter().any(|(stage, _)| stage == "load_project"),
            "expected a load_project progress event, got {events:?}"
        );
        assert!(
            events.iter().any(|(stage, p)| stage == "done" && *p >= 1.0),
            "expected a final done event, got {events:?}"
        );
    }

    #[test]
    fn render_with_preset_cancel_flag_returns_cancelled_error() {
        let cache = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("aurastitch-tests/datasets/rig-preview-2x2");
        let project = Project::open(fixture_dir.join("project.json")).unwrap();
        let sdk = Sdk::new(cache.path().to_path_buf());

        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let err = sdk
            .render(
                &project,
                RenderConfig {
                    stop_after_tiles: Some(1),
                    ..Default::default()
                }
                .out_dir(out.path())
                .with_cancel(cancel),
            )
            .unwrap_err();
        assert!(
            matches!(err, Error::Cancelled),
            "expected Error::Cancelled, got {err:?}"
        );
    }
}
