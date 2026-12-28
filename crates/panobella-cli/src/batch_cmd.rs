//! Batch commands: scan, run, watch, status and queue maintenance.

use super::*;

pub(crate) fn run_batch_dispatch(
    args: BatchArgs,
    gpu_on: bool,
    vram_cap_bytes_global: Option<u64>,
) -> anyhow::Result<()> {
    match args.command {
        BatchCommand::Init { state } => run_batch_init(state),
        BatchCommand::Scan(a) => run_batch_scan(a, gpu_on),
        BatchCommand::Watch(a) => run_batch_watch(a, gpu_on, vram_cap_bytes_global),
        BatchCommand::Run(a) => run_batch_run(a, gpu_on, vram_cap_bytes_global).map(|_| ()),
        BatchCommand::Append { state, from } => run_batch_append(state, from),
        BatchCommand::Merge { into, from, policy } => run_batch_merge(into, from, policy),
        BatchCommand::Status { state } => run_batch_status(state),
    }
}

pub(crate) fn sanitize_job_name(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        let ok = ch.is_ascii_alphanumeric() || ch == '-' || ch == '_';
        out.push(if ok { ch } else { '_' });
    }
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    out.trim_matches('_').to_string()
}

/// Per-job scratch directory under `root`.
///
/// Job ids are content-derived hashes, so they are collision-free on their
/// own. The fallback for jobs without an id appends a short digest of the
/// project path to the file stem so two projects that merely share a file
/// stem (e.g. two `project.json` files in different folders) never share a
/// scratch directory.
pub(crate) fn batch_job_scratch_dir(root: &Path, job: &panobella_batch::BatchJob) -> PathBuf {
    let raw = if !job.id.trim().is_empty() {
        job.id.clone()
    } else {
        let stem = job
            .project_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("job")
            .to_string();
        use sha2::Digest as _;
        let mut h = sha2::Sha256::new();
        h.update(job.project_path.to_string_lossy().as_bytes());
        let short = &hex::encode(h.finalize())[..12];
        format!("{stem}_{short}")
    };
    let safe: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    root.join(safe)
}

