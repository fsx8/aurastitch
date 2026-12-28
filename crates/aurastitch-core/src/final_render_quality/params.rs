//! Settings of a quality render and the rules between them.

use std::collections::BTreeMap;

use crate::photometric::vignetting::VignettingResult;
use crate::render::MaskImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeamEnable {
    Off,
    On,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeamMode {
    Simple,
    GraphCut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    Feather,
    Multiband,
    /// Multiband blend with a source-supported floor for severe dark ringing.
    MultibandShadowLimit,
    /// Widen low-frequency exposure transitions and keep fine seam ownership.
    MultibandCoarseFeather,
    /// Multiband blend with wider transitions in smooth overlaps.
    MultibandLowTexture {
        /// Normalized start of protected motion, or u16::MAX for a still scene.
        first_motion_row: u16,
    },
    /// Opt-in gradient-domain seam corrector: the composite is rendered as a hard
    /// seam cut (feather radius 0, seam forced on — the same composite
    /// policy as `zero_overlap`) and a smooth per-image correction field is
    /// solved afterwards so the corrected colors agree across every seam,
    /// anchored to the dominant image's field (see
    /// [`crate::blend::gradient`]). Not to be confused with `zero_overlap`,
    /// which is the plain hard cut.
    ///
    /// Supported only by the in-memory RGBA8 render path
    /// ([`super::render_quality_to_output`] family, full tile set); the RGB16 /
    /// RGB f32 inners and the planar mosaic reject it with a clear error.
    GradientSeam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskBehavior {
    Transparent,
    SeamOnly,
}

#[derive(Debug, Clone)]
pub struct QualityRenderParams {
    pub ba_backend: crate::ba_backend::BaBackend,
    pub editor: crate::panorama::EditorState,
    pub masks: BTreeMap<u32, MaskImage>,
    pub mask_behavior: MaskBehavior,
    pub tile_size: u32,
    /// If true and the `aurastitch-core/gpu` feature is enabled, this quality render path may use
    /// GPU acceleration for warp sampling when the current project settings are supported.
    ///
    /// Historical note: this GPU acceleration work was first introduced during Phase L.
    pub gpu: bool,

    /// Optional explicit GPU device id. When `None`, the runtime selects a suitable adapter.
    pub gpu_device_id: Option<String>,

    /// Optional VRAM cap for GPU work (bytes). When set, the GPU path will either tile GPU
    /// dispatches to fit or fall back to CPU if the cap is too small.
    pub vram_cap_bytes: Option<u64>,

    pub seam: SeamEnable,
    pub seam_mode: SeamMode,
    /// Bend the two frames of a seam toward each other where near and far
    /// objects leave a step (`render::seam_align`). `false` renders exactly
    /// as before the option existed.
    pub seam_align: bool,
    /// Take up brightness and color differences between the frames of a seam
    /// with smooth gains (`render::seam_level`). `false` renders exactly as
    /// before the option existed.
    pub seam_level: bool,
    pub seam_params: crate::seam::SeamParams,
    pub priorities: Option<Vec<i32>>,

    /// Per-image Blend Priority: relative overlap-share
    /// weights (neutral = 100) applied to the crossfade blend weights while the
    /// optimum seam finder is NOT driving ownership (`seam = SeamEnable::Off`,
    /// or the degenerate no-seam-map fallback). With 150 and 100 the
    /// first image takes the larger part of the overlap. `None` (the default)
    /// keeps the legacy weight path byte-identical; a list whose entries are
    /// all 100 normalizes back to `None` in
    /// [`QualityRenderParams::blend_priority_factors`].
    pub blend_priorities: Option<Vec<u32>>,

    pub blend: BlendMode,
    pub multiband_levels: Option<u32>,
    /// Feather radius (px) applied to blend weights; 0 disables. Ignored in zero-overlap mode.
    pub feather_radius: u16,
    pub exposure_fusion: bool,
    /// Fusion-single modifier: when true
    /// AND `exposure_fusion` is true, every image is joined by artificial
    /// darker/brighter copies (`blend::score::fusion_single_variant_scales`,
    /// 0/-1/+1 EV at the default step) for the fusion score AND
    /// the composite, recovering detail in shadows/highlights on
    /// non-bracketed projects. The copies exist ONLY inside their parent
    /// image's blend-weight footprint: seams/ownership are decided before
    /// this stage from the real image set, so the variant fusing can never
    /// move a seam. Callers must pass the effective value — false when the
    /// project has bracket groups (the flag is a no-op there) — see the
    /// schema-side predicate. Off (false) is byte-identical. Ignored when
    /// `exposure_fusion` is false.
    pub exposure_fusion_single: bool,
    /// Exposure-fusion well-exposedness sigma (`sigma`, UI
    /// default 0.2): the width of the default fusion recipe's
    /// well-exposedness Gaussian in `blend::score`, evaluated on
    /// sRGB-ENCODED luma. f64 so the default is
    /// bit-exact with `blend::score::WELL_EXPOSED_SIGMA`. Scores are always
    /// computed CPU-side with this value (including on the GPU blend path —
    /// the kernels are domain-agnostic weighted averages fed CPU-computed
    /// scores), so any sigma renders identically on GPU and CPU.
    pub exposure_fusion_sigma: f64,
    /// Exposure-fusion algorithm selector; `Default` is the fitted
    /// recipe, `ExposureWeighted` the legacy
    /// arm (the only algorithm refused on the GPU blend path).
    pub exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm,
    /// If true, use zero-overlap blending mode for minimal overlap areas.
    pub zero_overlap: bool,

    pub color_policy: crate::color::ColorPolicy,

    /// Optional display/view transform applied just before output encoding.
    ///
    /// This is used to keep preview and display-referred exports consistent.
    pub view_transform: crate::color::ViewTransform,

    /// Optional local warp meshes, keyed by image id (historical: Phase G).
    pub localwarp: Option<crate::localwarp::LocalWarpSet>,

    /// Optional hole filling (runs post-blend) (historical: Phase H).
    pub hole_fill: crate::fill::HoleFillParams,

    /// Vignetting correction settings.
    pub vignetting: Option<VignettingResult>,

    /// Viewpoint plane axis.
    pub viewpoint_plane_axis: String,

    /// Optional parallax-aware stitching settings.
    pub parallax: crate::parallax::ParallaxSettingsV1,

    /// Patches to apply.
    pub patches: Vec<crate::patch::Patch>,

    /// Optional tone mapping parameters.
    pub tonemap: Option<crate::hdr::ToneMapParams>,
    /// Preview can request exposure-only HDR inspection while final renders stay full-tone-mapped.
    pub tonemap_mode: crate::hdr::ToneMapApplicationMode,

    /// Dithering applied at this render's 8-bit RGBA8 quantization boundary.
    /// Ignored by the RGB16 / RGB f32 render
    /// inners — 16-bit and float outputs are never dithered. Default
    /// [`crate::dither::DitherMode::Off`] keeps the historical
    /// round-to-nearest output byte-identical.
    pub dither: crate::dither::DitherMode,

    /// Worker threads for the u8 quality render's tile loop (2026-12-03
    /// render-speed work). Tiles are independent once the seam and weight
    /// fields are known, so a worker pool renders them concurrently and the
    /// output stays byte-identical (per-tile inputs are immutable, writes are
    /// disjoint rectangles, and every order-dependent piece of render state —
    /// the GPU stages' parity gate, fallback flags and telemetry — keeps the
    /// sequential path: a render with any GPU stage active always runs the
    /// legacy sequential loop). `1` is that legacy sequential loop verbatim.
    /// The RGB16 / RGB f32 inners stay sequential this pass.
    ///
    /// Deliberately a parameters field, NOT an environment variable: the
    /// count multiplies the render's per-tile working set (each worker holds
    /// a halo-expanded tile of per-image buffers), so callers should pick it
    /// with [`Self::default_render_threads`] or their own budget and feed the
    /// same count to the memory planner (`MemoryBudgetRequest::threads`).
    pub render_threads: usize,
}

/// Worker-pool CAP for the u8 quality render
/// ([`QualityRenderParams::render_threads`], deliberate, NOT an environment
/// variable). History: a 2026-12-05 sweep on the 8-core Apple M1 reference
/// machine (4P+4E, 16 GiB, cold, outputs byte-identical at every size)
/// shipped six (VV-037 120.5 s sequential / 39.6 s at 4 / 35.8 s at 6 /
/// 33.0 s at 8; the largest export then peaked at 8.8 GiB with six). After
/// the render speed rounds the extra workers still pay on the usual 1536 px
/// work tiles (2026-12-09, three alternating cold runs each: VV-035 6.29 ->
/// 5.98 s, VV-037 4.39 -> 4.24 s, Slovenia 12.45 -> 12.22 s, VV-017 12.80 ->
/// 12.69 s) but not on VV-015's 1920 px bright-handoff work tiles (34.2 ->
/// 38.8 s: page reclaims 4.7M -> 7.4M). The cap is therefore eight, and
/// [`super::WORK_PIXELS_IN_FLIGHT`] bounds the pool by work-tile area
/// ([`super::render_workers_for`]). Bytes never depend on the worker count.
/// NOT read from an environment variable by design.
pub const DEFAULT_RENDER_THREADS_CAP: usize = 8;

/// The deliberate tile-worker count for a quality render: the machine's
/// available parallelism clamped to [`DEFAULT_RENDER_THREADS_CAP`] (1 when
/// parallelism is unknown).
pub fn default_render_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(DEFAULT_RENDER_THREADS_CAP))
}

