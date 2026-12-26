use std::path::PathBuf;
use std::process::Command;

use tempfile::tempdir;

fn job_state(
    id: &str,
    project_path: &str,
    output_dir: &str,
    status: aurastitch_batch::JobStatus,
    attempts: u32,
) -> aurastitch_batch::JobState {
    aurastitch_batch::JobState {
        job: aurastitch_batch::BatchJob {
            id: id.to_string(),
            name: id.to_string(),
            project_path: PathBuf::from(project_path),
            output_dir: PathBuf::from(output_dir),
            template_path: Some(PathBuf::from("templates/default.json")),
            inputs: vec![PathBuf::from("in/a.jpg"), PathBuf::from("in/b.jpg")],
            output_name: Some("pano".to_string()),
            format: None,
            run_align_before: None,
            delete_project_after: None,
        },
        status,
        attempts,
        last_error: None,
        last_error_code: None,
        started_at: None,
        finished_at: None,
    }
}

#[test]
fn batch_append_uses_append_semantics_without_merging_progress() {
    let tmp = tempdir().unwrap();
    let dst_path = tmp.path().join("dst.batch.json");
    let src_path = tmp.path().join("src.batch.json");

    let dst = aurastitch_batch::BatchState {
        version: 1,
        jobs: vec![job_state(
            "same",
            "dst/project.json",
            "out/existing",
            aurastitch_batch::JobStatus::Pending,
            0,
        )],
        created_at: None,
    };
    aurastitch_batch::save_state_atomic(&dst_path, &dst).unwrap();

    let src = aurastitch_batch::BatchState {
        version: 1,
        jobs: vec![
            job_state(
                "same",
                "dst/project.json",
                "out/existing",
                aurastitch_batch::JobStatus::Done,
                3,
            ),
            job_state(
                "identity-clash",
                "src/ignored.json",
                "out/ignored",
                aurastitch_batch::JobStatus::Pending,
                0,
            ),
            aurastitch_batch::JobState {
                job: aurastitch_batch::BatchJob {
                    id: "fresh".to_string(),
                    name: "fresh".to_string(),
                    project_path: PathBuf::from("src/fresh.json"),
                    output_dir: PathBuf::from("out/fresh"),
                    template_path: Some(PathBuf::from("templates/other.json")),
                    inputs: vec![PathBuf::from("in/c.jpg"), PathBuf::from("in/d.jpg")],
                    output_name: Some("fresh-pano".to_string()),
                    format: None,
                    run_align_before: None,
                    delete_project_after: None,
                },
                status: aurastitch_batch::JobStatus::Pending,
                attempts: 0,
                last_error: None,
                last_error_code: None,
                started_at: None,
                finished_at: None,
            },
        ],
        created_at: None,
    };
    aurastitch_batch::save_state_atomic(&src_path, &src).unwrap();

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let output = Command::new(bin)
        .arg("batch")
        .arg("append")
        .arg("--state")
        .arg(&dst_path)
        .arg("--from")
        .arg(&src_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(stdout["report"]["added"], 1);
    assert_eq!(stdout["report"]["duplicates"], serde_json::json!(["same"]));
    assert_eq!(
        stdout["report"]["duplicate_identities"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let merged = aurastitch_batch::load_state(&dst_path).unwrap();
    assert_eq!(merged.jobs.len(), 2);
    assert_eq!(merged.jobs[0].job.id, "same");
    assert_eq!(merged.jobs[0].status, aurastitch_batch::JobStatus::Pending);
    assert_eq!(merged.jobs[0].attempts, 0);
    assert_eq!(merged.jobs[1].job.id, "fresh");
}