pub(crate) fn collect_matching_images(
    dir: &Path,
    glob: &globset::GlobMatcher,
) -> anyhow::Result<Vec<PathBuf>> {
    let mut inputs: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("read_dir {}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && glob.is_match(p.file_name().unwrap_or_default()))
        .collect();
    inputs.sort();
    Ok(inputs)
}

pub(crate) fn relative_path(from: &Path, to: &Path) -> PathBuf {
    use std::path::Component;
    if !from.is_absolute() {
        return to.to_path_buf();
    }
    if !to.is_absolute() {
        return to.to_path_buf();
    }

    let from_comps: Vec<Component<'_>> = from.components().collect();
    let mut to_comps: Vec<Component<'_>> = to.components().collect();
    if from_comps.first() != to_comps.first() {
        return to.to_path_buf();
    }

    let mut i = 0usize;
    while i < from_comps.len() && i < to_comps.len() && from_comps[i] == to_comps[i] {
        i += 1;
    }
    let mut out = PathBuf::new();
    for _ in i..from_comps.len() {
        out.push("..");
    }
    for c in to_comps.drain(i..) {
        out.push(c.as_os_str());
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

pub(crate) fn run_batch_scan(args: BatchScanArgs, _gpu_on: bool) -> anyhow::Result<()> {
    std::fs::create_dir_all(&args.output_dir)
        .with_context(|| format!("create {}", args.output_dir.display()))?;
    let state_path = args
        .state
        .clone()
        .unwrap_or_else(|| args.output_dir.join("batch_state.json"));

    #[derive(serde::Serialize)]
    struct ScanFailure {
        stage: String,
        job: String,
        dir: String,
        error: String,
    }

    let mut failures: Vec<ScanFailure> = Vec::new();

    // Batch scan always applies a template; headless/batch rendering uses the engine runner.
    // Validate the template's output format early to avoid building a queue that can't run.
    let tmpl = panobella_project::TemplateV1::load_json(&args.template)
        .map_err(|e| ExitCodeError::new(11, format!("template load failed: {e:#}")))?;
    if normalize_engine_output_format(&tmpl.settings.output.format).is_none() {
        return Err(ExitCodeError::new(
            2,
            format!(
                "batch scan template output.format='{}' is unsupported for headless/batch (supported: png|png16|jpg|jxl|jxl16|jp2|tiff16); use `panobella export` for exr/tiff16f/tiff32f/dng",
                tmpl.settings.output.format
            ),
        )
        .into());
    }

    let grouping_norm = args.grouping.trim().to_ascii_lowercase();
    let uses_grouping_manifest = args.grouping_manifest_in.is_some();
    let uses_new_grouping = matches!(
        grouping_norm.as_str(),
        "exif_time"
            | "exif-time"
            | "multi_camera_subdir"
            | "multi-camera-subdir"
            | "multi_camera_filename_prefix"
            | "multi-camera-prefix"
            | "multi-camera-filename-prefix"
            | "fixed_count"
            | "fixed-count"
            | "content"
            | "content_time"
    );
    if matches!(grouping_norm.as_str(), "fixed_count" | "fixed-count")
        && args.fixed_count.is_none_or(|n| n < 1)
    {
        return Err(ExitCodeError::new(
            2,
            "--grouping fixed-count requires --fixed-count N (>= 1): the number of images per project"
                .to_string(),
        )
        .into());
    }
    if matches!(grouping_norm.as_str(), "content" | "content_time")
        && args.content_gap_multiple.is_some_and(|m| m < 1)
    {
        return Err(ExitCodeError::new(
            2,
            "--content-gap-multiple must be >= 1 (the split threshold as a multiple of the median inter-shot interval)"
                .to_string(),
        )
        .into());
    }

    #[derive(Clone)]
    struct JobSpec {
        name: String,
        source_hint: String,
        inputs_abs: Vec<PathBuf>,
        bracket_abs_to_id: std::collections::BTreeMap<PathBuf, String>,
    }

    let mut job_specs: Vec<JobSpec> = Vec::new();

    if uses_grouping_manifest || uses_new_grouping {
        let manifest_out = args
            .grouping_manifest_out
            .clone()
            .unwrap_or_else(|| args.output_dir.join("grouping_manifest.json"));
        let diagnostics_out = args
            .grouping_diagnostics_out
            .clone()
            .unwrap_or_else(|| args.output_dir.join("grouping_diagnostics.json"));

        let manifest: panobella_batch::grouping::GroupingManifestV1 =
            if let Some(in_path) = args.grouping_manifest_in.as_ref() {
                let bytes = std::fs::read(in_path)
                    .with_context(|| format!("read {}", in_path.display()))?;
                let m: panobella_batch::grouping::GroupingManifestV1 =
                    serde_json::from_slice(&bytes)
                        .with_context(|| format!("parse {}", in_path.display()))?;
                if args.grouping_manifest_out.is_some() {
                    let _ = std::fs::write(&manifest_out, serde_json::to_vec_pretty(&m)?);
                }
                m
            } else {
                // Heuristic grouping.
                let cfg = panobella_batch::grouping::GroupingConfigV1 {
                    mode: grouping_norm.clone(),
                    pano_gap_seconds: args.pano_gap_seconds,
                    clock_drift_seconds: args.clock_drift_seconds,
                    min_images: args.min_images.max(1),
                    anchor_slot: args.anchor_slot.clone(),
                    filename_prefix_delimiters: args.filename_prefix_delimiters.clone(),
                    bracket_size_override: args.bracket_size,
                    bracket_span_seconds: args.bracket_span_seconds,
                    fixed_count_size: args.fixed_count,
                    content_gap_multiple: args
                        .content_gap_multiple
                        .unwrap_or_else(panobella_batch::grouping::default_content_gap_multiple),
                    ..Default::default()
                };
                let mut paths = panobella_batch::grouping::discover_images_under_dir(
                    &args.input_dir,
                    &args.pattern,
                    true,
                )?;
                // Avoid scanning inside the output directory if it lives under input_dir.
                if args.output_dir.starts_with(&args.input_dir) {
                    paths.retain(|p| !p.starts_with(&args.output_dir));
                }
                let records = panobella_batch::grouping::collect_image_records_from_paths_v1(
                    &args.input_dir,
                    paths,
                    &cfg,
                );
                let plan = panobella_batch::grouping::plan_grouping_from_inputs_v1(cfg, records);

                // Persist grouping outputs for debuggability/repro.
                let _ = std::fs::write(&manifest_out, serde_json::to_vec_pretty(&plan.manifest)?);
                let _ = std::fs::write(
                    &diagnostics_out,
                    serde_json::to_vec_pretty(&plan.diagnostics)?,
                );
                plan.manifest
            };

        let jobs = panobella_batch::grouping::jobs_from_manifest_v1(&manifest, &args.input_dir)?;
        let mut used: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for j in jobs {
            let base = sanitize_job_name(&j.name_hint);
            let mut name = base;
            if used.contains(&name) {
                let mut n = 2u32;
                loop {
                    let cand = format!("{name}__{n}");
                    if !used.contains(&cand) {
                        name = cand;
                        break;
                    }
                    n += 1;
                }
            }
            used.insert(name.clone());

            let mut bracket_abs_to_id: std::collections::BTreeMap<PathBuf, String> =
                std::collections::BTreeMap::new();
            for (rel, bid) in j.bracket_ids_by_rel {
                let abs = args.input_dir.join(rel);
                let key = std::fs::canonicalize(&abs).unwrap_or(abs);
                bracket_abs_to_id.insert(key, bid);
            }
            job_specs.push(JobSpec {
                name,
                source_hint: j.group_id,
                inputs_abs: j.inputs_abs,
                bracket_abs_to_id,
            });
        }
    } else {
        // Legacy folder-based scanning.
        let glob = globset::Glob::new(&args.pattern)?.compile_matcher();

        let grouping = match grouping_norm.as_str() {
            "subdir" => "subdir",
            "manifest" => "manifest",
            other => anyhow::bail!(
                "unsupported --grouping '{other}' (supported: subdir|manifest|exif-time|multi-camera-subdir|multi-camera-prefix|fixed-count|content)"
            ),
        };

        #[derive(Clone)]
        struct CandidateJob {
            base_name: String,
            dir: PathBuf,
            inputs: Vec<PathBuf>,
        }

        fn inputs_from_manifest(
            dir: &Path,
            manifest_name: &str,
        ) -> anyhow::Result<Option<(Vec<PathBuf>, Option<String>)>> {
            let manifest_path = dir.join(manifest_name);
            if !manifest_path.is_file() {
                return Ok(None);
            }
            let m = panobella_batch::watch::WatchManifestV1::load_json(&manifest_path)?;
            let mut inputs: Vec<PathBuf> = Vec::with_capacity(m.images.len());
            for s in &m.images {
                let p = PathBuf::from(s);
                let abs = if p.is_absolute() { p } else { dir.join(p) };
                anyhow::ensure!(
                    abs.is_file(),
                    "manifest referenced missing file: {}",
                    abs.display()
                );
                // Preserve manifest order while still avoiding duplicates.
                if !inputs.contains(&abs) {
                    inputs.push(abs);
                }
            }
            Ok(Some((inputs, m.output_name)))
        }

        let min_images = args.min_images.max(1) as usize;

        let mut job_dirs: Vec<CandidateJob> = Vec::new();
        if args.recursive {
            for ent in walkdir::WalkDir::new(&args.input_dir)
                .follow_links(false)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if !ent.file_type().is_dir() {
                    continue;
                }
                let p = ent.path();
                if p == args.input_dir.as_path() {
                    continue;
                }
                // Avoid scanning inside the output directory if it lives under input_dir.
                if args.output_dir.starts_with(&args.input_dir) && p.starts_with(&args.output_dir) {
                    continue;
                }
                let rel = p
                    .strip_prefix(&args.input_dir)
                    .ok()
                    .and_then(|r| r.to_str())
                    .unwrap_or_else(|| p.file_name().and_then(|s| s.to_str()).unwrap_or("job"));

                let (inputs, name_hint) = if grouping == "manifest" {
                    match inputs_from_manifest(p, &args.manifest_name) {
                        Ok(Some((inputs, hint))) => (inputs, hint),
                        Ok(None) => continue,
                        Err(e) => {
                            failures.push(ScanFailure {
                                stage: "scan".to_string(),
                                job: rel.to_string(),
                                dir: p.display().to_string(),
                                error: format!("{e:#}"),
                            });
                            continue;
                        }
                    }
                } else {
                    match collect_matching_images(p, &glob) {
                        Ok(inputs) => (inputs, None),
                        Err(e) => {
                            failures.push(ScanFailure {
                                stage: "scan".to_string(),
                                job: rel.to_string(),
                                dir: p.display().to_string(),
                                error: format!("{e:#}"),
                            });
                            continue;
                        }
                    }
                };
                if inputs.len() < min_images {
                    continue;
                }

                let hint = name_hint.as_deref().unwrap_or(rel);
                let base = sanitize_job_name(hint);
                if base.is_empty() {
                    continue;
                }
                job_dirs.push(CandidateJob {
                    base_name: base,
                    dir: p.to_path_buf(),
                    inputs,
                });
            }
        } else {
            for ent in std::fs::read_dir(&args.input_dir)? {
                let ent = match ent {
                    Ok(e) => e,
                    Err(e) => {
                        failures.push(ScanFailure {
                            stage: "scan".to_string(),
                            job: "".to_string(),
                            dir: args.input_dir.display().to_string(),
                            error: format!("{e:#}"),
                        });
                        continue;
                    }
                };
                let p = ent.path();
                if !p.is_dir() {
                    continue;
                }

                let (inputs, name_hint) = if grouping == "manifest" {
                    match inputs_from_manifest(&p, &args.manifest_name) {
                        Ok(Some((inputs, hint))) => (inputs, hint),
                        Ok(None) => continue,
                        Err(e) => {
                            failures.push(ScanFailure {
                                stage: "scan".to_string(),
                                job: p
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("job")
                                    .to_string(),
                                dir: p.display().to_string(),
                                error: format!("{e:#}"),
                            });
                            continue;
                        }
                    }
                } else {
                    match collect_matching_images(&p, &glob) {
                        Ok(inputs) => (inputs, None),
                        Err(e) => {
                            failures.push(ScanFailure {
                                stage: "scan".to_string(),
                                job: p
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("job")
                                    .to_string(),
                                dir: p.display().to_string(),
                                error: format!("{e:#}"),
                            });
                            continue;
                        }
                    }
                };
                if inputs.len() < min_images {
                    continue;
                }

                let hint = name_hint
                    .as_deref()
                    .or_else(|| p.file_name().and_then(|s| s.to_str()))
                    .unwrap_or("job");
                let base = sanitize_job_name(hint);
                if base.is_empty() {
                    continue;
                }
                job_dirs.push(CandidateJob {
                    base_name: base,
                    dir: p,
                    inputs,
                });
            }
        }

        // Stable/deterministic ordering + collision-safe output folder names.
        job_dirs.sort_by(|a, b| {
            a.base_name
                .cmp(&b.base_name)
                .then_with(|| a.dir.cmp(&b.dir))
        });
        let mut used: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for j in job_dirs.into_iter() {
            let base = j.base_name.clone();
            let mut name = base;
            if used.contains(&name) {
                let mut n = 2u32;
                loop {
                    let cand = format!("{name}__{n}");
                    if !used.contains(&cand) {
                        name = cand;
                        break;
                    }
                    n += 1;
                }
            }
            used.insert(name.clone());
            job_specs.push(JobSpec {
                name,
                source_hint: j.dir.display().to_string(),
                inputs_abs: j.inputs,
                bracket_abs_to_id: std::collections::BTreeMap::new(),
            });
        }
    }

    if args.sequence {
        let mut renamed: Vec<JobSpec> = Vec::with_capacity(job_specs.len());
        for (i, j) in job_specs.iter().enumerate() {
            let mut j2 = j.clone();
            j2.name = format!("frame_{:06}", i + 1);
            renamed.push(j2);
        }
        job_specs = renamed;
    }

    if job_specs.is_empty() {
        return Err(ExitCodeError::new(21, "no jobs found").into());
    }

    let mut jobs: Vec<panobella_batch::BatchJob> = Vec::new();
    for spec in &job_specs {
        let job_name = &spec.name;
        let job_out = args.output_dir.join(job_name);
        std::fs::create_dir_all(&job_out)
            .with_context(|| format!("create {}", job_out.display()))?;
        let project_out = job_out.join("project.json");
        let report_out = job_out.join("alignment_report.json");

        let inputs_abs = spec.inputs_abs.clone();
        let inputs_for_id = inputs_abs.clone();
        tracing::info!(
            "batch scan: aligning job {} ({} images)",
            job_name,
            inputs_abs.len()
        );
        match run_align(
            inputs_abs,
            project_out.clone(),
            Some(args.template.clone()),
            args.preset.clone(),
            args.detector.clone(),
            Some(report_out),
            None,
            false,
            "ricoh_theta".to_string(),
            args.max_dimension,
            args.target_keypoints,
            args.ransac_threshold,
            args.min_inlier_ratio,
            args.ba_iterations,
            args.ba_convergence,
            args.assume_sequence,
            true,
            /* no_auto_level */ false,
            /* level_from_lines */ false,
            /* raw_preprocess */ None,
            LensModelFlagArgs::default(),
            /* level_second_pass */ false,
            /* h_line */ Vec::new(),
            /* v_line */ Vec::new(),
            false,
        ) {
            Ok(()) => {
                // Apply any explicit bracket ids.
                if !spec.bracket_abs_to_id.is_empty() {
                    let project_dir = project_out.parent().unwrap_or_else(|| Path::new("."));
                    if let Ok(mut proj) =
                        panobella_project::PanobellaProjectV1::load_json(&project_out)
                    {
                        for img in &mut proj.images {
                            let abs = project_dir.join(&img.image.path);
                            let key = std::fs::canonicalize(&abs).unwrap_or(abs);
                            if let Some(bid) = spec.bracket_abs_to_id.get(&key) {
                                img.bracket_id = Some(bid.clone());
                            }
                        }
                        let _ = proj.save_json(&project_out);
                    }
                }

                let state_dir = state_path.parent().unwrap_or_else(|| Path::new("."));
                let template_rel = relative_path(state_dir, &args.template);
                let mut input_rels: Vec<PathBuf> = Vec::with_capacity(inputs_for_id.len());
                for p in &inputs_for_id {
                    input_rels.push(relative_path(&job_out, p));
                }
                jobs.push(panobella_batch::BatchJob {
                    id: "".to_string(),
                    name: job_name.clone(),
                    project_path: project_out,
                    output_dir: job_out,
                    template_path: Some(template_rel),
                    inputs: input_rels,
                    output_name: None,
                    format: None,
                    run_align_before: None,
                    delete_project_after: None,
                });
            }
            Err(e) => {
                failures.push(ScanFailure {
                    stage: "align".to_string(),
                    job: job_name.clone(),
                    dir: spec.source_hint.clone(),
                    error: format!("{e:#}"),
                });
            }
        }
    }

    // Persist scan failures (if any) next to the batch output.
    if !failures.is_empty() {
        let failures_path = args.output_dir.join("scan_failures.json");
        if let Ok(bytes) = serde_json::to_vec_pretty(&failures) {
            let _ = std::fs::write(&failures_path, bytes);
        }
    }

    let state = panobella_batch::BatchState::new(jobs);
    panobella_batch::save_state_atomic(&state_path, &state)?;
    let out = serde_json::json!({
        "state": state_path,
        "jobs": state.jobs.len(),
        "failures": failures.len(),
        "failures_file": if failures.is_empty() { serde_json::Value::Null } else { serde_json::Value::String("scan_failures.json".to_string()) },
    });
    println!("{}", serde_json::to_string_pretty(&out)?);

    if failures.is_empty() {
        Ok(())
    } else {
        Err(ExitCodeError::new(
            22,
            format!(
                "batch scan completed with {} failed job(s) (see scan_failures.json)",
                failures.len()
            ),
        )
        .into())
    }
}

#[derive(serde::Serialize)]
pub(crate) struct WatchNotifyEvent<'a> {
    pub(crate) kind: &'a str, // detected|done|failed
    pub(crate) job_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<&'a str>,
    pub(crate) output_dir: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) timestamp: Option<&'a str>,
}

