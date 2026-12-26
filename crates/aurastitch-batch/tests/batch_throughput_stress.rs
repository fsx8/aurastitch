use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[test]
fn stress_suite_covers_concurrency_retries_autosave_and_resume_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let state_path = tmp.path().join("batch_state.json");
    let out_root = tmp.path().join("out");

    // Build a moderately sized synthetic queue.
    let mut jobs = Vec::new();
    for i in 0..60u32 {
        jobs.push(aurastitch_batch::BatchJob {
            id: format!("job-{i:03}"),
            name: format!("job-{i:03}"),
            project_path: PathBuf::from(format!("p-{i:03}.json")),
            output_dir: out_root.join(format!("j{i:03}")),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        });
    }
    let state0 = aurastitch_batch::BatchState::new(jobs);

    // Runner: fails once for every 7th job, then succeeds.
    let failures: Arc<Mutex<std::collections::BTreeMap<String, u32>>> =
        Arc::new(Mutex::new(std::collections::BTreeMap::new()));
    #[derive(Clone)]
    struct Runner {
        failures: Arc<Mutex<std::collections::BTreeMap<String, u32>>>,
    }
    impl aurastitch_batch::JobRunner for Runner {
        fn run(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
            std::fs::create_dir_all(&job.output_dir)?;
            let id = job.id.clone();
            if id.ends_with("0") || id.ends_with("7") {
                let mut m = self.failures.lock().unwrap();
                let c = m.entry(id.clone()).or_insert(0);
                if *c == 0 {
                    *c = 1;
                    anyhow::bail!("simulated failure")
                }
            }
            // Small sleep to increase contention on autosave.
            std::thread::sleep(std::time::Duration::from_millis(2));
            std::fs::write(job.output_dir.join("done.txt"), b"ok")?;
            Ok(())
        }
    }

    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done_reader = done.clone();
    let state_path_reader = state_path.clone();

    // Concurrent reader: repeatedly parses the state file while autosave updates it.
    let reader = std::thread::spawn(move || {
        while !done_reader.load(std::sync::atomic::Ordering::SeqCst) {
            if state_path_reader.is_file() {
                aurastitch_batch::load_state(&state_path_reader).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    });

    let runner_proto = Runner {
        failures: failures.clone(),
    };
    let state_final = aurastitch_batch::run_batch_workers(
        &state_path,
        state0,
        move || Box::new(runner_proto.clone()) as Box<dyn aurastitch_batch::JobRunner + Send>,
        2,
        8,
    )
    .unwrap();
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    reader.join().unwrap();

    assert!(state_final
        .jobs
        .iter()
        .all(|j| j.status == aurastitch_batch::JobStatus::Done));

    // Resume behavior: mark a job as running and ensure the runner recovers it.
    let mut st = state_final.clone();
    st.jobs[0].status = aurastitch_batch::JobStatus::Running;
    aurastitch_batch::save_state_atomic(&state_path, &st).unwrap();
    let loaded = aurastitch_batch::load_state(&state_path).unwrap();
    let state_final2 = aurastitch_batch::run_batch_workers(
        &state_path,
        loaded,
        {
            let failures = failures.clone();
            move || {
                Box::new(Runner {
                    failures: failures.clone(),
                }) as Box<dyn aurastitch_batch::JobRunner + Send>
            }
        },
        2,
        4,
    )
    .unwrap();
    assert_eq!(
        state_final2.jobs[0].status,
        aurastitch_batch::JobStatus::Done
    );
}
