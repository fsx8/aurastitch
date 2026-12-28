#![forbid(unsafe_code)]
use std::path::PathBuf;

use anyhow::Context as _;
use aurastitch_core::render::TiledOutput as _;
use clap::{Parser, Subcommand};

fn emit_batch_recovery_note(note: Option<&str>) {
    if let Some(note) = note.filter(|note| !note.trim().is_empty()) {
        eprintln!("warning: {note}");
    }
}

#[derive(Parser, Debug)]
#[command(name = "aurastitch-batch")]
#[command(about = "Batch runner for AuraStitch projects")]
struct Args {
    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run a batch against one or more `*.project.json` files.
    Run {
        /// Project JSON files.
        #[arg(required = true)]
        projects: Vec<PathBuf>,

        /// Output directory for rendered panoramas and reports.
        #[arg(long, default_value = "target/aurastitch-batch/out")]
        out_dir: PathBuf,

        /// Batch state file (for resume).
        #[arg(long, default_value = "target/aurastitch-batch/batch_state.json")]
        state: PathBuf,

        /// Cache directory.
        #[arg(long, default_value = "target/aurastitch-batch/cache")]
        cache_dir: PathBuf,

        /// Maximum attempts per job before giving up.
        #[arg(long, default_value_t = 2)]
        max_attempts: u32,

        /// JPEG quality 1-100 for jobs with format "jpeg"/"jpg" (default: 92,
        /// matching the engine batch path).
        #[arg(long, default_value_t = 92)]
        jpeg_quality: u8,

        /// JPEG chroma subsampling: 444 (full colour, default) | 422 | 420.
        #[arg(long, default_value = "444", value_parser = parse_jpeg_chroma)]
        jpeg_chroma: aurastitch_core::export::options::JpegChroma,

        /// Align-only mode ("-createproject"): solve each job's
        /// alignment and write `<stem>.aligned.project.json` (with the stored
        /// camera solution) into the job's output dir without rendering a
        /// panorama. The input project file is not modified.
        #[arg(long, default_value_t = false)]
        align_only: bool,
    },
    /// Print a summary of the current batch state.
    Status {
        #[arg(long, default_value = "target/aurastitch-batch/batch_state.json")]
        state: PathBuf,
    },

    /// Synthetic throughput/concurrency stress harness.
    ///
    /// Produces per-job logs and a small summary JSON report.
    Stress {
        /// Number of synthetic jobs.
        #[arg(long, default_value_t = 200)]
        jobs: u32,

        /// Worker threads for the queue.
        #[arg(long, default_value_t = 8)]
        workers: usize,

        /// Output directory for per-job artifacts.
        #[arg(long, default_value = "target/aurastitch-batch/stress")]
        out_dir: PathBuf,

        /// Batch state file.
        #[arg(
            long,
            default_value = "target/aurastitch-batch/stress/batch_state.json"
        )]
        state: PathBuf,

        /// Maximum attempts per job.
        #[arg(long, default_value_t = 2)]
        max_attempts: u32,

        /// Fail the first attempt for every Nth job (0 disables).
        #[arg(long, default_value_t = 7)]
        fail_every: u32,

        /// Per-job simulated work time (milliseconds).
        #[arg(long, default_value_t = 2)]
        sleep_ms: u64,
    },
}

struct PipelineJobRunner {
    pipeline: aurastitch_pipeline::Pipeline,
    jpeg: aurastitch_core::export::options::JpegOptions,
    align_only: bool,
}

impl PipelineJobRunner {
    fn new(
        cache_dir: PathBuf,
        jpeg: aurastitch_core::export::options::JpegOptions,
        align_only: bool,
    ) -> Self {
        Self {
            pipeline: aurastitch_pipeline::Pipeline::new(cache_dir),
            jpeg,
            align_only,
        }
    }

    fn load_project(
        job: &aurastitch_batch::BatchJob,
    ) -> anyhow::Result<aurastitch_project::AuraProjectV1> {
        let bytes = aurastitch_core::input_guard::read_regular_file(&job.project_path)
            .with_context(|| format!("read {}", job.project_path.display()))?;
        // Shared parse entry point: applies the same normalization as the
        // CLI's load_json (exif mirroring, metadata placement, validate,
        // lens re-sync, legacy migration) — batch used to bypass it, so the
        // same project could render differently between CLI/desktop and
        // batch.
        aurastitch_project::AuraProjectV1::parse_bytes(&bytes).context("parse project json")
    }

