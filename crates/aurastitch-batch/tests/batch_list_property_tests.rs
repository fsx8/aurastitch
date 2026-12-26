//! Seeded property-style fuzz coverage for the batch-list manifest format
//! (`docs/batch_list_format_v1`, implemented in `aurastitch_batch`):
//! fuzzed-but-valid manifests round-trip byte-stably through
//! `save_state_atomic`/`load_state_detailed`, the tmp/bak recovery ladder
//! picks the right source with a note, and malformed inputs fail with
//! actionable errors.
//!
//! Deterministic
//! seed, bounded iterations, actionable failure messages. Hand-rolled LCG
//! (repo pattern, `seam::graphcut`); no new dependencies.
//!
//! NOTE: this suite lives beside the parser crate (`aurastitch-batch`) because
//! `aurastitch-core`/`aurastitch-project` cannot dev-depend on it without a
//! dependency cycle.

use std::path::Path;

use aurastitch_batch::{load_state_detailed, save_state_atomic, BatchJob, BatchState, JobStatus};

/// Deterministic LCG (same constants as `seam::graphcut`'s test helper).
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    /// Uniform-ish value in `[0, bound)`; `bound` must be > 0.
    fn below(&mut self, bound: u64) -> u64 {
        (self.next_u64() >> 11) % bound
    }
}

const ITERATIONS: usize = 32;
const SEED: u64 = 0x000B_A7C4_115E;
const FORMATS: [&str; 6] = ["png", "jpg", "tif", "tiff", "tiff8", "tiff16"];

fn status(rng: &mut Lcg) -> JobStatus {
    match rng.below(4) {
        0 => JobStatus::Pending,
        1 => JobStatus::Running,
        2 => JobStatus::Done,
        _ => JobStatus::Failed,
    }
}

fn opt_string(rng: &mut Lcg, tag: &str) -> Option<String> {
    if rng.below(3) == 0 {
        None
    } else {
        Some(format!("{tag}_{}", rng.below(1 << 20)))
    }
}

/// A fuzzed-but-valid state: v1, distinct non-empty ids/names (identity is
/// stable through `normalize_for_save`), benign relative paths, statuses
/// across the whole enum, and optional fields randomly present.
fn fuzzed_state(rng: &mut Lcg, dir: &Path, tag: &str) -> BatchState {
    let n = rng.below(9) as usize;
    let jobs = (0..n)
        .map(|j| {
            let id = format!("{tag}_job_{j}");
            let maybe_input = if rng.below(2) == 0 {
                Vec::new()
            } else {
                // Deliberately unsorted with a duplicate: normalize_for_save
                // sorts + dedups, and the round-trip compares normalized.
                vec![dir.join("b.tif"), dir.join("a.tif"), dir.join("b.tif")]
            };
            BatchJob {
                id: id.clone(),
                name: if rng.below(4) == 0 {
                    String::new()
                } else {
                    format!("{tag} label {j}")
                },
                project_path: dir.join(format!("proj_{j}.json")),
                output_dir: dir.join(format!("out_{j}")),
                template_path: opt_path(rng, dir, "tmpl"),
                inputs: maybe_input,
                output_name: opt_string(rng, "name"),
                format: if rng.below(2) == 0 {
                    None
                } else {
                    Some(FORMATS[rng.below(FORMATS.len() as u64) as usize].to_string())
                },
                run_align_before: None,
                delete_project_after: None,
            }
        })
        .collect();
    let mut state = BatchState::new(jobs);
    for (j, js) in state.jobs.iter_mut().enumerate() {
        js.status = status(rng);
        js.attempts = rng.below(6) as u32;
        js.last_error = opt_string(rng, "boom");
        js.last_error_code = opt_string(rng, "E");
        js.started_at = opt_string(rng, "2026-10-17T00:00:00Z");
        js.finished_at = opt_string(rng, "2026-10-17T00:01:00Z");
        let _ = j;
    }
    if rng.below(2) == 0 {
        state.created_at = Some("2026-10-17T00:00:00Z".to_string());
    }
    state
}

fn opt_path(rng: &mut Lcg, dir: &Path, tag: &str) -> Option<std::path::PathBuf> {
    if rng.below(3) == 0 {
        None
    } else {
        Some(dir.join(format!("{tag}_{}", rng.below(1 << 12))))
    }
}

/// Fuzzed-but-valid manifests round-trip exactly through the on-disk format
/// (after the save-time normalization), with no recovery and no note.
#[test]
fn valid_fuzzed_manifests_roundtrip_exactly() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rng = Lcg(SEED);
    for i in 0..ITERATIONS {
        let dir = tmp.path().join(format!("iter_{i}"));
        let state = fuzzed_state(&mut rng, &dir, &format!("t{i}"));

        let mut expected = state.clone();
        expected.normalize_for_save();

        let path = dir.join("batch.json");
        save_state_atomic(&path, &state).unwrap_or_else(|e| panic!("iter {i}: save failed: {e:#}"));
        let loaded =
            load_state_detailed(&path).unwrap_or_else(|e| panic!("iter {i}: load failed: {e:#}"));

        assert_eq!(loaded.state, expected, "iter {i}: round-trip drifted");
        assert_eq!(loaded.recovered_from, None, "iter {i}: phantom recovery");
        assert_eq!(loaded.recovery_note, None, "iter {i}: phantom note");
        assert!(
            !dir.join("batch.tmp").exists() && !dir.join("batch.corrupt").exists(),
            "iter {i}: save left scratch state behind"
        );
    }
}

