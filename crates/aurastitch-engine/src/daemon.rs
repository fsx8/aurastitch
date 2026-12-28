use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead as _, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct EngineDaemonConfig {
    /// Bind address, e.g. 127.0.0.1:9876.
    pub bind: SocketAddr,
}

impl Default for EngineDaemonConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:9876".parse().unwrap(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcRequest {
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub details: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: String,
    pub ok: bool,
    #[serde(default)]
    pub result: serde_json::Value,
    #[serde(default)]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event")]
pub enum RpcEvent {
    #[serde(rename = "progress")]
    Progress {
        id: String,
        stage: String,
        progress: f32,
        #[serde(default)]
        eta_ms: Option<u64>,
    },
    #[serde(rename = "log")]
    Log {
        id: String,
        level: String,
        message: String,
    },
}

fn write_json_line<T: Serialize>(w: &mut dyn Write, v: &T) -> anyhow::Result<()> {
    let mut s = serde_json::to_string(v)?;
    s.push('\n');
    w.write_all(s.as_bytes())?;
    w.flush()?;
    Ok(())
}

/// Capacity of the per-connection event queue. A stalled reader must not grow
/// the queue without bound; oldest events are dropped on overflow.
const EVENT_QUEUE_CAP: usize = 256;

struct EventQueue {
    inner: Mutex<VecDeque<RpcEvent>>,
    cond: Condvar,
}

impl EventQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(VecDeque::new()),
            cond: Condvar::new(),
        })
    }

    /// Push an event, dropping the oldest when the queue is full.
    fn push(&self, ev: RpcEvent) {
        let mut q = self.inner.lock().unwrap();
        if q.len() >= EVENT_QUEUE_CAP {
            q.pop_front();
        }
        q.push_back(ev);
        drop(q);
        self.cond.notify_one();
    }

    fn close(&self) {
        self.cond.notify_all();
    }
}