pub(crate) fn append_notify_jsonl(path: &Path, line: &str) {
    use std::io::Write as _;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

pub(crate) fn run_batch_watch(
    args: BatchWatchArgs,
    gpu_on: bool,
    vram_cap_bytes_global: Option<u64>,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(&args.output_dir)
        .with_context(|| format!("create {}", args.output_dir.display()))?;

    let state_path = args
        .state
        .clone()
        .unwrap_or_else(|| args.output_dir.join("batch_state.json"));
    let watch_state_path = args
        .watch_state
        .clone()
        .unwrap_or_else(|| args.output_dir.join("watch_state.json"));

    let tmpl = panobella_project::TemplateV1::load_json(&args.template)
        .map_err(|e| ExitCodeError::new(11, format!("template load failed: {e:#}")))?;
    if normalize_engine_output_format(&tmpl.settings.output.format).is_none() {
        return Err(ExitCodeError::new(
            2,
            format!(
                "batch watch template output.format='{}' is unsupported for headless/batch (supported: png|png16|jpg|jxl|jxl16|jp2|tiff16); use `panobella export` for exr/tiff16f/tiff32f/dng",
                tmpl.settings.output.format
            ),
        )
        .into());
    }

    let grouping = match args.grouping.trim().to_ascii_lowercase().as_str() {
        "subdir" => panobella_batch::watch::GroupingRule::Subdir,
        "manifest" => panobella_batch::watch::GroupingRule::Manifest,
        "content" => panobella_batch::watch::GroupingRule::Content,
        other => {
            anyhow::bail!("unsupported --grouping '{other}' (supported: subdir|manifest|content)")
        }
    };
    if let Some(m) = args.content_gap_multiple {
        anyhow::ensure!(m >= 1, "--content-gap-multiple must be >= 1 (got {m})");
    }

    let cfg = panobella_batch::watch::WatchScannerConfig {
        template: tmpl,
        input_dir: args.input_dir.clone(),
        output_dir: args.output_dir.clone(),
        pattern: args.pattern.clone(),
        recursive: args.recursive,
        min_images: args.min_images as usize,
        grouping,
        manifest_name: args.manifest_name.clone(),
        content_gap_multiple: args.content_gap_multiple,
    };
    let mut scanner =
        panobella_batch::watch::WatchScanner::load_or_new(cfg, watch_state_path.clone())?;

    let max_steps = args.max_steps;
    let mut steps_done: u32 = 0;

    loop {
        if max_steps != 0 && steps_done >= max_steps {
            break;
        }
        steps_done = steps_done.saturating_add(1);

        let step = scanner.scan_step(args.dirs_per_step)?;

        if let Some(notify_path) = args.notify_jsonl.as_ref() {
            for j in &step.new_jobs {
                let out_dir = j.output_dir.display().to_string();
                if let Ok(line) = serde_json::to_string(&WatchNotifyEvent {
                    kind: "detected",
                    job_id: j.id.as_str(),
                    status: None,
                    output_dir: out_dir.as_str(),
                    message: None,
                    timestamp: None,
                }) {
                    append_notify_jsonl(notify_path, &line);
                }
            }
        }

        let mut added = 0usize;
        if !step.new_jobs.is_empty() {
            added = panobella_batch::watch::enqueue_jobs_into_state_file(
                &state_path,
                step.new_jobs.clone(),
            )?;
        }

        let mut run_counts: Option<serde_json::Value> = None;
        if args.run && state_path.is_file() {
            let before = panobella_batch::load_state(&state_path).ok();

            let run_args = BatchRunArgs {
                state: state_path.clone(),
                cache_dir: args.cache_dir.clone(),
                scratch_dir: args.scratch_dir.clone(),
                cache_shared: args.cache_shared,
                max_attempts: args.max_attempts,
                resume: args.resume,
                checkpoint_every_tiles: args.checkpoint_every_tiles,
                tile_size: args.tile_size,
                ram_cap_mb: args.ram_cap_mb,
                vram_cap_mb: args.vram_cap_mb,
                compression: args.compression.clone(),
                bigtiff: args.bigtiff.clone(),
                ba_backend: args.ba_backend.clone(),
                support_bundle_on_fail: args.support_bundle_on_fail,
                workers: args.workers,
                inner_threads: args.inner_threads,
                cpu_cap_threads: args.cpu_cap_threads,
                hooks: args.hooks,
            };
            // Route through run_batch_run so watch inherits the same exit-code
            // mapping (24/25 lock conflicts, 20 unfinished queue) as batch run.
            let after = run_batch_run(run_args, gpu_on, vram_cap_bytes_global)?;

            if let Some(notify_path) = args.notify_jsonl.as_ref() {
                if let Some(before) = before {
                    let before_by_id: std::collections::BTreeMap<&str, &panobella_batch::JobState> =
                        before.jobs.iter().map(|j| (j.job.id.as_str(), j)).collect();
                    for js_after in after.jobs.iter() {
                        let js_before = before_by_id.get(js_after.job.id.as_str());
                        if let Some(js_before) = js_before {
                            if js_before.status == js_after.status {
                                continue;
                            }
                        }
                        let out_dir = js_after.job.output_dir.display().to_string();
                        let status = match js_after.status {
                            panobella_batch::JobStatus::Done => Some("done"),
                            panobella_batch::JobStatus::Failed => Some("failed"),
                            _ => None,
                        };
                        if let Some(status) = status {
                            let msg = js_after.last_error.as_deref();
                            if let Ok(line) = serde_json::to_string(&WatchNotifyEvent {
                                kind: status,
                                job_id: js_after.job.id.as_str(),
                                status: Some(status),
                                output_dir: out_dir.as_str(),
                                message: msg,
                                timestamp: js_after.finished_at.as_deref(),
                            }) {
                                append_notify_jsonl(notify_path, &line);
                            }
                        }
                    }
                }
            }

            // Build counts for the status JSON.
            let mut counts: std::collections::BTreeMap<String, u32> =
                std::collections::BTreeMap::new();
            for j in &after.jobs {
                *counts.entry(format!("{:?}", j.status)).or_insert(0) += 1;
            }
            run_counts = Some(serde_json::json!({
                "jobs": after.jobs.len(),
                "counts": counts,
                "done": after.is_done(),
            }));
        }

        let out = serde_json::json!({
            "watch_state": watch_state_path.clone(),
            "state": state_path.clone(),
            "visited_dirs": step.visited_dirs,
            "queue_len": step.queue_len,
            "cycle": step.cycle,
            "new_jobs": step.new_jobs.len(),
            "enqueued": added,
            "recent_scan_errors": scanner.state().errors.len(),
            "ran": run_counts,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);

        if args.interval_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(args.interval_ms));
        }
    }
    Ok(())
}