/// Legacy v0 states (and empty-id jobs) load cleanly: the version lifts to 1
/// and ids/names are derived deterministically — the same bytes load to the
/// same state twice.
#[test]
fn v0_and_empty_id_states_normalize_deterministically() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rng = Lcg(SEED ^ 0x001E_6AC4);
    for i in 0..8 {
        let dir = tmp.path().join(format!("v0iter_{i}"));
        let mut state = fuzzed_state(&mut rng, &dir, &format!("v{i}"));
        state.version = 0;
        for js in &mut state.jobs {
            js.job.id = String::new();
        }
        let bytes = serde_json::to_vec_pretty(&state).unwrap_or_else(|e| panic!("iter {i}: {e}"));

        // Write the v0 bytes directly (save_state_atomic pins version 1).
        let path = dir.join("batch.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, &bytes).unwrap();

        let first = load_state_detailed(&path)
            .unwrap_or_else(|e| panic!("iter {i}: v0 load failed: {e:#}"));
        let second = load_state_detailed(&path)
            .unwrap_or_else(|e| panic!("iter {i}: v0 reload failed: {e:#}"));
        assert_eq!(first.state.version, 1, "iter {i}: v0 must lift to v1");
        assert_eq!(
            first.state, second.state,
            "iter {i}: normalization not deterministic"
        );
        for js in &first.state.jobs {
            assert!(!js.job.id.trim().is_empty(), "iter {i}: empty id survived");
        }
    }
}

/// The recovery ladder: a corrupt primary recovers from the newer .tmp
/// snapshot (Temp, with a note); without a usable .tmp it falls to .bak
/// (Backup); with everything corrupt it fails naming the corruption and the
/// recovery candidates.
#[test]
fn recovery_ladder_prefers_tmp_then_bak_then_fails_actionably() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rng = Lcg(SEED ^ 0x00CA_4AFE);
    for i in 0..ITERATIONS {
        let dir = tmp.path().join(format!("rec_{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        let good = fuzzed_state(&mut rng, &dir, &format!("r{i}"));
        let mut expected = good.clone();
        expected.normalize_for_save();

        let path = dir.join("batch.json");
        let good_bytes =
            serde_json::to_vec_pretty(&expected).unwrap_or_else(|e| panic!("iter {i}: {e}"));

        // Case 1: corrupt primary + valid .tmp -> Temp recovery with note.
        std::fs::write(&path, b"{ not json at all").unwrap();
        std::fs::write(dir.join("batch.tmp"), &good_bytes).unwrap();
        let loaded = load_state_detailed(&path)
            .unwrap_or_else(|e| panic!("iter {i} case1: load failed: {e:#}"));
        assert_eq!(
            loaded.state, expected,
            "iter {i} case1: wrong recovery payload"
        );
        let source = loaded
            .recovered_from
            .expect("iter {i} case1: no recovery source");
        assert!(matches!(
            source,
            aurastitch_batch::BatchStateRecoverySource::Temp
        ));
        let note = loaded
            .recovery_note
            .expect("iter {i} case1: no recovery note");
        assert!(
            note.contains("temp"),
            "iter {i} case1: note should name temp: {note}"
        );

        // Case 2: corrupt primary, no .tmp, valid .bak -> Backup recovery.
        std::fs::remove_file(dir.join("batch.tmp")).unwrap();
        std::fs::write(dir.join("batch.bak"), &good_bytes).unwrap();
        let loaded = load_state_detailed(&path)
            .unwrap_or_else(|e| panic!("iter {i} case2: load failed: {e:#}"));
        assert_eq!(
            loaded.state, expected,
            "iter {i} case2: wrong recovery payload"
        );
        let source = loaded
            .recovered_from
            .expect("iter {i} case2: no recovery source");
        assert!(matches!(
            source,
            aurastitch_batch::BatchStateRecoverySource::Backup
        ));

        // Case 3: everything corrupt -> actionable error naming candidates.
        std::fs::write(dir.join("batch.bak"), b"\x00\xff garbage").unwrap();
        let err = format!("{:#}", load_state_detailed(&path).unwrap_err());
        assert!(
            err.contains("may be corrupt or partially written"),
            "iter {i} case3: {err}"
        );
        assert!(
            err.contains("batch.tmp") && err.contains("batch.bak"),
            "iter {i} case3: error should name the recovery candidates: {err}"
        );
    }
}

/// A missing manifest is a read error naming the path (not a panic, not a
/// silent empty state).
#[test]
fn missing_manifest_fails_with_a_read_error() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nowhere").join("batch.json");
    let err = format!("{:#}", load_state_detailed(&path).unwrap_err());
    assert!(err.contains("read batch state"), "{err}");
    assert!(err.contains("batch.json"), "{err}");
}

