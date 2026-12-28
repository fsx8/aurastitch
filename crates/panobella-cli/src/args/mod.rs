//! Command-line surface: the `Cli` root, every subcommand and its arguments.

use super::*;

mod batch;
mod export;
mod stitch;
mod subcommands;
mod video;

pub(crate) use batch::*;
pub(crate) use export::*;
pub(crate) use stitch::*;
pub(crate) use subcommands::*;
pub(crate) use video::*;

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MetricsCollectionMode {
    #[default]
    On,
    Off,
}

#[derive(Parser, Debug)]
#[command(name = "panobella-cli")]
#[command(version)]
#[command(about = "Panorama stitching from the command line")]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,

    #[command(flatten)]
    pub(crate) stitch: StitchArgs,

    /// Log format: text|json (default: text).
    #[arg(long, default_value = "text", global = true)]
    pub(crate) log_format: String,

    /// Performance metrics collection: on|off (default: on).
    #[arg(long, value_enum, default_value_t = MetricsCollectionMode::On, global = true)]
    pub(crate) metrics_collection: MetricsCollectionMode,
}

/// Default `align --detector` value: the pure-Rust ORB, the only real
/// detector ("akaze"/"sift"/"orb" are deterministic grid fixtures).
pub(crate) const DEFAULT_ALIGN_DETECTOR: &str = "orb_rust";

// Parsed once per process; boxing the `stitch`/`export` option sets would
// only add indirection to every destructuring site.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand, Debug)]
pub(crate) enum Command {
    /// Cache utilities.
    Cache {
        #[command(subcommand)]
        command: CacheCommand,

        /// Cache directory (defaults to .panobella-cache in the current directory).
        #[arg(long)]
        cache_dir: Option<PathBuf>,
    },

    /// Performance metrics utilities.
    Metrics {
        #[command(subcommand)]
        command: MetricsCommand,
    },