pub(crate) fn split_cap_bytes_per_job(cap_bytes: Option<u64>, workers: usize) -> Option<u64> {
    cap_bytes.map(|b| b.saturating_div(workers.max(1) as u64))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BatchCpuPlan {
    pub(crate) effective_workers: usize,
    pub(crate) effective_inner_threads: usize,
}

pub(crate) fn plan_batch_cpu_limits(
    requested_workers: usize,
    requested_inner_threads: usize,
    cpu_cap_threads: Option<usize>,
) -> BatchCpuPlan {
    let requested_workers = requested_workers.max(1);
    match cpu_cap_threads.filter(|cap| *cap > 0) {
        Some(cap) => {
            let effective_workers = requested_workers.min(cap).max(1);
            let max_inner_threads = (cap / effective_workers).max(1);
            let effective_inner_threads = if requested_inner_threads > 0 {
                requested_inner_threads.min(max_inner_threads).max(1)
            } else {
                max_inner_threads
            };
            BatchCpuPlan {
                effective_workers,
                effective_inner_threads,
            }
        }
        None => BatchCpuPlan {
            effective_workers: requested_workers,
            effective_inner_threads: requested_inner_threads,
        },
    }
}

pub(crate) fn emit_batch_recovery_note(note: Option<&str>) {
    if let Some(note) = note.filter(|note| !note.trim().is_empty()) {
        eprintln!("warning: {note}");
    }
}

pub(crate) fn run_batch_run_impl(
    args: BatchRunArgs,
    gpu_on: bool,
    vram_cap_bytes_global: Option<u64>,
) -> anyhow::Result<panobella_batch::BatchState> {
    let cpu_plan = plan_batch_cpu_limits(args.workers, args.inner_threads, args.cpu_cap_threads);

    // Best-effort: fix Rayon inner parallelism for deterministic floating-point reductions.
    // This still allows cross-job parallelism via `--workers`.
    if cpu_plan.effective_inner_threads > 0 {
        std::env::set_var(
            "RAYON_NUM_THREADS",
            format!("{}", cpu_plan.effective_inner_threads),
        );
        if let Err(e) = rayon::ThreadPoolBuilder::new()
            .num_threads(cpu_plan.effective_inner_threads)
            .build_global()
        {
            tracing::debug!("rayon global pool already initialized: {e}");
        }
    }

    let started_at = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
    let instance_ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_else(|_| std::time::Duration::from_secs(0))
        .as_millis();
    let instance_id = format!("pid{}-{}", std::process::id(), instance_ts_ms);
    let state_dir = args
        .state
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let runner_log_path = state_dir.join(format!("batch_runner.{instance_id}.log.jsonl"));
    let runner_report_path = state_dir.join(format!("batch_run_report.{instance_id}.json"));

    use std::io::Write as _;
    let log_event = |v: serde_json::Value| {
        let _ = std::fs::create_dir_all(&state_dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&runner_log_path)
        {
            let _ = writeln!(f, "{}", v);
        }
    };
    log_event(serde_json::json!({
        "kind": "instance_start",
        "instance_id": instance_id,
        "pid": std::process::id(),
        "started_at": started_at,
        "state": args.state,
        "cache_dir": args.cache_dir,
        "scratch_dir": args.scratch_dir,
        "workers": args.workers,
        "workers_effective": cpu_plan.effective_workers,
        "inner_threads": args.inner_threads,
        "inner_threads_effective": cpu_plan.effective_inner_threads,
        "cpu_cap_threads": args.cpu_cap_threads,
        "ram_cap_mb": args.ram_cap_mb,
        "vram_cap_mb": args.vram_cap_mb,
        "cache_shared": args.cache_shared,
        "resume": args.resume,
    }));

    fn job_scratch_dir(root: &Path, job: &panobella_batch::BatchJob) -> PathBuf {
        batch_job_scratch_dir(root, job)
    }

    let loaded = panobella_batch::load_state_detailed(&args.state)?;
    emit_batch_recovery_note(loaded.recovery_note.as_deref());
    let state0 = loaded.state;
    let cache_dir = args.cache_dir.clone().unwrap_or_else(|| {
        args.state
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".panobella-cache")
    });
    let scratch_root = args.scratch_dir.clone().unwrap_or_else(|| {
        args.state
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".panobella-scratch")
    });
    std::fs::create_dir_all(&cache_dir)
        .with_context(|| format!("create {}", cache_dir.display()))?;
    std::fs::create_dir_all(&scratch_root)
        .with_context(|| format!("create {}", scratch_root.display()))?;

    let tiff_opts = parse_tiff_opts(
        &args.compression,
        &args.bigtiff,
        panobella_core::export::options::HdrSampleFormat::Float32,
        // The engine runner rejects dng output; keep the auto policy (no DNG
        // is ever written from this path).
        None,
    )?;
    let ba_backend = parse_ba_backend(&args.ba_backend)?;

    // Per-runner budgets: split caps across workers to prevent memory/VRAM spikes.
    let ram_budget_bytes_per_job = split_cap_bytes_per_job(
        args.ram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
        cpu_plan.effective_workers,
    );
    let vram_cap_bytes_base = args
        .vram_cap_mb
        .map(|mb| mb.saturating_mul(1024 * 1024))
        .or(vram_cap_bytes_global);
    let vram_cap_bytes_per_job =
        split_cap_bytes_per_job(vram_cap_bytes_base, cpu_plan.effective_workers);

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
        tiff_opts: panobella_core::export::options::TiffOptions,
        ba_backend: panobella_core::ba_backend::BaBackend,
        support_bundle_on_fail: bool,
        hooks_enabled: bool,
    }
    impl panobella_batch::JobRunner for Runner {
        fn run(&mut self, job: &panobella_batch::BatchJob) -> anyhow::Result<()> {
            let cfg = panobella_engine::EngineRunConfig {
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
                gpu_device_id: std::env::var("PANOBELLA_GPU_DEVICE_ID").ok(),
                vram_cap_bytes: self.vram_cap_bytes,
                tiff_opts: self.tiff_opts,
                ba_backend: self.ba_backend.clone(),
                stop_after_tiles: None,
                hooks: panobella_engine::EngineHookSettings {
                    enabled: self.hooks_enabled,
                    ..Default::default()
                },
            };
            let res = panobella_engine::run_project(cfg);
            match res {
                Ok(_) => Ok(()),
                Err(e) => {
                    if self.support_bundle_on_fail {
                        let zip_path = job.output_dir.join("support_bundle.zip");
                        let _ = write_minimal_support_bundle(
                            &zip_path,
                            &job.project_path,
                            &job.output_dir,
                            Some(&self.cache_dir),
                            &format!("{e:#}"),
                        );
                    }
                    Err(e)
                }
            }
        }
    }

    let runner_proto = Runner {
        cache_dir,
        scratch_root,
        shared_cache: args.cache_shared || cpu_plan.effective_workers > 1,
        resume: args.resume,
        checkpoint_every_tiles: args.checkpoint_every_tiles,
        tile_size: args.tile_size,
        ram_budget_bytes: ram_budget_bytes_per_job,
        vram_cap_bytes: vram_cap_bytes_per_job,
        gpu: gpu_on,
        tiff_opts,
        ba_backend,
        support_bundle_on_fail: args.support_bundle_on_fail,
        hooks_enabled: args.hooks,
    };

    let state = if cpu_plan.effective_workers <= 1 {
        let mut runner = runner_proto;
        panobella_batch::run_batch(&args.state, state0, &mut runner, args.max_attempts)?
    } else {
        panobella_batch::run_batch_workers(
            &args.state,
            state0,
            move || Box::new(runner_proto.clone()) as Box<dyn panobella_batch::JobRunner + Send>,
            args.max_attempts,
            cpu_plan.effective_workers,
        )?
    };

    let finished_at = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
    let mut counts: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    for j in &state.jobs {
        *counts
            .entry(format!("{:?}", j.status).to_ascii_lowercase())
            .or_insert(0) += 1;
    }
    let report = serde_json::json!({
        "version": 1,
        "instance_id": instance_id,
        "pid": std::process::id(),
        "started_at": started_at,
        "finished_at": finished_at,
        "state": args.state,
        "workers": args.workers,
        "workers_effective": cpu_plan.effective_workers,
        "inner_threads": args.inner_threads,
        "inner_threads_effective": cpu_plan.effective_inner_threads,
        "cpu_cap_threads": args.cpu_cap_threads,
        "cache_shared": args.cache_shared || cpu_plan.effective_workers > 1,
        "ram_cap_bytes_per_job": ram_budget_bytes_per_job,
        "vram_cap_bytes_per_job": vram_cap_bytes_per_job,
        "gpu": gpu_on,
        "counts": counts,
    });
    let _ = std::fs::write(&runner_report_path, serde_json::to_vec_pretty(&report)?);
    log_event(serde_json::json!({
        "kind": "instance_finish",
        "instance_id": instance_id,
        "pid": std::process::id(),
        "finished_at": finished_at,
        "done": state.is_done(),
        "report": runner_report_path,
        "log": runner_log_path,
    }));

    Ok(state)
}

