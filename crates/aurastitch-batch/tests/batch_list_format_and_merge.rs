use std::path::PathBuf;

#[test]
fn batch_state_v1_schema_golden_fixture_matches_pretty_json() {
    let mut state = aurastitch_batch::BatchState::new(vec![aurastitch_batch::BatchJob {
        id: "jid".to_string(),
        name: "demo".to_string(),
        project_path: PathBuf::from("job/project.json"),
        output_dir: PathBuf::from("out/job"),
        template_path: Some(PathBuf::from("templates/default.json")),
        inputs: vec![PathBuf::from("in/a.jpg"), PathBuf::from("in/b.jpg")],
        output_name: Some("pano".to_string()),
        format: None,
        run_align_before: None,
        delete_project_after: None,
    }]);
    state.normalize_for_save();

    let got = serde_json::to_string_pretty(&state).unwrap();
    let expected = include_str!("fixtures/batch_state_v1_golden.json").trim_end();
    assert_eq!(got, expected);
}

#[test]
fn load_state_migrates_legacy_v0_files_and_derives_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch_state.json");
    std::fs::write(&path, include_str!("fixtures/batch_state_v0_legacy.json")).unwrap();

    let st = aurastitch_batch::load_state(&path).unwrap();
    assert_eq!(st.version, 1);
    assert_eq!(st.jobs.len(), 1);
    assert_eq!(st.jobs[0].job.name, "job");

    // Deterministic derived id for this fixture. Id-less (v0-era) jobs now
    // derive the v2 identity; v1 state files with stored ids keep those.
    assert_eq!(
        st.jobs[0].job.id,
        "7eef1c241945c9bfb84179b2d0d3f3ce033a6b9235d545ee345d8d2ab37195eb"
    );
}

#[test]
fn job_identity_is_order_insensitive_and_normalizes_separators() {
    fn mk(inputs: Vec<&str>) -> aurastitch_batch::BatchJob {
        aurastitch_batch::BatchJob {
            id: "".to_string(),
            name: "".to_string(),
            project_path: PathBuf::from("p.json"),
            output_dir: PathBuf::from("out"),
            template_path: Some(PathBuf::from("C:\\templates\\default.json")),
            inputs: inputs.into_iter().map(PathBuf::from).collect(),
            output_name: Some("pano".to_string()),
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }
    }

    let mut a = aurastitch_batch::BatchState::new(vec![mk(vec!["in\\b.jpg", "in/a.jpg"])]);
    a.normalize_for_save();
    let mut b = aurastitch_batch::BatchState::new(vec![mk(vec!["in/a.jpg", "in\\b.jpg"])]);
    b.normalize_for_save();
    assert_eq!(a.jobs[0].job.id, b.jobs[0].job.id);
}

