//! Arguments of the `batch` commands.

use super::*;

#[derive(Parser, Debug, Clone)]
pub(crate) struct BatchArgs {
    #[command(subcommand)]
    pub(crate) command: BatchCommand,
}

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum BatchCommand {
    /// Create a new empty batch list.
    Init {
        /// Output batch state JSON path.
        #[arg(long)]
        state: PathBuf,
    },
    /// Scan a folder tree and build a resumable batch queue.
    Scan(BatchScanArgs),
    /// Watch a folder tree and incrementally enqueue new jobs.
    Watch(BatchWatchArgs),
    /// Run (or resume) a batch queue.
    Run(BatchRunArgs),
    /// Append jobs from another batch list (dedup by job identity).
    Append {
        /// Destination batch state JSON path.
        #[arg(long)]
        state: PathBuf,
        /// Source batch state JSON path.
        #[arg(long)]
        from: PathBuf,
    },
    /// Merge another batch list into this list with an explicit policy.
    Merge {
        /// Destination batch state JSON path.
        #[arg(long)]
        into: PathBuf,
        /// Source batch state JSON path.
        #[arg(long)]
        from: PathBuf,
        /// Merge policy for conflicting job ids: keep|replace|skip.
        #[arg(long, default_value = "keep")]
        policy: String,
    },
    /// Print a summary of a batch queue state file.
    Status {
        /// Batch state JSON path.
        #[arg(long)]
        state: PathBuf,
    },
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct BatchScanArgs {
    /// Template JSON to apply to each generated project.
    #[arg(long)]
    pub(crate) template: PathBuf,

    /// Root directory to scan.
    #[arg(long)]
    pub(crate) input_dir: PathBuf,

    /// Output directory where per-job folders and projects are written.
    #[arg(long)]
    pub(crate) output_dir: PathBuf,

    /// Output batch state JSON path (default: <output_dir>/batch_state.json).
    #[arg(long)]
    pub(crate) state: Option<PathBuf>,

    /// Glob pattern for images inside candidate job folders (default: *.jpg).
    #[arg(long, default_value = "*.jpg")]
    pub(crate) pattern: String,

    /// Minimum matching images required for a job folder (default: 2).
    #[arg(long, default_value_t = 2)]
    pub(crate) min_images: u32,

    /// Grouping rule: subdir|manifest|exif-time|multi-camera-subdir|multi-camera-prefix|fixed-count|content (default: subdir).
    #[arg(long, default_value = "subdir")]
    pub(crate) grouping: String,

    /// Optional grouping manifest to import. When set, grouping is taken from this file and
    /// heuristic grouping is skipped.
    #[arg(long)]
    pub(crate) grouping_manifest_in: Option<PathBuf>,

    /// Where to write the grouping manifest JSON (default: <output_dir>/grouping_manifest.json).
    #[arg(long)]
    pub(crate) grouping_manifest_out: Option<PathBuf>,

    /// Where to write grouping diagnostics JSON (default: <output_dir>/grouping_diagnostics.json).
    #[arg(long)]
    pub(crate) grouping_diagnostics_out: Option<PathBuf>,

    /// Manifest filename when --grouping=manifest (default: aurastitch.watch.manifest.json).
    #[arg(long, default_value = "aurastitch.watch.manifest.json")]
    pub(crate) manifest_name: String,

    /// EXIF-time grouping: maximum time gap (seconds) between images in the same panorama.
    #[arg(long, default_value_t = 30)]
    pub(crate) pano_gap_seconds: u32,

    /// Multi-camera grouping: clock drift tolerance (seconds) when matching slots to an anchor.
    #[arg(long, default_value_t = 2)]
    pub(crate) clock_drift_seconds: u32,

    /// Multi-camera grouping: optional explicit anchor slot id (subdir name or filename prefix).
    #[arg(long)]
    pub(crate) anchor_slot: Option<String>,

    /// Multi-camera filename-prefix grouping: delimiter characters (default: "_-").
    #[arg(long, default_value = "_-")]
    pub(crate) filename_prefix_delimiters: String,

    /// Bracket linking: explicit bracket size override (N>=2). Only used by EXIF-time grouping.
    #[arg(long)]
    pub(crate) bracket_size: Option<u32>,

    /// Bracket linking: maximum time span (seconds) within a bracket burst (default: 5).
    #[arg(long, default_value_t = 5)]
    pub(crate) bracket_span_seconds: u32,

    /// Fixed-count grouping: images per project (N >= 1).
    ///
    /// Only used by --grouping=fixed-count. Images are ordered by filename and
    /// chunked into consecutive projects of N; the last project may be short.
    /// A short remainder is kept when it has at least --min-images images,
    /// otherwise its images are reported unassigned.
    #[arg(long)]
    pub(crate) fixed_count: Option<u32>,

    /// Content-based detection (--grouping=content): the split threshold as a
    /// multiple of the median inter-shot capture interval (default 3). A time
    /// gap between consecutive shots splits the panorama when it strictly
    /// exceeds this multiple of the median interval.
    #[arg(long)]
    pub(crate) content_gap_multiple: Option<u32>,

    /// Scan directories recursively.
    #[arg(long, default_value_t = false)]
    pub(crate) recursive: bool,

    /// Alignment preset: fast|balanced|accurate (default: balanced).
    #[arg(long, default_value = "balanced")]
    pub(crate) preset: String,

    /// Feature detector (default: orb_rust, the only real detector).
    /// Historical fixture-detector aliases stay accepted for tests/datasets
    /// but select deterministic synthetic grids.
    #[arg(long, default_value = DEFAULT_ALIGN_DETECTOR)]
    pub(crate) detector: String,

    /// Max image dimension for feature detection (default: 2048).
    #[arg(long, default_value_t = 2048)]
    pub(crate) max_dimension: u32,

    /// Target number of keypoints per image (default: 2000).
    #[arg(long, default_value_t = 2000)]
    pub(crate) target_keypoints: u32,

    /// RANSAC inlier threshold in pixels (default: 3.0).
    #[arg(long, default_value_t = 3.0)]
    pub(crate) ransac_threshold: f32,

    /// Minimum inlier ratio to accept a match (default: 0.3).
    #[arg(long, default_value_t = 0.3)]
    pub(crate) min_inlier_ratio: f32,

    /// Maximum iterations for bundle adjustment (default: 100).
    #[arg(long, default_value_t = 100)]
    pub(crate) ba_iterations: u32,

    /// Convergence threshold for bundle adjustment (default: 1e-6).
    #[arg(long, default_value_t = 1e-6)]
    pub(crate) ba_convergence: f64,

    /// Assume images are in sequence order (for pair selection).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) assume_sequence: bool,

    /// If set, treat each discovered job folder as a frame in a time-lapse sequence and use
    /// deterministic frame naming (frame_000001, frame_000002, ...).
    #[arg(long, default_value_t = false)]
    pub(crate) sequence: bool,
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct BatchRunArgs {
    /// Batch state JSON path.
    #[arg(long)]
    pub(crate) state: PathBuf,

    /// Cache directory (defaults to .aurastitch-cache next to the batch state file).
    #[arg(long)]
    pub(crate) cache_dir: Option<PathBuf>,

    /// Scratch root for per-job tiles/checkpoints (defaults to <state_dir>/.aurastitch-scratch).
    #[arg(long)]
    pub(crate) scratch_dir: Option<PathBuf>,

    /// Shared cache mode (integrity-first; safe for concurrent writers).
    #[arg(long, default_value_t = false)]
    pub(crate) cache_shared: bool,

    /// Maximum attempts per job before giving up.
    #[arg(long, default_value_t = 2)]
    pub(crate) max_attempts: u32,

    /// Resume per-job renders from `render_state.json` and existing tiles.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) resume: bool,

    /// Checkpoint every N tiles (default: 32).
    #[arg(long, default_value_t = 32)]
    pub(crate) checkpoint_every_tiles: u32,

    /// Render tile size (default: 512).
    #[arg(long, default_value_t = 512)]
    pub(crate) tile_size: u32,

    /// Hard RAM cap in MB for render working set.
    #[arg(long)]
    pub(crate) ram_cap_mb: Option<u64>,

    /// Hard VRAM cap in MB for GPU stages (warp sampling).
    #[arg(long)]
    pub(crate) vram_cap_mb: Option<u64>,

    /// TIFF compression: zip|deflate|lzw|none|jxl (default: zip).
    #[arg(long, default_value = "zip")]
    pub(crate) compression: String,

    /// BigTIFF: auto|on|off (default: auto).
    #[arg(long, default_value = "auto")]
    pub(crate) bigtiff: String,

    /// BA backend: in-process|noop (default: in-process).
    #[arg(long, default_value = "in-process")]
    pub(crate) ba_backend: String,

    /// Write a support bundle zip next to failed jobs.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) support_bundle_on_fail: bool,

    /// Worker threads for the batch queue (default: 1).
    #[arg(long, default_value_t = 1)]
    pub(crate) workers: usize,

    /// Max Rayon threads used by each job (default: 0 = auto).
    ///
    /// Tip: when running multiple batch runner instances, set this so you don't oversubscribe CPU.
    #[arg(long, default_value_t = 0)]
    pub(crate) inner_threads: usize,

    /// Hard CPU-thread cap for this runner across queue workers and per-job Rayon threads.
    ///
    /// When set, AuraStitch may lower the effective worker count and/or per-job inner threads so
    /// `workers * inner_threads` does not exceed this cap.
    #[arg(long)]
    pub(crate) cpu_cap_threads: Option<usize>,

    /// Enable external pre/post hooks. Disabled by default.
    ///
    /// Warning: hooks execute external commands and are outside determinism guarantees.
    #[arg(long, default_value_t = false)]
    pub(crate) hooks: bool,
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct BatchWatchArgs {
    /// Template JSON to apply to each generated project.
    #[arg(long)]
    pub(crate) template: PathBuf,

    /// Root directory to scan.
    #[arg(long)]
    pub(crate) input_dir: PathBuf,

    /// Output directory where per-job folders and projects are written.
    #[arg(long)]
    pub(crate) output_dir: PathBuf,

    /// Watch scanner state JSON path (default: <output_dir>/watch_state.json).
    #[arg(long)]
    pub(crate) watch_state: Option<PathBuf>,

    /// Output batch state JSON path (default: <output_dir>/batch_state.json).
    #[arg(long)]
    pub(crate) state: Option<PathBuf>,

    /// Glob pattern for images inside candidate job folders (default: *.jpg).
    #[arg(long, default_value = "*.jpg")]
    pub(crate) pattern: String,

    /// Scan directories recursively.
    #[arg(long, default_value_t = false)]
    pub(crate) recursive: bool,

    /// Minimum matching images required for a job folder (default: 2).
    #[arg(long, default_value_t = 2)]
    pub(crate) min_images: u32,

    /// Grouping rule: subdir|manifest|content (default: subdir).
    #[arg(long, default_value = "subdir")]
    pub(crate) grouping: String,

    /// Manifest filename when --grouping=manifest (default: aurastitch.watch.manifest.json).
    #[arg(long, default_value = "aurastitch.watch.manifest.json")]
    pub(crate) manifest_name: String,

    /// Content-based detection (--grouping=content): the split threshold as a
    /// multiple of the median inter-shot capture interval (default 3). Each
    /// watched directory's matching files are grouped by EXIF capture-time
    /// cadence with the same shared grouping code as `batch scan`; every
    /// detected group becomes a job. A time gap splits the panorama when it
    /// strictly exceeds this multiple of the median interval.
    #[arg(long)]
    pub(crate) content_gap_multiple: Option<u32>,

    /// Maximum directories processed per scan step (default: 512).
    #[arg(long, default_value_t = 512)]
    pub(crate) dirs_per_step: usize,

    /// Milliseconds to sleep between scan steps (default: 1000).
    #[arg(long, default_value_t = 1000)]
    pub(crate) interval_ms: u64,

    /// Maximum scan steps before exiting (0 = run forever) (default: 0).
    #[arg(long, default_value_t = 0)]
    pub(crate) max_steps: u32,

    /// If true, run the batch queue after each scan step (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) run: bool,

    /// Optional notifications JSONL file path (appends job events).
    #[arg(long)]
    pub(crate) notify_jsonl: Option<PathBuf>,

    // --- Run options (same semantics as `batch run`) ---
    /// Cache directory (defaults to .aurastitch-cache in the output directory).
    #[arg(long)]
    pub(crate) cache_dir: Option<PathBuf>,

    /// Scratch root for per-job tiles/checkpoints (defaults to <output_dir>/.aurastitch-scratch).
    #[arg(long)]
    pub(crate) scratch_dir: Option<PathBuf>,

    /// Shared cache mode (integrity-first; safe for concurrent writers).
    #[arg(long, default_value_t = false)]
    pub(crate) cache_shared: bool,

    /// Maximum attempts per job before giving up.
    #[arg(long, default_value_t = 2)]
    pub(crate) max_attempts: u32,

    /// Resume per-job renders from `render_state.json` and existing tiles.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) resume: bool,

    /// Checkpoint every N tiles (default: 32).
    #[arg(long, default_value_t = 32)]
    pub(crate) checkpoint_every_tiles: u32,

    /// Render tile size (default: 512).
    #[arg(long, default_value_t = 512)]
    pub(crate) tile_size: u32,

    /// Hard RAM cap in MB for render working set.
    #[arg(long)]
    pub(crate) ram_cap_mb: Option<u64>,

    /// Hard VRAM cap in MB for GPU stages (warp sampling).
    #[arg(long)]
    pub(crate) vram_cap_mb: Option<u64>,

    /// TIFF compression: zip|deflate|lzw|none|jxl (default: zip).
    #[arg(long, default_value = "zip")]
    pub(crate) compression: String,

    /// BigTIFF: auto|on|off (default: auto).
    #[arg(long, default_value = "auto")]
    pub(crate) bigtiff: String,

    /// BA backend: in-process|noop (default: in-process).
    #[arg(long, default_value = "in-process")]
    pub(crate) ba_backend: String,

    /// Write a support bundle zip next to failed jobs.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) support_bundle_on_fail: bool,

    /// Worker threads for the batch queue (default: 1).
    #[arg(long, default_value_t = 1)]
    pub(crate) workers: usize,
    /// Worker threads inside each job's render pipeline (same semantics as `batch run`).
    #[arg(long, default_value_t = 0)]
    pub(crate) inner_threads: usize,

    /// Cap total rayon threads for the whole batch run (same semantics as `batch run`).
    #[arg(long)]
    pub(crate) cpu_cap_threads: Option<usize>,

    /// Enable the opt-in hooks runner for each job (same semantics as `batch run`).
    #[arg(long, default_value_t = false)]
    pub(crate) hooks: bool,
}