    fn job_stem(job: &aurastitch_batch::BatchJob) -> String {
        job.project_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("project")
            .to_string()
    }

    /// Align-only mode ("-createproject"): solve the project's
    /// alignment and persist the solved poses without rendering. The solved
    /// copy is written to the job's output dir; the input project is left
    /// untouched.
    fn run_align_only(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
        let project = Self::load_project(job)?;
        let _path = aurastitch_batch::output::write_aligned_project(
            &mut self.pipeline,
            job,
            &project,
            // Match `aurastitch-cli batch run`: run the real in-process
            // solver, not the Noop pass-through that ships unoptimized poses.
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )?;
        Ok(())
    }
}

impl aurastitch_batch::JobRunner for PipelineJobRunner {
    fn run(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
        if self.align_only {
            return self.run_align_only(job);
        }

        // Resolve the requested output format up front so unsupported values
        // fail the job before any render time is spent.
        let format = aurastitch_batch::output::resolve_job_output_format(job.format.as_deref())?;

        let project = Self::load_project(job)?;

        // Optional blend planes: the project field drives emission after the
        // main output below. Fail the job here — before render time — when
        // patches meet more than one blend plane. The HDR flag shares the gate:
        // it names the SAME `<stem>_exposure_<n>.tif` files in float form. The HDR
        // schema gates (DNG, LDR/HDR mutual exclusion, merge_using needs
        // planes, merge_using vs hdr_workflow) are already inherited from
        // `load_project`'s `validate_basic`.
        if project.output.blend_planes || project.output.hdr_blend_planes {
            aurastitch_pipeline::blend_planes::validate_patches_single_plane_precondition(&project)
                .context("blend planes")?;
        }

        // HDR merge using (blend-then-merge): the merged true-HDR panorama
        // REPLACES the main output and is written as a 32-bit-float TIFF
        // (desktop non-EXR arm parity), so a low-dynamic-range job format
        // would be silently replaced by a container the job never asked for;
        // fail the job before any render time instead. Exposure fusion is
        // tone-mapped LDR and fits every format.
        if project.photometric.hdr_merge_using == Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr)
        {
            anyhow::ensure!(
                matches!(
                    format,
                    aurastitch_batch::output::BatchOutputFormat::Tiff8
                        | aurastitch_batch::output::BatchOutputFormat::Tiff16
                ),
                "HDR merge using 'true_hdr' produces a float radiance panorama, \
                 but the job output format '{}' is a low-dynamic-range container; \
                 set the job format to 'tiff' or 'tiff16' (the merged panorama is \
                 written as a 32-bit-float TIFF), or use \
                 photometric.hdr_merge_using='exposure_fusion' for LDR output",
                format.canonical_name()
            );
        }

        std::fs::create_dir_all(&job.output_dir)
            .with_context(|| format!("create {}", job.output_dir.display()))?;
        let stem = Self::job_stem(job);
        let out_path = job
            .output_dir
            .join(format!("{stem}.{}", format.extension()));
        let out_raw = job.output_dir.join(format!("{stem}.rgba8"));
        let out_report = job.output_dir.join(format!("{stem}.run_report.json"));

        let mut out = aurastitch_core::render::MemmapTiledOutput::new(out_raw.clone());
        let (_metrics, _cameras, _exposure, _seam, stats, _run_report) =
            self.pipeline.render_final_to_output(
                &job.project_path,
                &project,
                // Match `aurastitch-cli batch run`: run the real in-process
                // solver, not the Noop pass-through that ships unoptimized
                // poses.
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut out,
            )?;
        out.flush().ok();

        let (w, h) = out
            .dimensions()
            .ok_or_else(|| anyhow::anyhow!("missing output dimensions"))?;
        let rgba = out.read_to_vec_rgba8().context("read raw output")?;
        aurastitch_batch::output::write_panorama_rgba8_with_jpeg(
            &out_path, format, w, h, &rgba, self.jpeg,
        )
        .with_context(|| format!("write {}", out_path.display()))?;
        // Source camera EXIF, as the CLI and desktop write it.
        if let Some(exif) = project.output_exif() {
            aurastitch_core::export::exif::embed_exif_in_file(&out_path, &exif)?;
        }

