#![forbid(unsafe_code)]
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::Context as _;
use panobella_metrics::now_rfc3339_utc;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchJob {
    /// Stable identifier for the job (used for incremental enqueue / watch folders).
    ///
    /// Legacy state files may omit this field.
    #[serde(default)]
    pub id: String,

    /// Optional human-friendly label for UI/diagnostics.
    ///
    /// This is not part of the job's identity.
    #[serde(default)]
    pub name: String,

    pub project_path: PathBuf,
    #[serde(default)]
    pub output_dir: PathBuf,

    /// Optional template ref used to create the project (repro context for batch lists).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_path: Option<PathBuf>,

    /// Optional canonicalized input list (repro context for batch lists).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<PathBuf>,

    /// Optional output naming hint from the batch builder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,

    /// Main-output format for the job's panorama file:
    /// "png" | "jpg" | "jpeg" | "tif" | "tiff" | "tiff8" | "tiff16". Bare
    /// "tiff" means 8-bit (the Create flow's default TIFF flavor); "tiff16"
    /// selects 16-bit. `None` (legacy lists) = PNG, the historical behavior.
    /// Resolved by the runner via `output::resolve_job_output_format` against
    /// the same rules as the Create flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,

    /// Batch Builder wizard option (ADR-0015): align each project before
    /// stitching. Persisted per-job hint only — the current runner has no
    /// per-job align stage (align-only is a runner-level CLI mode), so the flag
    /// is a no-op there for now. `None` (legacy lists) = unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_align_before: Option<bool>,

    /// Batch Builder wizard option: delete the project files after batch
    /// processing. Implemented success-only: after a job's runner returns `Ok`,
    /// the shared batch engines delete the generated project file —
    /// best-effort, provenance-gated (see [`crate::delete_after`]): only
    /// project files inside the job's own `output_dir` are eligible (the
    /// batch-managed folder the wizard generate step and `batch scan` write
    /// into); anything else is refused with a warning and never deleted.
    /// Deletion failures warn and never retroactively fail the `Done` job.
    /// `None` (legacy lists) = unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_project_after: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobStatus {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobState {
    pub job: BatchJob,
    pub status: JobStatus,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchJobReportV1 {
    pub version: u32, // = 1

    /// Stable job id (empty for legacy jobs).
    #[serde(default)]
    pub job_id: String,

    /// Optional human-friendly label.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub job_name: String,

    pub project_path: String,
    pub output_dir: String,
    pub status: String, // pending|running|done|failed

    #[serde(default)]
    pub attempt: u32,
    #[serde(default)]
    pub max_attempts: u32,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,

    /// Stable error code for failed jobs (best-effort).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,

    /// If the engine produced a report, this is its relative path within the job output dir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_report: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchState {
    /// Batch list file format version.
    ///
    /// - v0: legacy (missing or 0)
    /// - v1: versioned batch lists with deterministic ids
    #[serde(default)]
    pub version: u32,
    pub jobs: Vec<JobState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchStateRecoverySource {
    Temp,
    Backup,
}

impl BatchStateRecoverySource {
    fn label(self) -> &'static str {
        match self {
            Self::Temp => "temp",
            Self::Backup => "backup",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedBatchState {
    pub state: BatchState,
    pub recovered_from: Option<BatchStateRecoverySource>,
    pub recovery_note: Option<String>,
}

impl BatchState {
    pub fn new(jobs: Vec<BatchJob>) -> Self {
        Self {
            version: 1,
            jobs: jobs
                .into_iter()
                .map(|j| JobState {
                    job: j,
                    status: JobStatus::Pending,
                    attempts: 0,
                    last_error: None,
                    last_error_code: None,
                    started_at: None,
                    finished_at: None,
                })
                .collect(),
            created_at: None,
        }
    }

    pub fn is_done(&self) -> bool {
        self.jobs
            .iter()
            .all(|j| matches!(j.status, JobStatus::Done))
    }

    pub fn pending_indices(&self) -> Vec<usize> {
        self.jobs
            .iter()
            .enumerate()
            .filter_map(|(i, j)| (j.status == JobStatus::Pending).then_some(i))
            .collect()
    }

    pub fn normalize_for_save(&mut self) {
        if self.version == 0 {
            self.version = 1;
        }
        for js in &mut self.jobs {
            if !js.job.inputs.is_empty() {
                js.job.inputs.sort();
                js.job.inputs.dedup();
            }
            if js.job.id.trim().is_empty() {
                js.job.id = derive_job_id_v2(&js.job);
            }
            if js.job.name.trim().is_empty() {
                js.job.name = derive_job_name_fallback(&js.job);
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct JobLogEvent<'a> {
    kind: &'a str,
    job_index: usize,
    status: &'a str,
    attempt: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp: Option<&'a str>,
}

fn append_job_log(output_dir: &Path, line: &str) {
    let _ = std::fs::create_dir_all(output_dir);
    let path = output_dir.join("job.log.jsonl");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{line}");
    }
}

enum AutosaveMsg {
    Snapshot(BatchState),
    Shutdown(std::sync::mpsc::Sender<anyhow::Result<()>>),
}

#[derive(Clone)]
struct AutosaveHandle {
    tx: std::sync::mpsc::Sender<AutosaveMsg>,
    error: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

impl AutosaveHandle {
    fn request_save(&self, st: BatchState) {
        let _ = self.tx.send(AutosaveMsg::Snapshot(st));
    }

    fn error_message(&self) -> Option<String> {
        self.error.lock().ok().and_then(|msg| msg.clone())
    }
}

struct BackgroundAutosaver {
    handle: AutosaveHandle,
    join: Option<std::thread::JoinHandle<()>>,
}

/// Persisted-state saver injected by callers (CLI/engine) for testability.
type BatchStateSaveFn =
    std::sync::Arc<dyn Fn(&Path, &BatchState) -> anyhow::Result<()> + Send + Sync + 'static>;

impl BackgroundAutosaver {
    fn new(state_path: PathBuf, save_fn: BatchStateSaveFn) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<AutosaveMsg>();
        let error: std::sync::Arc<std::sync::Mutex<Option<String>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        let error_bg = error.clone();
        let join = std::thread::spawn(move || {
            let record_error = |err: &anyhow::Error| {
                if let Ok(mut slot) = error_bg.lock() {
                    if slot.is_none() {
                        *slot = Some(format!(
                            "background autosave failed for {}: {err:#}",
                            state_path.display()
                        ));
                    }
                }
            };
            let mut pending: Option<BatchState> = None;
            loop {
                match rx.recv() {
                    Ok(AutosaveMsg::Snapshot(st)) => {
                        pending = Some(st);
                        while let Ok(msg) = rx.try_recv() {
                            match msg {
                                AutosaveMsg::Snapshot(st2) => pending = Some(st2),
                                AutosaveMsg::Shutdown(done) => {
                                    let res = if let Some(st) = pending.as_ref() {
                                        (save_fn)(&state_path, st)
                                    } else {
                                        Ok(())
                                    };
                                    if let Err(ref err) = res {
                                        record_error(err);
                                    }
                                    let _ = done.send(res);
                                    return;
                                }
                            }
                        }
                        if let Some(st) = pending.as_ref() {
                            if let Err(err) = (save_fn)(&state_path, st) {
                                record_error(&err);
                            }
                        }
                    }
                    Ok(AutosaveMsg::Shutdown(done)) => {
                        let res = if let Some(st) = pending.as_ref() {
                            (save_fn)(&state_path, st)
                        } else {
                            Ok(())
                        };
                        if let Err(ref err) = res {
                            record_error(err);
                        }
                        let _ = done.send(res);
                        return;
                    }
                    Err(_) => return,
                }
            }
        });
        Self {
            handle: AutosaveHandle { tx, error },
            join: Some(join),
        }
    }

    fn handle(&self) -> AutosaveHandle {
        self.handle.clone()
    }

    fn shutdown(mut self) -> anyhow::Result<()> {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let _ = self.handle.tx.send(AutosaveMsg::Shutdown(done_tx));
        let res = done_rx
            .recv()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("autosave shutdown failed")));
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        res
    }
}

pub(crate) fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).context("serialize json")?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &bytes).with_context(|| format!("write {}", tmp.display()))?;

    // Use the platform's replacement primitive. Never delete the previous
    // snapshot before a replacement that can still fail.
    panobella_project::project_fs::atomic_replace_file(&tmp, path)
        .with_context(|| format!("commit {}", path.display()))?;
    Ok(())
}

pub struct BatchStateLockGuard {
    path: PathBuf,
    _file: std::fs::File,
}

impl BatchStateLockGuard {
    pub fn lock_path(&self) -> &Path {
        self.path.as_path()
    }
}

// The file handle owns an OS lock. Keep the lock file in place: unlinking
// it would let another process lock a new inode while this one is still held.
// Closing the handle (including process exit) releases the lock automatically.

pub fn batch_state_lock_path(state_path: &Path) -> PathBuf {
    state_path.with_extension("lock")
}

fn batch_lock_timeout() -> Duration {
    Duration::from_millis(
        std::env::var("PANOBELLA_BATCH_LOCK_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(30_000),
    )
}

fn batch_lock_stale_after() -> Duration {
    Duration::from_millis(
        std::env::var("PANOBELLA_BATCH_LOCK_STALE_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(12 * 60 * 60 * 1000),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchStateLockInfoV1 {
    pub version: u32, // = 1
    pub lock_path: String,
    /// Raw owner line written by the lock holder (best-effort). May be empty
    /// where mandatory file locking prevents another handle reading it.
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<String>,
    pub timeout_ms: u64,
    /// Legacy diagnostic setting retained for schema compatibility. OS locks
    /// are released on process exit and are never stolen based on this age.
    pub stale_after_ms: u64,
}

pub fn batch_state_lock_info_v1(state_path: &Path) -> Option<BatchStateLockInfoV1> {
    let lock_path = batch_state_lock_path(state_path);
    let probe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .ok()?;
    if probe.try_lock().is_ok() {
        return None; // An idle persistent lock file is not a conflict.
    }
    let owner = std::fs::read_to_string(&lock_path).unwrap_or_default();
    let modified_at = std::fs::metadata(&lock_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| {
            let dt = time::OffsetDateTime::from(t);
            dt.format(&time::format_description::well_known::Rfc3339)
                .ok()
        });

    Some(BatchStateLockInfoV1 {
        version: 1,
        lock_path: lock_path.display().to_string(),
        owner: owner.trim().to_string(),
        modified_at,
        timeout_ms: batch_lock_timeout().as_millis() as u64,
        stale_after_ms: batch_lock_stale_after().as_millis() as u64,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchLockConflictRecordV1 {
    pub version: u32, // = 1
    pub kind: String, // = "batch_state_lock"
    pub state_path: String,
    pub operation: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<BatchStateLockInfoV1>,
}

/// Write a best-effort machine-readable conflict record next to the batch state file.
///
/// This is intended for support bundles and UI debugging.
pub fn write_batch_lock_conflict_record_v1(
    state_path: &Path,
    operation: &str,
    message: &str,
) -> Option<PathBuf> {
    let record_path = state_path.with_extension("conflict.json");
    let rec = BatchLockConflictRecordV1 {
        version: 1,
        kind: "batch_state_lock".to_string(),
        state_path: state_path.display().to_string(),
        operation: operation.to_string(),
        message: message.to_string(),
        observed_at: now_rfc3339_utc(),
        lock: batch_state_lock_info_v1(state_path),
    };
    write_json_atomic(&record_path, &rec).ok()?;
    Some(record_path)
}

fn acquire_batch_state_lock_inner(state_path: &Path) -> anyhow::Result<BatchStateLockGuard> {
    let lock_path = batch_state_lock_path(state_path);
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open {}", lock_path.display()))?;
    let start = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                file.set_len(0)?;
                writeln!(
                    file,
                    "pid={} acquired_at={:?}",
                    std::process::id(),
                    SystemTime::now()
                )?;
                return Ok(BatchStateLockGuard {
                    path: lock_path,
                    _file: file,
                });
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if start.elapsed() >= batch_lock_timeout() {
                    let owner = std::fs::read_to_string(&lock_path).unwrap_or_default();
                    anyhow::bail!(
                        "E_BATCH_STATE_LOCKED: timed out waiting for batch state lock {} (owner info: {})\nHint: wait for the owning process to finish; its lock is released automatically on exit.",
                        lock_path.display(), owner.trim()
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("lock {}", lock_path.display()));
            }
        }
    }
}

/// Acquire the batch state lock for `state_path`.
///
/// This is the same lock used by the batch runners to prevent cross-instance corruption.
pub fn acquire_batch_state_lock(state_path: &Path) -> anyhow::Result<BatchStateLockGuard> {
    acquire_batch_state_lock_inner(state_path)
}

fn batch_job_report_path(output_dir: &Path) -> PathBuf {
    output_dir.join("batch_job_report.json")
}

fn write_batch_job_report(output_dir: &Path, report: &BatchJobReportV1) {
    let _ = std::fs::create_dir_all(output_dir);
    let path = batch_job_report_path(output_dir);
    let _ = write_json_atomic(&path, report);
}

fn engine_report_rel_if_present(output_dir: &Path) -> Option<String> {
    let p = output_dir.join("report.json");
    p.is_file().then_some("report.json".to_string())
}

/// Multi-worker runner with resumability and deterministic job claiming.
///
/// - Concurrency is controlled by `workers`.
/// - Jobs are claimed in deterministic index order.
/// - Jobs in `Running` state are treated as `Pending` on start (crash recovery).
/// - Failed jobs are retried while `attempts < max_attempts`.
pub fn run_batch_workers<F>(
    state_path: &Path,
    state: BatchState,
    runner_factory: F,
    max_attempts: u32,
    workers: usize,
) -> anyhow::Result<BatchState>
where
    F: Fn() -> Box<dyn JobRunner + Send> + Send + Sync + 'static,
{
    run_batch_workers_with_save_fn(
        state_path,
        state,
        runner_factory,
        max_attempts,
        workers,
        std::sync::Arc::new(save_state_atomic),
    )
}

fn run_batch_workers_with_save_fn<F>(
    state_path: &Path,
    mut state: BatchState,
    runner_factory: F,
    max_attempts: u32,
    workers: usize,
    save_fn: BatchStateSaveFn,
) -> anyhow::Result<BatchState>
where
    F: Fn() -> Box<dyn JobRunner + Send> + Send + Sync + 'static,
{
    let _state_lock = acquire_batch_state_lock(state_path)?;
    if state_path.is_file() {
        state = load_state_for_resume(state_path, state)?;
    }
    use std::sync::{Arc, Mutex};

    // Crash recovery: treat "Running" as "Pending" (giving back the attempt).
    // Note: attempts are incremented when a worker claims a job. If we crashed after claiming but
    // before completing, the persisted state would otherwise consume an attempt without ever
    // running, and the job could become permanently ineligible when `attempts == max_attempts`.
    recover_interrupted_runs(&mut state);
    (save_fn)(state_path, &state)?;

    let autosaver = BackgroundAutosaver::new(state_path.to_path_buf(), save_fn);
    let autosave = autosaver.handle();

    let state = Arc::new(Mutex::new(state));
    let fatal = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fatal_msg: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    // `delete_project_after` intents are DEFERRED to the end of the run: the
    // Done status must be on disk (via the synchronous final save below)
    // before the project file disappears, or a crash in between leaves a
    // persisted Running job whose project no longer exists — recovery would
    // re-run it and fail at max_attempts even though its output is complete.
    let pending_deletes: Arc<Mutex<Vec<BatchJob>>> = Arc::new(Mutex::new(Vec::new()));
    let max_attempts = max_attempts.max(1);
    let workers = workers.max(1);
    let factory = Arc::new(runner_factory);

    let mut threads = Vec::new();
    for _wid in 0..workers {
        let state = state.clone();
        let factory = factory.clone();
        let autosave = autosave.clone();
        let fatal = fatal.clone();
        let fatal_msg = fatal_msg.clone();
        let pending_deletes = pending_deletes.clone();
        threads.push(std::thread::spawn(move || {
            let mut runner = factory();
            loop {
                if let Some(msg) = autosave.error_message() {
                    fatal.store(true, std::sync::atomic::Ordering::SeqCst);
                    *fatal_msg.lock().unwrap() = Some(msg);
                    return;
                }
                if fatal.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                // Claim next job deterministically (state lock only).
                let (idx, job, out_dir, attempt, started_at) = {
                    let mut st = state.lock().unwrap();

                    // Prefer Pending over Failed retries.
                    let mut pick: Option<usize> = None;
                    for (i, js) in st.jobs.iter().enumerate() {
                        if js.status == JobStatus::Pending && js.attempts < max_attempts {
                            pick = Some(i);
                            break;
                        }
                    }
                    if pick.is_none() {
                        for (i, js) in st.jobs.iter().enumerate() {
                            if js.status == JobStatus::Failed && js.attempts < max_attempts {
                                pick = Some(i);
                                break;
                            }
                        }
                    }

                    let Some(idx) = pick else {
                        return;
                    };

                    st.jobs[idx].status = JobStatus::Running;
                    st.jobs[idx].attempts = st.jobs[idx].attempts.saturating_add(1);
                    st.jobs[idx].started_at = now_rfc3339_utc();
                    st.jobs[idx].finished_at = None;
                    st.jobs[idx].last_error = None;
                    st.jobs[idx].last_error_code = None;

                    let attempt = st.jobs[idx].attempts;
                    let started_at = st.jobs[idx].started_at.clone();
                    let job = st.jobs[idx].job.clone();
                    let out_dir = job.output_dir.clone();
                    // Enqueue while holding the state lock: releasing it before
                    // sending lets a slower worker overwrite newer progress.
                    // Sending to this unbounded channel performs no disk I/O.
                    autosave.request_save(st.clone());
                    (idx, job, out_dir, attempt, started_at)
                };

                // Best-effort per-job report + log (outside the state lock).
                write_batch_job_report(
                    &out_dir,
                    &BatchJobReportV1 {
                        version: 1,
                        job_id: job.id.clone(),
                        job_name: job.name.clone(),
                        project_path: job.project_path.display().to_string(),
                        output_dir: out_dir.display().to_string(),
                        status: "running".to_string(),
                        attempt,
                        max_attempts,
                        started_at: started_at.clone(),
                        finished_at: None,
                        last_error: None,
                        error_code: None,
                        engine_report: engine_report_rel_if_present(&out_dir),
                    },
                );
                if let Ok(line) = serde_json::to_string(&JobLogEvent {
                    kind: "state",
                    job_index: idx,
                    status: "running",
                    attempt,
                    message: None,
                    timestamp: started_at.as_deref(),
                }) {
                    append_job_log(&out_dir, &line);
                }
                if let Some(msg) = autosave.error_message() {
                    fatal.store(true, std::sync::atomic::Ordering::SeqCst);
                    *fatal_msg.lock().unwrap() = Some(msg);
                    return;
                }

                let res = runner.run(&job);
                let (out_dir, attempt, started_at, finished_at, status, msg, fatal_now) = {
                    let mut st = state.lock().unwrap();
                    let out_dir = st.jobs[idx].job.output_dir.clone();
                    st.jobs[idx].finished_at = now_rfc3339_utc();
                    let finished_at = st.jobs[idx].finished_at.clone();

                    let (status, msg) = match res {
                        Ok(()) => {
                            st.jobs[idx].status = JobStatus::Done;
                            st.jobs[idx].last_error = None;
                            st.jobs[idx].last_error_code = None;
                            ("done", None)
                        }
                        Err(e) => {
                            st.jobs[idx].status = JobStatus::Failed;
                            let class = classify_job_error(&e);
                            let msg = format!("{e:#}");
                            st.jobs[idx].last_error = Some(msg.clone());
                            st.jobs[idx].last_error_code = Some(class.code.clone());
                            if class.fatal {
                                fatal.store(true, std::sync::atomic::Ordering::SeqCst);
                                *fatal_msg.lock().unwrap() = Some(msg.clone());
                            }
                            ("failed", Some(msg))
                        }
                    };

                    autosave.request_save(st.clone());
                    (
                        out_dir,
                        st.jobs[idx].attempts,
                        st.jobs[idx].started_at.clone(),
                        finished_at,
                        status.to_string(),
                        msg,
                        fatal.load(std::sync::atomic::Ordering::SeqCst),
                    )
                };

                // per-job hint (`delete_project_after`):
                // success-only, DEFERRED to the end of the run (see
                // pending_deletes above) so the Done status is durably
                // persisted first. Failures and provenance refusals warn;
                // they never retroactively fail the job or change the batch
                // exit code.
                if status == "done" {
                    pending_deletes.lock().unwrap().push(job.clone());
                }

                // Best-effort report/log (outside the state lock). The error code
                // recorded on the job state is authoritative.
                let (last_error, error_code) = {
                    let st_code = state.lock().unwrap();
                    let recorded = st_code.jobs[idx].last_error_code.clone();
                    let last = st_code.jobs[idx].last_error.clone();
                    (last, recorded)
                };
                write_batch_job_report(
                    &out_dir,
                    &BatchJobReportV1 {
                        version: 1,
                        job_id: job.id.clone(),
                        job_name: job.name.clone(),
                        project_path: job.project_path.display().to_string(),
                        output_dir: out_dir.display().to_string(),
                        status: status.clone(),
                        attempt,
                        max_attempts,
                        started_at,
                        finished_at: finished_at.clone(),
                        last_error,
                        error_code: error_code.clone(),
                        engine_report: engine_report_rel_if_present(&out_dir),
                    },
                );
                if let Ok(line) = serde_json::to_string(&JobLogEvent {
                    kind: "state",
                    job_index: idx,
                    status: status.as_str(),
                    attempt,
                    message: msg.as_deref(),
                    timestamp: finished_at.as_deref(),
                }) {
                    append_job_log(&out_dir, &line);
                }
                if let Some(msg) = autosave.error_message() {
                    fatal.store(true, std::sync::atomic::Ordering::SeqCst);
                    *fatal_msg.lock().unwrap() = Some(msg);
                    return;
                }

                if fatal_now {
                    return;
                }
            }
        }));
    }
    for t in threads {
        if t.join().is_err() {
            fatal.store(true, std::sync::atomic::Ordering::SeqCst);
            *fatal_msg.lock().unwrap() =
                Some("batch worker panicked; incomplete jobs can be resumed".to_string());
        }
    }

    let out = state.lock().unwrap().clone();
    autosave.request_save(out.clone());
    autosaver.shutdown()?;
    if let Some(msg) = autosave.error_message() {
        anyhow::bail!(msg);
    }
    if let Some(msg) = fatal_msg.lock().unwrap().clone() {
        anyhow::bail!(msg);
    }
    // The final synchronous save has landed: the Done statuses are on disk,
    // so the deferred project deletions can no longer orphan a persisted job.
    for job in pending_deletes.lock().unwrap().drain(..) {
        let outcome = delete_after::maybe_delete_project_after(&job);
        delete_after::warn_on_delete_project_after(&job, &outcome);
    }
    Ok(out)
}

pub trait JobRunner {
    fn run(&mut self, job: &BatchJob) -> anyhow::Result<()>;
}

/// Classification of a failed batch job: an error code plus whether the failure
/// is fatal to the whole batch run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobErrorClass {
    pub code: String,
    pub fatal: bool,
}

/// Classify a job failure.
///
/// Fatal classes (the whole run aborts) are:
/// - structured cancellation (`panobella_core::Error::Cancelled`), and
/// - stable sentinel codes emitted by pinned external tools
///   (`E_CANCELLED`, `E_CACHE_LOCKED`).
///
/// Free-form error text that merely *contains* the word "cancelled" (external
/// hook output, enblend stderr, ...) is recorded as `E_JOB_FAILED` and does not
/// abort the batch; the job itself is retried like any other failure.
fn classify_job_error(e: &anyhow::Error) -> JobErrorClass {
    let is_core_cancelled = e.chain().any(|cause| {
        cause
            .downcast_ref::<panobella_core::Error>()
            .is_some_and(|ce| matches!(ce, panobella_core::Error::Cancelled))
    });
    if is_core_cancelled {
        return JobErrorClass {
            code: "E_CANCELLED".to_string(),
            fatal: true,
        };
    }
    let msg = format!("{e:#}");
    if msg.contains("E_CACHE_LOCKED") {
        return JobErrorClass {
            code: "E_CACHE_LOCKED".to_string(),
            fatal: true,
        };
    }
    if msg.contains("E_CANCELLED") {
        return JobErrorClass {
            code: "E_CANCELLED".to_string(),
            fatal: true,
        };
    }
    JobErrorClass {
        code: "E_JOB_FAILED".to_string(),
        fatal: false,
    }
}

/// Crash recovery: a persisted `Running` job means the process died between
/// claiming the job and recording its completion. Reset it to `Pending` and
/// give back the attempt it consumed, so a job can never be marked `Failed`
/// without its final attempt having actually executed.
fn recover_interrupted_runs(state: &mut BatchState) {
    for j in &mut state.jobs {
        if j.status == JobStatus::Running {
            j.status = JobStatus::Pending;
            j.attempts = j.attempts.saturating_sub(1);
            j.started_at = None;
            j.finished_at = None;
            j.last_error = None;
            j.last_error_code = None;
        }
    }
}

/// Load the persisted state at `state_path` for a resume run.
///
/// On recovery (tmp/bak snapshots) the recovery note is logged. If the file
/// cannot be parsed at all, it is backed up as `<state>.corrupt` and the
/// caller's in-memory snapshot is used instead of silently discarding the
/// on-disk truth.
fn load_state_for_resume(state_path: &Path, fallback: BatchState) -> anyhow::Result<BatchState> {
    match load_state_detailed(state_path) {
        Ok(loaded) => {
            if let Some(note) = loaded.recovery_note.as_deref() {
                tracing::warn!("batch state recovery: {note}");
            }
            Ok(loaded.state)
        }
        Err(e) => {
            let backup = state_path.with_extension("corrupt");
            match std::fs::copy(state_path, &backup) {
                Ok(_) => tracing::error!(
                    "batch state {} is unreadable ({e:#}); corrupt copy saved to {};                      continuing from the in-memory snapshot",
                    state_path.display(),
                    backup.display()
                ),
                Err(backup_err) => tracing::error!(
                    "batch state {} is unreadable ({e:#}); backup to {} failed: {backup_err};                      continuing from the in-memory snapshot",
                    state_path.display(),
                    backup.display()
                ),
            }
            Ok(fallback)
        }
    }
}

pub fn load_state_detailed(path: &Path) -> anyhow::Result<LoadedBatchState> {
    #[derive(Clone)]
    struct ParsedCandidate {
        recovery_source: Option<BatchStateRecoverySource>,
        candidate_path: PathBuf,
        modified: Option<SystemTime>,
        state: BatchState,
    }

    fn parse(bytes: &[u8], label: &str) -> anyhow::Result<BatchState> {
        let mut st: BatchState = serde_json::from_slice(bytes)
            .with_context(|| format!("parse batch state ({label})"))?;
        match st.version {
            0 | 1 => {
                st.normalize_for_save();
                Ok(st)
            }
            other => anyhow::bail!("unsupported batch state version {other}"),
        }
    }

    fn load_candidate(
        candidate_path: &Path,
        label: &'static str,
        recovery_source: Option<BatchStateRecoverySource>,
    ) -> Option<anyhow::Result<ParsedCandidate>> {
        if !candidate_path.is_file() {
            return None;
        }
        Some((|| -> anyhow::Result<ParsedCandidate> {
            let bytes = std::fs::read(candidate_path)
                .with_context(|| format!("read batch state {}", candidate_path.display()))?;
            let state = parse(&bytes, label)?;
            let modified = std::fs::metadata(candidate_path)
                .ok()
                .and_then(|meta| meta.modified().ok());
            Ok(ParsedCandidate {
                recovery_source,
                candidate_path: candidate_path.to_path_buf(),
                modified,
                state,
            })
        })())
    }

    let tmp_path = path.with_extension("tmp");
    let bak_path = path.with_extension("bak");

    let primary = load_candidate(path, "primary", None).transpose();
    let primary_err = primary.as_ref().err().map(|e| format!("{e:#}"));
    let primary_ok = primary.ok().flatten();
    let tmp_ok = load_candidate(&tmp_path, "tmp", Some(BatchStateRecoverySource::Temp))
        .transpose()
        .ok()
        .flatten();
    let bak_ok = load_candidate(&bak_path, "bak", Some(BatchStateRecoverySource::Backup))
        .transpose()
        .ok()
        .flatten();

    if let Some(primary_ok) = primary_ok.as_ref() {
        let newer_temp = tmp_ok.clone().filter(|candidate| {
            candidate
                .modified
                .zip(primary_ok.modified)
                .map(|(cand, prim)| cand >= prim)
                .unwrap_or(false)
        });
        if let Some(candidate) = newer_temp {
            let source = candidate.recovery_source.expect("recovery source");
            return Ok(LoadedBatchState {
                state: candidate.state,
                recovered_from: Some(source),
                recovery_note: Some(format!(
                    "Recovered newer {} batch-state snapshot from {} after an interrupted save.",
                    source.label(),
                    candidate.candidate_path.display()
                )),
            });
        }
        return Ok(LoadedBatchState {
            state: primary_ok.state.clone(),
            recovered_from: None,
            recovery_note: None,
        });
    }

    let recovered = [tmp_ok, bak_ok]
        .into_iter()
        .flatten()
        .max_by_key(|candidate| candidate.modified);
    if let Some(candidate) = recovered {
        let source = candidate.recovery_source.expect("recovery source");
        return Ok(LoadedBatchState {
            state: candidate.state,
            recovered_from: Some(source),
            recovery_note: Some(format!(
                "Recovered batch state from {} {} because the primary file could not be read cleanly.",
                source.label(),
                candidate.candidate_path.display()
            )),
        });
    }

    if let Some(err) = primary_err {
        anyhow::bail!(
            "{err}\nbatch state {} may be corrupt or partially written; if present, try recovering from {} or {}",
            path.display(),
            tmp_path.display(),
            bak_path.display()
        );
    }

    Err(std::fs::read(path)
        .with_context(|| format!("read batch state {}", path.display()))
        .err()
        .unwrap())
}

pub fn load_state(path: &Path) -> anyhow::Result<BatchState> {
    Ok(load_state_detailed(path)?.state)
}

pub fn save_state_atomic(path: &Path, state: &BatchState) -> anyhow::Result<()> {
    let mut cloned = state.clone();
    cloned.normalize_for_save();
    validate_batch_state(&cloned)?;

    let bytes = serde_json::to_vec_pretty(&cloned).context("serialize batch state")?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &bytes).with_context(|| format!("write {}", tmp.display()))?;

    // Best-effort rolling single backup for crash recovery.
    if path.is_file() {
        let bak = path.with_extension("bak");
        let _ = std::fs::copy(path, &bak);
    }

    // Use the platform's replacement primitive. Never delete the previous
    // snapshot before a replacement that can still fail.
    panobella_project::project_fs::atomic_replace_file(&tmp, path)
        .with_context(|| format!("commit {}", path.display()))?;
    Ok(())
}

fn validate_batch_state(state: &BatchState) -> anyhow::Result<()> {
    use std::collections::BTreeSet;
    anyhow::ensure!(
        state.version == 1,
        "batch state version must be 1 when saving"
    );
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for (i, js) in state.jobs.iter().enumerate() {
        let id = js.job.id.trim();
        anyhow::ensure!(!id.is_empty(), "job[{i}] is missing id");
        anyhow::ensure!(seen.insert(id), "duplicate job id '{id}'");
    }
    Ok(())
}

fn sha256_hex(s: &str) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

fn canonicalize_path_for_id(path: &Path) -> String {
    canonicalize_path_string_for_id(&path.to_string_lossy())
}

/// v2 path canonicalization: resolve through the filesystem first so
/// symlinked/aliased paths derive the same identity. Falls back to the v1
/// string normalization for paths that cannot be canonicalized (e.g. do not
/// exist yet).
fn canonicalize_path_for_id_v2(path: &Path) -> String {
    let best = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canonicalize_path_string_for_id(&best.to_string_lossy())
}

fn canonicalize_path_string_for_id(path: &str) -> String {
    // Deterministic, cross-platform-ish path normalization for job identities.
    //
    // Rules:
    // - convert `\\` to `/`
    // - collapse repeated separators
    // - remove `.` components
    // - resolve `..` components when possible
    // - lower-case Windows drive letter if present (e.g. `C:` -> `c:`)
    let mut s = path.trim().replace('\\', "/");
    while s.contains("//") {
        s = s.replace("//", "/");
    }

    let (prefix, rest, absolute) =
        if s.len() >= 2 && s.as_bytes()[1] == b':' && s.as_bytes()[0].is_ascii_alphabetic() {
            // Windows drive path: `C:` or `C:/...`
            let drive = s[..2].to_ascii_lowercase();
            let rest = s[2..].trim_start_matches('/').to_string();
            (drive, rest, true)
        } else if s.starts_with('/') {
            (String::new(), s.trim_start_matches('/').to_string(), true)
        } else {
            (String::new(), s, false)
        };

    let mut stack: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if let Some(last) = stack.last() {
                if *last != ".." {
                    stack.pop();
                    continue;
                }
            }
            if !absolute {
                stack.push("..");
            }
            continue;
        }
        stack.push(part);
    }
    let joined = stack.join("/");
    if absolute {
        if prefix.is_empty() {
            format!("/{joined}")
        } else if joined.is_empty() {
            prefix
        } else {
            format!("{prefix}/{joined}")
        }
    } else {
        if joined.is_empty() {
            ".".to_string()
        } else {
            joined
        }
    }
}

fn derive_job_id_v1(job: &BatchJob) -> String {
    // v1 job identity is derived from a canonicalized template ref + canonicalized inputs.
    // If those are missing (legacy state files), fall back to paths we have.
    let parts = derive_job_identity_parts(job, /*fs_canonicalize*/ false);
    // kept: part of stored fingerprints (the old name is part of the value).
    sha256_hex(&format!("aurastitch:batch_job:v1:{}", parts.join("\n")))
}

/// v2 job identity: identical inputs to v1 but every path is resolved through
/// the filesystem before string canonicalization, so the same job reached via
/// a symlink or `..` alias derives the same id. Non-existent paths fall back
/// to v1's string-only normalization.
fn derive_job_id_v2(job: &BatchJob) -> String {
    let parts = derive_job_identity_parts(job, /*fs_canonicalize*/ true);
    // kept: part of stored fingerprints (the old name is part of the value).
    sha256_hex(&format!("aurastitch:batch_job:v2:{}", parts.join("\n")))
}

fn derive_job_identity_parts(job: &BatchJob, fs_canonicalize: bool) -> Vec<String> {
    let canon = |p: &Path| {
        if fs_canonicalize {
            canonicalize_path_for_id_v2(p)
        } else {
            canonicalize_path_for_id(p)
        }
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = &job.template_path {
        parts.push(format!("template={}", canon(t)));
    }
    if !job.inputs.is_empty() {
        let mut inputs: Vec<String> = job.inputs.iter().map(|p| canon(p.as_path())).collect();
        inputs.sort();
        inputs.dedup();
        for p in inputs {
            parts.push(format!("input={p}"));
        }
    }
    if let Some(name) = &job.output_name {
        parts.push(format!("output_name={name}"));
    }
    if parts.is_empty() {
        parts.push(format!("project={}", canon(&job.project_path)));
        if !job.output_dir.as_os_str().is_empty() {
            parts.push(format!("out={}", canon(&job.output_dir)));
        }
    }
    parts
}

fn derive_job_name_fallback(job: &BatchJob) -> String {
    if !job.name.trim().is_empty() {
        return job.name.trim().to_string();
    }
    if let Some(n) = job
        .output_dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
    {
        return n.to_string();
    }
    if let Some(n) = job
        .project_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
    {
        return n.to_string();
    }
    if !job.id.trim().is_empty() {
        return job.id.chars().take(12).collect();
    }
    "job".to_string()
}

pub fn run_batch(
    state_path: &Path,
    state: BatchState,
    runner: &mut dyn JobRunner,
    max_attempts: u32,
) -> anyhow::Result<BatchState> {
    run_batch_with_save_fn(
        state_path,
        state,
        runner,
        max_attempts,
        std::sync::Arc::new(save_state_atomic),
    )
}

fn run_batch_with_save_fn(
    state_path: &Path,
    mut state: BatchState,
    runner: &mut dyn JobRunner,
    max_attempts: u32,
    save_fn: BatchStateSaveFn,
) -> anyhow::Result<BatchState> {
    let _state_lock = acquire_batch_state_lock(state_path)?;
    if state_path.is_file() {
        state = load_state_for_resume(state_path, state)?;
    }

    // Crash recovery: same semantics as the multi-worker runner — a persisted
    // `Running` job gets its attempt back and re-runs instead of being failed.
    recover_interrupted_runs(&mut state);

    // Ensure the initial normalized state exists on disk (crash recovery anchor).
    (save_fn)(state_path, &state)?;
    let autosaver = BackgroundAutosaver::new(state_path.to_path_buf(), save_fn);
    let autosave = autosaver.handle();

    // Deferred `delete_project_after` intents (see the worker-path comment):
    // executed only after the final synchronous save below.
    let mut deferred_deletes: Vec<BatchJob> = Vec::new();
    for idx in 0..state.jobs.len() {
        if let Some(msg) = autosave.error_message() {
            let _ = autosaver.shutdown();
            anyhow::bail!(msg);
        }
        let status = state.jobs[idx].status;
        if matches!(status, JobStatus::Done) {
            continue;
        }
        let attempts = state.jobs[idx].attempts;
        if attempts >= max_attempts.max(1) {
            state.jobs[idx].status = JobStatus::Failed;
            continue;
        }

        state.jobs[idx].status = JobStatus::Running;
        state.jobs[idx].attempts = attempts + 1;
        state.jobs[idx].started_at = now_rfc3339_utc();
        state.jobs[idx].finished_at = None;
        state.jobs[idx].last_error = None;
        state.jobs[idx].last_error_code = None;
        let out_dir = state.jobs[idx].job.output_dir.clone();
        write_batch_job_report(
            &out_dir,
            &BatchJobReportV1 {
                version: 1,
                job_id: state.jobs[idx].job.id.clone(),
                job_name: state.jobs[idx].job.name.clone(),
                project_path: state.jobs[idx].job.project_path.display().to_string(),
                output_dir: out_dir.display().to_string(),
                status: "running".to_string(),
                attempt: state.jobs[idx].attempts,
                max_attempts,
                started_at: state.jobs[idx].started_at.clone(),
                finished_at: None,
                last_error: None,
                error_code: None,
                engine_report: engine_report_rel_if_present(&out_dir),
            },
        );
        autosave.request_save(state.clone());
        if let Some(msg) = autosave.error_message() {
            let _ = autosaver.shutdown();
            anyhow::bail!(msg);
        }
        // Per-job log (read by batch_job_read_log): mirror the worker path so
        // single-threaded runs surface start/completion events in the UI too.
        if let Ok(line) = serde_json::to_string(&JobLogEvent {
            kind: "state",
            job_index: idx,
            status: "running",
            attempt: state.jobs[idx].attempts,
            message: None,
            timestamp: state.jobs[idx].started_at.as_deref(),
        }) {
            append_job_log(&out_dir, &line);
        }

        let job = state.jobs[idx].job.clone();
        let res = runner.run(&job);
        state.jobs[idx].finished_at = now_rfc3339_utc();
        match res {
            Ok(()) => {
                state.jobs[idx].status = JobStatus::Done;
                state.jobs[idx].last_error = None;
                state.jobs[idx].last_error_code = None;
                let out_dir = state.jobs[idx].job.output_dir.clone();
                write_batch_job_report(
                    &out_dir,
                    &BatchJobReportV1 {
                        version: 1,
                        job_id: state.jobs[idx].job.id.clone(),
                        job_name: state.jobs[idx].job.name.clone(),
                        project_path: state.jobs[idx].job.project_path.display().to_string(),
                        output_dir: out_dir.display().to_string(),
                        status: "done".to_string(),
                        attempt: state.jobs[idx].attempts,
                        max_attempts,
                        started_at: state.jobs[idx].started_at.clone(),
                        finished_at: state.jobs[idx].finished_at.clone(),
                        last_error: None,
                        error_code: None,
                        engine_report: engine_report_rel_if_present(&out_dir),
                    },
                );
                // per-job hint (`delete_project_after`):
                // success-only, DEFERRED to the end of the run (after the
                // final synchronous save) so a crash can never leave a
                // persisted Running job whose project file is already gone.
                deferred_deletes.push(job.clone());
            }
            Err(e) => {
                let class = classify_job_error(&e);
                let msg = format!("{e:#}");
                let code = class.code.clone();
                let is_fatal = class.fatal;

                state.jobs[idx].status = JobStatus::Failed;
                state.jobs[idx].last_error = Some(msg.clone());
                state.jobs[idx].last_error_code = Some(code.clone());
                let out_dir = state.jobs[idx].job.output_dir.clone();
                write_batch_job_report(
                    &out_dir,
                    &BatchJobReportV1 {
                        version: 1,
                        job_id: state.jobs[idx].job.id.clone(),
                        job_name: state.jobs[idx].job.name.clone(),
                        project_path: state.jobs[idx].job.project_path.display().to_string(),
                        output_dir: out_dir.display().to_string(),
                        status: "failed".to_string(),
                        attempt: state.jobs[idx].attempts,
                        max_attempts,
                        started_at: state.jobs[idx].started_at.clone(),
                        finished_at: state.jobs[idx].finished_at.clone(),
                        last_error: Some(msg),
                        error_code: Some(code.to_string()),
                        engine_report: engine_report_rel_if_present(&out_dir),
                    },
                );

                if is_fatal {
                    autosave.request_save(state.clone());
                    let _ = autosaver.shutdown();
                    return Err(e);
                }
            }
        }
        // Per-job completion event (read by batch_job_read_log); status and
        // error are final here.
        let status_str = match state.jobs[idx].status {
            JobStatus::Done => "done",
            JobStatus::Failed => "failed",
            JobStatus::Running => "running",
            JobStatus::Pending => "pending",
        };
        if let Ok(line) = serde_json::to_string(&JobLogEvent {
            kind: "state",
            job_index: idx,
            status: status_str,
            attempt: state.jobs[idx].attempts,
            message: state.jobs[idx].last_error.as_deref(),
            timestamp: state.jobs[idx].finished_at.as_deref(),
        }) {
            append_job_log(&out_dir, &line);
        }
        autosave.request_save(state.clone());
        if let Some(msg) = autosave.error_message() {
            let _ = autosaver.shutdown();
            anyhow::bail!(msg);
        }
    }
    autosave.request_save(state.clone());
    autosaver.shutdown()?;
    if let Some(msg) = autosave.error_message() {
        anyhow::bail!(msg);
    }
    // Done statuses are durably on disk — execute the deferred deletions.
    for job in deferred_deletes.drain(..) {
        let outcome = delete_after::maybe_delete_project_after(&job);
        delete_after::warn_on_delete_project_after(&job, &outcome);
    }
    Ok(state)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppendJobsReport {
    pub added: usize,
    /// Jobs skipped because the job id already exists in the destination.
    pub duplicates: Vec<String>,
    /// Jobs skipped because they appear to be the same job (identity match) with a different id.
    pub duplicate_identities: Vec<DuplicateIdentityRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergePolicy {
    /// Keep the destination job when a conflicting id is encountered.
    Keep,
    /// Replace the destination job with the source job when a conflicting id is encountered.
    Replace,
    /// Skip the source job when a conflicting id is encountered.
    Skip,
}

impl MergePolicy {
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "keep" => Ok(Self::Keep),
            "replace" => Ok(Self::Replace),
            "skip" => Ok(Self::Skip),
            other => {
                anyhow::bail!("unsupported merge policy '{other}' (supported: keep|replace|skip)")
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeReport {
    pub added: usize,
    /// Jobs skipped because the job id already exists in the destination.
    #[serde(default)]
    pub duplicate_ids: Vec<String>,
    /// Jobs skipped because they appear to be the same job (identity match) with a different id.
    #[serde(default)]
    pub duplicate_identities: Vec<DuplicateIdentityRecord>,
    /// Conflicts where the same id exists but the job spec differs.
    #[serde(default)]
    pub conflicts: Vec<MergeConflictRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateIdentityRecord {
    pub identity: String,
    pub existing_id: String,
    pub incoming_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeConflictRecord {
    pub job_id: String,
    pub policy: MergePolicy,
}

impl BatchState {
    /// Append jobs from another batch list.
    ///
    /// Determinism:
    /// - Existing job order is preserved.
    /// - Newly-added jobs are appended in `other.jobs` order.
    pub fn append_from(&mut self, other: &BatchState) -> AppendJobsReport {
        let mut jobs: Vec<BatchJob> = Vec::with_capacity(other.jobs.len());
        for js in &other.jobs {
            jobs.push(js.job.clone());
        }
        add_jobs_dedup(self, jobs)
    }

    /// Merge another batch list into this list.
    ///
    /// - Duplicate identities (same semantic job) are detected and skipped.
    /// - Conflicting ids are resolved by `policy`.
    /// - No merge ever rewrites job ids.
    pub fn merge_from(&mut self, other: &BatchState, policy: MergePolicy) -> MergeReport {
        self.normalize_for_save();
        let mut report = MergeReport::default();

        use std::collections::BTreeMap;
        let mut id_to_idx: BTreeMap<String, usize> = BTreeMap::new();
        let mut identity_to_id: BTreeMap<String, String> = BTreeMap::new();
        for (i, js) in self.jobs.iter().enumerate() {
            id_to_idx.insert(js.job.id.clone(), i);
            for identity in derive_job_identity_keys(&js.job) {
                identity_to_id.insert(identity, js.job.id.clone());
            }
        }

        for incoming in &other.jobs {
            let mut inc = incoming.clone();
            if inc.job.id.trim().is_empty() {
                inc.job.id = derive_job_id_v2(&inc.job);
            }
            if inc.job.name.trim().is_empty() {
                inc.job.name = derive_job_name_fallback(&inc.job);
            }
            let inc_keys = derive_job_identity_keys(&inc.job);
            let matched_identity = inc_keys.iter().find_map(|k| {
                identity_to_id
                    .get(k)
                    .map(|existing_id| (k.clone(), existing_id.clone()))
            });
            if let Some((identity, existing_id)) = matched_identity {
                if existing_id != inc.job.id {
                    report.duplicate_identities.push(DuplicateIdentityRecord {
                        identity,
                        existing_id,
                        incoming_id: inc.job.id.clone(),
                    });
                    continue;
                }
            }

            if let Some(&idx) = id_to_idx.get(&inc.job.id) {
                if self.jobs[idx].job == inc.job {
                    // Merge progress deterministically (keep the more-advanced job state).
                    merge_job_state_progress(&mut self.jobs[idx], &inc);
                    report.duplicate_ids.push(inc.job.id.clone());
                    continue;
                }
                report.conflicts.push(MergeConflictRecord {
                    job_id: inc.job.id.clone(),
                    policy,
                });
                match policy {
                    MergePolicy::Keep => {}
                    MergePolicy::Replace => {
                        self.jobs[idx] = inc.clone();
                    }
                    MergePolicy::Skip => {}
                }
                continue;
            }

            // New job.
            let idx = self.jobs.len();
            id_to_idx.insert(inc.job.id.clone(), idx);
            for k in inc_keys {
                identity_to_id.insert(k, inc.job.id.clone());
            }
            self.jobs.push(inc);
            report.added += 1;
        }
        self.normalize_for_save();
        report
    }

    pub fn remove_job_by_id(&mut self, job_id: &str) -> bool {
        let before = self.jobs.len();
        self.jobs.retain(|js| js.job.id != job_id);
        before != self.jobs.len()
    }

    pub fn reorder_jobs_by_id(&mut self, ordered_ids: &[String]) -> anyhow::Result<()> {
        anyhow::ensure!(
            ordered_ids.len() == self.jobs.len(),
            "reorder requires exactly {} ids (got {})",
            self.jobs.len(),
            ordered_ids.len()
        );
        use std::collections::BTreeMap;
        let mut map: BTreeMap<String, JobState> = BTreeMap::new();
        for js in self.jobs.drain(..) {
            map.insert(js.job.id.clone(), js);
        }
        let mut out: Vec<JobState> = Vec::with_capacity(ordered_ids.len());
        for id in ordered_ids {
            let Some(js) = map.remove(id.as_str()) else {
                anyhow::bail!("unknown job id '{id}' in reorder list");
            };
            out.push(js);
        }
        anyhow::ensure!(map.is_empty(), "reorder list did not include all jobs");
        self.jobs = out;
        Ok(())
    }
}

/// All identity keys a job may match under: the legacy v1 derivation and the
/// current v2 (fs-canonicalized) derivation. Dedup checks consider both so
/// state files written before v2 keep deduplicating against new jobs.
fn derive_job_identity_keys(job: &BatchJob) -> Vec<String> {
    let mut keys = Vec::with_capacity(2);
    if job.template_path.is_some() || !job.inputs.is_empty() || job.output_name.is_some() {
        keys.push(derive_job_id_v1(job));
        keys.push(derive_job_id_v2(job));
    } else {
        keys.push(format!(
            "project:{}",
            canonicalize_path_for_id(&job.project_path)
        ));
        keys.push(format!(
            "project:{}",
            canonicalize_path_for_id_v2(&job.project_path)
        ));
    }
    keys.sort();
    keys.dedup();
    keys
}

fn merge_job_state_progress(dst: &mut JobState, src: &JobState) {
    fn rank(s: JobStatus) -> u8 {
        match s {
            JobStatus::Pending => 0,
            JobStatus::Running => 1,
            JobStatus::Failed => 2,
            JobStatus::Done => 3,
        }
    }

    let dst_key = (
        rank(dst.status),
        dst.attempts,
        dst.finished_at.clone().unwrap_or_default(),
        dst.started_at.clone().unwrap_or_default(),
    );
    let src_key = (
        rank(src.status),
        src.attempts,
        src.finished_at.clone().unwrap_or_default(),
        src.started_at.clone().unwrap_or_default(),
    );
    if src_key > dst_key {
        dst.status = src.status;
        dst.attempts = src.attempts;
        dst.last_error = src.last_error.clone();
        dst.last_error_code = src.last_error_code.clone();
        dst.started_at = src.started_at.clone();
        dst.finished_at = src.finished_at.clone();
    }
}

pub fn add_jobs_dedup(state: &mut BatchState, mut jobs: Vec<BatchJob>) -> AppendJobsReport {
    use std::collections::{BTreeMap, BTreeSet};

    state.normalize_for_save();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut identity_to_id: BTreeMap<String, String> = BTreeMap::new();
    for js in &state.jobs {
        let key = if js.job.id.trim().is_empty() {
            derive_job_id_v2(&js.job)
        } else {
            js.job.id.clone()
        };
        seen.insert(key);
        for identity in derive_job_identity_keys(&js.job) {
            identity_to_id.insert(identity, js.job.id.clone());
        }
    }

    let mut out = AppendJobsReport::default();
    for mut j in jobs.drain(..) {
        let key = if j.id.trim().is_empty() {
            derive_job_id_v2(&j)
        } else {
            j.id.clone()
        };
        let inc_keys = derive_job_identity_keys(&j);
        let matched_identity = inc_keys.iter().find_map(|k| {
            identity_to_id
                .get(k)
                .map(|existing_id| (k.clone(), existing_id.clone()))
        });
        if let Some((identity, existing_id)) = matched_identity {
            if existing_id != key {
                out.duplicate_identities.push(DuplicateIdentityRecord {
                    identity,
                    existing_id,
                    incoming_id: key,
                });
                continue;
            }
        }
        if seen.contains(&key) {
            out.duplicates.push(key);
            continue;
        }
        seen.insert(key.clone());
        for identity in inc_keys {
            identity_to_id.insert(identity, key.clone());
        }
        j.id = key.clone();
        state.jobs.push(JobState {
            job: j,
            status: JobStatus::Pending,
            attempts: 0,
            last_error: None,
            last_error_code: None,
            started_at: None,
            finished_at: None,
        });
        out.added += 1;
    }
    out
}

pub mod delete_after;
pub mod grouping;
pub mod output;
pub mod temp_copy_reclaim;
pub mod watch;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex, OnceLock};

    fn test_env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
    }

    struct FlakyRunner {
        fail_once: bool,
        ran: u32,
    }

    #[test]
    fn job_id_v2_resolves_symlink_aliases_to_one_identity() {
        #[cfg(unix)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let real_dir = tmp.path().join("real");
            let link_dir = tmp.path().join("link");
            std::fs::create_dir_all(real_dir.join("out")).unwrap();
            for f in ["project.json", "t.json", "a.jpg", "b.jpg"] {
                std::fs::write(real_dir.join(f), b"x").unwrap();
            }
            std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();

            let mk = |dir: &Path| BatchJob {
                id: String::new(),
                name: String::new(),
                project_path: dir.join("project.json"),
                output_dir: dir.join("out"),
                template_path: Some(dir.join("t.json")),
                inputs: vec![dir.join("a.jpg"), dir.join("b.jpg")],
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            };
            let via_real = mk(&real_dir);
            let via_link = mk(&link_dir);

            // v1 (string canonicalization) sees two different jobs.
            assert_ne!(derive_job_id_v1(&via_real), derive_job_id_v1(&via_link));
            // v2 (fs canonicalization) collapses the alias to one identity,
            // and the identity key spaces overlap on the v2 key.
            assert_eq!(derive_job_id_v2(&via_real), derive_job_id_v2(&via_link));
            let keys_real = derive_job_identity_keys(&via_real);
            let keys_link = derive_job_identity_keys(&via_link);
            assert!(keys_real.iter().any(|k| keys_link.contains(k)));
        }
    }

    #[test]
    fn append_dedups_legacy_v1_jobs_against_v2_derived_incoming() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let job_dir = tmp.path().join("job");
        std::fs::create_dir_all(&job_dir).unwrap();
        for f in ["project.json", "t.json", "a.jpg", "b.jpg"] {
            std::fs::write(job_dir.join(f), b"x").unwrap();
        }
        let mk = || BatchJob {
            id: String::new(),
            name: "job".to_string(),
            project_path: job_dir.join("project.json"),
            output_dir: job_dir.join("out"),
            template_path: Some(job_dir.join("t.json")),
            inputs: vec![job_dir.join("a.jpg"), job_dir.join("b.jpg")],
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        };

        // Legacy state: the job carries its v1-derived id (pre-v2 state files).
        let mut legacy = mk();
        legacy.id = derive_job_id_v1(&legacy);
        let mut state = BatchState::new(vec![legacy]);

        // The same job arrives via append with no id (new v2 derivation).
        let report = add_jobs_dedup(&mut state, vec![mk()]);
        assert_eq!(report.added, 0, "identical job must dedup across id eras");
        assert_eq!(report.duplicate_identities.len(), 1);
        assert_eq!(state.jobs.len(), 1);
    }

    #[test]
    fn normalize_for_save_keeps_existing_ids_and_fills_v2_for_new() {
        let tmp = tempfile::tempdir().unwrap();
        let existing = BatchJob {
            id: "legacy-id".to_string(),
            name: "legacy".to_string(),
            project_path: tmp.path().join("p.json"),
            output_dir: tmp.path().join("out"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        };
        let fresh = BatchJob {
            id: String::new(),
            name: String::new(),
            project_path: tmp.path().join("q.json"),
            output_dir: tmp.path().join("out2"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        };
        let mut state = BatchState::new(vec![existing, fresh]);
        state.normalize_for_save();
        assert_eq!(state.jobs[0].job.id, "legacy-id");
        let expected = derive_job_id_v2(&state.jobs[1].job);
        assert_eq!(state.jobs[1].job.id, expected);
    }

    impl JobRunner for FlakyRunner {
        fn run(&mut self, _job: &BatchJob) -> anyhow::Result<()> {
            self.ran += 1;
            if self.fail_once {
                self.fail_once = false;
                anyhow::bail!("simulated failure")
            }
            Ok(())
        }
    }

    #[test]
    fn batch_state_persists_and_resumes() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let jobs = vec![BatchJob {
            id: "".to_string(),
            name: "".to_string(),
            project_path: PathBuf::from("a.json"),
            output_dir: tmp.path().join("out"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }];
        let state = BatchState::new(jobs);
        save_state_atomic(&state_path, &state).unwrap();

        let loaded = load_state(&state_path).unwrap();
        assert_eq!(loaded.jobs.len(), 1);
        assert_eq!(loaded.jobs[0].status, JobStatus::Pending);

        let mut runner = FlakyRunner {
            fail_once: true,
            ran: 0,
        };
        let s1 = run_batch(&state_path, loaded, &mut runner, 2).unwrap();
        assert_eq!(runner.ran, 1);
        assert_eq!(s1.jobs[0].status, JobStatus::Failed);

        // Resume: run again with the persisted state.
        let loaded2 = load_state(&state_path).unwrap();
        let s2 = run_batch(&state_path, loaded2, &mut runner, 2).unwrap();
        assert_eq!(runner.ran, 2);
        assert_eq!(s2.jobs[0].status, JobStatus::Done);
    }

    #[test]
    fn multi_worker_runner_retries_and_writes_per_job_logs() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let out_root = tmp.path().join("out");

        let jobs = vec![
            BatchJob {
                id: "job0".to_string(),
                name: "job0".to_string(),
                project_path: PathBuf::from("job0.json"),
                output_dir: out_root.join("j0"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            },
            BatchJob {
                id: "job1".to_string(),
                name: "job1".to_string(),
                project_path: PathBuf::from("fail_once.json"),
                output_dir: out_root.join("j1"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            },
            BatchJob {
                id: "job2".to_string(),
                name: "job2".to_string(),
                project_path: PathBuf::from("job2.json"),
                output_dir: out_root.join("j2"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            },
        ];
        let state = BatchState::new(jobs);

        let failures: Arc<Mutex<std::collections::BTreeMap<String, u32>>> =
            Arc::new(Mutex::new(std::collections::BTreeMap::new()));

        struct Runner {
            failures: Arc<Mutex<std::collections::BTreeMap<String, u32>>>,
        }
        impl JobRunner for Runner {
            fn run(&mut self, job: &BatchJob) -> anyhow::Result<()> {
                std::fs::create_dir_all(&job.output_dir)?;
                let key = job.project_path.display().to_string();
                if key.contains("fail_once") {
                    let mut m = self.failures.lock().unwrap();
                    let c = m.entry(key.clone()).or_insert(0);
                    if *c == 0 {
                        *c = 1;
                        anyhow::bail!("simulated failure")
                    }
                }
                std::fs::write(job.output_dir.join("done.txt"), b"ok")?;
                Ok(())
            }
        }

        let state = run_batch_workers(
            &state_path,
            state,
            {
                let failures = failures.clone();
                move || {
                    Box::new(Runner {
                        failures: failures.clone(),
                    }) as Box<dyn JobRunner + Send>
                }
            },
            2,
            2,
        )
        .unwrap();

        assert!(state.jobs.iter().all(|j| j.status == JobStatus::Done));
        assert_eq!(state.jobs[1].attempts, 2);
        assert!(state.jobs[1].last_error.is_none());

        for j in &state.jobs {
            assert!(j.job.output_dir.join("done.txt").is_file());
            assert!(j.job.output_dir.join("job.log.jsonl").is_file());
            assert!(j.job.output_dir.join("batch_job_report.json").is_file());
        }
    }

    // Block one worker in log I/O AFTER its state mutation. A second worker
    // finishes while it is blocked; releasing the first must not persist its
    // older snapshot over the completed job. The FIFO forces the old race.
    #[cfg(unix)]
    #[test]
    fn multi_worker_autosave_cannot_regress_after_slow_log_io() {
        let _lock = test_env_lock();
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        let tmp = tempfile::tempdir().unwrap();
        let slow_dir = tmp.path().join("slow");
        std::fs::create_dir_all(&slow_dir).unwrap();
        let fifo = slow_dir.join("job.log.jsonl");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let jobs = ["slow", "fast"]
            .into_iter()
            .map(|id| {
                serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "project_path": "project.json", "output_dir": tmp.path().join(id)
        })).unwrap()
            })
            .collect();
        let state_path = tmp.path().join("batch.json");
        let completed_seen = Arc::new(AtomicBool::new(false));
        let (done_tx, done_rx) = mpsc::channel();
        let (regressed_tx, regressed_rx) = mpsc::channel();
        let save_fn: BatchStateSaveFn = Arc::new(move |p, st| {
            let done = st.jobs[1].status == JobStatus::Done;
            if done {
                if !completed_seen.swap(true, Ordering::SeqCst) {
                    let _ = done_tx.send(());
                }
            } else if completed_seen.load(Ordering::SeqCst) {
                let _ = regressed_tx.send(());
            }
            save_state_atomic(p, st)
        });
        let (finish_tx, finish_rx) = mpsc::channel();
        let finish_rx = Arc::new(Mutex::new(finish_rx));
        struct Runner(Arc<Mutex<mpsc::Receiver<()>>>);
        impl JobRunner for Runner {
            fn run(&mut self, job: &BatchJob) -> anyhow::Result<()> {
                if job.id == "slow" {
                    self.0
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))?;
                }
                Ok(())
            }
        }
        let worker = std::thread::spawn(move || {
            run_batch_workers_with_save_fn(
                &state_path,
                BatchState::new(jobs),
                move || Box::new(Runner(finish_rx.clone())),
                1,
                2,
                save_fn,
            )
        });
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // Opening the reader releases the blocked writer. Unlink the FIFO so
        // subsequent completion logs use a regular file and cannot block.
        let reader = std::fs::File::open(&fifo).unwrap();
        std::fs::remove_file(&fifo).unwrap();
        let regression = regressed_rx
            .recv_timeout(Duration::from_millis(250))
            .is_ok();
        let _ = finish_tx.send(());
        let result = worker.join().unwrap().unwrap();
        drop(reader);
        assert!(
            !regression,
            "a delayed older snapshot overwrote completed progress"
        );
        assert!(result.jobs.iter().all(|j| j.status == JobStatus::Done));
    }

    #[test]
    fn multi_worker_panic_is_an_error_and_leaves_resumable_state() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch.json");
        let job: BatchJob = serde_json::from_value(serde_json::json!({
            "id": "panic", "name": "panic", "project_path": "project.json",
            "output_dir": tmp.path().join("out")
        }))
        .unwrap();
        struct PanicRunner;
        impl JobRunner for PanicRunner {
            fn run(&mut self, _: &BatchJob) -> anyhow::Result<()> {
                panic!("injected worker panic")
            }
        }
        let err = run_batch_workers(
            &state_path,
            BatchState::new(vec![job]),
            || Box::new(PanicRunner),
            1,
            1,
        )
        .unwrap_err();
        assert!(err.to_string().contains("worker panicked"));
        let mut saved = load_state(&state_path).unwrap();
        assert_eq!(saved.jobs[0].status, JobStatus::Running);
        recover_interrupted_runs(&mut saved);
        assert_eq!(saved.jobs[0].status, JobStatus::Pending);
        assert_eq!(saved.jobs[0].attempts, 0);
    }

    #[test]
    fn multi_worker_runner_recovers_running_jobs_to_pending() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let job_out = tmp.path().join("out");
        let jobs = vec![BatchJob {
            id: "job".to_string(),
            name: "job".to_string(),
            project_path: PathBuf::from("job.json"),
            output_dir: job_out.clone(),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }];
        let mut state = BatchState::new(jobs);
        state.jobs[0].status = JobStatus::Running;
        save_state_atomic(&state_path, &state).unwrap();

        struct OkRunner;
        impl JobRunner for OkRunner {
            fn run(&mut self, job: &BatchJob) -> anyhow::Result<()> {
                std::fs::create_dir_all(&job.output_dir)?;
                std::fs::write(job.output_dir.join("ok.txt"), b"ok")?;
                Ok(())
            }
        }

        let loaded = load_state(&state_path).unwrap();
        let state = run_batch_workers(
            &state_path,
            loaded,
            || Box::new(OkRunner) as Box<dyn JobRunner + Send>,
            1,
            1,
        )
        .unwrap();
        assert_eq!(state.jobs[0].status, JobStatus::Done);
        assert!(job_out.join("ok.txt").is_file());
        assert!(job_out.join("batch_job_report.json").is_file());
    }

    #[test]
    fn job_report_schema_serializes_stably() {
        let _lock = test_env_lock();
        let rep = BatchJobReportV1 {
            version: 1,
            job_id: "jid".to_string(),
            job_name: "job".to_string(),
            project_path: "p/project.json".to_string(),
            output_dir: "out/job".to_string(),
            status: "failed".to_string(),
            attempt: 2,
            max_attempts: 3,
            started_at: Some("2026-03-05T00:00:00Z".to_string()),
            finished_at: Some("2026-03-05T00:00:01Z".to_string()),
            last_error: Some("boom".to_string()),
            error_code: Some("E_JOB_FAILED".to_string()),
            engine_report: Some("report.json".to_string()),
        };
        let v = serde_json::to_value(&rep).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "version": 1,
                "job_id": "jid",
                "job_name": "job",
                "project_path": "p/project.json",
                "output_dir": "out/job",
                "status": "failed",
                "attempt": 2,
                "max_attempts": 3,
                "started_at": "2026-03-05T00:00:00Z",
                "finished_at": "2026-03-05T00:00:01Z",
                "last_error": "boom",
                "error_code": "E_JOB_FAILED",
                "engine_report": "report.json"
            })
        );
    }

    #[test]
    fn state_lock_prevents_duplicate_cross_instance_execution() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let output_dir = tmp.path().join("out");
        let state = BatchState::new(vec![BatchJob {
            id: "job".to_string(),
            name: "job".to_string(),
            project_path: PathBuf::from("job.json"),
            output_dir: output_dir.clone(),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }]);
        save_state_atomic(&state_path, &state).unwrap();

        let runs = Arc::new(Mutex::new(0u32));

        struct SlowRunner {
            runs: Arc<Mutex<u32>>,
        }
        impl JobRunner for SlowRunner {
            fn run(&mut self, job: &BatchJob) -> anyhow::Result<()> {
                std::thread::sleep(Duration::from_millis(150));
                *self.runs.lock().unwrap() += 1;
                std::fs::create_dir_all(&job.output_dir)?;
                std::fs::write(job.output_dir.join("done.txt"), b"ok")?;
                Ok(())
            }
        }

        let t1 = {
            let runs = runs.clone();
            let state = state.clone();
            let state_path = state_path.clone();
            std::thread::spawn(move || {
                let mut runner = SlowRunner { runs };
                run_batch(&state_path, state, &mut runner, 1).unwrap()
            })
        };

        std::thread::sleep(Duration::from_millis(25));

        let t2 = {
            let runs = runs.clone();
            let state = state.clone();
            let state_path = state_path.clone();
            std::thread::spawn(move || {
                let mut runner = SlowRunner { runs };
                run_batch(&state_path, state, &mut runner, 1).unwrap()
            })
        };

        let s1 = t1.join().unwrap();
        let s2 = t2.join().unwrap();
        assert_eq!(*runs.lock().unwrap(), 1, "job should only run once");
        assert_eq!(s1.jobs[0].status, JobStatus::Done);
        assert_eq!(s2.jobs[0].status, JobStatus::Done);
        assert!(output_dir.join("done.txt").is_file());
    }

    #[test]
    fn failed_jobs_write_error_codes_and_per_job_logs() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let out_root = tmp.path().join("out");

        let jobs = vec![BatchJob {
            id: "job".to_string(),
            name: "job".to_string(),
            project_path: PathBuf::from("job.json"),
            output_dir: out_root.join("j0"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }];
        let state = BatchState::new(jobs);

        struct AlwaysFail;
        impl JobRunner for AlwaysFail {
            fn run(&mut self, _job: &BatchJob) -> anyhow::Result<()> {
                anyhow::bail!("boom")
            }
        }

        let state = run_batch_workers(
            &state_path,
            state,
            || Box::new(AlwaysFail) as Box<dyn JobRunner + Send>,
            1,
            1,
        )
        .unwrap();

        assert_eq!(state.jobs[0].status, JobStatus::Failed);
        assert_eq!(
            state.jobs[0].last_error_code.as_deref(),
            Some("E_JOB_FAILED")
        );

        let rep_path = state.jobs[0].job.output_dir.join("batch_job_report.json");
        let rep_bytes = std::fs::read(&rep_path).unwrap();
        let rep_val: serde_json::Value = serde_json::from_slice(&rep_bytes).unwrap();
        assert_eq!(
            rep_val.get("error_code").and_then(|v| v.as_str()),
            Some("E_JOB_FAILED")
        );
        assert!(state.jobs[0].job.output_dir.join("job.log.jsonl").is_file());
    }

    #[test]
    fn background_autosave_does_not_block_job_start() {
        let _lock = test_env_lock();
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc;

        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let out_dir = tmp.path().join("out");
        let state = BatchState::new(vec![BatchJob {
            id: "job".to_string(),
            name: "job".to_string(),
            project_path: PathBuf::from("job.json"),
            output_dir: out_dir.clone(),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }]);

        let save_calls = Arc::new(AtomicUsize::new(0));
        let run_started = Arc::new(AtomicBool::new(false));
        let (save_started_tx, save_started_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));

        let save_calls2 = save_calls.clone();
        let release_rx2 = release_rx.clone();
        let save_fn = {
            let save_started_tx = save_started_tx.clone();
            Arc::new(
                move |p: &std::path::Path, st: &BatchState| -> anyhow::Result<()> {
                    let n = save_calls2.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        return save_state_atomic(p, st);
                    }
                    if n == 1 {
                        let _ = save_started_tx.send(());
                        let _ = release_rx2
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(2));
                    }
                    save_state_atomic(p, st)
                },
            )
        };

        struct Runner {
            run_started: Arc<AtomicBool>,
            release_tx: mpsc::Sender<()>,
        }
        impl JobRunner for Runner {
            fn run(&mut self, job: &BatchJob) -> anyhow::Result<()> {
                self.run_started.store(true, Ordering::SeqCst);
                let _ = self.release_tx.send(());
                std::fs::create_dir_all(&job.output_dir)?;
                std::fs::write(job.output_dir.join("done.txt"), b"ok")?;
                Ok(())
            }
        }

        let run_started2 = run_started.clone();
        let release_tx2 = release_tx.clone();
        let t = std::thread::spawn(move || {
            let mut runner = Runner {
                run_started: run_started2,
                release_tx: release_tx2,
            };
            run_batch_with_save_fn(&state_path, state, &mut runner, 1, save_fn).unwrap();
        });

        // Wait until the background saver starts the first async save.
        save_started_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        // The job should start even while the saver is blocked.
        let start = std::time::Instant::now();
        while !run_started.load(Ordering::SeqCst) {
            if start.elapsed() > Duration::from_secs(2) {
                panic!("job did not start while autosave was blocked");
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        t.join().unwrap();
        assert!(out_dir.join("done.txt").is_file());
    }

    #[test]
    fn background_autosave_errors_are_reported() {
        let _lock = test_env_lock();
        use std::sync::atomic::{AtomicUsize, Ordering};

        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let out_dir = tmp.path().join("out");
        let state = BatchState::new(vec![BatchJob {
            id: "job".to_string(),
            name: "job".to_string(),
            project_path: PathBuf::from("job.json"),
            output_dir: out_dir.clone(),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }]);

        let save_calls = Arc::new(AtomicUsize::new(0));
        let save_fn = {
            let save_calls = save_calls.clone();
            Arc::new(
                move |p: &std::path::Path, st: &BatchState| -> anyhow::Result<()> {
                    let n = save_calls.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        return save_state_atomic(p, st);
                    }
                    anyhow::bail!("synthetic autosave failure")
                },
            )
        };

        struct SlowOkRunner;
        impl JobRunner for SlowOkRunner {
            fn run(&mut self, job: &BatchJob) -> anyhow::Result<()> {
                std::thread::sleep(Duration::from_millis(25));
                std::fs::create_dir_all(&job.output_dir)?;
                std::fs::write(job.output_dir.join("done.txt"), b"ok")?;
                Ok(())
            }
        }

        let mut runner = SlowOkRunner;
        let err = run_batch_with_save_fn(&state_path, state, &mut runner, 1, save_fn).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("background autosave failed"), "msg={msg}");
        assert!(msg.contains("synthetic autosave failure"), "msg={msg}");
    }

    #[test]
    fn state_lock_timeout_includes_owner_info() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let _held = acquire_batch_state_lock(&state_path).unwrap();
        _held
            ._file
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(SystemTime::now() - Duration::from_secs(24 * 60 * 60)),
            )
            .unwrap();
        let old = std::env::var("PANOBELLA_BATCH_LOCK_TIMEOUT_MS").ok();
        std::env::set_var("PANOBELLA_BATCH_LOCK_TIMEOUT_MS", "10");

        struct NoopRunner;
        impl JobRunner for NoopRunner {
            fn run(&mut self, _job: &BatchJob) -> anyhow::Result<()> {
                Ok(())
            }
        }

        let mut runner = NoopRunner;
        let err = run_batch(&state_path, BatchState::new(Vec::new()), &mut runner, 1).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("E_BATCH_STATE_LOCKED"));
        #[cfg(unix)] // Advisory locks permit reading the owner diagnostic.
        assert!(msg.contains(&format!("pid={}", std::process::id())));

        match old {
            Some(v) => std::env::set_var("PANOBELLA_BATCH_LOCK_TIMEOUT_MS", v),
            None => std::env::remove_var("PANOBELLA_BATCH_LOCK_TIMEOUT_MS"),
        }
    }

    #[test]
    fn lock_info_reads_owner_and_timestamps() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let lock_path = batch_state_lock_path(&state_path);
        let held = acquire_batch_state_lock(&state_path).unwrap();

        let info = batch_state_lock_info_v1(&state_path).expect("lock info");
        assert_eq!(info.version, 1);
        assert!(
            info.lock_path.ends_with(".lock"),
            "lock_path={}",
            info.lock_path
        );
        #[cfg(unix)]
        assert!(
            info.owner.contains(&format!("pid={}", std::process::id())),
            "owner={}",
            info.owner
        );
        drop(held);
        assert!(lock_path.exists());
        assert!(batch_state_lock_info_v1(&state_path).is_none());
        assert!(info.timeout_ms > 0);
        assert!(info.stale_after_ms > 0);
        // Timestamp is best-effort.
    }

    #[test]
    fn lock_conflict_record_is_written_next_to_state_file() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let _held = acquire_batch_state_lock(&state_path).unwrap();

        let out_path = write_batch_lock_conflict_record_v1(
            &state_path,
            "run",
            "E_BATCH_STATE_LOCKED: synthetic",
        )
        .expect("record path");
        assert!(out_path.is_file());
        let bytes = std::fs::read(&out_path).unwrap();
        let rec: BatchLockConflictRecordV1 = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(rec.version, 1);
        assert_eq!(rec.kind, "batch_state_lock");
        assert_eq!(rec.operation, "run");
        assert!(rec.message.contains("E_BATCH_STATE_LOCKED"));
        assert!(rec.lock.is_some());
        #[cfg(unix)]
        assert!(
            rec.lock
                .unwrap()
                .owner
                .contains(&format!("pid={}", std::process::id())),
            "lock owner missing"
        );
    }

    #[test]
    fn cache_lock_errors_abort_and_persist_diagnostics() {
        let _lock = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp.path().join("batch_state.json");
        let out_root = tmp.path().join("out");
        let state = BatchState::new(vec![BatchJob {
            id: "job".to_string(),
            name: "job".to_string(),
            project_path: PathBuf::from("job.json"),
            output_dir: out_root.join("j0"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }]);

        struct CacheLocked;
        impl JobRunner for CacheLocked {
            fn run(&mut self, _job: &BatchJob) -> anyhow::Result<()> {
                anyhow::bail!("E_CACHE_LOCKED: synthetic")
            }
        }

        let mut runner = CacheLocked;
        let err = run_batch(&state_path, state, &mut runner, 1).unwrap_err();
        assert!(format!("{err:#}").contains("E_CACHE_LOCKED"));

        let loaded = load_state(&state_path).unwrap();
        assert_eq!(loaded.jobs.len(), 1);
        assert_eq!(loaded.jobs[0].status, JobStatus::Failed);
        assert_eq!(
            loaded.jobs[0].last_error_code.as_deref(),
            Some("E_CACHE_LOCKED")
        );
    }

    #[test]
    fn batch_builder_option_flags_roundtrip_and_legacy_lists_stay_unset() {
        // the wizard flags serialize only when set, and a legacy
        // list without them keeps parsing with both unset.
        let legacy = r#"{
            "version": 1,
            "jobs": [
                {
                    "job": {
                        "id": "legacy",
                        "name": "",
                        "project_path": "/tmp/p.json",
                        "output_dir": "/tmp/out"
                    },
                    "status": "Pending",
                    "attempts": 0
                }
            ]
        }"#;
        let parsed: BatchState = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.jobs[0].job.run_align_before, None);
        assert_eq!(parsed.jobs[0].job.delete_project_after, None);

        let job = BatchJob {
            id: String::new(),
            name: String::new(),
            project_path: PathBuf::from("p.json"),
            output_dir: PathBuf::from("out"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: Some(true),
            delete_project_after: Some(false),
        };
        let bytes = serde_json::to_vec(&job).unwrap();
        let back: BatchJob = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, job);

        // Unset flags are omitted from the JSON (legacy-shaped output).
        let mut unset = job.clone();
        unset.run_align_before = None;
        unset.delete_project_after = None;
        let text = serde_json::to_string(&unset).unwrap();
        assert!(!text.contains("run_align_before"));
        assert!(!text.contains("delete_project_after"));
    }
}
