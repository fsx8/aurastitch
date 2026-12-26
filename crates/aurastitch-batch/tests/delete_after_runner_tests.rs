//! Runner-level behavior of the `delete_project_after` hint (follow-up):
//! success-only, best-effort deletion of the batch-generated project file,
//! enforced through the shared batch engines (`run_batch` /
//! `run_batch_workers`) so every JobRunner consumer inherits it.

use std::path::{Path, PathBuf};

use aurastitch_batch::{run_batch, run_batch_workers, BatchJob, BatchState, JobRunner};

struct OkRunner;
impl JobRunner for OkRunner {
    fn run(&mut self, _job: &BatchJob) -> anyhow::Result<()> {
        Ok(())
    }
}

struct FailRunner;
impl JobRunner for FailRunner {
    fn run(&mut self, _job: &BatchJob) -> anyhow::Result<()> {
        anyhow::bail!("boom")
    }
}

/// Fails exactly the named job id (used with the workers engine, where the
/// factory cannot vary per job).
struct FailNamedRunner {
    fail_id: &'static str,
}
impl JobRunner for FailNamedRunner {
    fn run(&mut self, job: &BatchJob) -> anyhow::Result<()> {
        if job.id == self.fail_id {
            anyhow::bail!("boom")
        }
        Ok(())
    }
}

/// Wizard/scan layout: `<out>/<job>/project.json` with output_dir = out.
fn job_in(dir: &Path, delete: Option<bool>) -> (BatchJob, PathBuf) {
    job_named(dir, "j1", delete)
}

fn job_named(dir: &Path, id: &str, delete: Option<bool>) -> (BatchJob, PathBuf) {
    let out = dir.join(format!("out_{id}"));
    std::fs::create_dir_all(&out).unwrap();
    let project = out.join("project.json");
    std::fs::write(&project, b"{}").unwrap();
    (
        BatchJob {
            id: id.to_string(),
            name: id.to_string(),
            project_path: project.clone(),
            output_dir: out,
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: delete,
        },
        project,
    )
}

#[test]
fn run_batch_deletes_project_after_successful_job_when_hinted() {
    let dir = tempfile::tempdir().unwrap();
    let (job, project) = job_in(dir.path(), Some(true));

    let state = run_batch(
        &dir.path().join("state.json"),
        BatchState::new(vec![job]),
        &mut OkRunner,
        1,
    )
    .unwrap();
    assert_eq!(state.jobs[0].status, aurastitch_batch::JobStatus::Done);
    assert!(!project.exists(), "hinted success must delete the project");
}

#[test]
fn run_batch_keeps_project_after_failed_job() {
    let dir = tempfile::tempdir().unwrap();
    let (job, project) = job_in(dir.path(), Some(true));

    let state = run_batch(
        &dir.path().join("state.json"),
        BatchState::new(vec![job]),
        &mut FailRunner,
        1,
    )
    .unwrap();
    assert_eq!(state.jobs[0].status, aurastitch_batch::JobStatus::Failed);
    assert!(
        project.exists(),
        "failure must never delete (retry may need it)"
    );
}

#[test]
fn run_batch_hint_off_never_deletes() {
    let dir = tempfile::tempdir().unwrap();
    // Legacy list (None): the historical no-op must hold.
    let (job, project) = job_in(dir.path(), None);
    run_batch(
        &dir.path().join("state.json"),
        BatchState::new(vec![job]),
        &mut OkRunner,
        1,
    )
    .unwrap();
    assert!(project.exists());
}

#[test]
fn run_batch_workers_delete_on_success_and_keep_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (ok_job, ok_project) = job_in(dir.path(), Some(true));
    let fail_dir = dir.path().join("second");
    let (fail_job, fail_project) = job_named(&fail_dir, "j2", Some(true));

    let state = run_batch_workers(
        &dir.path().join("state.json"),
        BatchState::new(vec![ok_job, fail_job]),
        move || Box::new(FailNamedRunner { fail_id: "j2" }) as Box<dyn JobRunner + Send>,
        1,
        2,
    )
    .unwrap();
    assert_eq!(state.jobs[0].status, aurastitch_batch::JobStatus::Done);
    assert!(!ok_project.exists());
    // The failed job never reaches the deletion path.
    assert!(fail_project.exists());
    assert_eq!(state.jobs[1].status, aurastitch_batch::JobStatus::Failed);
}

#[test]
fn run_batch_refuses_user_picked_project_outside_output_dir() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out_job");
    std::fs::create_dir_all(&out).unwrap();
    // A user-picked project somewhere else entirely (hand-authored list).
    let user_project = dir.path().join("user_project.json");
    std::fs::write(&user_project, b"{}").unwrap();
    let job = BatchJob {
        project_path: user_project.clone(),
        output_dir: out,
        delete_project_after: Some(true),
        ..job_in(dir.path(), Some(true)).0
    };

    let state = run_batch(
        &dir.path().join("state.json"),
        BatchState::new(vec![job]),
        &mut OkRunner,
        1,
    )
    .unwrap();
    // Provenance refusal: the job still succeeds, the user file survives.
    assert_eq!(state.jobs[0].status, aurastitch_batch::JobStatus::Done);
    assert!(user_project.exists());
}

/// Crash-safety ordering: the persisted `Done` status must reach disk BEFORE
/// the project file is deleted, so a kill between the two can never leave a
/// persisted Running/Pending job whose project is gone (recovery would fail
/// it at max_attempts although its output exists). Both engines now defer
/// deletions until after their final synchronous save; this pins the
/// observable end state for each engine: Done durably on disk AND the
/// project file gone.
#[test]
fn deletes_happen_only_after_done_is_persisted_single_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (job, project) = job_in(dir.path(), Some(true));
    let state_path = dir.path().join("state.json");
    let state = run_batch(&state_path, BatchState::new(vec![job]), &mut OkRunner, 1).unwrap();
    assert_eq!(state.jobs[0].status, aurastitch_batch::JobStatus::Done);
    let reloaded = aurastitch_batch::load_state_detailed(&state_path)
        .unwrap()
        .state;
    assert_eq!(
        reloaded.jobs[0].status,
        aurastitch_batch::JobStatus::Done,
        "Done must be durably persisted before the delete could have run"
    );
    assert!(!project.exists(), "hinted success must delete the project");
}

#[test]
fn deletes_happen_only_after_done_is_persisted_workers() {
    let dir = tempfile::tempdir().unwrap();
    let (job, project) = job_in(dir.path(), Some(true));
    let state_path = dir.path().join("state.json");
    let state = run_batch_workers(
        &state_path,
        BatchState::new(vec![job]),
        move || Box::new(OkRunner) as Box<dyn JobRunner + Send>,
        1,
        1,
    )
    .unwrap();
    assert_eq!(state.jobs[0].status, aurastitch_batch::JobStatus::Done);
    let reloaded = aurastitch_batch::load_state_detailed(&state_path)
        .unwrap()
        .state;
    assert_eq!(
        reloaded.jobs[0].status,
        aurastitch_batch::JobStatus::Done,
        "Done must be durably persisted before the delete could have run"
    );
    assert!(!project.exists(), "hinted success must delete the project");
}