impl QualityRenderParams {
    /// The default tile-worker count for a quality render
    /// ([`default_render_threads`]): the machine's parallelism clamped to
    /// [`DEFAULT_RENDER_THREADS_CAP`]. Pass `1` for the legacy sequential
    /// loop.
    pub fn default_render_threads() -> usize {
        default_render_threads()
    }

    /// Per-image crossfade share factors from [`Self::blend_priorities`]
    /// (Blend Priority). `None` when the list is
    /// absent, empty, or every value is neutral (100) — so callers can skip
    /// the factor multiply entirely and the no-priority render stays
    /// byte-identical. Otherwise `factor_i = blend_priority_i / 100` (150 vs
    /// 100 gives the first image the larger overlap share).
    pub fn blend_priority_factors(priorities: Option<&[u32]>) -> Option<Vec<f32>> {
        let values = priorities?;
        if values.is_empty() || values.iter().all(|&p| p == 100) {
            return None;
        }
        Some(values.iter().map(|&p| p as f32 / 100.0).collect())
    }

    /// The exposure-fusion score parameters for this render: the project
    /// sigma/algorithm selections as consumed by `blend::score`. At the
    /// defaults this is bit-identical to `FusionScoreParams::default()` (the
    /// module constants).
    pub fn fusion_score_params(&self) -> crate::blend::score::FusionScoreParams {
        crate::blend::score::FusionScoreParams {
            sigma: self.exposure_fusion_sigma,
            algorithm: self.exposure_fusion_algorithm,
        }
    }