    /// Configuration diagnostics (managed defaults, search order).
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },

    /// Template utilities.
    Template {
        #[command(subcommand)]
        command: TemplateCommand,
    },

    /// Recipe utilities (versioned, explainable templates).
    Recipe {
        #[command(subcommand)]
        command: RecipeCommand,
    },

    /// Lens profile utilities.
    LensProfile {
        #[command(subcommand)]
        command: LensProfileCommand,
    },

    /// Persistent camera/sensor DB utilities.
    CameraDb {
        #[command(subcommand)]
        command: CameraDbCommand,
    },

    /// Persistent lens DB utilities.
    LensDb {
        #[command(subcommand)]
        command: LensDbCommand,
    },

    /// Offline sample datasets/projects for onboarding + smoke tests.
    Sample {
        #[command(subcommand)]
        command: SampleCommand,
    },

    /// Batch tools: scan folders, run/resume queue.
    Batch(BatchArgs),

    /// Video stitching utilities.
    Video(VideoArgs),

    /// Headless render runner with resume/checkpointing.
    Headless(HeadlessArgs),

    /// Export a self-contained HTML5 web viewer bundle.
    ExportWeb(ExportWebArgs),

    /// Validate/inspect a PTGui-shaped (.pts JSON) project file (interop).
    Pto {
        /// The .pts-shaped JSON file to inspect.
        #[arg(long)]
        input: PathBuf,

        /// Also print the top-level field inventory (name: type).
        /// Default on; disable with `--fields=false` or `--no-fields`-style
        /// `--fields false` (Set action, unlike the old always-true SetTrue).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        fields: bool,
    },

    /// Export a multi-scene web tour bundle (viewer platform).
    ExportTour(ExportTourArgs),

    /// Extract a rectilinear view from an equirectangular panorama.
    #[command(alias = "extract_view")]
    ExtractView(ExtractViewArgs),

    /// Defish a fisheye image into a rectilinear view.
    Defish(DefishArgs),

    /// Export a support bundle zip.
    SupportBundle {
        /// Project JSON to include.
        #[arg(long)]
        project: PathBuf,

        /// Output zip path.
        #[arg(long)]
        out: PathBuf,

        /// Cache directory to use while generating artifacts.
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// Redact input paths inside the bundled project.json.
        #[arg(long, default_value_t = false)]
        redact_paths: bool,

        /// Include extra debug artifacts (e.g. seam label map).
        #[arg(long, default_value_t = false)]
        debug: bool,

        /// BA backend used to compute artifacts: in-process|noop (default: in-process).
        #[arg(long, default_value = "in-process")]
        ba_backend: String,

        /// Optional output(s)/interop file(s) to validate and include as a report in the bundle.
        #[arg(long)]
        validate_input: Vec<PathBuf>,

        /// Recurse into subdirectories when validating a folder (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        validate_recursive: bool,

        /// Validation policy for the bundled report (default: permissive).
        #[arg(long, value_enum, default_value_t = validate_cli::ValidationSeverityPolicy::Permissive)]
        validate_policy: validate_cli::ValidationSeverityPolicy,

        /// Require Photo Sphere / GPano tags in the bundled report.
        #[arg(long, default_value_t = false)]
        validate_expect_photosphere: bool,

        /// Require ICC profile tags in the bundled report.
        #[arg(long, default_value_t = false)]
        validate_expect_icc: bool,
    },

    /// Validate exported outputs and interchange files.
    Validate(validate_cli::ValidateArgs),

    /// Export/import offline review bundles (annotations + preview).
    Review {
        #[command(subcommand)]
        command: ReviewCommand,
    },

    /// Project interop/maintenance utilities.
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },

    /// External editor integration utilities.
    ExternalTools {
        #[command(subcommand)]
        command: ExternalToolsCommand,
    },

    /// External automation hooks (pre/post) utilities.
    Hooks {
        #[command(subcommand)]
        command: HooksCommand,
    },

    /// Open a file or folder using the OS default handler.
    Open(OpenArgs),

    /// Edit project metadata (GPS/heading/orientation) for export embedding.
    Metadata {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Set GPS latitude in degrees.
        #[arg(long, allow_hyphen_values = true)]
        lat_deg: Option<f64>,
        /// Set GPS longitude in degrees.
        #[arg(long, allow_hyphen_values = true)]
        lon_deg: Option<f64>,
        /// Set GPS altitude in meters.
        #[arg(long, allow_hyphen_values = true)]
        alt_m: Option<f64>,

        /// Set heading (yaw) in degrees.
        #[arg(long, allow_hyphen_values = true)]
        heading_deg: Option<f64>,
        /// Set pitch in degrees.
        #[arg(long, allow_hyphen_values = true)]
        pitch_deg: Option<f64>,
        /// Set roll in degrees.
        #[arg(long, allow_hyphen_values = true)]
        roll_deg: Option<f64>,

        /// Clear all metadata.
        #[arg(long, default_value_t = false)]
        clear: bool,

        /// Clear only GPS metadata.
        #[arg(long, default_value_t = false)]
        clear_gps: bool,
    },

    /// Repair or inject metadata on existing outputs.
    OutputMetadata {
        #[command(subcommand)]
        command: output_metadata_cli::OutputMetadataCommand,
    },

    /// Export a minimal PanoTools/Hugin/PTGui interchange file (`.pto` or `.pts`).
    ExportPto {
        /// Project JSON to export.
        #[arg(long)]
        project: PathBuf,

        /// Output `.pto`/`.pts` path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Write an aligned project as a PTGui 12 project (`.pts`, schema v33):
    /// solved poses, lenses, control points and framing; PTGui opens it as
    /// optimized and stitches our alignment at our output size. Rectilinear
    /// and equidistant fisheye lenses (no distortion terms) with
    /// rectilinear, cylindrical or equirectangular output. Source masks are
    /// written as PTGui mask assets (PTGui reads masks only in its Pro
    /// edition); a manual white balance becomes per-image PTGui
    /// temperatures; exposure is left to PTGui.
    ExportPtgui {
        /// Aligned project JSON. Without a stored camera solution the
        /// alignment is solved in memory from the project's control points.
        #[arg(long)]
        project: PathBuf,

        /// Output `.pts` path. Source image paths are written relative to
        /// its folder when they lie below it.
        #[arg(long)]
        out: PathBuf,

        /// Panorama file PTGui writes when it stitches the project
        /// (default: PTGui's own naming).
        #[arg(long)]
        panorama_file: Option<String>,
    },

    /// Import a minimal `.pto`/`.pts` interchange file into a Panobella project JSON.
    ImportPto {
        /// Input `.pto`/`.pts` path.
        #[arg(long)]
        input: PathBuf,

        /// Output project JSON path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Inject a PTGui project's solved geometry (`.pts`, `com.ptgui.project`
    /// JSON) into a Panobella project so `export` renders with PTGui's
    /// poses (bundle adjustment skipped) and PTGui's output geometry.
    ///
    /// Converts PTGui's per-image yaw/pitch/roll + lens millimeter facts into
    /// our persisted camera solution (see `ptgui_pose_bridge` for the
    /// convention mapping), converts the `.pts` control points into project
    /// control points, and writes the panorama projection/crop into the editor
    /// state. Opt-in tooling: no default render path is touched.
    #[command(name = "import-ptgui-poses")]
    ImportPtGuiPoses {
        /// PTGui-written .pts project (schema-pinned JSON, `com.ptgui.project`).
        #[arg(long)]
        ptgui_project: PathBuf,

        /// Panobella project JSON to update (must reference the same images).
        #[arg(long)]
        project: PathBuf,

        /// Write the bridged project here instead of updating in place.
        #[arg(long)]
        out: Option<PathBuf>,

        /// A PTGui Create-Panorama export of the `.pts`. Its raster size pins
        /// the output pixel scale and crop (the `.pts` records only a
        /// relative output size). Omit to bridge the poses without touching
        /// the editor output geometry beyond the panorama projection.
        #[arg(long)]
        ptgui_output: Option<PathBuf>,
    },

    /// Export a final panorama and optional artifacts.
    Export {
        /// Project JSON to render.
        #[arg(long)]
        project: PathBuf,

        /// Output image path.
        #[arg(long)]
        out: PathBuf,

        /// Output format override: png|png16|jpg|tiff16|tiff16f|tiff32f|exr|dng|jxl|jxl16|jp2|psd|psd16|psb|psb16 (PSD caps at 30000 px per side and 2 GB; larger panoramas need psb).
        /// Note: DNG output is currently "Linear DNG" (float RGB TIFF) and may
        /// lack some standard DNG tags like ColorMatrix.
        #[arg(long)]
        format: Option<String>,

        /// JPEG quality (default: 95).
        #[arg(long, default_value_t = 95)]
        jpeg_quality: u8,

        /// JPEG chroma subsampling: 444 (full colour, default) | 422 | 420.
        #[arg(long, default_value = "444", value_parser = parse_jpeg_chroma)]
        jpeg_chroma: panobella_core::export::options::JpegChroma,

        /// TIFF/DNG compression: zip|deflate|lzw|none|jxl (default: zip).
        #[arg(long, default_value = "zip")]
        compression: String,

        /// BigTIFF: auto|on|off (default: auto).
        #[arg(long, default_value = "auto")]
        bigtiff: String,

        /// HDR TIFF/DNG sample format: float32|float16 (default: float32).
        #[arg(long, default_value = "float32")]
        hdr_sample_format: String,

        /// DNG f16 BaselineExposure shift override: auto|off|<1-16> (default: auto).
        /// Only affects float16 DNG (`--format dng --hdr-sample-format float16`).
        /// auto picks the smallest shift k with sample/2^k <= 1.0 and records
        /// +k EV in the DNG BaselineExposure tag (ADR-0020); off disables the
        /// workaround entirely (byte-identical to the pre-ADR-0020 writer);
        /// a number pins a fixed shift.
        #[arg(long)]
        dng_f16_shift: Option<String>,

        /// EXR compression: zip|piz|dwaa|htj2k256|rle|none (default: zip).
        #[arg(long, default_value = "zip")]
        exr_compression: String,

        /// Optional artifact bundle: basic|pro|debug (default: basic).
        #[arg(long, default_value = "basic")]
        bundle: String,

        /// Write a handoff manifest JSON describing the exported output for external-editor roundtrips.
        ///
        /// The manifest stores editor transform + a deterministic pixel hash, enabling strict
        /// reimport detection.
        #[arg(long)]
        handoff_manifest: Option<PathBuf>,

        /// Cache directory to use while generating artifacts.
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// Stereo output mode: auto|mono|stereo (default: auto).
        ///
        /// - auto: if project.stereo.enabled=true, export a left/right pair; otherwise export mono.
        /// - mono: force mono even if the project has stereo enabled.
        /// - stereo: force stereo; errors if stereo is not enabled in the project.
        ///
        /// When stereo is active, `--out` is treated as a base path and outputs are written as
        /// `<stem>_L.<ext>` and `<stem>_R.<ext>`.
        #[arg(long, default_value = "auto")]
        stereo: String,

        /// Stereo layout: auto|separate|sbs|ou (default: auto).
        ///
        /// - auto: use `project.output.stereo_layout` (default: separate)
        /// - separate: write `<stem>_L.<ext>` and `<stem>_R.<ext>`
        /// - sbs: side-by-side (combined) written to `--out`
        /// - ou: over-under (combined) written to `--out`
        #[arg(long, default_value = "auto")]
        stereo_layout: String,

        /// 8-bit output dithering override: off|ordered|floyd-steinberg.
        /// Overrides `project.output.dither` when given; applies to 8-bit
        /// outputs only (png / jpeg / 8-bit tiff). Default: the project
        /// setting (off = historical round-to-nearest, byte-identical).
        #[arg(long)]
        dither: Option<String>,

        /// Emit exposure planes: one full-canvas RGBA 8-bit LZW
        /// TIFF per exposure group next to the main output
        /// (`<stem>_exposure_<n>.tif`). Export-only override of
        /// `project.output.blend_planes` — the stored project file is not
        /// modified. Not available for DNG output; rejected
        /// for stereo exports.
        #[arg(long, visible_alias = "exposure-planes", default_value_t = false)]
        blend_planes: bool,

        /// Emit HDR exposure planes: the SAME
        /// `<stem>_exposure_<n>.tif` names in scene-linear 32-bit-float
        /// radiance (each plane normalized by its group's exposure scale).
        /// Export-only override of `project.output.hdr_blend_planes`; the
        /// stored project file is not modified. Mutually exclusive with
        /// --blend-planes (same files, two formats); not available for DNG
        /// output; rejected for stereo exports.
        #[arg(long, visible_alias = "hdr-exposure-planes", default_value_t = false)]
        hdr_blend_planes: bool,

        /// Merge the HDR blend planes into the main output : true-hdr writes a scene-linear float radiance
        /// panorama (EXR or float TIFF), exposure-fusion writes the
        /// Mertens-fused LDR result. In both cases the merged panorama REPLACES
        /// the main output (the planes are intermediates); the standard render
        /// still runs first. Requires --hdr-blend-planes.
        #[arg(long)]
        hdr_merge_using: Option<String>,

        /// Reject motion within registered RAW HDR brackets (export override).
        #[arg(long, default_value_t = false)]
        hdr_raw_motion_rejection: bool,
    },

    /// One-shot stitch: align raw images, auto-frame, and render a panorama.
    ///
    /// Equivalent to `align` + `export` in one step. The intermediate aligned
    /// project is written next to the output (or to `--project`) so it can be
    /// inspected or re-exported later.
    Stitch {
        /// Input images (2+).
        #[arg(long = "input", short = 'i', num_args = 1..)]
        input: Vec<PathBuf>,

        /// Output image path.
        #[arg(long)]
        out: PathBuf,

        /// Where to write the intermediate aligned project JSON.
        #[arg(long)]
        project: Option<PathBuf>,

        /// Optional project template JSON (rigs, sensitivity, etc.).
        #[arg(long)]
        template: Option<PathBuf>,

        /// Alignment preset: fast|balanced|accurate (default: balanced).
        #[arg(long, default_value = "balanced")]
        preset: String,

        /// Feature detector (default: orb_rust, the only real detector).
        /// Historical fixture-detector aliases stay accepted for
        /// tests/datasets but select deterministic synthetic grids.
        #[arg(long, default_value = DEFAULT_ALIGN_DETECTOR)]
        detector: String,

        /// Assume images are in sequence order (for pair selection).
        #[arg(long)]
        assume_sequence: bool,

        /// Treat the sequence as circular (connect last image to first).
        #[arg(long)]
        circular: bool,

        /// Dual-fisheye input handling.
        #[arg(long)]
        dual_fisheye: bool,

        /// Fisheye model for dual-fisheye input (circular|ricoh_theta|insta360|gopro_max; "circular" = default 0/180 rig).
        #[arg(long, default_value = "circular")]
        fisheye_model: String,

        /// Max image dimension used for detection.
        #[arg(long, default_value_t = 2048)]
        max_dimension: u32,

        /// Target keypoints per image.
        #[arg(long, default_value_t = 2000)]
        target_keypoints: u32,

        /// RANSAC inlier threshold (px).
        #[arg(long, default_value_t = 3.0)]
        ransac_threshold: f32,

        /// Minimum inlier ratio.
        #[arg(long, default_value_t = 0.1)]
        min_inlier_ratio: f32,

        /// BA iterations.
        #[arg(long, default_value_t = 2000)]
        ba_iterations: u32,

        /// BA convergence threshold.
        #[arg(long, default_value_t = 0.001)]
        ba_convergence: f64,

        /// Output format override: png|png16|jpg|tiff16|tiff16f|tiff32f|exr|dng|jxl|jxl16|jp2|psd|psd16|psb|psb16 (PSD caps at 30000 px per side and 2 GB; larger panoramas need psb).
        #[arg(long)]
        format: Option<String>,

        /// JPEG quality (default: 95).
        #[arg(long, default_value_t = 95)]
        jpeg_quality: u8,

        /// JPEG chroma subsampling: 444 (full colour, default) | 422 | 420.
        #[arg(long, default_value = "444", value_parser = parse_jpeg_chroma)]
        jpeg_chroma: panobella_core::export::options::JpegChroma,

        /// TIFF/DNG compression: zip|deflate|lzw|none|jxl (default: zip).
        #[arg(long, default_value = "zip")]
        compression: String,

        /// BigTIFF: auto|on|off (default: auto).
        #[arg(long, default_value = "auto")]
        bigtiff: String,

        /// HDR TIFF/DNG sample format: float32|float16 (default: float32).
        #[arg(long, default_value = "float32")]
        hdr_sample_format: String,

        /// DNG f16 BaselineExposure shift override: auto|off|<1-16> (default: auto).
        /// Only affects float16 DNG (`--format dng --hdr-sample-format float16`).
        /// auto picks the smallest shift k with sample/2^k <= 1.0 and records
        /// +k EV in the DNG BaselineExposure tag (ADR-0020); off disables the
        /// workaround entirely (byte-identical to the pre-ADR-0020 writer);
        /// a number pins a fixed shift.
        #[arg(long)]
        dng_f16_shift: Option<String>,

        /// EXR compression: zip|piz|dwaa|htj2k256|rle|none (default: zip).
        #[arg(long, default_value = "zip")]
        exr_compression: String,

        /// Optional artifact bundle: basic|pro|debug (default: basic).
        #[arg(long, default_value = "basic")]
        bundle: String,

        /// 8-bit output dithering override: off|ordered|floyd-steinberg.
        /// Overrides `project.output.dither` when given; applies to 8-bit
        /// outputs only (png / jpeg / 8-bit tiff). Default: the project
        /// setting (off = historical round-to-nearest, byte-identical).
        #[arg(long)]
        dither: Option<String>,

        /// Emit exposure planes: one full-canvas RGBA 8-bit LZW
        /// TIFF per exposure group next to the main output
        /// (`<stem>_exposure_<n>.tif`). Sets `output.blend_planes` on the
        /// exported project in memory only. Not available for DNG output.
        #[arg(long, visible_alias = "exposure-planes", default_value_t = false)]
        blend_planes: bool,

        /// Emit HDR exposure planes: the SAME
        /// `<stem>_exposure_<n>.tif` names in scene-linear 32-bit-float
        /// radiance (each plane normalized by its group's exposure scale).
        /// Sets `output.hdr_blend_planes` on the exported project in memory
        /// only. Mutually exclusive with --blend-planes; not available for
        /// DNG output; requires full EXIF exposure data (time, f-number,
        /// ISO) on every exposure level.
        #[arg(long, visible_alias = "hdr-exposure-planes", default_value_t = false)]
        hdr_blend_planes: bool,

        /// Merge the HDR blend planes into the main output : true-hdr writes a scene-linear float radiance
        /// panorama (EXR or float TIFF), exposure-fusion writes the
        /// Mertens-fused LDR result. In both cases the merged panorama REPLACES
        /// the main output (the planes are intermediates); the standard render
        /// still runs first. Requires --hdr-blend-planes.
        #[arg(long)]
        hdr_merge_using: Option<String>,

        /// Fuse overlapping exposures instead of picking one exposure per region.
        #[arg(long, default_value_t = false)]
        exposure_fusion: bool,

        /// Exposure fusion for single exposures: on non-bracketed projects,
        /// fuse each image with artificial +/-1 EV copies (0/-1/+1 EV,
        /// Panobella convention) during exposure fusion to recover detail in
        /// shadows and highlights. Requires --exposure-fusion; inert on
        /// projects with bracket groups.
        #[arg(long, default_value_t = false)]
        exposure_fusion_single: bool,

        /// Exposure-fusion algorithm (`algorithm`): default|ptgui12 (default:
        /// default). The default weights each image by a Gaussian on encoded
        /// luma times blurred contrast^0.35 and fuses in gamma (code) space
        /// with a 0.925 output gain. "ptgui12" uses a pure exposure weight
        /// `exp(0.890·L)` in linear light with a 0.730 output gain, the look
        /// PTGui 12 projects expect. Requires --exposure-fusion to have any
        /// effect.
        #[arg(long, default_value = "default")]
        exposure_fusion_algorithm: String,

        /// Disable gravity-consistent auto-leveling: without this, sets whose
        /// images all carry roll/pitch capture metadata (drone gimbal, pano
        /// XMP) are leveled after the solve so the average prior-derived
        /// horizon is level ("level horizon").
        #[arg(long, default_value_t = false)]
        no_auto_level: bool,

        /// Use image-line consensus for leveling when gravity metadata is unavailable.
        /// Conservative and opt-in; --no-auto-level takes precedence.
        #[arg(long, default_value_t = false)]
        level_from_lines: bool,

        /// RAW noise reduction: off|legacy|low|medium|high (default: off).
        /// Bare `--raw-nr` (no value) keeps its historical meaning: `legacy`,
        /// the fixed 3x3 per-channel median filter.
        #[arg(
            long,
            num_args = 0..=1,
            default_missing_value = "legacy",
            default_value = "off"
        )]
        raw_nr: String,

        /// RAW chromatic aberration removal: off|legacy|adaptive|manual
        /// (default: off). Bare `--raw-ca` (no value) means `legacy` (the
        /// fixed radial scales). `manual` requires `--raw-ca-scales <r>,<b>`.
        #[arg(
            long,
            num_args = 0..=1,
            default_missing_value = "legacy",
            default_value = "off"
        )]
        raw_ca: String,

        /// Manual CA radial scale offsets for `--raw-ca manual` as `<r>,<b>`
        /// (offsets added to 1.0; legacy fixed scales are `0.0005,-0.0005`).
        #[arg(long)]
        raw_ca_scales: Option<String>,

        /// Reconstruct clipped highlights before RAW demosaic (default: off).
        #[arg(long, default_value_t = false)]
        raw_highlight_recovery: bool,

        /// Input lens projection model for all lens groups:
        /// pinhole-radtan|fisheye-equidistant.
        /// Switching the model re-derives the focal from the image circle
        /// and resets the distortion coefficients (fresh calibration basis).
        #[arg(long)]
        lens_kind: Option<String>,

        /// Fisheye image-circle format for `--lens-kind fisheye-equidistant`:
        /// circular (circle inscribed in the sensor) | fullframe (circle
        /// covers the sensor diagonal). Requires --lens-kind.
        #[arg(long)]
        lens_circle: Option<String>,

        /// Field of view (degrees) covered by the fisheye image circle
        /// diameter (default: 180). Requires --lens-kind.
        #[arg(long)]
        lens_fov_deg: Option<f64>,

        /// Level in a second pass: after the alignment solve,
        /// a second pass solves a single shared world rotation (the horizon)
        /// from the horizontal/vertical line constraints below and bakes it
        /// into the persisted camera solution the render reuses. Default off
        /// = byte-identical.
        #[arg(long, default_value_t = false)]
        level_second_pass: bool,

        /// Horizontal line constraints for --level-second-pass as
        /// `idx=x1,y1,x2,y2` (repeatable; pixel coordinates in image `idx`).
        #[arg(long, num_args = 0..)]
        h_line: Vec<String>,

        /// Vertical line constraints for --level-second-pass as
        /// `idx=x1,y1,x2,y2` (repeatable; pixel coordinates in image `idx`).
        #[arg(long, num_args = 0..)]
        v_line: Vec<String>,

        /// Cache directory to use while rendering.
        #[arg(long)]
        cache_dir: Option<PathBuf>,
    },

    /// Export per-image warped layers.
    ExportLayers {
        /// Project JSON to render.
        #[arg(long)]
        project: PathBuf,

        /// Output directory.
        #[arg(long)]
        out_dir: PathBuf,

        /// Downscale factor for layers (1|2|4; default: 1).
        #[arg(long, default_value_t = 1)]
        downscale: u32,

        /// Layer format: tiff16 (default) or png.
        #[arg(long, default_value = "tiff16")]
        format: String,

        /// Layer mode: rgb+alpha (two files) or rgba (embedded alpha) (default: rgb+alpha).
        #[arg(long, default_value = "rgb+alpha")]
        layers_mode: String,

        /// Include user-provided masks into `masks/` (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        include_masks: bool,

        /// Include seam label export (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        include_seam: bool,

        /// Render the project's blend planes (one per exposure group,
        /// darkest first) and emit them into both destinations the desktop
        /// create flow uses: standalone `<project-stem>_exposure_<n>.tif`
        /// files in the output directory AND named "Exposure N" layers
        /// in the bundle manifest.
        /// Requires --downscale 1 and a non-DNG output format. Default off =
        /// plane-less bundle (byte-identical).
        #[arg(long, visible_alias = "exposure-planes", default_value_t = false)]
        blend_planes: bool,

        /// TIFF compression: zip|deflate|lzw|none|jxl (default: zip).
        #[arg(long, default_value = "zip")]
        compression: String,

        /// BigTIFF: auto|on|off (default: auto).
        #[arg(long, default_value = "auto")]
        bigtiff: String,

        /// Also write every layer into one Photoshop document: off|psd|psb
        /// (default: off). `layers.psd`/`layers.psb` holds one layer per
        /// source image ("img <id>"), then patches and blend planes, each
        /// cropped to its pixels; 8-bit with --format png, 16-bit with
        /// tiff16. PSD caps at 30000 px per side and 2 GB.
        #[arg(long, default_value = "off")]
        layered_psd: String,

        /// Add the blended panorama as the top layer of the layered document
        /// as well as the individual layers. Renders the
        /// panorama once more at the export canvas; needs --layered-psd and
        /// --downscale 1. Default off.
        #[arg(long, default_value_t = false)]
        psd_blended: bool,

        /// Cache directory to use while generating artifacts.
        #[arg(long)]
        cache_dir: Option<PathBuf>,
    },

    /// Reimport external edits from a layered export back into a project.
    ///
    /// This ingests modified layer assets as non-destructive patches and optionally
    /// updates masks.
    LayersReimport {
        /// Project JSON to update.
        #[arg(long)]
        project: PathBuf,

        /// Layered export directory (must contain `manifest.json`).
        #[arg(long)]
        layers_dir: PathBuf,

        /// Do not write a backup copy of the project JSON.
        #[arg(long, default_value_t = false)]
        no_backup: bool,

        /// Do not modify the project; only report what would change.
        #[arg(long, default_value_t = false)]
        dry_run: bool,

        /// Apply the export's editor transform (yaw/pitch/roll/crop) before reimport.
        #[arg(long, default_value_t = false)]
        apply_editor: bool,

        /// Ingest modified warped layers as patches (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        ingest_layers: bool,

        /// Ingest modified masks (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        ingest_masks: bool,
    },

    /// Reimport external edits from a final export handoff manifest back into a project.
    ///
    /// This ingests the edited output as a full-frame non-destructive patch.
    HandoffReimport {
        /// Project JSON to update.
        #[arg(long)]
        project: PathBuf,

        /// Handoff manifest JSON written by `panobella export --handoff-manifest`.
        #[arg(long)]
        manifest: PathBuf,

        /// Edited output path to ingest (defaults to `manifest.output.path`;
        /// needed when that file is not in the folder of the manifest).
        #[arg(long)]
        edited: Option<PathBuf>,

        /// Do not write a backup copy of the project JSON.
        #[arg(long, default_value_t = false)]
        no_backup: bool,

        /// Do not modify the project; only report what would change.
        #[arg(long, default_value_t = false)]
        dry_run: bool,

        /// Apply the export's editor transform (yaw/pitch/roll/crop) before reimport.
        #[arg(long, default_value_t = false)]
        apply_editor: bool,
    },

    /// Generate a Photoshop (ExtendScript/JSX) bridge script to assemble an exported layer folder.
    LayersBridgePhotoshop {
        /// Layered export directory (must contain `manifest.json`).
        #[arg(long)]
        layers_dir: PathBuf,

        /// Output JSX path (default: `<layers-dir>/photoshop_import.jsx`).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Open a file/folder in an external editor.
    ///
    /// If `--editor` is not provided, uses the OS default opener.
    LayersOpen {
        /// Path to open (file or directory).
        #[arg(long)]
        path: PathBuf,

        /// External editor executable to run.
        #[arg(long)]
        editor: Option<PathBuf>,

        /// Extra args to pass to the editor.
        #[arg(long, num_args = 0..)]
        editor_args: Vec<String>,
    },

    /// Export 360 outputs (equirect + optional cubemap).
    Export360 {
        /// Project JSON to render (projection should be spherical for equirect).
        #[arg(long)]
        project: PathBuf,

        /// Output directory.
        #[arg(long)]
        out_dir: PathBuf,

        /// Mode: equirect|cubemap|both (default: both).
        #[arg(long, default_value = "both")]
        mode: String,

        /// Cubemap face size (default: 2048).
        #[arg(long, default_value_t = 2048)]
        cubemap_face_size: u32,

        /// Write sidecar metadata JSON (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        metadata: bool,

        /// Nadir patch helper: off|suggest (default: off).
        #[arg(long, default_value = "off")]
        nadir_patch: String,

        /// Nadir radius (degrees) for suggested mask (default: 12).
        #[arg(long, default_value_t = 12.0)]
        nadir_radius_deg: f64,

        /// Cache directory to use while generating artifacts.
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// Also write a legacy QTVR-style QuickTime `.mov` (deterministic, strict subset).
        ///
        /// This is intended only for compatibility with legacy workflows; prefer equirect (`equirect.jpg`).
        #[arg(long, default_value_t = false)]
        qtvr: bool,
    },

    /// Convert a legacy QTVR-style `.mov` to modern 360 outputs.
    ///
    /// The supported subset is strict: a single JPEG sample in a video track.
    /// For `.jpg` equirect output, the exact JPEG bytes are extracted without re-encoding.
    QtvrConvert {
        /// Input `.mov` file.
        #[arg(long)]
        input: PathBuf,

        /// Output directory.
        #[arg(long)]
        out_dir: PathBuf,

        /// Mode: equirect|cubemap|both (default: both).
        #[arg(long, default_value = "both")]
        mode: String,

        /// Cubemap face size (default: 2048).
        #[arg(long, default_value_t = 2048)]
        cubemap_face_size: u32,
    },

    /// Reconstruct an equirectangular panorama from cube faces.
    Reconstruct360 {
        /// Input cube face images.
        #[arg(short, long, num_args = 1..)]
        input: Vec<PathBuf>,

        /// Output equirectangular image.
        #[arg(short, long)]
        output: PathBuf,

        /// Output width (default: 4x face size).
        #[arg(long)]
        width: Option<u32>,

        /// Output height (default: 2x face size).
        #[arg(long)]
        height: Option<u32>,
    },

    /// Create a nadir patch for a project.
    NadirPatch {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Output project JSON (defaults to input path).
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Patch size in pixels (default: 512).
        #[arg(long, default_value_t = 512)]
        size: u32,
    },

    /// Export the bottom cube face (nadir) for retouching.
    ExportBottomFace {
        /// Project JSON to render.
        #[arg(long)]
        project: PathBuf,

        /// Output image path.
        #[arg(short, long)]
        output: PathBuf,

        /// Face size in pixels (default: 2048).
        #[arg(long, default_value_t = 2048)]
        size: u32,

        /// Cache directory to use.
        #[arg(long)]
        cache_dir: Option<PathBuf>,
    },

    /// Automatic alignment pipeline: aligns images without manual control points.
    #[command(alias = "create-project", alias = "create_project")]
    Align {
        /// Input images to align.
        #[arg(short, long, num_args = 0..)]
        input: Vec<PathBuf>,

        /// Output project JSON file.
        #[arg(short, long)]
        output: PathBuf,

        /// Optional template JSON to apply to the created project.
        #[arg(long)]
        template: Option<PathBuf>,

        /// Alignment preset: fast|balanced|accurate (default: balanced).
        #[arg(long, default_value = "balanced")]
        preset: String,

        /// Feature detector (default: orb_rust, the only real detector).
        /// Historical fixture-detector aliases stay accepted for
        /// tests/datasets but select deterministic synthetic grids.
        #[arg(long, default_value = DEFAULT_ALIGN_DETECTOR)]
        detector: String,

        /// Output alignment report JSON.
        #[arg(long)]
        report: Option<PathBuf>,

        /// Output debug artifacts directory.
        #[arg(long)]
        debug_dir: Option<PathBuf>,

        /// Process as dual-fisheye 360 images.
        #[arg(long, default_value_t = false)]
        dual_fisheye: bool,

        /// Dual-fisheye camera model: ricoh_theta|insta360|gopro_max (default: ricoh_theta).
        #[arg(long, default_value = "ricoh_theta")]
        fisheye_model: String,

        /// Max image dimension for feature detection (default: 2048).
        #[arg(long, default_value_t = 2048)]
        max_dimension: u32,

        /// Target number of keypoints per image (default: 2000).
        #[arg(long, default_value_t = 2000)]
        target_keypoints: u32,

        /// RANSAC inlier threshold in pixels (default: 3.0).
        #[arg(long, default_value_t = 3.0)]
        ransac_threshold: f32,

        /// Minimum inlier ratio to accept a match (default: 0.3).
        #[arg(long, default_value_t = 0.3)]
        min_inlier_ratio: f32,

        /// Maximum iterations for bundle adjustment (default: 100).
        #[arg(long, default_value_t = 100)]
        ba_iterations: u32,

        /// Convergence threshold for bundle adjustment (default: 1e-6).
        #[arg(long, default_value_t = 1e-6)]
        ba_convergence: f64,

        /// Assume images are in sequence order (for pair selection).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        assume_sequence: bool,

        /// Circular panorama: connect first and last images (default true;
        /// use --circular=false for open/linear panoramas).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        circular: bool,

        /// Disable gravity-consistent auto-leveling: without this, sets whose
        /// images all carry roll/pitch capture metadata (drone gimbal, pano
        /// XMP) are leveled after the solve so the average prior-derived
        /// horizon is level ("level horizon").
        #[arg(long, default_value_t = false)]
        no_auto_level: bool,

        /// Use image-line consensus for leveling when gravity metadata is unavailable.
        /// Conservative and opt-in; --no-auto-level takes precedence.
        #[arg(long, default_value_t = false)]
        level_from_lines: bool,

        /// RAW noise reduction: off|legacy|low|medium|high (default: off).
        /// Bare `--raw-nr` (no value) keeps its historical meaning: `legacy`,
        /// the fixed 3x3 per-channel median filter. The chosen params feed
        /// both the alignment decode and the persisted project photometric.
        #[arg(
            long,
            num_args = 0..=1,
            default_missing_value = "legacy",
            default_value = "off"
        )]
        raw_nr: String,

        /// RAW chromatic aberration removal: off|legacy|adaptive|manual
        /// (default: off). Bare `--raw-ca` (no value) means `legacy` (the
        /// fixed radial scales). `manual` requires `--raw-ca-scales <r>,<b>`.
        #[arg(
            long,
            num_args = 0..=1,
            default_missing_value = "legacy",
            default_value = "off"
        )]
        raw_ca: String,

        /// Manual CA radial scale offsets for `--raw-ca manual` as `<r>,<b>`
        /// (offsets added to 1.0; legacy fixed scales are `0.0005,-0.0005`).
        #[arg(long)]
        raw_ca_scales: Option<String>,

        /// Reconstruct clipped highlights before RAW demosaic (default: off).
        #[arg(long, default_value_t = false)]
        raw_highlight_recovery: bool,

        /// Input lens projection model for all lens groups:
        /// pinhole-radtan|fisheye-equidistant.
        /// Switching the model re-derives the focal from the image circle
        /// and resets the distortion coefficients (fresh calibration basis).
        #[arg(long)]
        lens_kind: Option<String>,

        /// Fisheye image-circle format for `--lens-kind fisheye-equidistant`:
        /// circular (circle inscribed in the sensor) | fullframe (circle
        /// covers the sensor diagonal). Requires --lens-kind.
        #[arg(long)]
        lens_circle: Option<String>,

        /// Field of view (degrees) covered by the fisheye image circle
        /// diameter (default: 180). Requires --lens-kind.
        #[arg(long)]
        lens_fov_deg: Option<f64>,

        /// Level in a second pass: after the alignment solve,
        /// a second pass solves a single shared world rotation (the horizon)
        /// from the horizontal/vertical line constraints below and bakes it
        /// into the persisted camera solution. Default off = byte-identical.
        #[arg(long, default_value_t = false)]
        level_second_pass: bool,

        /// Horizontal line constraints for --level-second-pass as
        /// `idx=x1,y1,x2,y2` (repeatable; pixel coordinates in image `idx`).
        #[arg(long, num_args = 0..)]
        h_line: Vec<String>,

        /// Vertical line constraints for --level-second-pass as
        /// `idx=x1,y1,x2,y2` (repeatable; pixel coordinates in image `idx`).
        #[arg(long, num_args = 0..)]
        v_line: Vec<String>,
    },

    /// Cleanup control points.
    Cleanup {
        /// Project JSON to clean up.
        #[arg(long)]
        project: PathBuf,

        /// Output project JSON (defaults to input path, modifying in-place).
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Maximum image index distance (optional).
        #[arg(long)]
        max_index_distance: Option<u32>,

        /// Maximum match graph distance (optional).
        #[arg(long)]
        max_graph_distance: Option<u32>,

        /// Cache directory to use while generating graph.
        #[arg(long)]
        cache_dir: Option<PathBuf>,
    },
}
