use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};

use anyhow::Context as _;
use aurastitch_metrics::now_rfc3339_utc;
use serde::{Deserialize, Serialize};

use crate::{add_jobs_dedup, BatchJob, BatchState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupingRule {
    /// Each directory containing >= min_images matching files becomes a job.
    Subdir,
    /// A manifest file inside a directory explicitly defines the job.
    Manifest,
    /// Content-based detection: the matching files of each directory are
    /// grouped by EXIF-capture-time cadence via the shared
    /// `aurastitch_batch::grouping` `content` mode (median-gap split rule);
    /// each detected group becomes a job.
    Content,
}

#[derive(Debug, Clone)]
pub struct WatchScannerConfig {
    pub template: aurastitch_project::TemplateV1,
    pub input_dir: PathBuf,
    pub output_dir: PathBuf,
    pub pattern: String,
    pub recursive: bool,
    pub min_images: usize,
    pub grouping: GroupingRule,
    /// Manifest filename when grouping==Manifest.
    pub manifest_name: String,
    /// Content grouping split threshold (`grouping==Content` only): a
    /// time gap splits a panorama when it strictly exceeds this multiple of
    /// the median inter-shot capture interval. `None` = the shared grouping
    /// default (`DEFAULT_CONTENT_GAP_MULTIPLE`).
    pub content_gap_multiple: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchManifestV1 {
    pub version: u32, // = 1

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,

    pub images: Vec<String>,
}

impl WatchManifestV1 {
    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
        let ver = v.get("version").and_then(|x| x.as_u64()).unwrap_or(0);
        anyhow::ensure!(ver == 1, "unsupported watch manifest version {ver}");
        let m: WatchManifestV1 = serde_json::from_value(v)
            .with_context(|| format!("parse manifest v1 {}", path.display()))?;
        Ok(m)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchJobRecordV1 {
    pub job_id: String,
    pub kind: String, // subdir|manifest
    pub rel_dir: String,
    pub job_name: String,
    pub project_path: String,
    pub output_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_seen_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchDetectionV1 {
    pub job_id: String,
    pub job_name: String,
    pub rel_dir: String,
    pub image_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchScanErrorV1 {
    pub rel_dir: String,
    pub op: String,
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchScannerStateV1 {
    pub version: u32, // = 1
    pub input_dir: String,
    pub output_dir: String,
    pub pattern: String,
    pub recursive: bool,
    pub min_images: u32,
    pub grouping: String,
    #[serde(default)]
    pub manifest_name: String,

    #[serde(default)]
    pub cycle: u64,

    /// BFS queue of directories to visit, relative to input_dir.
    #[serde(default)]
    pub queue: Vec<String>,

    /// Known/enqueued jobs by stable id.
    #[serde(default)]
    pub jobs: BTreeMap<String, WatchJobRecordV1>,

    /// Recent detections (most recent last), bounded.
    #[serde(default)]
    pub recent: Vec<WatchDetectionV1>,

    /// Recent scan errors (most recent last), bounded.
    #[serde(default)]
    pub errors: Vec<WatchScanErrorV1>,

    /// Last observed subdir file-set signatures (subdir and content grouping
    /// quiescence). A directory only becomes a job after its file set
    /// (names + sizes + mtimes) is unchanged across two consecutive
    /// observations, so files that are still copying do not produce a
    /// permanently-latched partial job.
    #[serde(default)]
    pub subdir_sigs: BTreeMap<String, String>,

    /// Content grouping split threshold (`grouping == "content"` only);
    /// mirrors `WatchScannerConfig::content_gap_multiple`. `None` = default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_gap_multiple: Option<u32>,
}

impl WatchScannerStateV1 {
    pub fn new(cfg: &WatchScannerConfig) -> Self {
        Self {
            version: 1,
            input_dir: cfg.input_dir.display().to_string(),
            output_dir: cfg.output_dir.display().to_string(),
            pattern: cfg.pattern.clone(),
            recursive: cfg.recursive,
            min_images: cfg.min_images as u32,
            grouping: match cfg.grouping {
                GroupingRule::Subdir => "subdir".to_string(),
                GroupingRule::Manifest => "manifest".to_string(),
                GroupingRule::Content => "content".to_string(),
            },
            manifest_name: cfg.manifest_name.clone(),
            cycle: 0,
            queue: vec![".".to_string()],
            jobs: BTreeMap::new(),
            recent: Vec::new(),
            errors: Vec::new(),
            subdir_sigs: BTreeMap::new(),
            content_gap_multiple: cfg.content_gap_multiple,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WatchScanStepResult {
    pub visited_dirs: usize,
    pub queue_len: usize,
    pub cycle: u64,
    pub new_jobs: Vec<BatchJob>,
}

fn sanitize_job_name(s: &str) -> String {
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

/// Absolutize against the CWD (lexical; no filesystem access) so stored
/// config/state roots and generated relative paths never depend on which
/// directory the daemon later runs from.
fn absolutize_path(p: &Path) -> PathBuf {
    if p.is_absolute() {
        return p.to_path_buf();
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(p),
        Err(_) => p.to_path_buf(),
    }
}

fn relative_path(from: &Path, to: &Path) -> PathBuf {
    // Absolutize both sides instead of giving up: a relative base used to
    // make this return `to` verbatim, storing CWD-dependent image paths in
    // generated projects.
    let from = &absolutize_path(from);
    let to = &absolutize_path(to);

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

fn sha256_hex(s: &str) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn normalize_rel_dir_key(rel_dir: &str) -> String {
    // Stable identifiers should not depend on platform-specific separators.
    rel_dir.replace('\\', "/")
}

fn normalize_path_for_compare(p: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c;
    }
    if p.is_absolute() {
        return p.to_path_buf();
    }
    if let Ok(cwd) = std::env::current_dir() {
        return cwd.join(p);
    }
    p.to_path_buf()
}

fn validate_state_matches_cfg(
    st: &WatchScannerStateV1,
    cfg: &WatchScannerConfig,
) -> anyhow::Result<()> {
    let st_in = normalize_path_for_compare(Path::new(&st.input_dir));
    let st_out = normalize_path_for_compare(Path::new(&st.output_dir));
    let cfg_in = normalize_path_for_compare(&cfg.input_dir);
    let cfg_out = normalize_path_for_compare(&cfg.output_dir);

    let grouping = match cfg.grouping {
        GroupingRule::Subdir => "subdir",
        GroupingRule::Manifest => "manifest",
        GroupingRule::Content => "content",
    };

    let mut mismatches: Vec<String> = Vec::new();
    if st_in != cfg_in {
        mismatches.push(format!(
            "input_dir: state='{}' cfg='{}'",
            st_in.display(),
            cfg_in.display()
        ));
    }
    if st_out != cfg_out {
        mismatches.push(format!(
            "output_dir: state='{}' cfg='{}'",
            st_out.display(),
            cfg_out.display()
        ));
    }
    if st.pattern != cfg.pattern {
        mismatches.push(format!(
            "pattern: state='{}' cfg='{}'",
            st.pattern, cfg.pattern
        ));
    }
    if st.recursive != cfg.recursive {
        mismatches.push(format!(
            "recursive: state='{}' cfg='{}'",
            st.recursive, cfg.recursive
        ));
    }
    if st.min_images != cfg.min_images as u32 {
        mismatches.push(format!(
            "min_images: state='{}' cfg='{}'",
            st.min_images, cfg.min_images
        ));
    }
    if st.grouping.trim().to_ascii_lowercase() != grouping {
        mismatches.push(format!(
            "grouping: state='{}' cfg='{}'",
            st.grouping, grouping
        ));
    }
    if grouping == "manifest" && st.manifest_name != cfg.manifest_name {
        mismatches.push(format!(
            "manifest_name: state='{}' cfg='{}'",
            st.manifest_name, cfg.manifest_name
        ));
    }
    if grouping == "content" && st.content_gap_multiple != cfg.content_gap_multiple {
        mismatches.push(format!(
            "content_gap_multiple: state={:?} cfg={:?}",
            st.content_gap_multiple, cfg.content_gap_multiple
        ));
    }

    if mismatches.is_empty() {
        return Ok(());
    }

    anyhow::bail!(
        "watch scanner state was created with different settings ({}); use a different state file path or delete the existing state",
        mismatches.join(", ")
    );
}

fn collect_matching_files(dir: &Path, glob: &globset::GlobMatcher) -> anyhow::Result<Vec<PathBuf>> {
    let mut inputs: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("read_dir {}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && glob.is_match(p.file_name().unwrap_or_default()))
        .collect();
    inputs.sort();
    Ok(inputs)
}

fn build_project_for_job(
    template: &aurastitch_project::TemplateV1,
    inputs_abs: &[PathBuf],
    project_path: &Path,
) -> anyhow::Result<()> {
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let mut images: Vec<aurastitch_project::ProjectImageV1> = Vec::with_capacity(inputs_abs.len());
    for (i, p) in inputs_abs.iter().enumerate() {
        let rel = relative_path(project_dir, p);
        let content_hash = aurastitch_project::compute_image_hash_first_1mb(p.as_path()).ok();
        let hash_mtime = std::fs::metadata(p.as_path())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        images.push(aurastitch_project::ProjectImageV1 {
            id: i as u32,
            image: aurastitch_project::ImageRef {
                path: rel,
                content_hash,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime,
                hash_size: None,
            },
            exif: None,
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: None,
            exposure_group_id: None,
            wb_group_id: None,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0.0,
            enabled: true,
            viewpoint_correction: false,
            priority: 0,
            blend_priority: 100,
            exposure_gain_rgb: None,
            bracket_id: None,
            exposure_value: None,
            embedded_lens_profile: None,
            unplaced: None,
        });
    }

    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: template.settings.stitch_mode,
        planar: template.settings.planar.clone(),
        images,
        lens_groups: template.settings.lens_groups.clone(),
        lens_group_camera_overrides: template.settings.lens_group_camera_overrides.clone(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: template.settings.response_curves.clone(),
        lens_group_response_curves: template.settings.lens_group_response_curves.clone(),
        image_response_curves: template.settings.image_response_curves.clone(),
        optimize: template.settings.optimize.clone(),
        sequence: template.settings.sequence.clone(),
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: template.settings.control_point_assistant.clone(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: template.settings.photometric.clone(),
        output: template.settings.output.clone(),
        color_management: template.settings.color_management.clone(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: template.settings.editor.clone(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    project.validate_basic().context("validate project")?;
    project
        .save_json(project_path)
        .context("save project json")?;
    Ok(())
}

/// True when an existing `<out>/<job>/project.json` resolves to exactly the
/// currently detected inputs (sorted comparison), i.e. it is safe to reuse as
/// the job's input list. A pre-existing project from an earlier run with a
/// different image set must be rebuilt, not reused.
fn project_matches_inputs(project_path: &Path, inputs_abs: &[PathBuf]) -> bool {
    if !project_path.is_file() {
        return false;
    }
    let Ok(project) = aurastitch_project::AuraProjectV1::load_json(project_path) else {
        return false;
    };
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let mut existing: Vec<PathBuf> = project
        .images
        .iter()
        .map(|img| {
            let p = &img.image.path;
            normalize_path_for_compare(&if p.is_absolute() {
                p.clone()
            } else {
                project_dir.join(p)
            })
        })
        .collect();
    existing.sort();
    let mut expected: Vec<PathBuf> = inputs_abs
        .iter()
        .map(|p| normalize_path_for_compare(p))
        .collect();
    expected.sort();
    existing == expected
}

pub struct WatchScanner {
    cfg: WatchScannerConfig,
    state_path: PathBuf,
    glob: globset::GlobMatcher,
    state: WatchScannerStateV1,
    queue: VecDeque<String>,
}

/// One detected manifest job: (job_id, inputs, rel_dir, optional label).
type ManifestScanHit = (String, Vec<PathBuf>, String, Option<String>);

/// One content-detected job candidate from [`WatchScanner::consider_content_jobs`].
struct ContentJobCandidate {
    job_id: String,
    inputs_abs: Vec<PathBuf>,
    name_hint: String,
}

/// Order-independent file-set signature (names + sizes + mtimes) used by the
/// subdir and content grouping rules for quiescence gating and (subdir) job
/// addressing.
fn file_set_signature(inputs: &[PathBuf]) -> String {
    let mut sig_parts: Vec<String> = Vec::with_capacity(inputs.len());
    for p in inputs {
        let (len, mtime) = match std::fs::metadata(p) {
            Ok(md) => {
                let len = md.len();
                let mtime = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                (len, mtime)
            }
            Err(_) => (0, 0),
        };
        let name = p
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        sig_parts.push(format!("{name}:{len}:{mtime}"));
    }
    sig_parts.sort();
    sha256_hex(&sig_parts.join("|"))
}

impl WatchScanner {
    pub fn load_or_new(cfg: WatchScannerConfig, state_path: PathBuf) -> anyhow::Result<Self> {
        let glob = globset::Glob::new(&cfg.pattern)
            .with_context(|| format!("invalid pattern '{}'", cfg.pattern))?
            .compile_matcher();

        // Absolutize the configured roots ONCE: relative --input-dir /
        // --output-dir values must not leak into generated project files as
        // CWD-dependent image paths (the pipeline resolves image paths
        // against the project dir, so a relative input dir produced
        // nonexistent per-job paths and every generated job failed).
        let cfg = WatchScannerConfig {
            input_dir: absolutize_path(&cfg.input_dir),
            output_dir: absolutize_path(&cfg.output_dir),
            ..cfg
        };

        let state = if state_path.is_file() {
            let bytes = std::fs::read(&state_path)
                .with_context(|| format!("read {}", state_path.display()))?;
            let st: WatchScannerStateV1 =
                serde_json::from_slice(&bytes).context("parse watch scanner state")?;
            anyhow::ensure!(
                st.version == 1,
                "unsupported watch state version {}",
                st.version
            );
            validate_state_matches_cfg(&st, &cfg).with_context(|| {
                format!("watch scanner state mismatch ({})", state_path.display())
            })?;
            st
        } else {
            WatchScannerStateV1::new(&cfg)
        };

        let queue: VecDeque<String> = state.queue.iter().cloned().collect();
        Ok(Self {
            cfg,
            state_path,
            glob,
            state,
            queue,
        })
    }

    pub fn state(&self) -> &WatchScannerStateV1 {
        &self.state
    }

    pub fn save_state(&mut self) -> anyhow::Result<()> {
        self.state.queue = self.queue.iter().cloned().collect();
        let bytes = serde_json::to_vec_pretty(&self.state).context("serialize watch state")?;
        let parent = self.state_path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        let tmp = self.state_path.with_extension("tmp");
        std::fs::write(&tmp, bytes).with_context(|| format!("write {}", tmp.display()))?;
        if let Err(e) = std::fs::rename(&tmp, &self.state_path) {
            // Windows rename refuses to replace an existing destination file.
            // Mirror the batch state's tmp+bak recovery chain: keep the old
            // state as `<state>.bak` instead of deleting it outright, so a
            // crash between the swap steps cannot lose the scanner state.
            if self.state_path.is_file() {
                let bak = self.state_path.with_extension("bak");
                let _ = std::fs::remove_file(&bak);
                let _ = std::fs::rename(&self.state_path, &bak);
                std::fs::rename(&tmp, &self.state_path)
                    .with_context(|| format!("commit {}", self.state_path.display()))?;
            } else {
                return Err(e).with_context(|| format!("commit {}", self.state_path.display()));
            }
        }
        Ok(())
    }

    fn used_job_names(&self) -> BTreeSet<String> {
        self.state
            .jobs
            .values()
            .map(|r| r.job_name.clone())
            .collect()
    }

    fn allocate_job_name(&self, base: &str) -> String {
        let base = sanitize_job_name(base);
        let base = if base.is_empty() {
            "job".to_string()
        } else {
            base
        };
        let used = self.used_job_names();
        if !used.contains(&base) {
            return base;
        }
        let mut n = 2u32;
        loop {
            let cand = format!("{base}__{n}");
            if !used.contains(&cand) {
                return cand;
            }
            n = n.saturating_add(1);
        }
    }

    fn should_skip_dir(&self, abs_dir: &Path) -> bool {
        // Avoid scanning inside the output directory if it lives under input_dir.
        if self.cfg.output_dir.starts_with(&self.cfg.input_dir)
            && abs_dir.starts_with(&self.cfg.output_dir)
        {
            return true;
        }
        false
    }

    fn consider_subdir_job(
        &mut self,
        rel_dir: &str,
        abs_dir: &Path,
    ) -> anyhow::Result<Option<(String, Vec<PathBuf>, String)>> {
        let inputs = collect_matching_files(abs_dir, &self.glob)?;
        if inputs.len() < self.cfg.min_images {
            return Ok(None);
        }
        let rel_key = normalize_rel_dir_key(rel_dir);
        // Content signature: file names + sizes + mtimes, order-independent.
        // This both (a) debounces directories whose files are still being
        // written (the signature keeps changing, so the dir never settles)
        // and (b) makes the job id content-addressed, so images arriving
        // after a first job was enqueued produce a NEW job with the full
        // set instead of being silently ignored.
        let sig = file_set_signature(&inputs);

        // Quiescence gate: require the file set to be identical to the previous
        // observation of this directory before turning it into a job.
        if !self.record_dir_signature_and_check_stable(&rel_key, &sig) {
            return Ok(None);
        }

        let job_id = sha256_hex(&format!("watch:v1:subdir:{}:{}", rel_key, sig));
        Ok(Some((job_id, inputs, rel_dir.to_string())))
    }

    /// Quiescence gate shared by the subdir and content rules: record the
    /// directory's current file-set signature and report whether it is
    /// unchanged since the previous observation.
    fn record_dir_signature_and_check_stable(&mut self, rel_key: &str, sig: &str) -> bool {
        let stable = self.state.subdir_sigs.get(rel_key).map(String::as_str) == Some(sig);
        if self.state.subdir_sigs.len() > 20_000 {
            // Bound memory on huge trees; worst case dirs need one extra cycle to settle.
            self.state.subdir_sigs.clear();
        }
        self.state
            .subdir_sigs
            .insert(rel_key.to_string(), sig.to_string());
        stable
    }

    /// Content grouping (`GroupingRule::Content`): group this directory's
    /// matching files by EXIF-capture-time cadence using the shared
    /// `aurastitch_batch::grouping` `content` mode (median-gap split rule,
    /// `content_gap_multiple` config), and return one stable job candidate
    /// per detected group. Subject to the same file-set quiescence gate as
    /// the subdir rule so still-copying files never produce a partial job.
    fn consider_content_jobs(
        &mut self,
        rel_dir: &str,
        abs_dir: &Path,
    ) -> anyhow::Result<Vec<ContentJobCandidate>> {
        let inputs = collect_matching_files(abs_dir, &self.glob)?;
        if inputs.len() < self.cfg.min_images {
            return Ok(Vec::new());
        }
        let rel_key = normalize_rel_dir_key(rel_dir);
        let sig = file_set_signature(&inputs);
        if !self.record_dir_signature_and_check_stable(&rel_key, &sig) {
            return Ok(Vec::new());
        }

        let mut gcfg = crate::grouping::GroupingConfigV1 {
            mode: "content".to_string(),
            min_images: self.cfg.min_images as u32,
            ..Default::default()
        };
        gcfg.content_gap_multiple = self
            .cfg
            .content_gap_multiple
            .unwrap_or(crate::grouping::DEFAULT_CONTENT_GAP_MULTIPLE);

        let records = crate::grouping::collect_image_records_from_paths_v1(
            &self.cfg.input_dir,
            inputs,
            &gcfg,
        );
        let plan = crate::grouping::plan_grouping_from_inputs_v1(gcfg, records);

        let mut candidates = Vec::with_capacity(plan.jobs.len());
        for job in plan.jobs {
            // The group id is already content-addressed (stable hash of the
            // sorted member rel paths), so unchanged groups keep their job
            // id and changed/late-arriving members produce a new job.
            let job_id = sha256_hex(&format!("watch:v1:content:{}:{}", rel_key, job.group_id));
            candidates.push(ContentJobCandidate {
                job_id,
                inputs_abs: job.inputs_abs,
                name_hint: job.name_hint,
            });
        }
        Ok(candidates)
    }

    fn consider_manifest_job(
        &mut self,
        rel_dir: &str,
        abs_dir: &Path,
    ) -> anyhow::Result<Option<ManifestScanHit>> {
        let manifest_path = abs_dir.join(&self.cfg.manifest_name);
        if !manifest_path.is_file() {
            return Ok(None);
        }
        let m = WatchManifestV1::load_json(&manifest_path)?;
        // Include manifest contents in the job id so edits are detected.
        // Normalize image order to avoid id changes on pure reordering.
        #[derive(Serialize)]
        struct ManifestIdInputs<'a> {
            output_name: &'a Option<String>,
            images: Vec<&'a str>,
        }
        let mut id_images: Vec<&str> = m.images.iter().map(|s| s.as_str()).collect();
        id_images.sort();
        id_images.dedup();
        let manifest_digest = sha256_hex_bytes(
            &serde_json::to_vec(&ManifestIdInputs {
                output_name: &m.output_name,
                images: id_images,
            })
            .context("serialize manifest for id")?,
        );
        let mut inputs: Vec<PathBuf> = Vec::with_capacity(m.images.len());
        for s in &m.images {
            let p = PathBuf::from(s);
            let abs = if p.is_absolute() { p } else { abs_dir.join(p) };
            anyhow::ensure!(
                abs.is_file(),
                "manifest referenced missing file: {}",
                abs.display()
            );
            inputs.push(abs);
        }
        inputs.sort();
        inputs.dedup();
        if inputs.len() < self.cfg.min_images {
            return Ok(None);
        }
        let rel_key = normalize_rel_dir_key(rel_dir);
        let job_id = sha256_hex(&format!(
            "watch:v1:manifest:{}/{}:{}",
            rel_key, self.cfg.manifest_name, manifest_digest
        ));
        Ok(Some((job_id, inputs, rel_dir.to_string(), m.output_name)))
    }

    fn record_detection(
        &mut self,
        job_id: &str,
        job_name: &str,
        rel_dir: &str,
        image_count: usize,
    ) {
        self.state.recent.push(WatchDetectionV1 {
            job_id: job_id.to_string(),
            job_name: job_name.to_string(),
            rel_dir: rel_dir.to_string(),
            image_count: image_count as u32,
            detected_at: now_rfc3339_utc(),
        });
        const MAX_RECENT: usize = 50;
        if self.state.recent.len() > MAX_RECENT {
            let drop = self.state.recent.len() - MAX_RECENT;
            self.state.recent.drain(0..drop);
        }
    }

    fn record_error(&mut self, rel_dir: &str, op: &str, err: &anyhow::Error) {
        self.state.errors.push(WatchScanErrorV1 {
            rel_dir: rel_dir.to_string(),
            op: op.to_string(),
            error: format!("{err:#}"),
            at: now_rfc3339_utc(),
        });
        const MAX_ERRORS: usize = 50;
        if self.state.errors.len() > MAX_ERRORS {
            let drop = self.state.errors.len() - MAX_ERRORS;
            self.state.errors.drain(0..drop);
        }
    }

    fn finalize_new_job(
        &mut self,
        job_id: String,
        rel_dir: String,
        kind: &str,
        job_name_hint: &str,
        inputs_abs: Vec<PathBuf>,
    ) -> anyhow::Result<BatchJob> {
        let job_name = self.allocate_job_name(job_name_hint);
        let out_dir = self.cfg.output_dir.join(&job_name);
        std::fs::create_dir_all(&out_dir)
            .with_context(|| format!("create {}", out_dir.display()))?;
        let project_path = out_dir.join("project.json");
        // Reuse a pre-existing project only when its image set still matches
        // the currently detected inputs; a stale one (e.g. left behind after
        // the input directory changed) is rebuilt in place.
        if !project_matches_inputs(&project_path, &inputs_abs) {
            build_project_for_job(&self.cfg.template, &inputs_abs, &project_path)?;
        }

        let rec = WatchJobRecordV1 {
            job_id: job_id.clone(),
            kind: kind.to_string(),
            rel_dir: rel_dir.clone(),
            job_name: job_name.clone(),
            project_path: project_path.display().to_string(),
            output_dir: out_dir.display().to_string(),
            first_seen_at: now_rfc3339_utc(),
        };
        self.state.jobs.insert(job_id.clone(), rec);
        self.record_detection(&job_id, &job_name, &rel_dir, inputs_abs.len());

        let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
        let mut inputs_rel: Vec<PathBuf> = Vec::with_capacity(inputs_abs.len());
        for p in &inputs_abs {
            inputs_rel.push(relative_path(project_dir, p));
        }
        inputs_rel.sort();
        inputs_rel.dedup();

        Ok(BatchJob {
            id: job_id,
            name: job_name,
            project_path,
            output_dir: out_dir,
            template_path: None,
            inputs: inputs_rel,
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        })
    }

    /// Process up to `max_dirs` directories from the traversal queue.
    ///
    /// This is incremental/resumable: traversal progress and known jobs persist in `state_path`.
    pub fn scan_step(&mut self, max_dirs: usize) -> anyhow::Result<WatchScanStepResult> {
        let mut visited = 0usize;
        let mut new_jobs: Vec<BatchJob> = Vec::new();
        let max_dirs = max_dirs.max(1);

        while visited < max_dirs {
            let Some(rel_dir) = self.queue.pop_front() else {
                // Completed a full cycle.
                self.state.cycle = self.state.cycle.saturating_add(1);
                self.queue.push_back(".".to_string());
                break;
            };
            visited += 1;

            let abs_dir = if rel_dir == "." {
                self.cfg.input_dir.clone()
            } else {
                self.cfg.input_dir.join(&rel_dir)
            };
            if !abs_dir.is_dir() {
                continue;
            }
            if self.should_skip_dir(&abs_dir) {
                continue;
            }

            // Determine if this directory is a job.
            let rel_norm = if rel_dir == "." {
                "".to_string()
            } else {
                rel_dir.clone()
            };

            match self.cfg.grouping {
                GroupingRule::Subdir => {
                    if !rel_norm.is_empty() {
                        match self.consider_subdir_job(&rel_norm, &abs_dir) {
                            Ok(Some((job_id, inputs_abs, rel_dir2))) => {
                                if !self.state.jobs.contains_key(&job_id) {
                                    let job = self.finalize_new_job(
                                        job_id,
                                        rel_dir2.clone(),
                                        "subdir",
                                        &rel_dir2,
                                        inputs_abs,
                                    )?;
                                    new_jobs.push(job);
                                }
                            }
                            Ok(None) => {}
                            Err(e) => {
                                self.record_error(&rel_norm, "consider_subdir_job", &e);
                            }
                        }
                    }
                }
                GroupingRule::Manifest => match self.consider_manifest_job(&rel_norm, &abs_dir) {
                    Ok(Some((job_id, inputs_abs, rel_dir2, name_hint))) => {
                        if !self.state.jobs.contains_key(&job_id) {
                            let hint = name_hint.as_deref().unwrap_or(&rel_dir2);
                            let job = self.finalize_new_job(
                                job_id,
                                rel_dir2.clone(),
                                "manifest",
                                hint,
                                inputs_abs,
                            )?;
                            new_jobs.push(job);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.record_error(&rel_norm, "consider_manifest_job", &e);
                    }
                },
                GroupingRule::Content => {
                    if !rel_norm.is_empty() {
                        match self.consider_content_jobs(&rel_norm, &abs_dir) {
                            Ok(candidates) => {
                                for cand in candidates {
                                    if !self.state.jobs.contains_key(&cand.job_id) {
                                        let job = self.finalize_new_job(
                                            cand.job_id,
                                            rel_norm.clone(),
                                            "content",
                                            &cand.name_hint,
                                            cand.inputs_abs,
                                        )?;
                                        new_jobs.push(job);
                                    }
                                }
                            }
                            Err(e) => {
                                self.record_error(&rel_norm, "consider_content_jobs", &e);
                            }
                        }
                    }
                }
            }

            // Enqueue child directories (deterministic ordering).
            //
            // - recursive=true: traverse full tree.
            // - recursive=false: traverse only root's immediate children.
            let enqueue_children = self.cfg.recursive || rel_dir == ".";
            if enqueue_children {
                let mut children: Vec<String> = Vec::new();
                match std::fs::read_dir(&abs_dir)
                    .with_context(|| format!("read_dir {}", abs_dir.display()))
                {
                    Ok(rd) => {
                        for ent in rd {
                            let ent = match ent {
                                Ok(e) => e,
                                Err(_) => continue,
                            };
                            let p = ent.path();
                            // Only REAL directories are traversed: descending
                            // through symlinked directories (e.g. a `ln -s .`
                            // loop inside the input tree) would recurse
                            // forever with unbounded queue growth. Symlinked
                            // files still match as inputs in
                            // collect_matching_files, which follows symlinks.
                            let md = match std::fs::symlink_metadata(&p) {
                                Ok(md) => md,
                                Err(_) => continue,
                            };
                            if md.is_symlink() || !md.is_dir() {
                                continue;
                            }
                            if self.should_skip_dir(&p) {
                                continue;
                            }
                            let child_rel = match p.strip_prefix(&self.cfg.input_dir) {
                                Ok(r) => r,
                                Err(_) => continue,
                            };
                            // Queue entries and generated project references
                            // are string-keyed; a lossy conversion would
                            // produce U+FFFD paths pointing at files that do
                            // not exist, so skip non-UTF8 names explicitly.
                            let Some(s) = child_rel.to_str() else {
                                tracing::warn!(
                                    "watch scanner skipping non-UTF8 path: {}",
                                    p.display()
                                );
                                continue;
                            };
                            if s.is_empty() {
                                continue;
                            }
                            children.push(s.to_string());
                        }
                    }
                    Err(e) => {
                        self.record_error(&rel_norm, "read_dir_children", &e);
                    }
                }
                children.sort();
                for c in children {
                    self.queue.push_back(c);
                }
            }
        }

        self.save_state()?;
        Ok(WatchScanStepResult {
            visited_dirs: visited,
            queue_len: self.queue.len(),
            cycle: self.state.cycle,
            new_jobs,
        })
    }
}

pub fn enqueue_jobs_into_state_file(
    state_path: &Path,
    jobs: Vec<BatchJob>,
) -> anyhow::Result<usize> {
    // Serialize with any concurrent runner on the same state file: without this
    // lock, enqueue-while-running would read-modify-write over the runner's
    // updates and lose them.
    let _lock = crate::acquire_batch_state_lock(state_path)?;
    let mut state = if state_path.is_file() {
        crate::load_state(state_path)?
    } else {
        BatchState::new(Vec::new())
    };

    let report = add_jobs_dedup(&mut state, jobs);
    crate::save_state_atomic(state_path, &state)?;
    Ok(report.added)
}