    /// True when the GPU blend stage reproduces this render's exposure
    /// fusion. Since the pinned-port fusion kernels landed (2026-11-02,
    /// `aurastitch_gpu::fusion_multires` — a faithful port of the pinned
    /// 3-band operator: σ = 1.2 reduce/expand with true-reflection padding
    /// and dropped out-of-range expand taps, level-2 mean amplification +
    /// membership-mass excursion compression, no per-level
    /// renormalization), the DEFAULT recipe is parity-eligible (goldens
    /// bar 1e-3 linear per kernel, <= 1 u8 end-to-end, pinned in
    /// `crates/aurastitch-core/tests/gpu_parity.rs`). The `ExposureWeighted`
    /// arm stays CPU-only: it has no GPU kernel, and running it through
    /// either GPU operator would be a silent CPU/GPU divergence — the
    /// refusal is deliberate and recorded. Fusion-off renders are
    /// trivially compatible.
    pub fn fusion_gpu_parity(&self) -> bool {
        !self.exposure_fusion
            || self.exposure_fusion_algorithm
                != crate::blend::score::FusionAlgorithm::ExposureWeighted
    }
}

/// Effective seam setting after applying the `zero_overlap` policy and the
/// gradient-seam mode: both must never blend overlapping images into
/// ghosts, so a seam is forced on even when the project disables it. Single
/// source of truth used by every quality render path AND by the callers
/// that decide whether to build the seam map in the first place (pipeline
/// stages, CLI, panorama entry point).
pub fn effective_seam_enabled(
    zero_overlap: bool,
    blend: BlendMode,
    seam: SeamEnable,
) -> SeamEnable {
    let forced = zero_overlap || blend == BlendMode::GradientSeam;
    if forced && seam == SeamEnable::Off {
        SeamEnable::On
    } else {
        seam
    }
}