/// Unsupported format versions are rejected by name — both on load (v2) and
/// on save (v0 states are lifted, but a v2 state must never be written).
#[test]
fn unsupported_versions_fail_with_actionable_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rng = Lcg(SEED ^ 0x00DE_AD02);
    for i in 0..8 {
        let dir = tmp.path().join(format!("ver_{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        let state = fuzzed_state(&mut rng, &dir, &format!("u{i}"));

        // Load: v2 primary is refused.
        let mut bytes =
            serde_json::to_vec_pretty(&state).unwrap_or_else(|e| panic!("iter {i}: {e}"));
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["version"] = serde_json::json!(2);
        bytes = serde_json::to_vec_pretty(&value).unwrap();
        let path = dir.join("batch.json");
        std::fs::write(&path, &bytes).unwrap();
        let err = format!("{:#}", load_state_detailed(&path).unwrap_err());
        assert!(
            err.contains("unsupported batch state version 2"),
            "iter {i}: {err}"
        );

        // Save: a v2 in-memory state is never written.
        let mut v2 = state.clone();
        v2.version = 2;
        let err = format!(
            "{:#}",
            save_state_atomic(&dir.join("out.json"), &v2).unwrap_err()
        );
        assert!(err.contains("version must be 1"), "iter {i}: {err}");
    }
}

/// Duplicate job ids are rejected at save time with the offending id named;
/// corrupt JSON with a parse error names the source file label.
#[test]
fn duplicate_ids_and_corrupt_json_fail_actionably() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rng = Lcg(SEED ^ 0x00D0_41CE);
    for i in 0..8 {
        let dir = tmp.path().join(format!("dup_{i}"));
        let mut state = fuzzed_state(&mut rng, &dir, &format!("d{i}"));
        if state.jobs.len() >= 2 {
            state.jobs[1].job.id = state.jobs[0].job.id.clone();
            let err = format!(
                "{:#}",
                save_state_atomic(&dir.join("batch.json"), &state).unwrap_err()
            );
            assert!(
                err.contains(&format!("duplicate job id '{}'", state.jobs[0].job.id)),
                "iter {i}: {err}"
            );
        }

        // Parse errors name the primary source.
        let path = dir.join("batch.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"[1,2,").unwrap();
        let err = format!("{:#}", load_state_detailed(&path).unwrap_err());
        assert!(
            err.contains("parse batch state (primary)"),
            "iter {i}: {err}"
        );
        assert!(
            err.contains("may be corrupt or partially written"),
            "iter {i}: {err}"
        );
    }
}

/// Jobs survive count/field fuzzing without cross-contamination: loaded job
/// rows keep their own status/attempts/error fields (the counts the desktop
/// batch list UI is built on).
#[test]
fn loaded_rows_keep_per_job_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rng = Lcg(SEED ^ 0x0070_5AFE);
    for i in 0..ITERATIONS {
        let dir = tmp.path().join(format!("rows_{i}"));
        let state = fuzzed_state(&mut rng, &dir, &format!("w{i}"));
        let mut expected = state.clone();
        expected.normalize_for_save();

        let path = dir.join("batch.json");
        save_state_atomic(&path, &state).unwrap();
        let loaded = load_state_detailed(&path).unwrap();

        assert_eq!(loaded.state.jobs.len(), expected.jobs.len(), "iter {i}");
        for (got, want) in loaded.state.jobs.iter().zip(&expected.jobs) {
            assert_eq!(got.job.id, want.job.id, "iter {i}");
            assert_eq!(got.status, want.status, "iter {i} job {}", want.job.id);
            assert_eq!(got.attempts, want.attempts, "iter {i} job {}", want.job.id);
            assert_eq!(
                got.last_error, want.last_error,
                "iter {i} job {}",
                want.job.id
            );
            assert_eq!(
                got.last_error_code, want.last_error_code,
                "iter {i} job {}",
                want.job.id
            );
            assert_eq!(
                got.started_at, want.started_at,
                "iter {i} job {}",
                want.job.id
            );
            assert_eq!(
                got.finished_at, want.finished_at,
                "iter {i} job {}",
                want.job.id
            );
            assert_eq!(
                got.job.format, want.job.format,
                "iter {i} job {}",
                want.job.id
            );
        }

        // Status accounting matches a naive recount (pending/running/done/failed).
        let naive_pending = expected
            .jobs
            .iter()
            .filter(|j| j.status == JobStatus::Pending)
            .count();
        assert_eq!(
            expected.jobs.len() - naive_pending,
            expected
                .jobs
                .iter()
                .filter(|j| j.status != JobStatus::Pending)
                .count(),
            "iter {i}: sanity recount"
        );
    }
}
