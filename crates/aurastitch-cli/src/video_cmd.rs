//! Video commands: frame ingest, per-frame stitching and encoding.

use super::*;

pub(crate) fn run_video_ingest(args: VideoIngestArgs) -> anyhow::Result<()> {
    std::fs::create_dir_all(&args.out_dir)
        .with_context(|| format!("create {}", args.out_dir.display()))?;
    let manifest_path = args
        .manifest
        .clone()
        .unwrap_or_else(|| args.out_dir.join("frames_manifest.json"));

    let (camera_dirs, source_videos): (Vec<PathBuf>, Vec<Option<PathBuf>>) =
        if !args.camera_video.is_empty() {
            let extract_root = args.out_dir.join("extracted_frames");
            let dirs = video::extract_frames_from_videos(
                &args.camera_video,
                &extract_root,
                video::ExtractFramesOptions {
                    fps: args.fps,
                    image_format: args.image_format.clone(),
                    ffmpeg_bin: args.ffmpeg_bin.clone(),
                },
            )?;
            let mut vids = Vec::with_capacity(args.camera_video.len());
            for v in &args.camera_video {
                vids.push(Some(v.clone()));
            }
            (dirs, vids)
        } else {
            anyhow::ensure!(
                !args.camera_dir.is_empty(),
                "video ingest requires --camera-video ... or --camera-dir ..."
            );
            (args.camera_dir.clone(), vec![None; args.camera_dir.len()])
        };

    let mut m = video::build_manifest_from_camera_dirs(
        &camera_dirs,
        &manifest_path,
        video::BuildManifestOptions {
            pattern: args.pattern.clone(),
            recursive: args.recursive,
            drop_incomplete: args.drop_incomplete,
            fps: args.fps,
        },
    )?;

    // Fill in source video paths when ingesting from video.
    let base_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    for (i, cam) in m.cameras.iter_mut().enumerate() {
        if let Some(v) = source_videos.get(i).and_then(|x| x.clone()) {
            cam.source_video = Some(project_rel_path(base_dir, &v)?);
        }
    }

    m.save_json(&manifest_path)?;

    let out = serde_json::json!({
        "manifest": manifest_path,
        "cameras": m.cameras.len(),
        "frames": m.frames.len(),
        "dropped": m.dropped.len(),
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

pub(crate) fn run_video_encode(args: VideoEncodeArgs) -> anyhow::Result<()> {
    video::encode_frames_to_video(
        &args.frames_dir,
        &args.out,
        video::FfmpegEncodeOptions {
            fps: args.fps,
            codec: args.codec,
            crf: args.crf,
            pix_fmt: args.pix_fmt,
            ffmpeg_bin: args.ffmpeg_bin,
            input_pattern: args.input_pattern,
        },
    )?;
    let out = serde_json::json!({
        "out": args.out,
        "frames_dir": args.frames_dir,
        "fps": args.fps,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

pub(crate) fn run_video_stitch(
    args: VideoStitchArgs,
    vram_cap_bytes_global: Option<u64>,
) -> anyhow::Result<()> {
    fn job_scratch_dir(root: &Path, job: &aurastitch_batch::BatchJob) -> PathBuf {
        batch_job_scratch_dir(root, job)
    }

    std::fs::create_dir_all(&args.out_dir)
        .with_context(|| format!("create {}", args.out_dir.display()))?;

    // Best-effort: fix Rayon inner parallelism for deterministic floating-point reductions.
    // This still allows cross-frame parallelism via `--workers`.
    if args.inner_threads > 0 {
        std::env::set_var("RAYON_NUM_THREADS", format!("{}", args.inner_threads));
        if let Err(e) = rayon::ThreadPoolBuilder::new()
            .num_threads(args.inner_threads)
            .build_global()
        {
            tracing::debug!("rayon global pool already initialized: {e}");
        }
    }

    let manifest = video::VideoFramesManifestV1::load_json(&args.manifest)?;
    let manifest_dir = args.manifest.parent().unwrap_or_else(|| Path::new("."));

    let reference = aurastitch_project::AuraProjectV1::load_json(&args.reference_project)
        .map_err(|e| ExitCodeError::new(10, format!("project load failed: {e:#}")))?;

    if !manifest.frames.is_empty() {
        anyhow::ensure!(
            manifest.frames[0].images.len() == reference.images.len(),
            "manifest camera count ({}) does not match reference project image count ({})",
            manifest.frames[0].images.len(),
            reference.images.len()
        );
    }

    let cache_dir = args
        .cache_dir
        .clone()
        .unwrap_or_else(|| args.out_dir.join(".aurastitch-cache"));
    let scratch_root = args
        .scratch_dir
        .clone()
        .unwrap_or_else(|| args.out_dir.join(".aurastitch-scratch"));
    std::fs::create_dir_all(&cache_dir)
        .with_context(|| format!("create {}", cache_dir.display()))?;
    std::fs::create_dir_all(&scratch_root)
        .with_context(|| format!("create {}", scratch_root.display()))?;

    let jobs_dir = args
        .jobs_dir
        .clone()
        .unwrap_or_else(|| args.out_dir.join("jobs"));
    let frames_dir = args
        .frames_dir
        .clone()
        .unwrap_or_else(|| args.out_dir.join("frames"));
    std::fs::create_dir_all(&jobs_dir).with_context(|| format!("create {}", jobs_dir.display()))?;
    std::fs::create_dir_all(&frames_dir)
        .with_context(|| format!("create {}", frames_dir.display()))?;

    let state_path = args
        .state
        .clone()
        .unwrap_or_else(|| args.out_dir.join("batch_state.json"));
    let report_path = args
        .report
        .clone()
        .unwrap_or_else(|| args.out_dir.join("frame_report.json"));

    // Compute the alignment lock once from the reference project.
    // If the reference already carries a sequence lock, reuse it.
    let lock = if let Some(lock) = reference
        .sequence
        .as_ref()
        .and_then(|s| (s.enabled).then_some(s))
        .and_then(|s| s.alignment_lock.clone())
    {
        lock
    } else {
        video::compute_alignment_lock_from_reference_project(
            &args.reference_project,
            &cache_dir,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )?
    };

    // Write per-frame projects + build the batch queue.
    let mut jobs: Vec<aurastitch_batch::BatchJob> = Vec::new();
    for f in &manifest.frames {
        let job_out = jobs_dir.join(&f.name);
        std::fs::create_dir_all(&job_out)
            .with_context(|| format!("create {}", job_out.display()))?;
        let project_out = job_out.join("project.json");

        let mut abs_images = Vec::with_capacity(f.images.len());
        for p in &f.images {
            if p.as_os_str().is_empty() {
                anyhow::bail!("frame '{}' has an empty image path", f.name);
            }
            let abs = if p.is_absolute() {
                p.clone()
            } else {
                manifest_dir.join(p)
            };
            abs_images.push(abs);
        }

        let frame_project = video::build_reuse_project_for_frame(
            &reference,
            // The reference project FILE's parent is the dir its
            // sidecar assets resolve against.
            args.reference_project
                .parent()
                .unwrap_or_else(|| std::path::Path::new(".")),
            &job_out,
            &abs_images,
            lock.clone(),
        )?;
        // Queue-level resume: if the per-frame project already exists, keep it stable.
        if !(args.resume && project_out.is_file()) {
            frame_project.save_json(&project_out)?;
        }

        jobs.push(aurastitch_batch::BatchJob {
            id: f.name.clone(),
            name: f.name.clone(),
            project_path: project_out,
            output_dir: job_out,
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        });
    }

    let state0 = if state_path.is_file() && args.resume {
        let loaded = aurastitch_batch::load_state(&state_path)?;
        anyhow::ensure!(
            loaded.jobs.len() == jobs.len(),
            "video stitch resume state mismatch: state has {} jobs but manifest has {}",
            loaded.jobs.len(),
            jobs.len()
        );
        for (i, js) in loaded.jobs.iter().enumerate() {
            let want = &jobs[i];
            anyhow::ensure!(
                js.job.id == want.id,
                "video stitch resume state mismatch at index {}: state job_id='{}' manifest job_id='{}'",
                i,
                js.job.id,
                want.id
            );
            anyhow::ensure!(
                js.job.project_path == want.project_path,
                "video stitch resume state mismatch at index {}: project_path differs",
                i
            );
            anyhow::ensure!(
                js.job.output_dir == want.output_dir,
                "video stitch resume state mismatch at index {}: output_dir differs",
                i
            );
        }
        loaded
    } else {
        let state0 = aurastitch_batch::BatchState::new(jobs);
        aurastitch_batch::save_state_atomic(&state_path, &state0)?;
        state0
    };

    // Consistent with the root dispatch: --gpu parse failures are generic
    // errors (exit 1), not a video-specific usage code.
    let (gpu_on, gpu_device_id) = parse_gpu_selection(&args.gpu)?;
    // Same subcommand-local device re-set as run_stitch (see there).
    match gpu_device_id.as_ref() {
        Some(id) => std::env::set_var("AURASTITCH_GPU_DEVICE_ID", id),
        None => std::env::remove_var("AURASTITCH_GPU_DEVICE_ID"),
    }
    let ba_backend = parse_ba_backend(&args.ba_backend)?;
    anyhow::ensure!(
        matches!(
            ba_backend,
            aurastitch_core::ba_backend::BaBackend::Noop
                | aurastitch_core::ba_backend::BaBackend::InProcess
        ),
        "video stitch supports --ba-backend noop|in-process"
    );

    #[derive(Clone)]
    struct Runner {
        cache_dir: PathBuf,
        scratch_root: PathBuf,
        shared_cache: bool,
        resume: bool,
        checkpoint_every_tiles: u32,
        tile_size: u32,
        ram_budget_bytes: Option<u64>,
        vram_cap_bytes: Option<u64>,
        gpu: bool,
        tiff_opts: aurastitch_core::export::options::TiffOptions,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        frames_dir: PathBuf,
    }
    impl aurastitch_batch::JobRunner for Runner {
        fn run(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
            let cfg = aurastitch_engine::EngineRunConfig {
                project_path: job.project_path.clone(),
                out_dir: job.output_dir.clone(),
                cache_dir: self.cache_dir.clone(),
                scratch_dir: Some(job_scratch_dir(&self.scratch_root, job)),
                shared_cache: self.shared_cache,
                resume: self.resume,
                checkpoint_every_tiles: self.checkpoint_every_tiles,
                tile_size: self.tile_size,
                ram_budget_bytes: self.ram_budget_bytes,
                gpu: self.gpu,
                gpu_device_id: std::env::var("AURASTITCH_GPU_DEVICE_ID").ok(),
                vram_cap_bytes: self.vram_cap_bytes,
                tiff_opts: self.tiff_opts,
                ba_backend: self.ba_backend.clone(),
                stop_after_tiles: None,
                hooks: aurastitch_engine::EngineHookSettings::default(),
            };
            let rep = aurastitch_engine::run_project(cfg)?;

            // Export a deterministically named frame alongside the job folder.
            let frame_name = job
                .output_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("frame");

            let mut output_path = PathBuf::from(rep.output_path);
            if !output_path.is_absolute() {
                if let Ok(cwd) = std::env::current_dir() {
                    output_path = cwd.join(output_path);
                }
            }
            let ext = output_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("png");
            let dst = self.frames_dir.join(format!("{frame_name}.{ext}"));
            link_or_copy_file(&output_path, &dst)?;
            Ok(())
        }
    }

    // When running with multiple workers, always enable shared cache mode to avoid concurrent
    // writer corruption/nondeterminism.
    let shared_cache = args.cache_shared || args.workers > 1;

    let runner_proto = Runner {
        cache_dir: cache_dir.clone(),
        scratch_root,
        shared_cache,
        resume: args.resume,
        checkpoint_every_tiles: args.checkpoint_every_tiles,
        tile_size: args.tile_size,
        ram_budget_bytes: args.ram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
        vram_cap_bytes: args
            .vram_cap_mb
            .map(|mb| mb.saturating_mul(1024 * 1024))
            .or(vram_cap_bytes_global),
        gpu: gpu_on,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend,
        frames_dir: frames_dir.clone(),
    };

    let state_final = if args.workers <= 1 {
        let mut runner = runner_proto;
        aurastitch_batch::run_batch(&state_path, state0, &mut runner, args.max_attempts)?
    } else {
        let proto = runner_proto;
        aurastitch_batch::run_batch_workers(
            &state_path,
            state0,
            move || Box::new(proto.clone()) as Box<dyn aurastitch_batch::JobRunner + Send>,
            args.max_attempts,
            args.workers,
        )?
    };

    #[derive(serde::Serialize)]
    struct FrameStatus {
        index: u32,
        name: String,
        status: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        output_frame: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        output_sha256: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    }

    let mut frames_status: Vec<FrameStatus> = Vec::new();
    for (i, f) in manifest.frames.iter().enumerate() {
        let js = state_final.jobs.get(i);
        let (status, err) = if let Some(js) = js {
            (
                format!("{:?}", js.status).to_ascii_lowercase(),
                js.last_error.clone(),
            )
        } else {
            ("unknown".to_string(), Some("missing job state".to_string()))
        };

        let mut output_frame: Option<String> = None;
        let mut output_sha256: Option<String> = None;
        if status == "done" {
            // Detect exported frame file.
            let candidates = [
                frames_dir.join(format!("{}.png", f.name)),
                frames_dir.join(format!("{}.jpg", f.name)),
                frames_dir.join(format!("{}.tif", f.name)),
                frames_dir.join(format!("{}.tiff", f.name)),
            ];
            if let Some(found) = candidates.iter().find(|p| p.is_file()) {
                output_sha256 = sha256_file_hex(found).ok();
                output_frame = Some(found.display().to_string());
            }
        }

        frames_status.push(FrameStatus {
            index: f.index,
            name: f.name.clone(),
            status,
            output_frame,
            output_sha256,
            error: err,
        });
    }

    #[derive(serde::Serialize)]
    struct VideoStitchReport {
        version: u32,
        created_at: String,
        manifest: String,
        reference_project: String,
        state: String,
        jobs_dir: String,
        frames_dir: String,
        frames: Vec<FrameStatus>,
        dropped: Vec<video::VideoDroppedFrameV1>,
    }

    let rep = VideoStitchReport {
        version: 1,
        created_at: time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string()),
        manifest: args.manifest.display().to_string(),
        reference_project: args.reference_project.display().to_string(),
        state: state_path.display().to_string(),
        jobs_dir: jobs_dir.display().to_string(),
        frames_dir: frames_dir.display().to_string(),
        frames: frames_status,
        dropped: manifest.dropped.clone(),
    };
    if let Some(parent) = report_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&report_path, serde_json::to_vec_pretty(&rep)?)?;

    let out = serde_json::json!({
        "out_dir": args.out_dir,
        "frames_dir": frames_dir,
        "jobs": state_final.jobs.len(),
        "done": state_final.is_done(),
        "report": report_path,
        "state": state_path,
        "dropped": manifest.dropped.len(),
    });
    println!("{}", serde_json::to_string_pretty(&out)?);

    if !state_final.is_done() {
        return Err(ExitCodeError::new(20, "video stitch finished with failures").into());
    }
    Ok(())
}
