//! Arguments of the `video` commands.

use super::*;

#[derive(Parser, Debug, Clone)]
pub(crate) struct VideoArgs {
    #[command(subcommand)]
    pub(crate) command: VideoCommand,
}

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum VideoCommand {
    /// Ingest camera videos or pre-extracted frame folders and write a frame manifest.
    Ingest(VideoIngestArgs),
    /// Stitch a frame sequence using a locked/reused alignment from a reference project.
    Stitch(VideoStitchArgs),
    /// Encode a stitched frame sequence back to a video (optional step).
    Encode(VideoEncodeArgs),
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct VideoIngestArgs {
    /// Camera video inputs (repeatable). If set, frames are extracted via ffmpeg.
    #[arg(long, num_args = 0..)]
    pub(crate) camera_video: Vec<PathBuf>,

    /// Pre-extracted camera frame directories (repeatable). Used when --camera-video is not set.
    #[arg(long, num_args = 0..)]
    pub(crate) camera_dir: Vec<PathBuf>,

    /// Output directory where extracted frames (optional) and manifest are written.
    #[arg(long)]
    pub(crate) out_dir: PathBuf,

    /// Output manifest path (default: <out_dir>/frames_manifest.json).
    #[arg(long)]
    pub(crate) manifest: Option<PathBuf>,

    /// Glob pattern for frames within each camera directory (default: frame_*.png).
    #[arg(long, default_value = "frame_*.png")]
    pub(crate) pattern: String,

    /// Scan camera directories recursively (default: false).
    #[arg(long, default_value_t = false)]
    pub(crate) recursive: bool,

    /// Drop incomplete frames (when any camera is missing) instead of keeping placeholders.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) drop_incomplete: bool,

    /// Optional ingest FPS when extracting from video.
    #[arg(long)]
    pub(crate) fps: Option<f32>,

    /// Extracted frame image format: png|jpg (default: png).
    #[arg(long, default_value = "png")]
    pub(crate) image_format: String,

    /// ffmpeg binary name/path (default: ffmpeg).
    #[arg(long, default_value = "ffmpeg")]
    pub(crate) ffmpeg_bin: String,
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct VideoStitchArgs {
    /// Frame manifest produced by `aurastitch video ingest`.
    #[arg(long)]
    pub(crate) manifest: PathBuf,

    /// Reference project JSON used to lock/reuse alignment.
    ///
    /// Typically this is an aligned project built from the first frame.
    #[arg(long)]
    pub(crate) reference_project: PathBuf,

    /// Output directory for the stitched frame sequence.
    #[arg(long)]
    pub(crate) out_dir: PathBuf,

    /// Cache directory (defaults to <out_dir>/.aurastitch-cache).
    #[arg(long)]
    pub(crate) cache_dir: Option<PathBuf>,

    /// Scratch root for per-frame tiles/checkpoints (defaults to <out_dir>/.aurastitch-scratch).
    #[arg(long)]
    pub(crate) scratch_dir: Option<PathBuf>,

    /// Shared cache mode (integrity-first; safe for concurrent writers).
    #[arg(long, default_value_t = false)]
    pub(crate) cache_shared: bool,

    /// Worker threads for the frame queue (default: 1).
    #[arg(long, default_value_t = 1)]
    pub(crate) workers: usize,

    /// Rayon worker threads used *within* each frame render (default: 1).
    ///
    /// For video sequences, cross-frame parallelism usually dominates, and forcing a single
    /// inner thread improves determinism.
    #[arg(long, default_value_t = 1)]
    pub(crate) inner_threads: usize,

    /// Resume per-frame renders from `render_state.json` and existing tiles.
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

    /// GPU acceleration toggle: off|cpu|cpu_only|prefer|on|auto|device:<id> (default: off).
    ///
    /// Cross-cutting flags like this one belong BEFORE the subcommand
    /// (`aurastitch-cli --gpu prefer batch run ...`); subcommand-local flags
    /// with the same name shadow it after the subcommand.
    #[arg(long, default_value = "off")]
    pub(crate) gpu: String,

    /// Maximum attempts per frame before giving up.
    #[arg(long, default_value_t = 2)]
    pub(crate) max_attempts: u32,

    /// Output directory for per-frame job folders (default: <out_dir>/jobs).
    #[arg(long)]
    pub(crate) jobs_dir: Option<PathBuf>,

    /// Output directory for stitched frame images (default: <out_dir>/frames).
    #[arg(long)]
    pub(crate) frames_dir: Option<PathBuf>,

    /// Batch state JSON path (default: <out_dir>/batch_state.json).
    #[arg(long)]
    pub(crate) state: Option<PathBuf>,

    /// Per-frame status report JSON path (default: <out_dir>/frame_report.json).
    #[arg(long)]
    pub(crate) report: Option<PathBuf>,

    /// BA backend for frame stitching: noop|in-process (default: noop).
    ///
    /// `noop` enforces strict parameter reuse (alignment is taken from the reference lock).
    #[arg(long, default_value = "noop")]
    pub(crate) ba_backend: String,
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct VideoEncodeArgs {
    /// Directory containing stitched frames (e.g. <out_dir>/frames).
    #[arg(long)]
    pub(crate) frames_dir: PathBuf,

    /// Output video path.
    #[arg(long)]
    pub(crate) out: PathBuf,

    /// Frames-per-second.
    #[arg(long)]
    pub(crate) fps: f32,

    /// ffmpeg input pattern relative to --frames-dir (default: frame_%06d.png).
    #[arg(long, default_value = "frame_%06d.png")]
    pub(crate) input_pattern: String,

    /// Codec (ffmpeg -c:v), e.g. libx264 (default).
    #[arg(long, default_value = "libx264")]
    pub(crate) codec: String,

    /// CRF quality (lower is higher quality; default: 18).
    #[arg(long, default_value_t = 18)]
    pub(crate) crf: u8,

    /// Pixel format (default: yuv420p).
    #[arg(long, default_value = "yuv420p")]
    pub(crate) pix_fmt: String,

    /// ffmpeg binary name/path (default: ffmpeg).
    #[arg(long, default_value = "ffmpeg")]
    pub(crate) ffmpeg_bin: String,
}