/// Parse a project `photometric.blend` string into a [`BlendMode`] for
/// call sites that consult the blend mode before the per-crate mapping
/// boilerplate runs (blend-adapter strings are outside the in-core modes
/// and map to [`BlendMode::Multiband`] here, mirroring the existing
/// plumbing).
pub fn blend_mode_from_project_str(s: &str) -> BlendMode {
    match s.trim() {
        "feather" | "linear" => BlendMode::Feather,
        "gradient" => BlendMode::GradientSeam,
        _ => BlendMode::Multiband,
    }
}

/// Convenience wrapper over [`effective_seam_enabled`] for project string flags
/// (`photometric.seam`: "off" disables, anything else enables).
pub fn seam_enabled_from_str(zero_overlap: bool, blend: BlendMode, seam: &str) -> SeamEnable {
    effective_seam_enabled(
        zero_overlap,
        blend,
        if seam == "off" {
            SeamEnable::Off
        } else {
            SeamEnable::On
        },
    )
}

/// Effective (blend mode, feather radius) after applying the `zero_overlap`
/// policy: force the feather blender with a hard cut (radius 0). Shared by all
/// quality render inner loops so the copies cannot drift again.
///
/// Zero-overlap is a hard seam cut; the gradient-domain seam blender is the
/// separate [`BlendMode`] variant.
pub(super) fn effective_zero_overlap_blend(
    zero_overlap: bool,
    blend: BlendMode,
    feather_radius: u16,
) -> (BlendMode, u16) {
    if zero_overlap {
        // GradientSeam must survive: the composite it needs IS the hard cut,
        // and `effective_gradient_seam_composite` folds the mode to
        // (Feather, 0) plus the post-pass. Folding it away here silently
        // disabled the correction field for zero_overlap + gradient.
        if blend == BlendMode::GradientSeam {
            (blend, 0)
        } else {
            (BlendMode::Feather, 0)
        }
    } else {
        (blend, feather_radius)
    }
}

/// Effective (blend, feather radius) for the gradient-seam post-corrector:
/// the composite it measures must be a hard seam cut (feather radius 0),
/// exactly the `zero_overlap` composite policy. Returns
/// `(BlendMode::Feather, 0)` with the third element set when the gradient
/// post-pass must run after the tile loop.
pub(super) fn effective_gradient_seam_composite(
    blend: BlendMode,
    feather_radius: u16,
) -> (BlendMode, u16, bool) {
    if blend == BlendMode::GradientSeam {
        (BlendMode::Feather, 0, true)
    } else {
        (blend, feather_radius, false)
    }
}