#[test]
fn merge_policies_are_deterministic_and_never_reassign_job_ids() {
    fn job(id: &str, out: &str) -> aurastitch_batch::JobState {
        aurastitch_batch::JobState {
            job: aurastitch_batch::BatchJob {
                id: id.to_string(),
                name: id.to_string(),
                project_path: PathBuf::from(format!("{id}.json")),
                output_dir: PathBuf::from(out),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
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
        }
    }

    let mut a = aurastitch_batch::BatchState {
        version: 1,
        jobs: vec![job("same", "out/a"), job("only_a", "out/a2")],
        created_at: None,
    };
    let b = aurastitch_batch::BatchState {
        version: 1,
        jobs: vec![job("same", "out/b"), job("only_b", "out/b2")],
        created_at: None,
    };

    let rep_keep = a.merge_from(&b, aurastitch_batch::MergePolicy::Keep);
    assert_eq!(rep_keep.added, 1);
    assert_eq!(rep_keep.conflicts.len(), 1);
    assert!(a.jobs.iter().any(|j| j.job.id == "only_b"));
    // Keep policy preserves the destination job spec.
    let same = a.jobs.iter().find(|j| j.job.id == "same").unwrap();
    assert_eq!(same.job.output_dir, PathBuf::from("out/a"));

    // Replace policy swaps the destination job spec but keeps the same id.
    let mut a2 = aurastitch_batch::BatchState {
        version: 1,
        jobs: vec![job("same", "out/a"), job("only_a", "out/a2")],
        created_at: None,
    };
    let rep_replace = a2.merge_from(&b, aurastitch_batch::MergePolicy::Replace);
    assert_eq!(rep_replace.added, 1);
    let same2 = a2.jobs.iter().find(|j| j.job.id == "same").unwrap();
    assert_eq!(same2.job.output_dir, PathBuf::from("out/b"));

    // Skip policy does not change the existing conflicting job.
    let mut a3 = aurastitch_batch::BatchState {
        version: 1,
        jobs: vec![job("same", "out/a"), job("only_a", "out/a2")],
        created_at: None,
    };
    let rep_skip = a3.merge_from(&b, aurastitch_batch::MergePolicy::Skip);
    assert_eq!(rep_skip.added, 1);
    let same3 = a3.jobs.iter().find(|j| j.job.id == "same").unwrap();
    assert_eq!(same3.job.output_dir, PathBuf::from("out/a"));
}

#[test]
fn reorder_and_remove_are_stable_and_do_not_change_ids() {
    fn js(id: &str) -> aurastitch_batch::JobState {
        aurastitch_batch::JobState {
            job: aurastitch_batch::BatchJob {
                id: id.to_string(),
                name: id.to_string(),
                project_path: PathBuf::from("p.json"),
                output_dir: PathBuf::from(format!("out/{id}")),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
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
        }
    }

    let mut st = aurastitch_batch::BatchState {
        version: 1,
        jobs: vec![js("a"), js("b"), js("c")],
        created_at: None,
    };

    st.reorder_jobs_by_id(&["c".into(), "a".into(), "b".into()])
        .unwrap();
    let ids: Vec<String> = st.jobs.iter().map(|j| j.job.id.clone()).collect();
    assert_eq!(ids, vec!["c", "a", "b"]);

    assert!(st.remove_job_by_id("a"));
    let ids2: Vec<String> = st.jobs.iter().map(|j| j.job.id.clone()).collect();
    assert_eq!(ids2, vec!["c", "b"]);
}

#[test]
fn append_is_deterministic_and_surfaces_duplicates() {
    fn bj(id: &str) -> aurastitch_batch::BatchJob {
        aurastitch_batch::BatchJob {
            id: id.to_string(),
            name: id.to_string(),
            project_path: PathBuf::from(format!("{id}.json")),
            output_dir: PathBuf::from(format!("out/{id}")),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }
    }

    let mut dst = aurastitch_batch::BatchState::new(vec![bj("a")]);
    let src = aurastitch_batch::BatchState::new(vec![bj("a"), bj("b")]);

    let rep = dst.append_from(&src);
    assert_eq!(rep.added, 1);
    assert_eq!(rep.duplicates, vec!["a".to_string()]);
    assert!(rep.duplicate_identities.is_empty());
    assert!(dst.jobs.iter().any(|j| j.job.id == "b"));
}

#[test]
fn append_skips_duplicate_job_identity_even_when_ids_differ() {
    fn bj(id: &str) -> aurastitch_batch::BatchJob {
        aurastitch_batch::BatchJob {
            id: id.to_string(),
            name: id.to_string(),
            project_path: PathBuf::from(format!("{id}.json")),
            output_dir: PathBuf::from(format!("out/{id}")),
            template_path: Some(PathBuf::from("templates/default.json")),
            inputs: vec![PathBuf::from("in/a.jpg"), PathBuf::from("in/b.jpg")],
            output_name: Some("pano".to_string()),
            format: None,
            run_align_before: None,
            delete_project_after: None,
        }
    }

    let mut dst = aurastitch_batch::BatchState::new(vec![bj("job-a")]);
    let src = aurastitch_batch::BatchState::new(vec![bj("job-b")]);

    let rep = dst.append_from(&src);
    assert_eq!(rep.added, 0);
    assert!(rep.duplicates.is_empty());
    assert_eq!(rep.duplicate_identities.len(), 1);
    assert_eq!(rep.duplicate_identities[0].existing_id, "job-a");
    assert_eq!(rep.duplicate_identities[0].incoming_id, "job-b");
    assert_eq!(dst.jobs.len(), 1);
}

#[test]
fn load_state_recovers_from_backup_or_tmp_on_partial_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch_state.json");

    let good = aurastitch_batch::BatchState::new(vec![aurastitch_batch::BatchJob {
        id: "jid".to_string(),
        name: "demo".to_string(),
        project_path: PathBuf::from("job/project.json"),
        output_dir: PathBuf::from("out/job"),
        template_path: None,
        inputs: Vec::new(),
        output_name: None,
        format: None,
        run_align_before: None,
        delete_project_after: None,
    }]);
    aurastitch_batch::save_state_atomic(&path, &good).unwrap();
    // A backup is created when overwriting an existing file.
    aurastitch_batch::save_state_atomic(&path, &good).unwrap();
    assert!(path.with_extension("bak").is_file());

    // Corrupt the primary file; loader should fall back to the backup.
    std::fs::write(&path, b"{ this is not json ").unwrap();
    let st = aurastitch_batch::load_state(&path).unwrap();
    assert_eq!(st.jobs.len(), 1);
    assert_eq!(st.jobs[0].job.id, "jid");

    // Corrupt primary and backup, but leave a valid tmp.
    std::fs::write(&path, b"{ not json ").unwrap();
    std::fs::write(path.with_extension("bak"), b"{ still not json ").unwrap();
    std::fs::write(
        path.with_extension("tmp"),
        serde_json::to_vec_pretty(&good).unwrap(),
    )
    .unwrap();
    let st2 = aurastitch_batch::load_state(&path).unwrap();
    assert_eq!(st2.jobs.len(), 1);
    assert_eq!(st2.jobs[0].job.id, "jid");
}

#[test]
fn load_state_prefers_newer_temp_snapshot_even_if_primary_is_valid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch_state.json");

    let base = aurastitch_batch::BatchState::new(vec![aurastitch_batch::BatchJob {
        id: "old".to_string(),
        name: "old".to_string(),
        project_path: PathBuf::from("old.json"),
        output_dir: PathBuf::from("out/old"),
        template_path: None,
        inputs: Vec::new(),
        output_name: None,
        format: None,
        run_align_before: None,
        delete_project_after: None,
    }]);
    aurastitch_batch::save_state_atomic(&path, &base).unwrap();

    std::thread::sleep(std::time::Duration::from_millis(1100));

    let newer = aurastitch_batch::BatchState::new(vec![aurastitch_batch::BatchJob {
        id: "new".to_string(),
        name: "new".to_string(),
        project_path: PathBuf::from("new.json"),
        output_dir: PathBuf::from("out/new"),
        template_path: None,
        inputs: Vec::new(),
        output_name: None,
        format: None,
        run_align_before: None,
        delete_project_after: None,
    }]);
    std::fs::write(
        path.with_extension("tmp"),
        serde_json::to_vec_pretty(&newer).unwrap(),
    )
    .unwrap();

    let loaded = aurastitch_batch::load_state_detailed(&path).unwrap();
    assert_eq!(loaded.state.jobs.len(), 1);
    assert_eq!(loaded.state.jobs[0].job.id, "new");
    assert!(loaded
        .recovery_note
        .as_deref()
        .unwrap_or("")
        .contains("Recovered newer temp"));
}
