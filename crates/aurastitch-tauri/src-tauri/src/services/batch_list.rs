//! Batch-list (`.aurastitch-batch`) summary/detail loading shared by the
//! batch commands and the app-session open planner.

use serde::Serialize;

use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchListSummaryResponse {
    pub(crate) path: String,
    pub(crate) total_jobs: usize,
    pub(crate) pending_jobs: usize,
    pub(crate) running_jobs: usize,
    pub(crate) done_jobs: usize,
    pub(crate) failed_jobs: usize,
    pub(crate) recovery_note: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchListJobResponse {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) project_path: String,
    pub(crate) output_dir: String,
    pub(crate) status: String,
    pub(crate) attempts: u32,
    pub(crate) last_error: Option<String>,
    pub(crate) last_error_code: Option<String>,
    pub(crate) started_at: Option<String>,
    pub(crate) finished_at: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub(crate) struct BatchListDetailResponse {
    pub(crate) path: String,
    pub(crate) total_jobs: usize,
    pub(crate) pending_jobs: usize,
    pub(crate) running_jobs: usize,
    pub(crate) done_jobs: usize,
    pub(crate) failed_jobs: usize,
    pub(crate) recovery_note: Option<String>,
    pub(crate) jobs: Vec<BatchListJobResponse>,
}
pub(crate) fn summarize_batch_list_path(path: &Path) -> Result<BatchListSummaryResponse, String> {
    let loaded = aurastitch_batch::load_state_detailed(path)
        .map_err(|e| format!("read {}: {e:#}", path.display()))?;
    let aurastitch_batch::LoadedBatchState {
        state,
        recovery_note,
        ..
    } = loaded;
    let mut pending_jobs = 0usize;
    let mut running_jobs = 0usize;
    let mut done_jobs = 0usize;
    let mut failed_jobs = 0usize;
    for job in &state.jobs {
        match job.status {
            aurastitch_batch::JobStatus::Pending => pending_jobs += 1,
            aurastitch_batch::JobStatus::Running => running_jobs += 1,
            aurastitch_batch::JobStatus::Done => done_jobs += 1,
            aurastitch_batch::JobStatus::Failed => failed_jobs += 1,
        }
    }
    Ok(BatchListSummaryResponse {
        path: path.display().to_string(),
        total_jobs: state.jobs.len(),
        pending_jobs,
        running_jobs,
        done_jobs,
        failed_jobs,
        recovery_note,
    })
}
pub(crate) fn load_batch_list_detail(path: &Path) -> Result<BatchListDetailResponse, String> {
    let loaded = aurastitch_batch::load_state_detailed(path)
        .map_err(|e| format!("read {}: {e:#}", path.display()))?;
    let aurastitch_batch::LoadedBatchState {
        state,
        recovery_note,
        ..
    } = loaded;
    let mut pending_jobs = 0usize;
    let mut running_jobs = 0usize;
    let mut done_jobs = 0usize;
    let mut failed_jobs = 0usize;
    let mut jobs = Vec::with_capacity(state.jobs.len());

    for job in state.jobs {
        let status = match job.status {
            aurastitch_batch::JobStatus::Pending => {
                pending_jobs += 1;
                "pending"
            }
            aurastitch_batch::JobStatus::Running => {
                running_jobs += 1;
                "running"
            }
            aurastitch_batch::JobStatus::Done => {
                done_jobs += 1;
                "done"
            }
            aurastitch_batch::JobStatus::Failed => {
                failed_jobs += 1;
                "failed"
            }
        };
        jobs.push(BatchListJobResponse {
            id: job.job.id,
            name: job.job.name,
            project_path: job.job.project_path.display().to_string(),
            output_dir: job.job.output_dir.display().to_string(),
            status: status.to_string(),
            attempts: job.attempts,
            last_error: job.last_error,
            last_error_code: job.last_error_code,
            started_at: job.started_at,
            finished_at: job.finished_at,
        });
    }

    Ok(BatchListDetailResponse {
        path: path.display().to_string(),
        total_jobs: jobs.len(),
        pending_jobs,
        running_jobs,
        done_jobs,
        failed_jobs,
        recovery_note,
        jobs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;
    #[test]
    fn batch_summary_counts_statuses() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");
        blank_project().save_json(&project_path).unwrap();
        let batch_path = dir.path().join("batch_state.json");
        let mut state = aurastitch_batch::BatchState::new(vec![
            aurastitch_batch::BatchJob {
                id: "job-1".to_string(),
                name: "job-1".to_string(),
                project_path: project_path.clone(),
                output_dir: dir.path().join("out-1"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            },
            aurastitch_batch::BatchJob {
                id: "job-2".to_string(),
                name: "job-2".to_string(),
                project_path: project_path.clone(),
                output_dir: dir.path().join("out-2"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            },
            aurastitch_batch::BatchJob {
                id: "job-3".to_string(),
                name: "job-3".to_string(),
                project_path: project_path.clone(),
                output_dir: dir.path().join("out-3"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            },
        ]);
        state.jobs[0].status = aurastitch_batch::JobStatus::Done;
        state.jobs[1].status = aurastitch_batch::JobStatus::Failed;
        state.jobs[2].status = aurastitch_batch::JobStatus::Running;
        aurastitch_batch::save_state_atomic(&batch_path, &state).unwrap();
        let summary = summarize_batch_list_path(&batch_path).unwrap();
        assert_eq!(summary.total_jobs, 3);
        assert_eq!(summary.done_jobs, 1);
        assert_eq!(summary.failed_jobs, 1);
        assert_eq!(summary.running_jobs, 1);
        assert_eq!(summary.pending_jobs, 0);
        assert!(summary.recovery_note.is_none());
    }
    #[test]
    fn batch_detail_includes_job_rows() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");
        blank_project().save_json(&project_path).unwrap();
        let batch_path = dir.path().join("batch_state.json");
        let mut state = aurastitch_batch::BatchState::new(vec![aurastitch_batch::BatchJob {
            id: "job-1".to_string(),
            name: "job-1".to_string(),
            project_path: project_path.clone(),
            output_dir: dir.path().join("out-1"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }]);
        state.jobs[0].status = aurastitch_batch::JobStatus::Running;
        state.jobs[0].attempts = 2;
        aurastitch_batch::save_state_atomic(&batch_path, &state).unwrap();
        let detail = load_batch_list_detail(&batch_path).unwrap();
        assert_eq!(detail.total_jobs, 1);
        assert_eq!(detail.jobs.len(), 1);
        assert_eq!(detail.jobs[0].id, "job-1");
        assert_eq!(detail.jobs[0].status, "running");
        assert_eq!(detail.jobs[0].attempts, 2);
        assert!(detail.recovery_note.is_none());
    }
}