        // Optional blend planes: one
        // full-canvas RGBA 8-bit LZW TIFF per exposure group next to the
        // main output (`<stem>_exposure_<n>.tif`). Only runs when the project
        // enables `output.blend_planes` — off = nothing extra is rendered
        // or written. Reuses the artifacts the main render just computed
        // (cached pipeline).
        if project.output.blend_planes {
            let artifacts = self.pipeline.compute_final_artifacts(
                &job.project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )?;
            let planes =
                aurastitch_pipeline::blend_planes::write_blend_planes(&artifacts, &out_path)
                    .with_context(|| {
                        format!("write blend planes next to {}", out_path.display())
                    })?;
            println!(
                "job {}: wrote {} blend plane(s) next to {}",
                job.id,
                planes.plane_paths.len(),
                out_path.display()
            );
        }

        // Optional HDR blend planes: the SAME `<stem>_exposure_<n>.tif` names as
        // the LDR emission above in scene-linear 32-bit-float radiance
        // normalized by each group's exposure scale. Off = nothing extra is
        // rendered or written. With `photometric.hdr_merge_using` set, the
        // merged panorama REPLACES the main output just written (desktop create
        // parity — the planes are intermediates): True HDR writes a
        // scene-linear 32-bit-float TIFF (IEEEFP/Deflate; gated above to the
        // TIFF job formats) and exposure fusion writes the tone-mapped LDR
        // result in the job's format. The standard render above still ran (it
        // feeds the run report); this overwrite is the documented cost of the
        // blend-then-merge arm, same as the desktop flow.
        if project.output.hdr_blend_planes {
            let artifacts = self.pipeline.compute_final_artifacts(
                &job.project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )?;
            let planes = aurastitch_pipeline::blend_planes::render_hdr_blend_planes(&artifacts)
                .context("HDR blend planes")?;
            let plane_paths = aurastitch_pipeline::blend_planes::write_rendered_hdr_blend_planes(
                &out_path, &planes,
            )
            .with_context(|| format!("write HDR blend planes next to {}", out_path.display()))?;
            println!(
                "job {}: wrote {} HDR blend plane(s) (32-bit float radiance) next to {}",
                job.id,
                plane_paths.len(),
                out_path.display()
            );
            if let Some(mode) = project.photometric.hdr_merge_using {
                let merged =
                    aurastitch_pipeline::blend_planes::merge_hdr_blend_planes(&planes, mode)
                        .context("merge HDR blend planes")?;
                match merged {
                    aurastitch_pipeline::blend_planes::MergedBlendPlanes::Radiance(radiance) => {
                        let (w, h) = radiance.dimensions();
                        let radiance = radiance.into_raw();
                        aurastitch_core::export::formats::tiff::write_rgb32f_tiff_with_icc_and_xmp(
                            &out_path,
                            w,
                            h,
                            &radiance,
                            aurastitch_core::export::options::TiffOptions {
                                compression:
                                    aurastitch_core::export::options::TiffCompression::Deflate,
                                hdr_sample_format:
                                    aurastitch_core::export::options::HdrSampleFormat::Float32,
                                ..Default::default()
                            },
                            None,
                            None,
                        )?;
                        println!(
                            "job {}: merged HDR panorama (true HDR) replaced the main output at {}",
                            job.id,
                            out_path.display()
                        );
                    }
                    aurastitch_pipeline::blend_planes::MergedBlendPlanes::Ldr(fused) => {
                        let (w, h) = fused.dimensions();
                        aurastitch_batch::output::write_panorama_rgba8_with_jpeg(
                            &out_path,
                            format,
                            w,
                            h,
                            fused.as_raw(),
                            self.jpeg,
                        )?;
                        println!(
                            "job {}: exposure-fused panorama replaced the main output at {}",
                            job.id,
                            out_path.display()
                        );
                    }
                }
            }
        }

        // Minimal run report (cache counters + stage counts). Timings are tracked in-pipeline.
        let mut report = aurastitch_metrics::RunReport::default();
        for (k, v) in &stats.computed {
            report.pipeline.insert(format!("computed:{k}"), *v);
        }
        for (k, v) in &stats.reused {
            report.pipeline.insert(format!("reused:{k}"), *v);
        }
        std::fs::write(&out_report, serde_json::to_string_pretty(&report)?)
            .with_context(|| format!("write {}", out_report.display()))?;

        Ok(())
    }
}