struct EventWriterHandle {
    queue: Arc<EventQueue>,
    closed: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl EventWriterHandle {
    fn send(&self, ev: RpcEvent) {
        self.queue.push(ev);
    }

    /// Stop accepting events and wait for the writer thread to drain and exit.
    fn finish(mut self) {
        self.closed.store(true, Ordering::Relaxed);
        self.queue.close();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn spawn_event_writer(mut stream: TcpStream) -> EventWriterHandle {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let queue = EventQueue::new();
    let closed = Arc::new(AtomicBool::new(false));
    let worker_queue = queue.clone();
    let worker_closed = closed.clone();
    let join = thread::spawn(move || {
        let mut q = worker_queue.inner.lock().unwrap();
        loop {
            match q.pop_front() {
                Some(ev) => {
                    drop(q);
                    if write_json_line(&mut stream, &ev).is_err() {
                        // Writer failed: drain quickly without writing and exit
                        // when the queue is closed.
                        q = worker_queue.inner.lock().unwrap();
                        q.clear();
                        break;
                    }
                    q = worker_queue.inner.lock().unwrap();
                }
                None => {
                    if worker_closed.load(Ordering::Relaxed) {
                        break;
                    }
                    let (guard, _timeout) = worker_queue
                        .cond
                        .wait_timeout(q, Duration::from_millis(200))
                        .unwrap();
                    q = guard;
                }
            }
        }
        drop(q);
        worker_queue.close();
    });
    EventWriterHandle {
        queue,
        closed,
        join: Some(join),
    }
}

fn rpc_err(id: &str, code: &str, message: &str) -> RpcResponse {
    RpcResponse {
        id: id.to_string(),
        ok: false,
        result: serde_json::Value::Null,
        error: Some(RpcError {
            code: code.to_string(),
            message: message.to_string(),
            details: serde_json::Value::Null,
        }),
    }
}

fn load_project(project_path: &Path) -> anyhow::Result<aurastitch_project::AuraProjectV1> {
    let bytes = aurastitch_core::input_guard::read_regular_file(project_path)
        .with_context(|| format!("read {}", project_path.display()))?;
    let project: aurastitch_project::AuraProjectV1 =
        aurastitch_project::AuraProjectV1::parse_bytes(&bytes).context("parse project")?;
    Ok(project)
}

fn create_minimal_project(
    project_dir: &Path,
    images: &[PathBuf],
) -> aurastitch_project::AuraProjectV1 {
    let mut out = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: std::collections::BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: std::collections::BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::for_new_capture(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            projection: aurastitch_core::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    for (i, p) in images.iter().enumerate() {
        // Best-effort: store relative paths when possible.
        let rel = p
            .strip_prefix(project_dir)
            .ok()
            .map(|r| r.to_path_buf())
            .unwrap_or_else(|| p.clone());

        out.images.push(aurastitch_project::ProjectImageV1 {
            id: i as u32,
            image: aurastitch_project::ImageRef {
                path: rel,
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
        });
    }
    out
}

#[derive(Debug, Clone, Deserialize)]
struct ProjectCreateParams {
    project_path: PathBuf,
    images: Vec<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
struct ProjectOpenParams {
    project_path: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
struct AlignParams {
    project_path: PathBuf,
    #[serde(default)]
    cache_dir: Option<PathBuf>,
    #[serde(default)]
    shared_cache: Option<bool>,
    #[serde(default)]
    ba_backend: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct PreviewParams {
    project_path: PathBuf,
    out_dir: PathBuf,
    #[serde(default)]
    cache_dir: Option<PathBuf>,
    #[serde(default)]
    shared_cache: Option<bool>,
    #[serde(default)]
    ba_backend: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct FinalRenderParams {
    project_path: PathBuf,
    out_dir: PathBuf,
    #[serde(default)]
    cache_dir: Option<PathBuf>,
    #[serde(default)]
    shared_cache: Option<bool>,
    #[serde(default)]
    resume: bool,
    #[serde(default)]
    checkpoint_every_tiles: Option<u32>,
    #[serde(default)]
    tile_size: Option<u32>,
    #[serde(default)]
    ram_cap_mb: Option<u64>,
    #[serde(default)]
    vram_cap_mb: Option<u64>,
    #[serde(default)]
    gpu: Option<bool>,
    #[serde(default)]
    compression: Option<String>,
    #[serde(default)]
    bigtiff: Option<String>,
    #[serde(default)]
    ba_backend: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ExportParams {
    project_path: PathBuf,
    out_dir: PathBuf,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    compression: Option<String>,
    #[serde(default)]
    bigtiff: Option<String>,
}

/// Daemon-wide state shared by all connection threads.
struct DaemonState {
    shutdown: AtomicBool,
    /// Set on `shutdown` RPC or signal; long-running jobs observe it.
    global_cancel: Arc<AtomicBool>,
    jobs: Mutex<BTreeMap<PathBuf, ActiveJob>>,
    live_connections: AtomicU64,
    next_job_id: AtomicU64,
}

impl DaemonState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            shutdown: AtomicBool::new(false),
            global_cancel: Arc::new(AtomicBool::new(false)),
            jobs: Mutex::new(BTreeMap::new()),
            live_connections: AtomicU64::new(0),
            next_job_id: AtomicU64::new(1),
        })
    }

    fn next_job_id(&self) -> String {
        let n = self
            .next_job_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("job-{n}")
    }

    fn is_shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }
}

struct ActiveJob {
    job_id: String,
    cancel: Arc<AtomicBool>,
}

/// Removes the active-job entry for `key` when dropped so a failed render never
/// leaves the per-out_dir slot permanently locked. The removal only fires when
/// the registered entry is still *this* job's: with per-target busy checks on
/// every job kind the slot can never be legitimately stolen mid-run, so a
/// mismatched entry means a registration bug and must not be clobbered.
struct JobRegistrationGuard {
    state: Arc<DaemonState>,
    key: PathBuf,
    job_id: String,
}

impl Drop for JobRegistrationGuard {
    fn drop(&mut self) {
        let mut jobs = self.state.jobs.lock().unwrap();
        if jobs
            .get(&self.key)
            .map(|active| active.job_id == self.job_id)
            .unwrap_or(false)
        {
            jobs.remove(&self.key);
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct JobCancelParams {
    job_id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct JobStatusParams {
    job_id: String,
}

fn parse_ba_backend_opt(
    s: Option<String>,
) -> anyhow::Result<aurastitch_core::ba_backend::BaBackend> {
    crate::parse::ba_backend(s.as_deref().unwrap_or("in-process"))
}

fn parse_tiff_opts_opt(
    compression: Option<String>,
    bigtiff: Option<String>,
) -> anyhow::Result<aurastitch_core::export::options::TiffOptions> {
    Ok(aurastitch_core::export::options::TiffOptions {
        bigtiff: crate::parse::bigtiff(bigtiff.as_deref().unwrap_or("auto"))?,
        compression: crate::parse::tiff_compression(compression.as_deref().unwrap_or("zip"))?,
        hdr_sample_format: aurastitch_core::export::options::HdrSampleFormat::Float32,
        dng_f16_baseline_exposure_shift: None,
    })
}

/// Spawn a watcher that propagates the daemon-wide cancel (shutdown or signal)
/// into a job's cancel flag.
fn spawn_global_cancel_watcher(
    state: Arc<DaemonState>,
    cancel: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        while !cancel.load(Ordering::Relaxed) {
            if state.global_cancel.load(Ordering::Relaxed) {
                cancel.store(true, Ordering::Relaxed);
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    })
}

fn handle_request(
    req: RpcRequest,
    w: &mut TcpStream,
    state: &Arc<DaemonState>,
) -> anyhow::Result<()> {
    let id = req.id.clone();
    match req.method.as_str() {
        "ping" => {
            let resp = RpcResponse {
                id,
                ok: true,
                result: serde_json::json!({"protocol": 1, "name": "aurastitch-engine-daemon"}),
                error: None,
            };
            write_json_line(w, &resp)
        }

        "shutdown" => {
            state.shutdown.store(true, Ordering::Relaxed);
            state.global_cancel.store(true, Ordering::Relaxed);
            write_json_line(
                w,
                &RpcResponse {
                    id,
                    ok: true,
                    result: serde_json::json!({"shutting_down": true}),
                    error: None,
                },
            )
        }

        "job.cancel" => {
            let p: JobCancelParams =
                serde_json::from_value(req.params).context("invalid params for job.cancel")?;
            let jobs = state.jobs.lock().unwrap();
            let found = jobs
                .values()
                .find(|j| j.job_id == p.job_id)
                .map(|j| j.cancel.clone());
            drop(jobs);
            match found {
                Some(cancel) => {
                    cancel.store(true, Ordering::Relaxed);
                    write_json_line(
                        w,
                        &RpcResponse {
                            id,
                            ok: true,
                            result: serde_json::json!({"job_id": p.job_id, "cancel_requested": true}),
                            error: None,
                        },
                    )
                }
                None => write_json_line(
                    w,
                    &rpc_err(&id, "not_found", &format!("no active job '{}'", p.job_id)),
                ),
            }
        }

        "job.status" => {
            let p: JobStatusParams =
                serde_json::from_value(req.params).context("invalid params for job.status")?;
            let jobs = state.jobs.lock().unwrap();
            let status = jobs
                .values()
                .find(|j| j.job_id == p.job_id)
                .map(|j| {
                    serde_json::json!({
                        "job_id": j.job_id,
                        "state": "running",
                        "cancel_requested": j.cancel.load(Ordering::Relaxed),
                    })
                })
                .unwrap_or_else(|| {
                    serde_json::json!({
                        "job_id": p.job_id,
                        "state": "unknown",
                    })
                });
            drop(jobs);
            write_json_line(
                w,
                &RpcResponse {
                    id,
                    ok: true,
                    result: status,
                    error: None,
                },
            )
        }

        "project.create" => {
            let p: ProjectCreateParams =
                serde_json::from_value(req.params).context("invalid params for project.create")?;
            if p.images.len() < 2 {
                return write_json_line(
                    w,
                    &rpc_err(&id, "invalid_input", "need at least 2 images"),
                );
            }
            let parent = p.project_path.parent().unwrap_or_else(|| Path::new("."));
            std::fs::create_dir_all(parent)?;
            let proj = create_minimal_project(parent, &p.images);
            proj.save_json(&p.project_path)?;
            let resp = RpcResponse {
                id,
                ok: true,
                result: serde_json::json!({"project_path": p.project_path}),
                error: None,
            };
            write_json_line(w, &resp)
        }

        "project.open" => {
            let p: ProjectOpenParams =
                serde_json::from_value(req.params).context("invalid params for project.open")?;
            let proj = load_project(&p.project_path)?;
            let resp = RpcResponse {
                id,
                ok: true,
                result: serde_json::json!({"project_path": p.project_path, "project": proj}),
                error: None,
            };
            write_json_line(w, &resp)
        }

        "align" => {
            let p: AlignParams =
                serde_json::from_value(req.params).context("invalid params for align")?;
            let cache_dir = p.cache_dir.unwrap_or_else(|| {
                p.project_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(".aurastitch-cache")
            });
            std::fs::create_dir_all(&cache_dir)?;
            let ba_backend = parse_ba_backend_opt(p.ba_backend)?;
            let project = load_project(&p.project_path)?;

            let cancel = Arc::new(AtomicBool::new(false));
            let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
            if p.shared_cache.unwrap_or(false) {
                pipeline.cache.enable_shared_cache_mode();
            }

            // Register the job so `job.cancel` / `job.status` can target it
            // (same contract as final_render); unregistered jobs were
            // uncancellable. Align and final_render serialize on the same key
            // when the project lives inside the render out_dir: two jobs on
            // one target would race the shared cache and tile store, so a
            // second registration is refused, not silently overwritten.
            let align_key =
                std::fs::canonicalize(&p.project_path).unwrap_or_else(|_| p.project_path.clone());
            let job_id = {
                let mut jobs = state.jobs.lock().unwrap();
                if let Some(active) = jobs.get(&align_key) {
                    return write_json_line(
                        w,
                        &rpc_err(
                            &id,
                            "job_busy",
                            &format!(
                                "{} already has an active job (job_id={})",
                                align_key.display(),
                                active.job_id
                            ),
                        ),
                    );
                }
                let job_id = state.next_job_id();
                jobs.insert(
                    align_key.clone(),
                    ActiveJob {
                        job_id: job_id.clone(),
                        cancel: cancel.clone(),
                    },
                );
                job_id
            };
            let _job_guard = JobRegistrationGuard {
                state: state.clone(),
                key: align_key,
                job_id,
            };

            let ev = spawn_event_writer(w.try_clone()?);
            let cancel_watcher = spawn_global_cancel_watcher(state.clone(), cancel.clone());

            let mut on_progress = |stage: &'static str, progress: f32| {
                ev.send(RpcEvent::Progress {
                    id: id.clone(),
                    stage: stage.to_string(),
                    progress,
                    eta_ms: None,
                });
            };

            let res = pipeline.stitch_preview_with_job(
                &p.project_path,
                &project,
                ba_backend,
                Some(&cancel),
                Some(&mut on_progress),
                None,
                None,
            );

            // Ensure the event writer is always shut down before we write the response.
            cancel.store(true, Ordering::Relaxed);
            let _ = cancel_watcher.join();
            ev.finish();

            let res = res?;

            let resp = RpcResponse {
                id,
                ok: true,
                result: serde_json::json!({
                    "cameras": res.cameras,
                    "stats": res.stats,
                    "run_report": res.run_report,
                }),
                error: None,
            };
            write_json_line(w, &resp)
        }

        "preview" => {
            let p: PreviewParams =
                serde_json::from_value(req.params).context("invalid params for preview")?;
            let cache_dir = p
                .cache_dir
                .unwrap_or_else(|| p.out_dir.join(".aurastitch-cache"));
            std::fs::create_dir_all(&cache_dir)?;
            std::fs::create_dir_all(&p.out_dir)?;
            let ba_backend = parse_ba_backend_opt(p.ba_backend)?;
            let project = load_project(&p.project_path)?;

            let cancel = Arc::new(AtomicBool::new(false));
            let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
            if p.shared_cache.unwrap_or(false) {
                pipeline.cache.enable_shared_cache_mode();
            }
            // Register so `job.cancel` / `job.status` can target this preview.
            // Same per-target busy gate as final_render: the preview shares the
            // out_dir's cache (and its default out_dir *is* the render target),
            // so a concurrent preview would race the pipeline state there.
            let preview_key =
                std::fs::canonicalize(&p.out_dir).unwrap_or_else(|_| p.out_dir.clone());
            let job_id = {
                let mut jobs = state.jobs.lock().unwrap();
                if let Some(active) = jobs.get(&preview_key) {
                    return write_json_line(
                        w,
                        &rpc_err(
                            &id,
                            "job_busy",
                            &format!(
                                "out_dir {} already has an active job (job_id={})",
                                preview_key.display(),
                                active.job_id
                            ),
                        ),
                    );
                }
                let job_id = state.next_job_id();
                jobs.insert(
                    preview_key.clone(),
                    ActiveJob {
                        job_id: job_id.clone(),
                        cancel: cancel.clone(),
                    },
                );
                job_id
            };
            let _job_guard = JobRegistrationGuard {
                state: state.clone(),
                key: preview_key,
                job_id,
            };
            let ev = spawn_event_writer(w.try_clone()?);
            let cancel_watcher = spawn_global_cancel_watcher(state.clone(), cancel.clone());
            let mut on_progress = |stage: &'static str, progress: f32| {
                ev.send(RpcEvent::Progress {
                    id: id.clone(),
                    stage: stage.to_string(),
                    progress,
                    eta_ms: None,
                });
            };
            let res = pipeline.stitch_preview_with_job(
                &p.project_path,
                &project,
                ba_backend,
                Some(&cancel),
                Some(&mut on_progress),
                None,
                None,
            );

            cancel.store(true, Ordering::Relaxed);
            let _ = cancel_watcher.join();
            ev.finish();

            let res = res?;

            let preview_path = p.out_dir.join("preview.png");
            std::fs::write(&preview_path, &res.preview_png)
                .with_context(|| format!("write {}", preview_path.display()))?;
            let resp = RpcResponse {
                id,
                ok: true,
                result: serde_json::json!({
                    "preview_path": preview_path,
                    "stats": res.stats,
                    "run_report": res.run_report,
                }),
                error: None,
            };
            write_json_line(w, &resp)
        }

        "final_render" => {
            let p: FinalRenderParams =
                serde_json::from_value(req.params).context("invalid params for final_render")?;
            std::fs::create_dir_all(&p.out_dir)?;
            let cache_dir = p
                .cache_dir
                .clone()
                .unwrap_or_else(|| p.out_dir.join(".aurastitch-cache"));
            std::fs::create_dir_all(&cache_dir)?;
            let ba_backend = parse_ba_backend_opt(p.ba_backend)?;
            let tiff_opts = parse_tiff_opts_opt(p.compression, p.bigtiff)?;

            // Serialize renders per out_dir: two concurrent renders targeting the
            // same directory would race on the tile store and render_state.json.
            let out_dir_key =
                std::fs::canonicalize(&p.out_dir).unwrap_or_else(|_| p.out_dir.clone());
            let job_id = state.next_job_id();
            {
                let mut jobs = state.jobs.lock().unwrap();
                if jobs.contains_key(&out_dir_key) {
                    let active = jobs.get(&out_dir_key).unwrap();
                    return write_json_line(
                        w,
                        &rpc_err(
                            &id,
                            "job_busy",
                            &format!(
                                "out_dir {} already has an active render (job_id={})",
                                out_dir_key.display(),
                                active.job_id
                            ),
                        ),
                    );
                }
                jobs.insert(
                    out_dir_key.clone(),
                    ActiveJob {
                        job_id: job_id.clone(),
                        cancel: Arc::new(AtomicBool::new(false)),
                    },
                );
            }
            // From here on the job must be unregistered on every exit path.
            let job_guard = JobRegistrationGuard {
                state: state.clone(),
                key: out_dir_key.clone(),
                job_id: job_id.clone(),
            };
            let job_cancel = state
                .jobs
                .lock()
                .unwrap()
                .get(&out_dir_key)
                .map(|j| j.cancel.clone())
                .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));

            let ev_writer = spawn_event_writer(w.try_clone()?);
            let cancel_watcher = spawn_global_cancel_watcher(state.clone(), job_cancel.clone());
            let mut on_progress = |ev: crate::EngineProgressEvent| {
                ev_writer.send(RpcEvent::Progress {
                    id: id.clone(),
                    stage: ev.stage,
                    progress: ev.progress,
                    eta_ms: ev.eta_ms,
                });
            };

            let cfg = crate::EngineRunConfig {
                project_path: p.project_path,
                out_dir: p.out_dir,
                cache_dir,
                scratch_dir: None,
                shared_cache: p.shared_cache.unwrap_or(false),
                resume: p.resume,
                checkpoint_every_tiles: p.checkpoint_every_tiles.unwrap_or(32),
                tile_size: p.tile_size.unwrap_or(512),
                ram_budget_bytes: p.ram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
                gpu: p.gpu.unwrap_or(false),
                gpu_device_id: None,
                vram_cap_bytes: p.vram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
                tiff_opts,
                ba_backend,
                stop_after_tiles: None,
                hooks: crate::EngineHookSettings::default(),
            };

            let rep = crate::run_project_with_progress_and_cancel(
                cfg,
                Some(job_cancel.clone()),
                Some(&mut on_progress),
            )
            .map_err(|e| anyhow::anyhow!("{e:#}"));

            job_cancel.store(true, Ordering::Relaxed);
            let _ = cancel_watcher.join();
            ev_writer.finish();
            drop(job_guard);

            let rep = match rep {
                Ok(rep) => rep,
                // A cancelled render is a normal outcome for job.cancel: report
                // it as a structured result instead of an internal error.
                Err(e)
                    if e.downcast_ref::<crate::EngineError>()
                        .is_some_and(|ee| matches!(ee, crate::EngineError::Cancelled { .. })) =>
                {
                    return write_json_line(
                        w,
                        &RpcResponse {
                            id,
                            ok: true,
                            result: serde_json::json!({
                                "job_id": job_id,
                                "cancelled": true,
                            }),
                            error: None,
                        },
                    );
                }
                Err(e) => return Err(e),
            };
            let mut value = serde_json::to_value(&rep)?;
            if let Some(obj) = value.as_object_mut() {
                obj.insert("job_id".to_string(), serde_json::Value::String(job_id));
            }
            let resp = RpcResponse {
                id,
                ok: true,
                result: value,
                error: None,
            };
            write_json_line(w, &resp)
        }

        "export" => {
            let p: ExportParams =
                serde_json::from_value(req.params).context("invalid params for export")?;
            std::fs::create_dir_all(&p.out_dir)?;
            let project = load_project(&p.project_path)?;
            let tiff_opts = parse_tiff_opts_opt(p.compression, p.bigtiff)?;

            let fmt = p
                .format
                .clone()
                .unwrap_or_else(|| project.output.format.clone());
            let fmt_norm = crate::normalize_engine_output_format(&fmt)?.to_string();
            let output_path = crate::output_path_default(&p.out_dir, &fmt_norm);
            let tiles_root = crate::tiles_root(&p.out_dir);
            anyhow::ensure!(
                tiles_root.is_dir(),
                "missing tiles store: {}",
                tiles_root.display()
            );

            let output_sha256 = match fmt_norm.as_str() {
                "jpeg" => {
                    let (w_img, h_img, rgb) =
                        crate::assemble_rgb8_from_tiles(tiles_root.clone(), project.output.dither)?;
                    let xmp = crate::build_xmp_for_output(&project, w_img, h_img);
                    if let Some(xmp) = xmp.as_deref() {
                        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                            &output_path,
                            w_img,
                            h_img,
                            &rgb,
                            aurastitch_core::export::options::JpegOptions {
                                quality: 92,
                                ..Default::default()
                            },
                            xmp,
                        )?;
                    } else {
                        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg(
                            &output_path,
                            w_img,
                            h_img,
                            &rgb,
                            aurastitch_core::export::options::JpegOptions {
                                quality: 92,
                                ..Default::default()
                            },
                        )?;
                    }
                    crate::sha256_file_hex(&output_path)?
                }
                "png" => {
                    let (w_img, h_img, rgb) =
                        crate::assemble_rgb8_from_tiles(tiles_root.clone(), project.output.dither)?;
                    // XMP rides the same unified gate as the other daemon
                    // arms (build_xmp_for_output); None keeps the bare PNG
                    // stream byte-identical.
                    let xmp = crate::build_xmp_for_output(&project, w_img, h_img);
                    crate::write_rgb8_png_with_xmp(
                        &output_path,
                        w_img,
                        h_img,
                        &rgb,
                        xmp.as_deref(),
                    )?;
                    crate::sha256_file_hex(&output_path)?
                }
                "png16" => {
                    // 16-bit PNG: the tile store's native rgb16 samples
                    // verbatim (no dither, no rescale) — the tiff16 route
                    // with a PNG writer. XMP gated like the 8-bit arm.
                    let (w_img, h_img, rgb16) =
                        crate::assemble_rgb16_from_tiles(tiles_root.clone())?;
                    let xmp = crate::build_xmp_for_output(&project, w_img, h_img);
                    aurastitch_core::export::formats::png::write_rgb16_png_with_icc_and_xmp(
                        &output_path,
                        w_img,
                        h_img,
                        &rgb16,
                        None,
                        xmp.as_deref(),
                    )?;
                    crate::sha256_file_hex(&output_path)?
                }
                "jxl" => {
                    let (w_img, h_img, rgb) =
                        crate::assemble_rgb8_from_tiles(tiles_root.clone(), project.output.dither)?;
                    let xmp = crate::build_xmp_for_output(&project, w_img, h_img);
                    aurastitch_core::export::formats::jxl::write_rgb8_jxl_with_color_and_xmp(
                        &output_path,
                        w_img,
                        h_img,
                        &rgb,
                        aurastitch_core::export::formats::jxl::JxlColorSpec::Srgb,
                        xmp.as_deref(),
                    )?;
                    crate::sha256_file_hex(&output_path)?
                }
                "jxl16" => {
                    // 16-bit JPEG XL (png16 naming precedent): native rgb16
                    // tile samples verbatim, XMP gated like the 8-bit arm.
                    let (w_img, h_img, rgb16) =
                        crate::assemble_rgb16_from_tiles(tiles_root.clone())?;
                    let xmp = crate::build_xmp_for_output(&project, w_img, h_img);
                    aurastitch_core::export::formats::jxl::write_rgb16_jxl_with_color_and_xmp(
                        &output_path,
                        w_img,
                        h_img,
                        &rgb16,
                        aurastitch_core::export::formats::jxl::JxlColorSpec::Srgb,
                        xmp.as_deref(),
                    )?;
                    crate::sha256_file_hex(&output_path)?
                }
                "jp2" => {
                    let (w_img, h_img, rgb) =
                        crate::assemble_rgb8_from_tiles(tiles_root.clone(), project.output.dither)?;
                    // XMP rides the same unified rule as the JXL/JPEG paths
                    // (spliced as a `uuid` box between jp2h and jp2c).
                    let xmp = crate::build_xmp_for_output(&project, w_img, h_img);
                    aurastitch_core::export::formats::jp2::write_rgb8_jp2_with_xmp(
                        &output_path,
                        w_img,
                        h_img,
                        &rgb,
                        xmp.as_deref(),
                    )?;
                    crate::sha256_file_hex(&output_path)?
                }
                "tiff16" => crate::assemble_tiff_from_tiles(
                    tiles_root.clone(),
                    &output_path,
                    tiff_opts,
                    Some(&project),
                )?,
                other => anyhow::bail!("unexpected output format '{other}'"),
            };

            let resp = RpcResponse {
                id,
                ok: true,
                result: serde_json::json!({
                    "output_path": output_path,
                    "output_sha256": output_sha256,
                }),
                error: None,
            };
            write_json_line(w, &resp)
        }

        other => write_json_line(
            w,
            &rpc_err(&id, "not_found", &format!("unknown method '{other}'")),
        ),
    }
}

fn handle_connection(stream: TcpStream, state: Arc<DaemonState>) -> anyhow::Result<()> {
    state.live_connections.fetch_add(1, Ordering::Relaxed);
    let result = (|| {
        stream.set_nodelay(true).ok();
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(200)));
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut writer = stream;

        loop {
            if state.is_shutting_down() {
                break;
            }
            let mut line = String::new();
            let n = match reader.read_line(&mut line) {
                Ok(n) => n,
                Err(e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if n == 0 {
                break;
            }
            let line = line.trim();
            if line.is_empty() {
                continue;
            }

            let req: RpcRequest = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(e) => {
                    let resp = rpc_err("", "parse_error", &format!("invalid json: {e}"));
                    let _ = write_json_line(&mut writer, &resp);
                    // This is a JSON-lines protocol, not HTTP. Continuing
                    // after an HTTP request line lets browser form bodies
                    // execute RPCs against the unauthenticated local daemon.
                    break;
                }
            };

            let req_id = req.id.clone();
            if let Err(e) = handle_request(req, &mut writer, &state) {
                let msg = format!("{e:#}");
                let resp = rpc_err(&req_id, "internal_error", &msg);
                let _ = write_json_line(&mut writer, &resp);
            }
        }
        Ok(())
    })();
    state.live_connections.fetch_sub(1, Ordering::Relaxed);
    result
}

/// Run a local engine daemon.
///
/// The daemon is local-first: it binds to a local socket address and serves simple JSON-RPC
/// requests over TCP using newline-delimited JSON.
///
/// SIGINT/SIGTERM stop the accept loop, request cancellation of all running
/// jobs (checkpoints remain resumable), wait for connection threads with a
/// grace deadline, and then return so the process can exit cleanly.
pub fn serve(cfg: EngineDaemonConfig) -> anyhow::Result<()> {
    let listener = TcpListener::bind(cfg.bind).with_context(|| format!("bind {}", cfg.bind))?;
    serve_with_listener(listener)
}

/// Grace period for in-flight jobs to observe cancellation and persist
/// checkpoints before the daemon gives up waiting.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(30);

pub fn serve_with_listener(listener: TcpListener) -> anyhow::Result<()> {
    let state = DaemonState::new();
    listener.set_nonblocking(true).ok();

    let sig_shutdown = install_signal_handlers(state.clone());

    while !state.is_shutting_down() && !sig_shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _addr)) => {
                let st = state.clone();
                thread::spawn(move || {
                    let _ = handle_connection(stream, st);
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                request_shutdown(&state);
                return Err(e).context("accept");
            }
        }
    }

    request_shutdown(&state);

    // Wait (bounded) for connection threads; running jobs observe the cancel
    // flag at tile boundaries and persist their checkpoints before exiting.
    let deadline = std::time::Instant::now() + SHUTDOWN_GRACE;
    while state.live_connections.load(Ordering::Relaxed) > 0 {
        if std::time::Instant::now() >= deadline {
            tracing::warn!(
                live = state.live_connections.load(Ordering::Relaxed),
                "shutdown grace exceeded; abandoning remaining connections"
            );
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }

    Ok(())
}

fn request_shutdown(state: &DaemonState) {
    state.shutdown.store(true, Ordering::Relaxed);
    state.global_cancel.store(true, Ordering::Relaxed);
}

static SIGNAL_SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_sig: libc::c_int) {
    // Async-signal-safe: only touch the static atomic.
    SIGNAL_SHUTDOWN.store(true, Ordering::Relaxed);
}

fn install_signal_handlers(state: Arc<DaemonState>) -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    thread::spawn(move || {
        while !SIGNAL_SHUTDOWN.load(Ordering::Relaxed) {
            if state.is_shutting_down() {
                // RPC-initiated shutdown wins; stop watching signals.
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if SIGNAL_SHUTDOWN.load(Ordering::Relaxed) {
            request_shutdown(&state);
        }
    });
    flag
}

#[cfg(test)]
mod daemon_registration_tests {
    use super::*;

    /// The registration guard removes the slot ONLY while the entry is still
    /// this job's: with the per-target busy gate on every job kind a slot is
    /// never legitimately stolen mid-run, so a mismatched drop must leave the
    /// (other) active job registered and cancellable. This pins the
    /// deregistration half of the preview/align busy-serialization fix.
    #[test]
    fn job_registration_guard_only_removes_its_own_entry() {
        let state = DaemonState::new();
        let key = std::path::PathBuf::from("/tmp/aurastitch-test-out-dir");

        {
            let mut jobs = state.jobs.lock().unwrap();
            jobs.insert(
                key.clone(),
                ActiveJob {
                    job_id: "job-1".to_string(),
                    cancel: Arc::new(AtomicBool::new(false)),
                },
            );
        }
        {
            let guard = JobRegistrationGuard {
                state: state.clone(),
                key: key.clone(),
                job_id: "job-1".to_string(),
            };
            drop(guard);
            assert!(
                !state.jobs.lock().unwrap().contains_key(&key),
                "the owning job's drop unregisters the slot"
            );
        }
        {
            // A different job id at the same key must not clobber the
            // (foreign) active entry. NOTE: the map lock is released before
            // the guard is dropped — the guard's own Drop re-locks the same
            // mutex, so holding `jobs` across `drop(guard)` would
            // self-deadlock.
            {
                let mut jobs = state.jobs.lock().unwrap();
                jobs.insert(
                    key.clone(),
                    ActiveJob {
                        job_id: "job-2".to_string(),
                        cancel: Arc::new(AtomicBool::new(false)),
                    },
                );
            }
            {
                let guard = JobRegistrationGuard {
                    state: state.clone(),
                    key: key.clone(),
                    job_id: "job-9".to_string(),
                };
                drop(guard);
            }
            let jobs = state.jobs.lock().unwrap();
            assert!(
                jobs.get(&key).map(|j| j.job_id == "job-2").unwrap_or(false),
                "a mismatched guard drop must not deregister the active job"
            );
        }
    }
}
