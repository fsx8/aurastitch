//! Crash-recovery and error-classification semantics shared by both batch
//! runners (single-worker and multi-worker).
//!
//! Regression coverage for the deferred-followup batch items:
//! - a persisted `Running` job at `attempts == max_attempts` must re-run once
//!   on resume instead of being marked `Failed` without executing;
//! - a job error whose message text merely contains the word "cancelled" must
//!   not abort the batch, while a structured `aurastitch_core::Error::Cancelled`
//!   must.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use aurastitch_batch::{
    run_batch, run_batch_workers, BatchJob, BatchState, JobRunner, JobState, JobStatus,
};

fn tmp_job(out_dir: &Path, name: &str) -> JobState {
    JobState {
        job: BatchJob {
            id: format!("job-{name}"),
            name: name.to_string(),
            project_path: PathBuf::from("/nonexistent/project.json"),
            output_dir: out_dir.to_path_buf(),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        },
        status: JobStatus::Pending,
        attempts: 0,
        last_error: None,
        last_error_code: None,
        started_at: None,
        finished_at: None,
    }
}

/// Runner that fails with the configured error and counts executions.
struct CountingRunner {
    error: Option<anyhow::Error>,
    runs: Arc<AtomicUsize>,
}

impl JobRunner for CountingRunner {
    fn run(&mut self, _job: &BatchJob) -> anyhow::Result<()> {
        let n = self.runs.fetch_add(1, Ordering::SeqCst);
        // When configured, fail only the first execution (later jobs succeed),
        // so callers can assert that the batch continues past a failure. The
        // error is moved out so structured errors keep their downcast chain.
        if n == 0 {
            if let Some(e) = self.error.take() {
                return Err(e);
            }
        }
        Ok(())
    }
}

#[test]
fn single_worker_reruns_running_job_at_max_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let state_path = dir.path().join("state.json");
    let out_dir = dir.path().join("out_a");

    // Simulate a crash: a `Running` job whose only attempt was consumed.
    let mut state = BatchState {
        version: 1,
        jobs: vec![{
            let mut job = tmp_job(&out_dir, "crashed");
            job.status = JobStatus::Running;
            job.attempts = 1;
            job
        }],
        created_at: None,
    };
    aurastitch_batch::save_state_atomic(&state_path, &state).unwrap();
    let _ = &mut state;

    let runs = Arc::new(AtomicUsize::new(0));
    let mut runner = CountingRunner {
        error: None,
        runs: runs.clone(),
    };
    let final_state = run_batch(
        &state_path,
        BatchState {
            version: 1,
            jobs: Vec::new(),
            created_at: None,
        },
        &mut runner,
        1,
    )
    .expect("batch run should succeed");
    let job = final_state
        .jobs
        .iter()
        .find(|j| j.job.output_dir == out_dir)
        .expect("job present");
    assert_eq!(
        job.status,
        JobStatus::Done,
        "job must have re-run and completed"
    );
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "job must execute exactly once"
    );
}

#[test]
fn multi_worker_reruns_running_job_at_max_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let state_path = dir.path().join("state.json");
    let out_dir = dir.path().join("out_b");

    let state = BatchState {
        version: 1,
        jobs: vec![{
            let mut job = tmp_job(&out_dir, "crashed");
            job.status = JobStatus::Running;
            job.attempts = 1;
            job
        }],
        created_at: None,
    };
    aurastitch_batch::save_state_atomic(&state_path, &state).unwrap();

    let runs = Arc::new(AtomicUsize::new(0));
    let runs_factory = runs.clone();
    let final_state = run_batch_workers(
        &state_path,
        BatchState {
            version: 1,
            jobs: Vec::new(),
            created_at: None,
        },
        move || {
            Box::new(CountingRunner {
                error: None,
                runs: runs_factory.clone(),
            }) as Box<dyn JobRunner + Send>
        },
        1,
        2,
    )
    .unwrap();
    let job = final_state
        .jobs
        .iter()
        .find(|j| j.job.output_dir == out_dir)
        .expect("job present");
    assert_eq!(job.status, JobStatus::Done);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[test]
fn free_text_cancelled_failure_does_not_abort_batch() {
    let dir = tempfile::tempdir().unwrap();
    let state_path = dir.path().join("state.json");
    let out_a = dir.path().join("out_fail");
    let out_b = dir.path().join("out_ok");

    let mut state = BatchState {
        version: 1,
        jobs: Vec::new(),
        created_at: None,
    };
    state.jobs.push(tmp_job(&out_a, "fails_with_text"));
    state.jobs.push(tmp_job(&out_b, "succeeds"));

    // The error text contains "cancelled" but carries no structured cancel
    // code: the job fails and the batch must keep going.
    let runs = Arc::new(AtomicUsize::new(0));
    let mut runner = CountingRunner {
        error: Some(anyhow::anyhow!(
            "external tool stderr: operation was cancelled by the operator"
        )),
        runs,
    };
    let result = run_batch(&state_path, state, &mut runner, 1);
    let state = result.expect("free-text 'cancelled' must not abort the batch");
    let failed = state
        .jobs
        .iter()
        .find(|j| j.job.output_dir == out_a)
        .unwrap();
    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(
        failed.last_error_code.as_deref(),
        Some("E_JOB_FAILED"),
        "free-text cancel must classify as a normal job failure"
    );
    let done = state
        .jobs
        .iter()
        .find(|j| j.job.output_dir == out_b)
        .unwrap();
    assert_eq!(done.status, JobStatus::Done, "later jobs must still run");
}

#[test]
fn structured_cancelled_error_aborts_batch() {
    let dir = tempfile::tempdir().unwrap();
    let state_path = dir.path().join("state.json");
    let out_a = dir.path().join("out_cancel");

    let mut state = BatchState {
        version: 1,
        jobs: Vec::new(),
        created_at: None,
    };
    state.jobs.push(tmp_job(&out_a, "cancelled"));

    let runs = Arc::new(AtomicUsize::new(0));
    let mut runner = CountingRunner {
        error: Some(anyhow::Error::new(aurastitch_core::Error::Cancelled)),
        runs,
    };
    let result = run_batch(&state_path, state, &mut runner, 1);
    assert!(
        result.is_err(),
        "structured cancellation must abort the batch"
    );
}

#[test]
fn e_cancelled_sentinel_text_aborts_batch() {
    let dir = tempfile::tempdir().unwrap();
    let state_path = dir.path().join("state.json");
    let out_a = dir.path().join("out_sentinel");

    let mut state = BatchState {
        version: 1,
        jobs: Vec::new(),
        created_at: None,
    };
    state.jobs.push(tmp_job(&out_a, "adapter_cancel"));

    let runs = Arc::new(AtomicUsize::new(0));
    let mut runner = CountingRunner {
        error: Some(anyhow::anyhow!(
            "E_CANCELLED: pinned adapter reported cancel"
        )),
        runs,
    };
    let result = run_batch(&state_path, state, &mut runner, 1);
    assert!(result.is_err(), "E_CANCELLED sentinel must abort the batch");
}