/// Preserve ordinary output paths, but namespace colliding project stems.
/// New jobs are changed before the queue is persisted; resumed queues are
/// validated separately so a legacy unsafe queue cannot silently overwrite.
fn separate_colliding_job_outputs(jobs: &mut [aurastitch_batch::BatchJob]) {
    use sha2::{Digest, Sha256};
    let mut counts = std::collections::BTreeMap::new();
    for job in jobs.iter() {
        *counts
            .entry((
                job.output_dir.clone(),
                PipelineJobRunner::job_stem(job).to_lowercase(),
            ))
            .or_insert(0usize) += 1;
    }
    for job in jobs {
        let stem = PipelineJobRunner::job_stem(job);
        if counts[&(job.output_dir.clone(), stem.to_lowercase())] > 1 {
            let path = std::fs::canonicalize(&job.project_path)
                .unwrap_or_else(|_| job.project_path.clone());
            let hash = hex::encode(Sha256::digest(path.as_os_str().as_encoded_bytes()));
            job.output_dir = job.output_dir.join(format!("{stem}-{}", &hash[..16]));
        }
    }
}

fn validate_job_outputs(state: &aurastitch_batch::BatchState) -> anyhow::Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for entry in &state.jobs {
        let job = &entry.job;
        let dir = std::fs::canonicalize(&job.output_dir).unwrap_or_else(|_| job.output_dir.clone());
        anyhow::ensure!(seen.insert((dir, PipelineJobRunner::job_stem(job).to_lowercase())),
            "batch jobs would overwrite the same output; use a fresh --state path or give the saved jobs distinct output directories");
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    match args.cmd {
        Command::Run {
            projects,
            out_dir,
            state,
            cache_dir,
            max_attempts,
            jpeg_quality,
            jpeg_chroma,
            align_only,
        } => {
            let mut jobs: Vec<aurastitch_batch::BatchJob> = projects
                .into_iter()
                .map(|p| {
                    let id = p.display().to_string();
                    aurastitch_batch::BatchJob {
                        id,
                        name: "".to_string(),
                        project_path: p,
                        output_dir: out_dir.clone(),
                        template_path: None,
                        inputs: Vec::new(),
                        output_name: None,
                        format: None,
                        run_align_before: None,
                        delete_project_after: None,
                    }
                })
                .collect();

            separate_colliding_job_outputs(&mut jobs);
            let mut state_obj = if state.is_file() {
                let loaded = aurastitch_batch::load_state_detailed(&state)?;
                emit_batch_recovery_note(loaded.recovery_note.as_deref());
                let mut loaded_state = loaded.state;
                // The projects on THIS command line must not be silently
                // dropped just because a state file exists: merge them in
                // (dedup by job id, so re-invoking the same batch is a no-op).
                if !jobs.is_empty() {
                    aurastitch_batch::add_jobs_dedup(&mut loaded_state, jobs);
                }
                loaded_state
            } else {
                aurastitch_batch::BatchState::new(jobs)
            };

            validate_job_outputs(&state_obj)?;
            let mut runner = PipelineJobRunner::new(
                cache_dir,
                aurastitch_core::export::options::JpegOptions {
                    quality: jpeg_quality,
                    chroma: jpeg_chroma,
                },
                align_only,
            );
            state_obj = aurastitch_batch::run_batch(&state, state_obj, &mut runner, max_attempts)?;
            if !state_obj.is_done() {
                anyhow::bail!("batch finished with failures");
            }
            Ok(())
        }
        Command::Status { state } => {
            let loaded = aurastitch_batch::load_state_detailed(&state)?;
            emit_batch_recovery_note(loaded.recovery_note.as_deref());
            let state_obj = loaded.state;
            let mut counts: std::collections::BTreeMap<String, u32> =
                std::collections::BTreeMap::new();
            for j in &state_obj.jobs {
                // Plain variant names: formatting the key a second time with
                // `{:?}` used to print quoted debug strings (`"Pending": 3`).
                let name = match j.status {
                    aurastitch_batch::JobStatus::Pending => "Pending",
                    aurastitch_batch::JobStatus::Running => "Running",
                    aurastitch_batch::JobStatus::Done => "Done",
                    aurastitch_batch::JobStatus::Failed => "Failed",
                };
                *counts.entry(name.to_string()).or_insert(0u32) += 1;
            }
            for (k, v) in counts {
                println!("{k}: {v}");
            }
            Ok(())
        }
        Command::Stress {
            jobs,
            workers,
            out_dir,
            state,
            max_attempts,
            fail_every,
            sleep_ms,
        } => {
            std::fs::create_dir_all(&out_dir)
                .with_context(|| format!("create {}", out_dir.display()))?;
            if let Some(parent) = state.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("create {}", parent.display()))?;
            }

            let mut queue = Vec::new();
            for i in 0..jobs {
                let id = format!("job-{i:06}");
                queue.push(aurastitch_batch::BatchJob {
                    id: id.clone(),
                    name: id,
                    project_path: PathBuf::from("synthetic"),
                    output_dir: out_dir.join(format!("j{i:06}")),
                    template_path: None,
                    inputs: Vec::new(),
                    output_name: None,
                    format: None,
                    run_align_before: None,
                    delete_project_after: None,
                });
            }
            let state0 = aurastitch_batch::BatchState::new(queue);
            aurastitch_batch::save_state_atomic(&state, &state0)?;

            let attempts: std::sync::Arc<
                std::sync::Mutex<std::collections::BTreeMap<String, u32>>,
            > = std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new()));

            #[derive(Clone)]
            struct StressRunner {
                attempts: std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, u32>>>,
                fail_every: u32,
                sleep_ms: u64,
            }
            impl aurastitch_batch::JobRunner for StressRunner {
                fn run(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
                    std::fs::create_dir_all(&job.output_dir)?;
                    if self.sleep_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(self.sleep_ms));
                    }
                    if self.fail_every > 0 {
                        // Fail first attempt for every Nth job.
                        let suffix = job.id.rsplit('-').next().unwrap_or("0");
                        if let Ok(idx) = suffix.parse::<u32>() {
                            if idx % self.fail_every == 0 {
                                let mut m = self.attempts.lock().unwrap();
                                let c = m.entry(job.id.clone()).or_insert(0);
                                if *c == 0 {
                                    *c = 1;
                                    anyhow::bail!("synthetic failure")
                                }
                            }
                        }
                    }
                    std::fs::write(job.output_dir.join("done.txt"), b"ok")?;
                    Ok(())
                }
            }

            let t0 = std::time::Instant::now();
            let proto = StressRunner {
                attempts: attempts.clone(),
                fail_every,
                sleep_ms,
            };
            let final_state = aurastitch_batch::run_batch_workers(
                &state,
                state0,
                move || Box::new(proto.clone()) as Box<dyn aurastitch_batch::JobRunner + Send>,
                max_attempts,
                workers,
            )?;

            let mut counts: std::collections::BTreeMap<String, u32> =
                std::collections::BTreeMap::new();
            for j in &final_state.jobs {
                *counts
                    .entry(format!("{:?}", j.status).to_ascii_lowercase())
                    .or_insert(0) += 1;
            }
            let rep = serde_json::json!({
                "version": 1,
                "jobs": jobs,
                "workers": workers,
                "max_attempts": max_attempts,
                "fail_every": fail_every,
                "sleep_ms": sleep_ms,
                "elapsed_ms": t0.elapsed().as_millis(),
                "counts": counts,
                "state": state,
                "out_dir": out_dir,
            });
            let rep_path = out_dir.join("stress_report.json");
            std::fs::write(&rep_path, serde_json::to_vec_pretty(&rep)?)
                .with_context(|| format!("write {}", rep_path.display()))?;
            println!("{}", serde_json::to_string_pretty(&rep)?);

            if !final_state.is_done() {
                anyhow::bail!("stress run finished with failures")
            }
            Ok(())
        }
    }
}

