//! Arguments of the default stitch command and the value parsers it uses.

use super::*;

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

    /// Input image files to stitch.
    #[arg(short, long, num_args = 0..)]
    pub(crate) input: Vec<PathBuf>,

    /// Output panorama image path.
    #[arg(short, long)]
    pub(crate) output: Option<PathBuf>,

    /// Feature detector (default: orb_rust, the only real detector).
    /// Historical fixture-detector aliases stay accepted for tests/datasets
    /// but select deterministic synthetic grids.
    #[arg(long, default_value = DEFAULT_ALIGN_DETECTOR)]
    pub(crate) detector: String,

    /// Write run timings and metrics as JSON to this path.
    #[arg(long)]
    pub(crate) metrics: Option<PathBuf>,

    /// Output projection: spherical|cylindrical|mercator|transverse-equirectangular|transverse-cylindrical|transverse-mercator|rectilinear|circular-fisheye|fullframe-fisheye|vedutismo|transverse-vedutismo|stereographic|stereographic-down.
    #[arg(long, default_value = "spherical")]
    pub(crate) projection: String,

    /// Minimum match confidence threshold (0.0-1.0).
    #[arg(long, default_value_t = 0.8)]
    pub(crate) confidence: f64,

    /// Blending strength for multiband blending (1-10).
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

    /// Take up brightness and color differences between neighbouring frames
    /// along the seams with gains that fade out slowly: off|on (default: on).
    #[arg(long, default_value = "on")]
    pub(crate) seam_level: String,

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

    /// Weight-softening feather radius in pixels (0 disables softening).
    #[arg(long, default_value_t = 0)]
    pub(crate) feather_radius: u16,

    /// Fuse overlapping exposures instead of picking one exposure per region.
    #[arg(long, default_value_t = false)]
    pub(crate) exposure_fusion: bool,

    /// Exposure fusion for single exposures: on non-bracketed projects, fuse
    /// each image with artificial +/-1 EV copies (0/-1/+1 EV, Panobella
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
    /// (`panobella-cli --gpu prefer batch run ...`); subcommand-local flags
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

    /// Cache directory (defaults to .panobella-cache next to the project file).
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
) -> Result<panobella_core::export::options::JpegChroma, String> {
    panobella_core::export::options::JpegChroma::parse(s)
        .ok_or_else(|| format!("invalid JPEG chroma '{s}' (use 444, 422 or 420)"))
}
