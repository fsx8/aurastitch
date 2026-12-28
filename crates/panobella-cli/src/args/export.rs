//! Arguments of the headless, web export, view extraction and defish commands.

use super::*;

#[derive(Parser, Debug, Clone)]
pub(crate) struct HeadlessArgs {
    /// Project JSON path.
    #[arg(long)]
    pub(crate) project: PathBuf,

    /// Output directory.
    #[arg(long)]
    pub(crate) out_dir: PathBuf,

    /// Cache directory (default: <out_dir>/.panobella-cache).
    #[arg(long)]
    pub(crate) cache_dir: Option<PathBuf>,

    /// Shared cache mode (integrity-first; safe for concurrent writers).
    #[arg(long, default_value_t = false)]
    pub(crate) cache_shared: bool,

    /// Apply a template JSON before running (does not modify the input project).
    #[arg(long)]
    pub(crate) template: Option<PathBuf>,

    /// Override output size (width).
    #[arg(long, requires = "final_height")]
    pub(crate) final_width: Option<u32>,

    /// Override output size (height).
    #[arg(long, requires = "final_width")]
    pub(crate) final_height: Option<u32>,

    /// Output format override: png|jpg|tiff16 (default: from project/template).
    #[arg(long)]
    pub(crate) format: Option<String>,

    /// Resume from `render_state.json` and existing tiles.
    #[arg(long, default_value_t = false)]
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

    /// Write a support bundle zip on failure.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) support_bundle_on_fail: bool,

    /// Enable external pre/post hooks. Disabled by default.
    ///
    /// Warning: hooks execute external commands and are outside determinism guarantees.
    #[arg(long, default_value_t = false)]
    pub(crate) hooks: bool,

    /// Testing hook: stop after writing N tiles.
    #[arg(long, hide = true)]
    pub(crate) stop_after_tiles: Option<u32>,
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct ExportWebArgs {
    /// Project JSON to render and publish.
    #[arg(long)]
    pub(crate) project: PathBuf,

    /// Output directory for the web bundle.
    #[arg(long)]
    pub(crate) out_dir: PathBuf,

    /// Cache directory to use while rendering.
    #[arg(long)]
    pub(crate) cache_dir: Option<PathBuf>,

    /// Export mode: auto|equirect|cubemap (default: auto).
    #[arg(long, default_value = "auto")]
    pub(crate) mode: String,

    /// Equirect output width override (height becomes width/2).
    #[arg(long)]
    pub(crate) equirect_width: Option<u32>,

    /// Cubemap face size (default: 2048).
    #[arg(long, default_value_t = 2048)]
    pub(crate) cubemap_face_size: u32,

    /// JPEG quality (default: 92).
    #[arg(long, default_value_t = 92)]
    pub(crate) jpeg_quality: u8,
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct ExportTourArgs {
    /// Tour spec JSON (v1).
    ///
    /// The spec describes scenes (project paths) and hotspots.
    #[arg(long)]
    pub(crate) tour: PathBuf,

    /// Output directory for the web tour bundle.
    #[arg(long)]
    pub(crate) out_dir: PathBuf,

    /// Cache directory to use while rendering scenes.
    #[arg(long)]
    pub(crate) cache_dir: Option<PathBuf>,
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct ExtractViewArgs {
    /// Input equirectangular panorama image(s).
    #[arg(short, long, num_args = 1..)]
    pub(crate) input: Vec<PathBuf>,

    /// Output image path (single input only).
    #[arg(short, long)]
    pub(crate) output: Option<PathBuf>,

    /// Output directory (required for multiple inputs; optional for single input).
    #[arg(long)]
    pub(crate) out_dir: Option<PathBuf>,

    /// Load extract-view params JSON (RectilinearViewExtractParamsV1).
    #[arg(long)]
    pub(crate) params: Option<PathBuf>,

    /// Save the resolved params JSON (RectilinearViewExtractParamsV1).
    #[arg(long)]
    pub(crate) save_params: Option<PathBuf>,

    /// Optional template JSON to pull view/output defaults from.
    /// Uses `template.settings.editor` fields (yaw/pitch/roll, rectilinear hfov, output size).
    #[arg(long)]
    pub(crate) template: Option<PathBuf>,

    /// View yaw (degrees). Matches editor yaw convention.
    #[arg(long)]
    pub(crate) yaw: Option<f64>,

    /// View pitch (degrees). Matches editor pitch convention.
    #[arg(long)]
    pub(crate) pitch: Option<f64>,

    /// View roll (degrees). Matches editor roll convention.
    #[arg(long)]
    pub(crate) roll: Option<f64>,

    /// Horizontal field-of-view for the rectilinear output (degrees).
    #[arg(long)]
    pub(crate) hfov: Option<f64>,

    /// Output width in pixels.
    #[arg(long)]
    pub(crate) width: Option<u32>,

    /// Output height in pixels.
    #[arg(long)]
    pub(crate) height: Option<u32>,

    /// If true, skip work when output file already exists.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) resume: bool,

    /// JPEG quality when writing .jpg/.jpeg outputs (default: 92).
    #[arg(long, default_value_t = 92)]
    pub(crate) jpeg_quality: u8,
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct DefishArgs {
    /// Input fisheye image(s).
    #[arg(short, long, num_args = 1..)]
    pub(crate) input: Vec<PathBuf>,

    /// Optional project JSON to source lens parameters (lens_groups) and/or an input image from.
    ///
    /// If provided without `--input`, you must also pass `--image-id`.
    #[arg(long)]
    pub(crate) project: Option<PathBuf>,

    /// Image id within `--project` used to pick a lens group and (when `--input` is omitted)
    /// as the source image.
    #[arg(long)]
    pub(crate) image_id: Option<u32>,

    /// Lens group id within `--project` to use for lens parameters.
    ///
    /// If set, this overrides the lens group inferred from `--image-id`.
    #[arg(long)]
    pub(crate) lens_group_id: Option<String>,

    /// Panobella lens profile exchange JSON (`*.panobella-lens-profile.json`) to use for lens parameters.
    ///
    /// When set, defish uses the pinhole+radtan lens model instead of the fisheye heuristic.
    #[arg(long)]
    pub(crate) lens_profile: Option<PathBuf>,

    /// Output image path (single input only).
    #[arg(short, long)]
    pub(crate) output: Option<PathBuf>,

    /// Output directory (required for multiple inputs; optional for single input).
    #[arg(long)]
    pub(crate) out_dir: Option<PathBuf>,

    /// Fisheye format: auto|circular|fullframe (default: auto).
    #[arg(long, default_value = "auto")]
    pub(crate) fisheye_format: String,

    /// Source fisheye diagonal FOV (degrees). If omitted, tries EXIF (35mm equiv), else defaults.
    #[arg(long)]
    pub(crate) fov_diag: Option<f64>,

    /// Output rectilinear horizontal FOV (degrees) (default: 90).
    #[arg(long)]
    pub(crate) out_hfov: Option<f64>,

    /// Output width in pixels (default: input width).
    #[arg(long)]
    pub(crate) width: Option<u32>,

    /// Output height in pixels (default: input height).
    #[arg(long)]
    pub(crate) height: Option<u32>,

    /// Optional template JSON to pull output size/FOV defaults from.
    /// Uses `template.settings.editor` fields (rectilinear hfov, output size).
    #[arg(long)]
    pub(crate) template: Option<PathBuf>,

    /// If true, skip work when output file already exists.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) resume: bool,

    /// JPEG quality when writing .jpg/.jpeg outputs (default: 92).
    #[arg(long, default_value_t = 92)]
    pub(crate) jpeg_quality: u8,
}