fn parse_jpeg_chroma(s: &str) -> Result<aurastitch_core::export::options::JpegChroma, String> {
    aurastitch_core::export::options::JpegChroma::parse(s)
        .ok_or_else(|| format!("invalid JPEG chroma '{s}' (use 444, 422 or 420)"))
}

#[cfg(test)]
mod output_collision_tests {
    #[test]
    fn same_stem_projects_get_distinct_stable_output_directories() {
        let jobs = ["a/project.json", "b/project.json", "c/unique.json"].map(|path| {
            aurastitch_batch::BatchJob {
                id: path.into(),
                name: String::new(),
                project_path: path.into(),
                output_dir: "out".into(),
                template_path: None,
                inputs: vec![],
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            }
        });
        let mut separated = jobs.clone();
        super::separate_colliding_job_outputs(&mut separated);
        assert_ne!(separated[0].output_dir, separated[1].output_dir);
        assert_eq!(separated[2].output_dir, jobs[2].output_dir);
        let mut again = jobs.clone();
        super::separate_colliding_job_outputs(&mut again);
        assert_eq!(separated, again);
        assert!(
            super::validate_job_outputs(&aurastitch_batch::BatchState::new(jobs.to_vec())).is_err()
        );
        assert!(
            super::validate_job_outputs(&aurastitch_batch::BatchState::new(separated.to_vec()))
                .is_ok()
        );
    }
}
