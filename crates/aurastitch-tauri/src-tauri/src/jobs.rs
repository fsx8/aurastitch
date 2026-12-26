use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use aurastitch_diagnostics as diag;
use aurastitch_metrics::now_rfc3339_utc;
use serde::Serialize;
use tauri::Emitter as _;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Canceled,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobSummary {
    pub id: String,
    pub kind: String,
    pub status: JobStatus,
    pub progress: f32,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobLogLine {
    pub ts: Option<String>,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobDetail {
    pub job: JobSummary,
    pub logs: Vec<JobLogLine>,
    pub result_json: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobEventPayload {
    pub job: JobSummary,
    #[serde(default)]
    pub log: Option<JobLogLine>,
}

struct JobRecord {
    summary: JobSummary,
    logs: Vec<JobLogLine>,
    result_json: Option<String>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct JobManagerInner {
    jobs: Mutex<BTreeMap<Uuid, JobRecord>>,
}

#[derive(Clone, Default)]
pub struct JobManager {
    inner: Arc<JobManagerInner>,
}

pub struct JobContext {
    pub id: String,
    pub cancel: Arc<AtomicBool>,
    app: tauri::AppHandle,
    manager: JobManager,
}

impl JobManager {
    /// Keep job registration excluded for the entire update installation.
    /// A separate list()/check would race a newly queued render.
    pub(crate) fn with_idle<R>(
        &self,
        action: impl FnOnce() -> Result<R, String>,
    ) -> Result<R, String> {
        let guard = self
            .inner
            .jobs
            .lock()
            .map_err(|_| "jobs lock poisoned".to_string())?;
        if guard
            .values()
            .any(|r| matches!(r.summary.status, JobStatus::Queued | JobStatus::Running))
        {
            return Err("Wait for active jobs to finish before installing an update.".to_string());
        }
        let result = action();
        drop(guard);
        result
    }

    pub fn list(&self) -> Vec<JobSummary> {
        let Ok(guard) = self.inner.jobs.lock() else {
            return Vec::new();
        };
        guard.values().map(|r| r.summary.clone()).collect()
    }

    pub fn get(&self, id: &str) -> Option<JobDetail> {
        let Ok(uuid) = Uuid::parse_str(id) else {
            return None;
        };
        let Ok(guard) = self.inner.jobs.lock() else {
            return None;
        };
        let rec = guard.get(&uuid)?;
        Some(JobDetail {
            job: rec.summary.clone(),
            logs: rec.logs.clone(),
            result_json: rec.result_json.clone(),
        })
    }

    pub fn cancel(&self, id: &str) -> bool {
        let Ok(uuid) = Uuid::parse_str(id) else {
            return false;
        };
        let Ok(mut guard) = self.inner.jobs.lock() else {
            return false;
        };
        let Some(rec) = guard.get_mut(&uuid) else {
            return false;
        };
        rec.cancel.store(true, Ordering::Relaxed);
        true
    }

    pub fn start_job<F>(&self, app: tauri::AppHandle, kind: &str, f: F) -> String
    where
        F: FnOnce(JobContext) -> anyhow::Result<Option<String>> + Send + 'static,
    {
        let id = Uuid::new_v4();
        let cancel = Arc::new(AtomicBool::new(false));
        let summary = JobSummary {
            id: id.to_string(),
            kind: kind.to_string(),
            status: JobStatus::Queued,
            progress: 0.0,
            started_at: None,
            finished_at: None,
            message: None,
        };
        let rec = JobRecord {
            summary: summary.clone(),
            logs: Vec::new(),
            result_json: None,
            cancel: cancel.clone(),
        };
        if let Ok(mut guard) = self.inner.jobs.lock() {
            guard.insert(id, rec);
            // Bound memory in long sessions: evict the oldest finished jobs.
            const MAX_FINISHED_JOBS: usize = 100;
            let finished = guard
                .values()
                .filter(|r| !matches!(r.summary.status, JobStatus::Queued | JobStatus::Running))
                .count();
            if finished > MAX_FINISHED_JOBS {
                let mut to_remove = Vec::with_capacity(finished - MAX_FINISHED_JOBS);
                for (k, r) in guard.iter() {
                    if !matches!(r.summary.status, JobStatus::Queued | JobStatus::Running) {
                        to_remove.push(*k);
                        if to_remove.len() >= finished - MAX_FINISHED_JOBS {
                            break;
                        }
                    }
                }
                for k in to_remove {
                    guard.remove(&k);
                }
            }
        }
        let _ = app.emit(
            "aurastitch://job",
            JobEventPayload {
                job: summary,
                log: None,
            },
        );

        let mgr = self.clone();
        std::thread::spawn(move || {
            mgr.set_status(
                &app,
                id,
                JobStatus::Running,
                Some("started".to_string()),
                0.01,
            );
            mgr.set_started_at(&app, id);
            mgr.log(&app, id, "info", "job started");

            let ctx = JobContext {
                id: id.to_string(),
                cancel: cancel.clone(),
                app: app.clone(),
                manager: mgr.clone(),
            };
            // A panic in the job closure must not leave the job stuck in
            // "Running" forever — convert it to a normal failure.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(ctx)))
                .unwrap_or_else(|payload| {
                    let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                        (*s).to_string()
                    } else if let Some(s) = payload.downcast_ref::<String>() {
                        s.clone()
                    } else {
                        "unknown panic payload".to_string()
                    };
                    Err(anyhow::anyhow!("job panicked: {msg}"))
                });

            match result {
                Ok(res_json) => {
                    if cancel.load(Ordering::Relaxed) {
                        mgr.set_status(
                            &app,
                            id,
                            JobStatus::Canceled,
                            Some("canceled".to_string()),
                            1.0,
                        );
                        mgr.set_finished_at(&app, id);
                        mgr.log(&app, id, "warn", "job canceled");
                    } else {
                        mgr.set_result(&app, id, res_json);
                        mgr.set_status(&app, id, JobStatus::Succeeded, Some("ok".to_string()), 1.0);
                        mgr.set_finished_at(&app, id);
                        mgr.log(&app, id, "info", "job completed");
                    }
                }
                Err(e) => {
                    let info = diag::diagnose_anyhow(&e, Some("job"));
                    let msg_full = info.format_user_message();
                    let msg_summary = format!("{}: {}", info.code, info.message);
                    let is_cancel = info.code == diag::ErrorCode::Cancelled.as_str()
                        || msg_full.to_ascii_lowercase().contains("cancelled")
                        || cancel.load(Ordering::Relaxed);
                    if is_cancel {
                        mgr.set_status(
                            &app,
                            id,
                            JobStatus::Canceled,
                            Some("canceled".to_string()),
                            1.0,
                        );
                        mgr.set_finished_at(&app, id);
                        mgr.log(&app, id, "warn", "job canceled");
                    } else {
                        mgr.set_status(&app, id, JobStatus::Failed, Some(msg_summary), 1.0);
                        mgr.set_finished_at(&app, id);
                        mgr.log(&app, id, "error", &msg_full);
                    }
                }
            }
        });

        id.to_string()
    }

    pub(crate) fn set_progress(
        &self,
        app: &tauri::AppHandle,
        id: &str,
        stage: &str,
        progress: f32,
    ) {
        let Ok(uuid) = Uuid::parse_str(id) else {
            return;
        };
        let Ok(mut guard) = self.inner.jobs.lock() else {
            return;
        };
        let Some(rec) = guard.get_mut(&uuid) else {
            return;
        };
        rec.summary.progress = progress.clamp(0.0, 1.0);
        rec.summary.message = Some(stage.to_string());
        let _ = app.emit(
            "aurastitch://job",
            JobEventPayload {
                job: rec.summary.clone(),
                log: None,
            },
        );
    }

    fn set_started_at(&self, app: &tauri::AppHandle, id: Uuid) {
        if let Ok(mut guard) = self.inner.jobs.lock() {
            if let Some(rec) = guard.get_mut(&id) {
                rec.summary.started_at = now_rfc3339_utc();
                let _ = app.emit(
                    "aurastitch://job",
                    JobEventPayload {
                        job: rec.summary.clone(),
                        log: None,
                    },
                );
            }
        }
    }

    fn set_finished_at(&self, app: &tauri::AppHandle, id: Uuid) {
        if let Ok(mut guard) = self.inner.jobs.lock() {
            if let Some(rec) = guard.get_mut(&id) {
                rec.summary.finished_at = now_rfc3339_utc();
                let _ = app.emit(
                    "aurastitch://job",
                    JobEventPayload {
                        job: rec.summary.clone(),
                        log: None,
                    },
                );
            }
        }
    }

    fn set_status(
        &self,
        app: &tauri::AppHandle,
        id: Uuid,
        status: JobStatus,
        message: Option<String>,
        progress: f32,
    ) {
        if let Ok(mut guard) = self.inner.jobs.lock() {
            if let Some(rec) = guard.get_mut(&id) {
                rec.summary.status = status;
                rec.summary.message = message;
                rec.summary.progress = progress.clamp(0.0, 1.0);
                let _ = app.emit(
                    "aurastitch://job",
                    JobEventPayload {
                        job: rec.summary.clone(),
                        log: None,
                    },
                );
            }
        }
    }

    fn set_result(&self, app: &tauri::AppHandle, id: Uuid, result_json: Option<String>) {
        if let Ok(mut guard) = self.inner.jobs.lock() {
            if let Some(rec) = guard.get_mut(&id) {
                rec.result_json = result_json;
                let _ = app.emit(
                    "aurastitch://job",
                    JobEventPayload {
                        job: rec.summary.clone(),
                        log: None,
                    },
                );
            }
        }
    }

    fn log(&self, app: &tauri::AppHandle, id: Uuid, level: &str, message: &str) {
        let line = JobLogLine {
            ts: now_rfc3339_utc(),
            level: level.to_string(),
            message: message.to_string(),
        };
        if let Ok(mut guard) = self.inner.jobs.lock() {
            if let Some(rec) = guard.get_mut(&id) {
                rec.logs.push(line.clone());
                rec.logs.truncate(2000);
                let _ = app.emit(
                    "aurastitch://job",
                    JobEventPayload {
                        job: rec.summary.clone(),
                        log: Some(line),
                    },
                );
            }
        }
    }
}

impl JobContext {
    pub fn is_canceled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn progress(&self, stage: &str, progress: f32) {
        self.manager
            .set_progress(&self.app, &self.id, stage, progress);
    }

    pub fn log_info(&self, message: &str) {
        let Ok(uuid) = Uuid::parse_str(&self.id) else {
            return;
        };
        self.manager.log(&self.app, uuid, "info", message);
    }

    pub fn log_warn(&self, message: &str) {
        let Ok(uuid) = Uuid::parse_str(&self.id) else {
            return;
        };
        self.manager.log(&self.app, uuid, "warn", message);
    }

    pub fn log_error(&self, message: &str) {
        let Ok(uuid) = Uuid::parse_str(&self.id) else {
            return;
        };
        self.manager.log(&self.app, uuid, "error", message);
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;

    #[test]
    fn update_install_excludes_active_jobs_and_holds_registration_lock() {
        let manager = JobManager::default();
        for status in [
            JobStatus::Queued,
            JobStatus::Running,
            JobStatus::Succeeded,
            JobStatus::Failed,
            JobStatus::Canceled,
        ] {
            let active = matches!(status, JobStatus::Queued | JobStatus::Running);
            let id = Uuid::new_v4();
            manager.inner.jobs.lock().unwrap().insert(
                id,
                JobRecord {
                    summary: JobSummary {
                        id: id.to_string(),
                        kind: "render".into(),
                        status,
                        progress: 0.0,
                        started_at: None,
                        finished_at: None,
                        message: None,
                    },
                    logs: Vec::new(),
                    result_json: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                },
            );
            let mut called = false;
            let result = manager.with_idle(|| {
                called = true;
                assert!(manager.inner.jobs.try_lock().is_err());
                Ok(())
            });
            assert_eq!(result.is_err(), active);
            assert_eq!(called, !active);
            manager.inner.jobs.lock().unwrap().clear();
        }
    }
}