pub(crate) fn run_batch_run(
    args: BatchRunArgs,
    gpu_on: bool,
    vram_cap_bytes_global: Option<u64>,
) -> anyhow::Result<panobella_batch::BatchState> {
    let state = run_batch_run_impl(args.clone(), gpu_on, vram_cap_bytes_global).map_err(|e| {
        let msg = format!("{e:#}");
        if msg.contains("E_BATCH_STATE_LOCKED") {
            anyhow::Error::new(ExitCodeError::new(24, msg))
        } else if msg.contains("E_CACHE_LOCKED") {
            anyhow::Error::new(ExitCodeError::new(25, msg))
        } else {
            e
        }
    })?;
    if !state.is_done() {
        return Err(ExitCodeError::new(20, "batch finished with failures").into());
    }
    let out = serde_json::json!({
        "state": args.state,
        "jobs": state.jobs.len(),
        "done": true,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(state)
}

pub(crate) fn run_batch_status(state: PathBuf) -> anyhow::Result<()> {
    let loaded = panobella_batch::load_state_detailed(&state)?;
    let panobella_batch::LoadedBatchState {
        state: state_obj,
        recovery_note,
        ..
    } = loaded;
    emit_batch_recovery_note(recovery_note.as_deref());
    let mut counts: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    for j in &state_obj.jobs {
        *counts.entry(format!("{:?}", j.status)).or_insert(0u32) += 1;
    }
    let out = serde_json::json!({
        "state": state,
        "counts": counts,
        "done": state_obj.is_done(),
        "recovery_note": recovery_note,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

pub(crate) fn run_batch_init(state: PathBuf) -> anyhow::Result<()> {
    let st = panobella_batch::BatchState::new(Vec::new());
    panobella_batch::save_state_atomic(&state, &st)?;
    let out = serde_json::json!({
        "state": state,
        "version": st.version,
        "jobs": st.jobs.len(),
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

pub(crate) fn run_batch_append(state: PathBuf, from: PathBuf) -> anyhow::Result<()> {
    let dst_loaded = panobella_batch::load_state_detailed(&state)?;
    let src_loaded = panobella_batch::load_state_detailed(&from)?;
    let panobella_batch::LoadedBatchState {
        state: mut dst,
        recovery_note: dst_recovery_note,
        ..
    } = dst_loaded;
    let panobella_batch::LoadedBatchState {
        state: src,
        recovery_note: src_recovery_note,
        ..
    } = src_loaded;
    emit_batch_recovery_note(dst_recovery_note.as_deref());
    emit_batch_recovery_note(src_recovery_note.as_deref());
    let report = dst.append_from(&src);
    panobella_batch::save_state_atomic(&state, &dst)?;
    let out = serde_json::json!({
        "state": state,
        "from": from,
        "report": report,
        "recovery_note": dst_recovery_note,
        "source_recovery_note": src_recovery_note,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

pub(crate) fn run_batch_merge(into: PathBuf, from: PathBuf, policy: String) -> anyhow::Result<()> {
    let pol = panobella_batch::MergePolicy::parse(&policy)?;
    let dst_loaded = panobella_batch::load_state_detailed(&into)?;
    let src_loaded = panobella_batch::load_state_detailed(&from)?;
    let panobella_batch::LoadedBatchState {
        state: mut dst,
        recovery_note: dst_recovery_note,
        ..
    } = dst_loaded;
    let panobella_batch::LoadedBatchState {
        state: src,
        recovery_note: src_recovery_note,
        ..
    } = src_loaded;
    emit_batch_recovery_note(dst_recovery_note.as_deref());
    emit_batch_recovery_note(src_recovery_note.as_deref());
    let report = dst.merge_from(&src, pol);
    panobella_batch::save_state_atomic(&into, &dst)?;
    let out = serde_json::json!({
        "into": into,
        "from": from,
        "policy": policy,
        "report": report,
        "recovery_note": dst_recovery_note,
        "source_recovery_note": src_recovery_note,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
