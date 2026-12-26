//! Command-line surface: the `Cli` root, every subcommand and its arguments.

use super::*;

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MetricsCollectionMode {
    #[default]
    On,
    Off,
}

#[derive(Parser, Debug)]
#[command(name = "aurastitch")]
#[command(about = "Professional panorama stitching CLI (AuraStitch v4)")]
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

        /// Cache directory (defaults to .aurastitch-cache in the current directory).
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

    /// Import a minimal `.pto`/`.pts` interchange file into an AuraStitch project JSON.
    ImportPto {
        /// Input `.pto`/`.pts` path.
        #[arg(long)]
        input: PathBuf,

        /// Output project JSON path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Inject a PTGui project's solved geometry (`.pts`, `com.ptgui.project`
    /// JSON) into an AuraStitch project so `export` renders with PTGui's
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

        /// AuraStitch project JSON to update (must reference the same images).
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
        jpeg_chroma: aurastitch_core::export::options::JpegChroma,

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
        jpeg_chroma: aurastitch_core::export::options::JpegChroma,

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

        #[arg(long, default_value_t = false)]
        exposure_fusion: bool,

        /// Exposure fusion for single exposures: on non-bracketed projects,
        /// fuse each image with artificial +/-1 EV copies (0/-1/+1 EV,
        /// AuraStitch convention) during exposure fusion to recover detail in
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

        /// Handoff manifest JSON written by `aurastitch export --handoff-manifest`.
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

#[derive(Subcommand, Debug)]
pub(crate) enum MetricsCommand {
    /// Compare two run reports and print deltas as JSON.
    Compare {
        /// Baseline run report JSON path.
        #[arg(long)]
        baseline: PathBuf,

        /// Candidate run report JSON path.
        #[arg(long)]
        candidate: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum ConfigCommand {
    /// Print resolved configuration paths and managed defaults status.
    Show {
        /// Print as JSON (default: false).
        #[arg(long, default_value_t = false)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum ExternalToolsCommand {
    /// Write a default external tools config file.
    Init {
        /// Where to write the config (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Overwrite if the file already exists.
        #[arg(long, default_value_t = false)]
        force: bool,
    },

    /// Print the current external tools config JSON.
    List {
        /// Config path (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,
    },

    /// Export the current config to a file (shareable presets).
    Export {
        /// Config path (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Output JSON path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Import presets/editors from a file into the current config.
    Import {
        /// Config path (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Input JSON path.
        #[arg(long)]
        input: PathBuf,

        /// Merge by id (default: true). If false, replaces the config.
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        merge: bool,
    },

    /// Run a handoff preset: export (final or layers) and optionally open in the editor.
    Handoff {
        /// Project JSON to render.
        #[arg(long)]
        project: PathBuf,

        /// Preset id (or name) from the external tools config.
        #[arg(long)]
        preset: String,

        /// Config path (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Override output directory.
        #[arg(long)]
        out_dir: Option<PathBuf>,

        /// Do not launch the external editor/viewer.
        #[arg(long, default_value_t = false)]
        no_open: bool,

        /// Do not execute; print the planned actions as JSON.
        #[arg(long, default_value_t = false)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum HooksCommand {
    /// Write a default hooks config file.
    Init {
        /// Write the per-user hooks config (default when no other target is provided).
        #[arg(long, default_value_t = false)]
        user: bool,

        /// Write the per-project hooks config for this project.json.
        #[arg(long)]
        project: Option<PathBuf>,

        /// Explicit output path override (highest priority).
        #[arg(long)]
        path: Option<PathBuf>,

        /// Overwrite if the file already exists.
        #[arg(long, default_value_t = false)]
        force: bool,
    },

    /// Print hooks config JSON.
    List {
        /// Read the per-user hooks config.
        #[arg(long, default_value_t = false)]
        user: bool,

        /// Read the per-project hooks config for this project.json.
        #[arg(long)]
        project: Option<PathBuf>,

        /// Explicit config path override (highest priority).
        #[arg(long)]
        path: Option<PathBuf>,
    },
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct OpenArgs {
    /// File or directory path to open.
    pub(crate) path: PathBuf,

    /// Open the containing folder instead of the file itself.
    #[arg(long, default_value_t = false)]
    pub(crate) containing_folder: bool,

    /// Print the resolved path and exit.
    #[arg(long, default_value_t = false)]
    pub(crate) print: bool,
}

#[derive(Subcommand, Debug)]
pub(crate) enum CacheCommand {
    Stats,
    /// Validate cache integrity (checksums/metadata). Optionally delete corrupt entries.
    Check {
        /// If set, corrupt entries are deleted so they can be recomputed.
        #[arg(long, default_value_t = false)]
        fix: bool,
    },
    Prune {
        /// Maximum cache size in megabytes.
        #[arg(long, default_value_t = 1024)]
        max_mb: u64,
    },
    /// Validate + purge corrupt entries, then recompute key pipeline stages for a project.
    Repair {
        /// Project JSON to use when recomputing missing/corrupt nodes.
        #[arg(long)]
        project: PathBuf,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ReviewAnnotationConflictMode {
    #[default]
    Fail,
    KeepLocal,
    TakeIncoming,
    DuplicateIncoming,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ReviewSettingsConflictMode {
    #[default]
    Fail,
    KeepLocal,
    TakeIncoming,
}

#[derive(Subcommand, Debug)]
pub(crate) enum ReviewCommand {
    /// Export a small offline review bundle (preview.png + annotations.json + settings.json).
    Export {
        /// Project JSON to export from.
        #[arg(long)]
        project: PathBuf,

        /// Output zip path.
        #[arg(long)]
        out: PathBuf,

        /// Cache directory to use while rendering preview.
        /// Defaults to .aurastitch-cache next to the project.
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// BA backend used for generating the preview: in-process|noop (default: in-process).
        #[arg(long, default_value = "in-process")]
        ba_backend: String,

        /// Override created_at (RFC3339) for deterministic exports/tests.
        #[arg(long)]
        created_at: Option<String>,

        /// Include settings.json (editor/metadata/overlays) in the bundle (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        include_settings: bool,

        /// Include editor_ui.overlays in settings.json (default: false).
        #[arg(long, default_value_t = false)]
        include_overlays: bool,
    },

    /// Import a review bundle into a project, merging annotations and (optionally) settings.
    Import {
        /// Project JSON to merge into.
        #[arg(long)]
        project: PathBuf,

        /// Review bundle zip exported by `aurastitch review export`.
        #[arg(long)]
        bundle: PathBuf,

        /// Output project JSON (defaults to input path, modifying in-place).
        #[arg(long)]
        out: Option<PathBuf>,

        /// Do not write any changes.
        #[arg(long, default_value_t = false)]
        dry_run: bool,

        /// If set, allow importing a bundle whose base digest does not match the target project.
        ///
        /// Default: false (refuse; prevents importing feedback into the wrong project).
        #[arg(long, default_value_t = false)]
        ignore_base_digest: bool,

        /// Conflict mode for annotations (default: fail).
        #[arg(long, value_enum, default_value_t = ReviewAnnotationConflictMode::Fail)]
        annotation_on_conflict: ReviewAnnotationConflictMode,

        /// If set, apply deletes from incoming tombstones.
        #[arg(long, default_value_t = false)]
        apply_annotation_deletes: bool,

        /// Apply editor settings from settings.json (pixel-affecting; default: false).
        #[arg(long, default_value_t = false)]
        apply_editor: bool,

        /// Apply metadata from settings.json (non-pixel; default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        apply_metadata: bool,

        /// Apply editor_ui.overlays from settings.json (UI-only; default: false).
        #[arg(long, default_value_t = false)]
        apply_overlays: bool,

        /// Conflict mode for settings merges (default: fail).
        #[arg(long, value_enum, default_value_t = ReviewSettingsConflictMode::Fail)]
        settings_on_conflict: ReviewSettingsConflictMode,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AppendIdConflictMode {
    #[default]
    Fail,
    RenameIncoming,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AppendSettingsConflictMode {
    #[default]
    Fail,
    KeepLocal,
    TakeIncoming,
}

#[derive(Subcommand, Debug)]
pub(crate) enum ProjectCommand {
    /// Append one project into another (merge images/assets/settings).
    Append {
        /// Destination/base project JSON to modify.
        #[arg(long)]
        dst: PathBuf,

        /// Incoming project JSON to append.
        #[arg(long)]
        incoming: PathBuf,

        /// Output project JSON (defaults to dst, modifying in-place).
        #[arg(long)]
        out: Option<PathBuf>,

        /// Conflict strategy for duplicate IDs (default: fail).
        #[arg(long, value_enum, default_value_t = AppendIdConflictMode::Fail)]
        id_conflict: AppendIdConflictMode,

        /// Conflict strategy for differing settings (default: fail).
        #[arg(long, value_enum, default_value_t = AppendSettingsConflictMode::Fail)]
        settings_conflict: AppendSettingsConflictMode,
    },

    /// Add images to an existing project.
    AddImages {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Image paths to add.
        #[arg(required = true)]
        images: Vec<PathBuf>,

        /// Keep existing alignment by locking the existing image prefix.
        #[arg(long, default_value_t = false)]
        keep_existing_alignment: bool,

        /// Output project JSON (defaults to input path, modifying in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Set a reference image and optional alignment/exposure constraints.
    AlignToReference {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Reference image id.
        #[arg(long)]
        reference_image_id: u32,

        /// Lock the reference image pose (panorama) / use it as planar reference (planar).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        lock_pose: bool,

        /// Lock exposure to the reference image.
        #[arg(long, default_value_t = false)]
        lock_exposure: bool,

        /// Validate by running an alignment-only BA pass.
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        validate: bool,

        /// Cache directory to use for validation.
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// BA backend used for validation: in-process|noop (default: in-process).
        #[arg(long, default_value = "in-process")]
        ba_backend: String,

        /// Output project JSON (defaults to input path, modifying in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum TemplateCommand {
    /// Write a template JSON from defaults (or from a project).
    New {
        #[arg(long)]
        out: PathBuf,

        #[arg(long, default_value = "template")]
        name: String,

        #[arg(long)]
        from_project: Option<PathBuf>,

        #[arg(long, default_value = "0.1.0")]
        app_version_min: String,
    },

    /// Apply a template to a project (in-place).
    Apply {
        #[arg(long)]
        template: PathBuf,

        #[arg(long)]
        project: PathBuf,
    },

    /// Compute an alignment lock from a project and store it in a template.
    ///
    /// This runs alignment/BA for the given project and records the resulting camera seeds and
    /// connected-pair graph into `template.settings.sequence.alignment_lock`.
    LockAlignmentFromProject {
        /// Template JSON to update.
        #[arg(long)]
        template: PathBuf,

        /// Project JSON to align and snapshot.
        #[arg(long)]
        project: PathBuf,

        /// Output template JSON path (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,

        /// Cache directory (defaults to <project_dir>/.aurastitch-cache).
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// BA backend: in-process|noop (default: in-process).
        #[arg(long, default_value = "in-process")]
        ba_backend: String,

        /// Enable sequence mode in the template (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        enable: bool,
    },

    /// List templates from managed + user template directories.
    ListProvisioned {
        /// Print as JSON (default: false).
        #[arg(long, default_value_t = false)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum RecipeCommand {
    /// List built-in recipes shipped with this build.
    ListBuiltin,

    /// Export a built-in recipe JSON to disk.
    ExportBuiltin {
        /// Built-in recipe id (see `list-builtin`).
        #[arg(long)]
        id: String,

        #[arg(long)]
        out: PathBuf,
    },

    /// Write a new recipe JSON from defaults (or from a project).
    New {
        #[arg(long)]
        out: PathBuf,

        #[arg(long, default_value = "recipe")]
        name: String,

        /// Stable id (recommended for sharing/versioning).
        #[arg(long, default_value = "custom")]
        id: String,

        #[arg(long)]
        from_project: Option<PathBuf>,

        /// Short markdown explanation.
        #[arg(long, default_value = "")]
        explanation_md: String,

        #[arg(long, default_value = "0.1.0")]
        app_version_min: String,
    },

    /// Apply a recipe to a project (in-place), writing a reversible backup.
    Apply {
        /// Recipe JSON to apply.
        #[arg(long)]
        recipe: PathBuf,

        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// If set, do not write a backup file.
        #[arg(long, default_value_t = false)]
        no_backup: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum LensProfileCommand {
    /// List lens profiles embedded in a project.
    List {
        /// Project JSON to read.
        #[arg(long)]
        project: PathBuf,
    },

    /// Create a new lens profile asset from a lens group.
    CreateFromLensGroup {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Lens group id to snapshot.
        #[arg(long)]
        lens_group_id: String,

        /// Profile name.
        #[arg(long)]
        name: String,

        /// Stable profile id (defaults to a random UUID).
        #[arg(long)]
        id: Option<String>,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Apply a lens profile to a lens group (copies parameters into lens_groups).
    Apply {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Lens group id to update.
        #[arg(long)]
        lens_group_id: String,

        /// Lens profile id to apply.
        #[arg(long)]
        profile_id: String,

        /// Lock the binding so it will not auto-sync.
        #[arg(long, default_value_t = false)]
        lock: bool,

        /// Copy intrinsics + distortion (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        intrinsics: bool,

        /// Copy lens locks + priors (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        locks_priors: bool,

        /// Copy vignetting + chromatic aberration (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        photometric: bool,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Import a profile from an OpenCV calibration JSON file.
    ImportOpenCv {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Input OpenCV calibration JSON path.
        #[arg(long)]
        input: PathBuf,

        /// Profile name.
        #[arg(long)]
        name: String,

        /// Stable profile id (defaults to a random UUID).
        #[arg(long)]
        id: Option<String>,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Import a profile from an Aura exchange lens profile JSON file.
    ImportAura {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Input Aura exchange profile path (`*.aura-lens-profile.json`).
        #[arg(long)]
        input: PathBuf,

        /// Optional profile name override.
        #[arg(long)]
        name: Option<String>,

        /// Optional stable profile id override.
        #[arg(long)]
        id: Option<String>,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Export a profile to an exchange file (Aura) or OpenCV calibration JSON.
    Export {
        /// Project JSON to read.
        #[arg(long)]
        project: PathBuf,

        /// Lens profile id to export.
        #[arg(long)]
        profile_id: String,

        /// Export format: aura|opencv (default: aura).
        #[arg(long, default_value = "aura")]
        format: String,

        /// Output file path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Remove a lens profile from a project (bindings are left intact).
    Remove {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Lens profile id to remove.
        #[arg(long)]
        profile_id: String,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum CameraDbCommand {
    /// Print the resolved global camera DB path.
    Path,

    /// Print the current global camera DB JSON.
    Show,

    /// Write the built-in seed camera DB to a path.
    ExportSeed {
        #[arg(long)]
        out: PathBuf,
    },

    /// Replace the global camera DB from a JSON file.
    Replace {
        #[arg(long)]
        input: PathBuf,
    },

    /// Re-apply the global camera DB to a project.
    ApplyProject {
        #[arg(long)]
        project: PathBuf,

        #[arg(long)]
        out: Option<PathBuf>,

        #[arg(long)]
        image_id: Vec<u32>,

        /// Allow the model-only camera DB fallback, which can apply sensor
        /// data recorded under a different make after the make+model lookup
        /// missed. Off by default.
        #[arg(long)]
        allow_model_only_fallback: bool,
    },

    /// List camera DB entries (merged user + bundled factory view) with a
    /// provenance source column.
    List {
        /// Restrict the listing by entry origin: all|user|factory.
        #[arg(long, default_value = "all")]
        source: String,
    },
}

#[derive(Subcommand, Debug)]
#[allow(clippy::large_enum_variant)] // clap subcommand enum, built once at startup
pub(crate) enum LensDbCommand {
    /// Print the resolved global lens DB path.
    Path,

    /// Print the current global lens DB JSON.
    Show,

    /// Replace the global lens DB from a JSON file.
    Replace {
        #[arg(long)]
        input: PathBuf,
    },

    /// Preview the auto-match outcome for a lens group.
    AutoMatch {
        #[arg(long)]
        project: PathBuf,

        #[arg(long)]
        lens_group_id: String,
    },

    /// Apply the auto-match outcome to a project, or persist a no-match decision.
    ApplyAutoMatch {
        #[arg(long)]
        project: PathBuf,

        #[arg(long)]
        lens_group_id: String,

        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Preview or save a lens-group calibration into the global lens DB.
    SaveFromGroup {
        #[arg(long)]
        project: PathBuf,

        #[arg(long)]
        lens_group_id: String,

        #[arg(long)]
        entry_stable_id: String,

        #[arg(long)]
        display_name: Option<String>,

        #[arg(long)]
        camera_make: Option<String>,

        #[arg(long)]
        camera_model: Option<String>,

        #[arg(long)]
        lens_model: Option<String>,

        #[arg(long)]
        lens_alias: Vec<String>,

        #[arg(long)]
        variant_stable_id: String,

        #[arg(long)]
        replace: bool,

        #[arg(long)]
        focal_length_mm: Option<f64>,

        #[arg(long, default_value_t = 0.75)]
        focal_length_tolerance_mm: f64,

        #[arg(long)]
        orientation: Option<u8>,

        #[arg(long)]
        focus_distance_m: Option<f64>,

        #[arg(long, default_value_t = 0.25)]
        focus_distance_tolerance_m: f64,

        #[arg(long)]
        sample_count: Option<u32>,

        #[arg(long)]
        mean_reprojection_error_px: Option<f64>,

        #[arg(long)]
        confidence_score: Option<f64>,

        #[arg(long)]
        recommendation: Option<String>,

        #[arg(long, default_value_t = false)]
        confirm: bool,
    },

    /// Restore a saved backup variant in the global lens DB.
    RestoreBackup {
        #[arg(long)]
        backup_id: String,
    },

    /// List lens DB entries (merged user + bundled factory view) with a
    /// provenance source column.
    List {
        /// Restrict the listing by entry origin: all|user|factory.
        #[arg(long, default_value = "all")]
        source: String,
    },

    /// Import lens entries from a PTGui lens-database document (`.ptglensdb`,
    /// `com.ptgui.lensdatabase` JSON).
    ///
    /// The importer is read-only: without `--confirm` this prints the import
    /// report only. With `--confirm`, imported entries are appended to the
    /// global user lens DB; stable IDs that already exist are skipped, so
    /// re-importing the same file is idempotent.
    #[command(name = "import-ptgui")]
    ImportPtGui {
        /// PTGui lens-database file to read.
        #[arg(long)]
        input: PathBuf,

        /// Append the imported entries to the global user lens DB.
        #[arg(long, default_value_t = false)]
        confirm: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum SampleCommand {
    /// Create the tiny offline tutorial project (images + project.json).
    TutorialTiny {
        #[arg(long)]
        out_dir: PathBuf,
    },

    /// Create a small smoke pack (multiple tiny sample projects).
    SmokePackTiny {
        #[arg(long)]
        out_dir: PathBuf,
    },
}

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

#[derive(Parser, Debug, Clone)]
pub(crate) struct HeadlessArgs {
    /// Project JSON path.
    #[arg(long)]
    pub(crate) project: PathBuf,

    /// Output directory.
    #[arg(long)]
    pub(crate) out_dir: PathBuf,

    /// Cache directory (default: <out_dir>/.aurastitch-cache).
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

    /// Aura lens profile exchange JSON (`*.aura-lens-profile.json`) to use for lens parameters.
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

#[derive(Parser, Debug, Clone, Default, PartialEq)]
pub(crate) struct StitchArgs {
    /// Load settings and inputs from a project JSON file.
    /// `--load-project` is accepted as an alias for compatibility.
    #[arg(
        long,
        alias = "load-project",
        alias = "load_project",
        conflicts_with = "hdr_merge"
    )]
    pub(crate) project: Option<PathBuf>,

    #[arg(short, long, num_args = 0..)]
    pub(crate) input: Vec<PathBuf>,

    #[arg(short, long)]
    pub(crate) output: Option<PathBuf>,

    /// Feature detector (default: orb_rust, the only real detector).
    /// Historical fixture-detector aliases stay accepted for tests/datasets
    /// but select deterministic synthetic grids.
    #[arg(long, default_value = DEFAULT_ALIGN_DETECTOR)]
    pub(crate) detector: String,

    #[arg(long)]
    pub(crate) metrics: Option<PathBuf>,

    #[arg(long, default_value = "spherical")]
    pub(crate) projection: String,

    #[arg(long, default_value_t = 0.8)]
    pub(crate) confidence: f64,

    #[arg(long, default_value_t = 5.0)]
    pub(crate) blend_strength: f32,

    /// Allow running even if EXIF heuristics suggest likely fisheye/unsupported lens.
    #[arg(long, default_value_t = false)]
    pub(crate) force: bool,

    /// attempt fisheye/ultra-wide support (heuristic undistortion).
    #[arg(long, default_value_t = false)]
    pub(crate) allow_fisheye: bool,

    /// output horizontal FOV (degrees) for fisheye undistortion.
    /// Only used when --allow-fisheye is set. Defaults to 90.0.
    #[arg(long)]
    pub(crate) fisheye_fov: Option<f64>,

    /// optional manual control points JSON (`ControlPoints` v1 or v2).
    #[arg(long)]
    pub(crate) control_points: Option<PathBuf>,

    /// bundle adjustment backend: inproc|external|noop.
    #[arg(long, default_value = "inproc")]
    pub(crate) ba_backend: String,

    /// external BA command (repeatable; first token is executable).
    #[arg(long, num_args = 0..)]
    pub(crate) ba_cmd: Vec<String>,

    /// timeout for external BA process.
    #[arg(long, default_value_t = 30_000)]
    pub(crate) ba_timeout_ms: u64,

    /// lens grouping mode for shared intrinsics: exif|dimensions|single.
    #[arg(long)]
    pub(crate) lens_grouping: Option<String>,

    /// focal length bin size (mm) used by exif lens grouping.
    #[arg(long)]
    pub(crate) focal_bin_mm: Option<f64>,

    /// optimize camera poses during BA.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub(crate) optimize_poses: bool,

    /// Disable gravity-consistent auto-leveling: without this, sets whose
    /// images all carry roll/pitch capture metadata (drone gimbal, pano
    /// XMP) are leveled after the solve so the average prior-derived
    /// horizon is level ("level horizon").
    #[arg(long, default_value_t = false)]
    pub(crate) no_auto_level: bool,

    /// Use image-line consensus for leveling when gravity metadata is unavailable.
    /// Conservative and opt-in; --no-auto-level takes precedence.
    #[arg(long, default_value_t = false)]
    pub(crate) level_from_lines: bool,

    /// fixed images (indices) that should not be moved during BA.
    #[arg(long, num_args = 0..)]
    pub(crate) fixed_images: Vec<u32>,

    /// optimize shared focal length / intrinsics during BA.
    #[arg(long, default_value_t = false)]
    pub(crate) optimize_lens: bool,

    /// optimize shared distortion during BA.
    #[arg(long, default_value_t = false)]
    pub(crate) optimize_distortion: bool,

    /// optimize shared principal point during BA.
    #[arg(long, default_value_t = false)]
    pub(crate) optimize_principal_point: bool,

    /// optimize shared shift (principal point) during BA.
    #[arg(long, default_value_t = false)]
    pub(crate) optimize_shift: bool,

    /// optimize viewpoint translations during BA.
    #[arg(long, default_value_t = false)]
    pub(crate) optimize_viewpoint: bool,

    /// indices of images that should use viewpoint correction.
    #[arg(long, num_args = 0..)]
    pub(crate) viewpoint_images: Vec<u32>,

    /// world axis for viewpoint correction plane: x|y|z (default: z).
    #[arg(long, default_value = "z")]
    pub(crate) viewpoint_plane: String,

    /// vertical line constraints as `idx=x1,y1,x2,y2`.
    #[arg(long, num_args = 0..)]
    pub(crate) v_line: Vec<String>,

    /// horizontal line constraints as `idx=x1,y1,x2,y2`.
    #[arg(long, num_args = 0..)]
    pub(crate) h_line: Vec<String>,

    /// self-calibration mode: off|focal|focal+dist|full.
    #[arg(long)]
    pub(crate) self_calib: Option<String>,

    /// self-calibration iterations (default: 5).
    #[arg(long)]
    pub(crate) self_calib_iters: Option<u32>,

    /// vignetting correction mode: off|on|estimate.
    #[arg(long)]
    pub(crate) vignetting: Option<String>,

    /// vignetting polynomial terms (2|3; default: 3).
    #[arg(long)]
    pub(crate) vignetting_terms: Option<u8>,

    /// vignetting regularization lambda (default: 0.1).
    #[arg(long)]
    pub(crate) vignetting_lambda: Option<f64>,

    /// vignetting correction strength (0.0 to 1.0+; default: 1.0).
    #[arg(long, default_value_t = 1.0)]
    pub(crate) vignetting_strength: f32,

    /// vignetting min-radius anchor weight (holds the gain near 1 at the
    /// centre; default: 64; 0 disables).
    #[arg(long)]
    pub(crate) vignetting_anchor_weight: Option<f64>,

    /// vignetting second-derivative smoothness weight (default: 0.01; 0
    /// disables).
    #[arg(long)]
    pub(crate) vignetting_smoothness_weight: Option<f64>,

    /// vignetting monotone (non-rising transmission) hinge weight (default:
    /// 64; 0 disables).
    #[arg(long)]
    pub(crate) vignetting_monotone_weight: Option<f64>,

    /// vignetting outer transmission floor T(1) >= endlimit (default: 0.25;
    /// <= 0 disables).
    #[arg(long)]
    pub(crate) vignetting_endlimit: Option<f64>,

    /// vignetting endlimit floor weight (default: 64).
    #[arg(long)]
    pub(crate) vignetting_endlimit_weight: Option<f64>,

    /// near-saturation sample exclusion threshold for the exposure/vignetting
    /// solves (default: 0.999; RAW uses normalized sensor values).
    #[arg(long)]
    pub(crate) saturation_threshold: Option<f64>,

    /// chromatic aberration correction mode: off|on|estimate.
    #[arg(long)]
    pub(crate) ca: Option<String>,

    /// chromatic aberration model: scale (default).
    #[arg(long)]
    pub(crate) ca_model: Option<String>,

    /// Render a final panorama using the tiled renderer.
    #[arg(long, default_value_t = false)]
    pub(crate) final_render: bool,

    /// Final render profile: baseline|quality (default: quality).
    ///
    /// This is a technical pipeline selection (not a roadmap concept).
    /// Historical mapping: baseline≈Phase D, quality≈Phase E.
    ///
    /// Note: the baseline profile is color-unmanaged by design (always sRGB
    /// in/out, ignores --input-assume / output color policy / view transforms);
    /// use quality for color-managed rendering.
    #[arg(long, value_enum, default_value_t = FinalRenderProfile::Quality)]
    pub(crate) final_render_profile: FinalRenderProfile,

    /// Final render output width (required with --final-render, unless project sets it).
    #[arg(long, requires = "final_height")]
    pub(crate) final_width: Option<u32>,

    /// Final render output height (required with --final-render, unless project sets it).
    #[arg(long, requires = "final_width")]
    pub(crate) final_height: Option<u32>,

    /// Per-image mask inputs like `0=mask0.png`.
    ///
    /// Mask semantics follow RGB masks:
    /// - Red channel: exclude weight (255 = fully excluded)
    /// - Green channel: include preference (255 = strongly preferred)
    #[arg(long, num_args = 0..)]
    pub(crate) mask: Vec<String>,

    /// Patches like `0=100,100,50,50` (image patch) or `clone=100,100,50,50@yaw,pitch` (clone patch).
    #[arg(long, num_args = 0..)]
    pub(crate) patch: Vec<String>,

    /// Exposure compensation: off|on|strong (default: on).
    #[arg(long, default_value = "on")]
    pub(crate) exposure_comp: String,

    /// Exposure mode: scalar|rgb (default: scalar).
    #[arg(long, default_value = "scalar")]
    pub(crate) exposure_mode: String,

    /// Input response handling: srgb|emor (default: srgb). "emor" runs the
    /// joint EMoR response + radiometric fit and
    /// linearizes the inputs through the fitted curve; "srgb" keeps the
    /// fixed sRGB decode (byte-identical legacy behavior).
    #[arg(long, default_value = "srgb")]
    pub(crate) photometric_response: String,

    /// ID of the reference image for exposure compensation (locks its gain).
    #[arg(long)]
    pub(crate) exposure_ref: Option<u32>,

    /// manual exposure gains like `0=1.0,1.0,1.0` (R,G,B).
    #[arg(long, num_args = 0..)]
    pub(crate) exposure_gain: Vec<String>,

    /// Global white balance temperature in Kelvin (default: 5500).
    #[arg(long, default_value_t = 5500)]
    pub(crate) wb_kelvin: u32,

    /// Global white balance tint (default: 0.0).
    #[arg(long, default_value_t = 0.0)]
    pub(crate) wb_tint: f32,

    /// Per-image WB offsets like `0=1000,-0.1` (Kelvin offset, Tint offset).
    #[arg(long, num_args = 0..)]
    pub(crate) wb_offset: Vec<String>,

    /// Seam finding: off|on (default: on, as for every new project; `--seam
    /// off` blends overlaps continuously).
    #[arg(long, default_value = "on")]
    pub(crate) seam: String,

    /// Seam mode: simple|graphcut (default: graphcut).
    #[arg(long, default_value = "graphcut")]
    pub(crate) seam_mode: String,

    /// Band (px) of the min-cut seam refine; 0 disables it (default: 8).
    #[arg(long, default_value_t = 8)]
    pub(crate) seam_mincut_band: u32,

    /// Negative log2 downscale of the optimum seam solve
    /// (`seamfindingprecision`): 0 = full resolution, -3 = solve at 1/8
    /// resolution and upscale the label map. Must be <= 0 (default: -1).
    #[arg(long, default_value_t = -1, allow_negative_numbers = true)]
    pub(crate) seam_precision: i32,

    /// Bend neighbouring frames toward each other along the seams where near
    /// and far objects would leave a step: off|on (default: on).
    #[arg(long, default_value = "on")]
    pub(crate) seam_align: String,

    /// Initial labeling of the optimum seam solver: greedy|watershed (default:
    /// greedy; watershed = marker-based watershed).
    #[arg(long, default_value = "greedy")]
    pub(crate) seam_init: String,

    /// Blending: feather|multiband|gradient (default: multiband; "gradient"
    /// is the opt-in gradient-domain seam corrector — in-memory RGBA8
    /// renders only, not the tiled/out-of-core path).
    #[arg(long, default_value = "multiband")]
    pub(crate) blend: String,

    /// Multiband levels (default: auto).
    #[arg(long)]
    pub(crate) multiband_levels: Option<u32>,

    #[arg(long, default_value_t = 0)]
    pub(crate) feather_radius: u16,

    #[arg(long, default_value_t = false)]
    pub(crate) exposure_fusion: bool,

    /// Exposure fusion for single exposures: on non-bracketed projects, fuse
    /// each image with artificial +/-1 EV copies (0/-1/+1 EV, AuraStitch
    /// convention) during exposure fusion to recover detail in shadows and
    /// highlights. Requires --exposure-fusion; inert on projects with bracket
    /// groups.
    #[arg(long, default_value_t = false)]
    pub(crate) exposure_fusion_single: bool,

    /// Exposure-fusion algorithm (`algorithm`): default|ptgui12 (default:
    /// default). The default weights each image by a Gaussian on encoded luma
    /// times blurred contrast^0.35 and fuses in gamma (code) space with a 0.925
    /// output gain. "ptgui12" uses a pure exposure weight `exp(0.890·L)` in
    /// linear light with a 0.730 output gain, the look PTGui 12 projects
    /// expect. Requires --exposure-fusion to have any effect.
    #[arg(long, default_value = "default")]
    pub(crate) exposure_fusion_algorithm: String,

    /// local warp: off|mesh (default: off).
    #[arg(long, default_value = "off")]
    pub(crate) localwarp: String,

    /// overlap minimum fraction to consider a flow pair (default: 0.01).
    #[arg(long, default_value_t = 0.01)]
    pub(crate) overlap_min: f32,

    /// maximum overlap pairs to compute flow for (default: 200).
    #[arg(long, default_value_t = 200)]
    pub(crate) flow_pairs_max: u32,

    /// flow/overlap resolution as a fraction of output (default: 0.125).
    #[arg(long, default_value_t = 0.125)]
    pub(crate) flow_res: f32,

    /// flow algorithm: block (default: block).
    #[arg(long, default_value = "block")]
    pub(crate) flow_algo: String,

    /// flow max magnitude in pixels at flow resolution (default: 12).
    #[arg(long, default_value_t = 12)]
    pub(crate) flow_max_mag_px: i32,

    /// flow sample step in pixels at flow resolution (default: 4).
    #[arg(long, default_value_t = 4)]
    pub(crate) flow_sample_step: u32,

    /// flow patch radius in pixels at flow resolution (default: 2).
    #[arg(long, default_value_t = 2)]
    pub(crate) flow_patch_radius: u32,

    /// flow minimum confidence (default: 0.2).
    #[arg(long, default_value_t = 0.2)]
    pub(crate) flow_conf_min: f32,

    /// flow texture gradient minimum for sampling (default: 0.02).
    #[arg(long, default_value_t = 0.02)]
    pub(crate) flow_texture_grad_min: f32,

    /// mesh grid X vertices (default: auto).
    #[arg(long)]
    pub(crate) mesh_nx: Option<u32>,

    /// mesh grid Y vertices (default: auto).
    #[arg(long)]
    pub(crate) mesh_ny: Option<u32>,

    /// mesh fit iterations (default: 60).
    #[arg(long, default_value_t = 60)]
    pub(crate) mesh_fit_iterations: u32,

    /// mesh fit step size (default: 0.08).
    #[arg(long, default_value_t = 0.08)]
    pub(crate) mesh_fit_step: f32,

    /// mesh smoothness regularization (default: 0.35).
    #[arg(long, default_value_t = 0.35)]
    pub(crate) mesh_lambda_smooth: f32,

    /// mesh magnitude damping (default: 0.02).
    #[arg(long, default_value_t = 0.02)]
    pub(crate) mesh_lambda_mag: f32,

    /// mesh max displacement clamp in pano pixels (default: 64).
    #[arg(long, default_value_t = 64.0)]
    pub(crate) mesh_max_disp_px: f32,

    /// mesh constraint confidence minimum (default: 0.25).
    #[arg(long, default_value_t = 0.25)]
    pub(crate) mesh_conf_min: f32,

    /// Deghosting: off|on|auto (default: auto).
    #[arg(long, default_value = "auto")]
    pub(crate) deghost: String,

    /// deghost preset: custom|crowds|foliage|waves (default: custom).
    #[arg(long, default_value = "custom")]
    pub(crate) deghost_preset: String,

    /// ghost analysis resolution as a fraction of output (default: 0.125).
    #[arg(long, default_value_t = 0.125)]
    pub(crate) ghost_res: f32,

    /// deghost bias mode: soft|hard (default: soft).
    #[arg(long, default_value = "soft")]
    pub(crate) deghost_mode: String,

    /// deghost bias weight (default: 1.0).
    #[arg(long, default_value_t = 1.0)]
    pub(crate) deghost_bias_weight: f32,

    /// ghost smoothing radius (default: 2).
    #[arg(long, default_value_t = 2)]
    pub(crate) deghost_smooth_radius: u32,

    /// ghost minimum visible images per pixel (default: 2).
    #[arg(long, default_value_t = 2)]
    pub(crate) deghost_min_views: u8,

    /// ghost threshold where probability saturates (default: 0.15).
    #[arg(long, default_value_t = 0.15)]
    pub(crate) deghost_threshold: f32,

    /// max per-image deviation used for normalization (default: 0.35).
    #[arg(long, default_value_t = 0.35)]
    pub(crate) deghost_dev_max: f32,

    /// texture gradient minimum for ghost detection (default: 0.02).
    #[arg(long, default_value_t = 0.02)]
    pub(crate) deghost_texture_grad_min: f32,

    /// rolling shutter: off|on (default: off).
    #[arg(long, default_value = "off")]
    pub(crate) rolling_shutter: String,

    /// rolling shutter scan direction: top_to_bottom|bottom_to_top (default: top_to_bottom).
    #[arg(long, default_value = "top_to_bottom")]
    pub(crate) rolling_shutter_scan: String,

    /// rolling shutter yaw (radians) across the frame (default: 0.0).
    #[arg(long, default_value_t = 0.0)]
    pub(crate) rolling_shutter_yaw_rad: f64,

    /// rolling shutter pitch (radians) across the frame (default: 0.0).
    #[arg(long, default_value_t = 0.0)]
    pub(crate) rolling_shutter_pitch_rad: f64,

    /// rolling shutter roll (radians) across the frame (default: 0.0).
    #[arg(long, default_value_t = 0.0)]
    pub(crate) rolling_shutter_roll_rad: f64,

    /// allow optimizing rolling shutter parameters during BA (default: false).
    #[arg(long, default_value_t = false)]
    pub(crate) optimize_rolling_shutter: bool,

    /// hole fill: off|diffuse (default: off).
    #[arg(long, default_value = "off")]
    pub(crate) hole_fill: String,

    /// hole fill iterations (default: 200).
    #[arg(long, default_value_t = 200)]
    pub(crate) hole_fill_iterations: u32,

    /// hole fill maximum connected-component area in output-canvas pixels
    /// (default: 50000).
    ///
    /// Fill eligibility is decided per connected hole component over the full
    /// output canvas (inclusive `area <= max_area`), so every pixel of a
    /// component receives the same decision regardless of the render chunk
    /// schedule. `0` disables automatic filling entirely; `u32::MAX` disables
    /// the area limit.
    #[arg(long, default_value_t = 50_000)]
    pub(crate) hole_fill_max_area: u32,

    /// write deghost-based *exclude* mask suggestions into this directory.
    #[arg(long)]
    pub(crate) mask_suggest_out: Option<PathBuf>,

    /// Additionally write semantic mask suggestions using an offline plugin id.
    ///
    /// Requires a semantic plugin to be registered in the host (e.g. `semantic:empty-v1`).
    #[arg(long)]
    pub(crate) mask_suggest_semantic_plugin: Option<String>,

    /// ghost threshold for mask suggestions (default: 0.7).
    #[arg(long, default_value_t = 0.7)]
    pub(crate) mask_suggest_ghost_threshold: f32,

    /// per-image deviation threshold as a fraction of `dev_max` (default: 0.5).
    #[arg(long, default_value_t = 0.5)]
    pub(crate) mask_suggest_dev_ratio: f32,

    /// Final render tile size (default: 1024, or 512 for outputs with fewer
    /// than twelve 1024 tiles).
    #[arg(long)]
    pub(crate) tile_size: Option<u32>,

    /// Hard RAM cap in MB for preview/final render working set.
    #[arg(long)]
    pub(crate) ram_cap_mb: Option<u64>,

    /// Hard VRAM cap in MB for GPU stages (warp sampling). When set, GPU dispatches are tiled to
    /// fit the cap or fall back to CPU.
    #[arg(long)]
    pub(crate) vram_cap_mb: Option<u64>,

    /// Output format: png|png16|jpg|tiff16|tiff16f|tiff32f|exr|dng|jxl|jxl16|jp2|psd|psd16|psb|psb16 (default: png).
    /// Note: HDR formats (tiff16f|tiff32f|exr|dng) are written from the float HDR render path when
    /// `photometric.hdr_workflow=merge` (or `--hdr-workflow merge`) is active.
    /// jxl requires the optional `jxl-encode` cargo feature (system libjxl);
    /// without it the writer returns an actionable rebuild error.
    #[arg(long, default_value = "png")]
    pub(crate) output_format: String,

    /// TIFF/DNG compression: zip|deflate|lzw|none|jxl (default: zip).
    #[arg(long, default_value = "zip")]
    pub(crate) compression: String,

    /// BigTIFF: auto|on|off (default: auto).
    #[arg(long, default_value = "auto")]
    pub(crate) bigtiff: String,

    /// HDR TIFF/DNG sample format: float32|float16 (default: float32).
    #[arg(long, default_value = "float32")]
    pub(crate) hdr_sample_format: String,

    /// DNG f16 BaselineExposure shift override: auto|off|<1-16> (default: auto).
    /// Only affects float16 DNG output. auto picks the smallest shift k with
    /// sample/2^k <= 1.0 and records +k EV in the DNG BaselineExposure tag
    /// (ADR-0020); off disables the workaround entirely (byte-identical to
    /// the pre-ADR-0020 writer); a number pins a fixed shift.
    #[arg(long)]
    pub(crate) dng_f16_shift: Option<String>,

    /// EXR compression: zip|piz|dwaa|htj2k256|rle|none (default: zip).
    #[arg(long, default_value = "zip")]
    pub(crate) exr_compression: String,

    /// Color working space (default: linear-srgb).
    #[arg(long, default_value = "linear-srgb")]
    pub(crate) color_working: String,

    /// Output encoding: srgb|linear (default: srgb).
    #[arg(
        long,
        default_value = "srgb",
        alias = "color-output",
        alias = "color_output"
    )]
    pub(crate) colorspace: String,

    /// LDR output profile override:
    /// auto|srgb|linear|display_p3|linear_display_p3|rec2020|linear_rec2020|aces_cg|aces2065_1.
    ///
    /// When set, this overrides the legacy `output.colorspace` field for SDR/8-16-bit outputs.
    #[arg(long)]
    pub(crate) ldr_profile: Option<String>,

    /// HDR output profile override:
    /// auto|linear|linear_display_p3|linear_rec2020|aces_cg|aces2065_1.
    ///
    /// When set, this controls the color metadata/profile used for float HDR outputs
    /// (exr|tiff16f|tiff32f|dng).
    #[arg(long)]
    pub(crate) hdr_profile: Option<String>,

    /// Input decode assumption for 8/16-bit sources: srgb|linear (default: srgb).
    #[arg(long)]
    pub(crate) input_assume: Option<String>,

    /// GPU acceleration toggle: off|cpu|cpu_only|prefer|on|auto|device:<id> (default: off).
    ///
    /// Cross-cutting flags like this one belong BEFORE the subcommand
    /// (`aurastitch-cli --gpu prefer batch run ...`); subcommand-local flags
    /// with the same name shadow it after the subcommand.
    /// Currently accelerates warp sampling for the `quality` final render profile for spherical, editor-inactive renders; otherwise falls back to CPU.
    #[arg(long, default_value = "off")]
    pub(crate) gpu: String,

    /// Merge an HDR bracket (inputs) instead of stitching a panorama.
    #[arg(long, default_value_t = false)]
    pub(crate) hdr_merge: bool,

    /// HDR bracket exposure values (must match number of inputs when using `--hdr-merge`).
    #[arg(long, num_args = 0..)]
    pub(crate) exposure: Vec<f32>,

    /// HDR workflow: none|merge|fusion (default: none).
    #[arg(long, default_value = "none")]
    pub(crate) hdr_workflow: String,

    /// Tone mapping exposure (EV).
    #[arg(long, default_value_t = 0.0)]
    pub(crate) tm_exposure: f32,

    /// Tone mapping gamma (default: 2.2).
    #[arg(long, default_value_t = 2.2)]
    pub(crate) tm_gamma: f32,

    /// Tone mapping operator: classic|extended_reinhard|filmic_hable
    /// (default: classic, the historical fixed pipeline).
    #[arg(long, default_value = "classic")]
    pub(crate) tonemap_operator: String,

    /// Tone mapping white-point shoulder for --tonemap-operator
    /// extended_reinhard: the scene-linear value that maps to display 1.0
    /// (default: 4).
    #[arg(long, default_value_t = 4.0)]
    pub(crate) tm_white_point: f32,

    /// Automatically detect bracketed sets from inputs.
    #[arg(long, default_value_t = false)]
    pub(crate) auto_detect_brackets: bool,

    /// RAW noise reduction: off|legacy|low|medium|high (default: off).
    /// Bare `--raw-nr` (no value) keeps its historical meaning: `legacy`,
    /// the fixed 3x3 per-channel median filter. low|medium|high select the
    /// deterministic edge-aware bilateral filter.
    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "legacy",
        default_value = "off"
    )]
    pub(crate) raw_nr: String,

    /// RAW chromatic aberration removal: off|legacy|adaptive|manual
    /// (default: off). Bare `--raw-ca` (no value) keeps its historical
    /// meaning: `legacy`, the fixed radial scales (k_r=1.0005, k_b=0.9995).
    /// `manual` requires `--raw-ca-scales <r>,<b>`.
    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "legacy",
        default_value = "off"
    )]
    pub(crate) raw_ca: String,

    /// Manual CA radial scale offsets for `--raw-ca manual` as `<r>,<b>`
    /// (finite numbers; offsets are added to 1.0, so the legacy fixed scales
    /// are `0.0005,-0.0005`).
    #[arg(long)]
    pub(crate) raw_ca_scales: Option<String>,

    /// Reconstruct clipped highlights before RAW demosaic (default: off).
    #[arg(long, default_value_t = false)]
    pub(crate) raw_highlight_recovery: bool,

    /// Input lens projection model for all lens groups:
    /// pinhole-radtan|fisheye-equidistant.
    /// Switching the model re-derives the focal from the image circle and
    /// resets the distortion coefficients (fresh calibration basis).
    #[arg(long)]
    pub(crate) lens_kind: Option<String>,

    /// Fisheye image-circle format for `--lens-kind fisheye-equidistant`:
    /// circular (circle inscribed in the sensor) | fullframe (circle covers
    /// the sensor diagonal). Requires --lens-kind.
    #[arg(long)]
    pub(crate) lens_circle: Option<String>,

    /// Field of view (degrees) covered by the fisheye image circle diameter
    /// (default: 180). Requires --lens-kind.
    #[arg(long)]
    pub(crate) lens_fov_deg: Option<f64>,

    /// Write a project JSON file capturing the current inputs + parameters.
    #[arg(long)]
    pub(crate) write_project: Option<PathBuf>,

    /// Apply a template JSON to the loaded/constructed project before running.
    #[arg(long)]
    pub(crate) template: Option<PathBuf>,

    /// Cache directory (defaults to .aurastitch-cache next to the project file).
    #[arg(long)]
    pub(crate) cache_dir: Option<PathBuf>,

    /// Shared cache mode (integrity-first; safe for concurrent writers).
    #[arg(long, default_value_t = false)]
    pub(crate) cache_shared: bool,

    /// Cache payload compression for newly written entries: none|deflate (default: none).
    #[arg(long, default_value = "none")]
    pub(crate) cache_compression: String,

    /// Cache verification mode for reads: off|len|sha256 (default: len).
    #[arg(long, default_value = "len")]
    pub(crate) cache_verify: String,

    /// Panorama editor: global yaw (degrees).
    #[arg(long, default_value_t = 0.0)]
    pub(crate) yaw: f64,
    /// Panorama editor: global pitch (degrees).
    #[arg(long, default_value_t = 0.0)]
    pub(crate) pitch: f64,
    /// Panorama editor: global roll (degrees).
    #[arg(long, default_value_t = 0.0)]
    pub(crate) roll: f64,
    /// Crop rectangle as `x,y,w,h` (in base output coordinates).
    #[arg(long)]
    pub(crate) crop: Option<String>,
    /// Rectilinear horizontal FOV (degrees).
    #[arg(long)]
    pub(crate) rectilinear_hfov: Option<f64>,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FinalRenderProfile {
    Baseline,
    #[default]
    Quality,
}

pub(crate) fn parse_jpeg_chroma(
    s: &str,
) -> Result<aurastitch_core::export::options::JpegChroma, String> {
    aurastitch_core::export::options::JpegChroma::parse(s)
        .ok_or_else(|| format!("invalid JPEG chroma '{s}' (use 444, 422 or 420)"))
}
