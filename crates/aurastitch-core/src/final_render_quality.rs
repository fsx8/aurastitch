use std::{collections::BTreeMap, path::PathBuf};

use image::{DynamicImage, GenericImageView as _};

use crate::{
    blend::{
        feather::FeatherBlender,
        multiband::{CoarseFeatherBlender, MultiBandBlender},
        BlendTileContext,
    },
    bundle_adjuster::{BundleAdjuster as _, ExternalProcessBundleAdjuster, NoopBundleAdjuster},
    metrics::{ReprojectionStats, StitchMetrics, StitchTimings},
    observations::{self, BuildTracksOptions},
    photometric::clip::SampleGain,
    photometric::exposure::{
        CpuExposureCompensator, ExposureCompStrength, ExposureCompensator as _, ExposureContext,
        ExposureResult, ImageGain,
    },
    photometric::vignetting::{
        apply_vignetting_correction, estimate_vignetting, VignettingEstimationContext,
        VignettingResult,
    },
    photometric::white_balance::apply_white_balance_to_gains,
    render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output, world_direction_for_output_f64,
        world_direction_for_output_with_editor, world_direction_for_output_with_editor_f64,
        MaskImage, RenderChunkSchedule, TiledOutput,
    },
    seam::{
        optimum::OptimumSeamFinder, simple::SimpleSeamFinder, SeamContext, SeamFinder as _,
        SeamMap, DEFAULT_TRANSITION_RADIUS_PX,
    },
    types::{CameraPose, FeatureDetector, Projection, StitchParams},
    Error, StitchOutput,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeamEnable {
    Off,
    On,
}

// The GPU texture sampler interpolates RGB independently of alpha. Sources
// with any transparent pixel must use the CPU's alpha-weighted interpolation.
fn has_nonopaque_pixels(image: &image::DynamicImage) -> bool {
    // Inspect borrowed buffers; an eligibility check must not allocate a
    // second full-resolution copy before GPU upload.
    match image {
        image::DynamicImage::ImageRgba8(p) => p.pixels().any(|p| p[3] != u8::MAX),
        image::DynamicImage::ImageLumaA8(p) => p.pixels().any(|p| p[1] != u8::MAX),
        image::DynamicImage::ImageRgba16(p) => p.pixels().any(|p| p[3] != u16::MAX),
        image::DynamicImage::ImageLumaA16(p) => p.pixels().any(|p| p[1] != u16::MAX),
        image::DynamicImage::ImageRgba32F(p) => p.pixels().any(|p| p[3] != 1.0),
        _ => false,
    }
}

/// Reusable buffers for [`window_min_max_pre`].
#[derive(Default)]
struct WindowMinMaxScratch {
    pre_min: Vec<u16>,
    suf_min: Vec<u16>,
    pre_max: Vec<u16>,
    suf_max: Vec<u16>,
}

/// Windowed min/max over the real labels of `row` (`u16::MAX` = empty,
/// neutral for both), window `[x - r, x + r]` clipped to the row.
fn window_min_max_real(
    row: &[u16],
    r: usize,
    mins: &mut [u16],
    maxs: &mut [u16],
    scratch: &mut WindowMinMaxScratch,
) {
    // Empty pixels count as neither: MAX is already neutral for min; map
    // them to 0 (neutral) for max.
    let as_max: Vec<u16> = row
        .iter()
        .map(|&l| if l == u16::MAX { 0 } else { l })
        .collect();
    window_min_max_pre(row, &as_max, r, mins, maxs, scratch);
}

/// van Herk/Gil-Werman sliding min of `min_src` and max of `max_src` over
/// windows `[i - r, i + r]` clipped to the slice (out-of-range = neutral
/// u16::MAX / 0): blocks of `2r + 1` with in-block prefix and suffix
/// extrema; a window spans at most two blocks.
fn window_min_max_pre(
    min_src: &[u16],
    max_src: &[u16],
    r: usize,
    mins: &mut [u16],
    maxs: &mut [u16],
    s: &mut WindowMinMaxScratch,
) {
    let n = min_src.len();
    if n == 0 {
        return;
    }
    let k = 2 * r + 1;
    // Padded index space: p = i + r, length n + 2r, neutral padding.
    let len = n + 2 * r;
    s.pre_min.clear();
    s.pre_min.resize(len, u16::MAX);
    s.suf_min.clear();
    s.suf_min.resize(len, u16::MAX);
    s.pre_max.clear();
    s.pre_max.resize(len, 0);
    s.suf_max.clear();
    s.suf_max.resize(len, 0);
    let at_min = |p: usize| {
        if p >= r && p - r < n {
            min_src[p - r]
        } else {
            u16::MAX
        }
    };
    let at_max = |p: usize| {
        if p >= r && p - r < n {
            max_src[p - r]
        } else {
            0
        }
    };
    for p in 0..len {
        let (vmin, vmax) = (at_min(p), at_max(p));
        if p % k == 0 {
            s.pre_min[p] = vmin;
            s.pre_max[p] = vmax;
        } else {
            s.pre_min[p] = s.pre_min[p - 1].min(vmin);
            s.pre_max[p] = s.pre_max[p - 1].max(vmax);
        }
    }
    for p in (0..len).rev() {
        let (vmin, vmax) = (at_min(p), at_max(p));
        if p % k == k - 1 || p == len - 1 {
            s.suf_min[p] = vmin;
            s.suf_max[p] = vmax;
        } else {
            s.suf_min[p] = s.suf_min[p + 1].min(vmin);
            s.suf_max[p] = s.suf_max[p + 1].max(vmax);
        }
    }
    // Window of output i covers padded [i, i + 2r].
    for i in 0..n {
        let (a, b) = (i, i + 2 * r);
        mins[i] = s.suf_min[a].min(s.pre_min[b]);
        maxs[i] = s.suf_max[a].max(s.pre_max[b]);
    }
}

/// Per-output-pixel memo of the seam owner query (the
/// `has_transition_near`/owner-branch `nearest_other_distance` pair that
/// every contributing image's seam weight recomputes for the same pixel).
/// Precomputed once per render; the owner-specific distance is a pure
/// function of the
/// pixel (the owner is `label_at(x, y)`), which is what makes the memo
/// sound. Entry encoding: 0 = not computed, 1 = computed with no matching
/// pixel within the radius, d+2 = computed distance d (u16: distances are
/// small in practice, but the encoding must not silently saturate — a
/// saturated entry would read back as a *smaller* distance and change the
/// transition weight).
struct SeamOwnerMemo {
    dist: Vec<u16>,
}

impl SeamOwnerMemo {
    fn new(width: u32, height: u32) -> Self {
        Self {
            dist: vec![0u16; width as usize * height as usize],
        }
    }

    /// Fill every entry the tile loop's weight helper can ever query: every
    /// in-bounds pixel with a real owner label (pixels without an owner
    /// return before touching the memo). The stored values are a pure
    /// function of the seam map, so a memo filled here up front is
    /// bit-identical to the lazy fills — this exists so the parallel tile
    /// workers can SHARE one memo (one allocation, no duplicated work)
    /// instead of each thread growing its own.
    ///
    /// Rows are filled in parallel (2026-12-09): every entry depends only on
    /// the seam map, so the row order cannot change a value.
    fn precompute(&mut self, seam: &SeamMap) {
        use rayon::prelude::*;
        let (w, h) = seam.dimensions();
        if w == 0 || h == 0 {
            return;
        }
        let (wu, hu) = (w as usize, h as usize);
        let SeamMap::LabelMap { labels, .. } = seam;
        let radius = DEFAULT_TRANSITION_RADIUS_PX as usize;
        let fill = |y: u32, x: u32, entry: &mut u16| {
            let owner = seam.label_at(x, y);
            if owner == u16::MAX {
                return;
            }
            let d = seam.nearest_other_distance(x, y, owner, DEFAULT_TRANSITION_RADIUS_PX);
            *entry = match d {
                None => 1,
                Some(d) => (d + 2).min(u16::MAX as u32) as u16,
            };
        };
        if labels.len() != wu * hu {
            self.dist[..wu * hu]
                .par_chunks_mut(wu)
                .enumerate()
                .for_each(|(y, row)| {
                    for (x, entry) in (0..w).zip(row.iter_mut()) {
                        fill(y as u32, x, entry);
                    }
                });
            return;
        }
        // 2026-12-09: every pixel the ray search can reach lies in its
        // (2r+1)^2 window, and the search only matches a real label other
        // than the owner. Where all real labels of the window are one label
        // (the owner itself), the search finds nothing: settle those pixels
        // from a separable windowed min/max of the real labels (empty
        // pixels and the canvas outside count as neither, exactly as
        // `label_at` reports them) and run the search near seams only.
        // Bands of rows run in parallel with an r-row context on each side.
        const BAND: usize = 64;
        self.dist[..wu * hu]
            .par_chunks_mut(BAND * wu)
            .enumerate()
            .for_each(|(band, out)| {
                let y0 = band * BAND;
                let rows = out.len() / wu;
                let c0 = y0.saturating_sub(radius);
                let c1 = (y0 + rows + radius).min(hu);
                // Horizontal pass over the band and its context rows
                // (van Herk/Gil-Werman windowed min/max: O(1) per pixel,
                // the same values as the direct window scan; 2026-12-10).
                let rows_c = c1 - c0;
                let mut hmin = vec![u16::MAX; rows_c * wu];
                let mut hmax = vec![0u16; rows_c * wu];
                let mut scratch = WindowMinMaxScratch::default();
                for (cy, (mins, maxs)) in hmin.chunks_mut(wu).zip(hmax.chunks_mut(wu)).enumerate() {
                    let row = &labels[(c0 + cy) * wu..(c0 + cy + 1) * wu];
                    window_min_max_real(row, radius, mins, maxs, &mut scratch);
                }
                // Vertical pass per column over the context rows, then the
                // search where the window mixes real labels.
                let mut vmin_all = vec![u16::MAX; rows * wu];
                let mut vmax_all = vec![0u16; rows * wu];
                {
                    let mut col_min = vec![u16::MAX; rows_c];
                    let mut col_max = vec![0u16; rows_c];
                    let mut out_min = vec![u16::MAX; rows_c];
                    let mut out_max = vec![0u16; rows_c];
                    for x in 0..wu {
                        for cy in 0..rows_c {
                            col_min[cy] = hmin[cy * wu + x];
                            col_max[cy] = hmax[cy * wu + x];
                        }
                        window_min_max_pre(
                            &col_min,
                            &col_max,
                            radius,
                            &mut out_min,
                            &mut out_max,
                            &mut scratch,
                        );
                        for ry in 0..rows {
                            let cy = y0 + ry - c0;
                            vmin_all[ry * wu + x] = out_min[cy];
                            vmax_all[ry * wu + x] = out_max[cy];
                        }
                    }
                }
                for (ry, row_out) in out.chunks_mut(wu).enumerate() {
                    let y = y0 + ry;
                    let vmin = &vmin_all[ry * wu..(ry + 1) * wu];
                    let vmax = &vmax_all[ry * wu..(ry + 1) * wu];
                    for (x, entry) in row_out.iter_mut().enumerate() {
                        if *entry != 0 || labels[y * wu + x] == u16::MAX {
                            continue;
                        }
                        if vmin[x] == vmax[x] {
                            *entry = 1;
                        } else {
                            fill(y as u32, x as u32, entry);
                        }
                    }
                }
            });
    }

    /// Read-only decode of a memo that [`Self::precompute`] filled. The `0`
    /// arm is unreachable for pixels the weight helper queries (in-bounds
    /// with a real owner — exactly what the precompute fills); it decodes to
    /// "no transition" so a defensive caller cannot read garbage.
    #[inline]
    fn owner_other_dist_shared(&self, w: u32, h: u32, x: u32, y: u32) -> Option<u32> {
        if x >= w || y >= h {
            return None;
        }
        let idx = (y as usize) * (w as usize) + (x as usize);
        if idx >= self.dist.len() {
            return None;
        }
        match self.dist[idx] {
            0 | 1 => None,
            d => Some(u32::from(d - 2)),
        }
    }
}

/// Mutable rows `y0..` of one work tile's warp outputs (per-image plates,
/// weights, validity, gradient donors, and the coverage mask), so bands of
/// rows can be warped in parallel.
struct WarpBand<'b> {
    y0: u32,
    rgb: Vec<&'b mut [f32]>,
    weight: Vec<&'b mut [f32]>,
    valid: Vec<&'b mut [u8]>,
    coverage: &'b mut [u8],
    donor: Vec<&'b mut [u8]>,
}

/// Split the warp outputs into row bands starting at `starts` (ascending,
/// the first 0); the last band runs to the end of the tile.
fn split_warp_bands<'b>(
    rgb: &'b mut [Vec<f32>],
    weight: &'b mut [Vec<f32>],
    valid: &'b mut [Vec<u8>],
    coverage: &'b mut [u8],
    donor: &'b mut [Vec<u8>],
    work_w: u32,
    starts: impl Iterator<Item = u32>,
) -> Vec<WarpBand<'b>> {
    fn split<'s, T>(rest: &mut [&'s mut [T]], len: usize) -> Vec<&'s mut [T]> {
        rest.iter_mut()
            .map(|slice| {
                let (head, tail) = std::mem::take(slice).split_at_mut(len);
                *slice = tail;
                head
            })
            .collect()
    }
    let w = work_w as usize;
    let mut rest_rgb: Vec<&'b mut [f32]> = rgb.iter_mut().map(|v| v.as_mut_slice()).collect();
    let mut rest_weight: Vec<&'b mut [f32]> = weight.iter_mut().map(|v| v.as_mut_slice()).collect();
    let mut rest_valid: Vec<&'b mut [u8]> = valid.iter_mut().map(|v| v.as_mut_slice()).collect();
    let mut rest_donor: Vec<&'b mut [u8]> = donor.iter_mut().map(|v| v.as_mut_slice()).collect();
    let mut rest_coverage = coverage;
    let starts: Vec<u32> = starts.collect();
    let mut bands = Vec::with_capacity(starts.len());
    for (k, &y0) in starts.iter().enumerate() {
        let rows = match starts.get(k + 1) {
            Some(&next) => (next - y0) as usize,
            None => rest_coverage.len() / w.max(1),
        };
        let take = rows * w;
        let (coverage_head, coverage_tail) = std::mem::take(&mut rest_coverage).split_at_mut(take);
        rest_coverage = coverage_tail;
        bands.push(WarpBand {
            y0,
            rgb: split(&mut rest_rgb, take * 3),
            weight: split(&mut rest_weight, take),
            valid: split(&mut rest_valid, take),
            coverage: coverage_head,
            donor: split(&mut rest_donor, take),
        });
    }
    bands
}

/// Per-pixel seam ownership weight for one image, against a PRECOMPUTED
/// [`SeamOwnerMemo`] (`SeamOwnerMemo::precompute`) shared immutably by the
/// tile workers. `transition_radius = 0` is a pure hard cut (`1.0` for the
/// owner, `0.0` for every other image) — the composite policy the
/// gradient-seam corrector requires. Any other radius cross-fades
/// owner/neighbor symmetrically, as shipped.
#[allow(clippy::too_many_arguments)]
fn seam_weight_for_output_pixel_shared(
    seam_enabled: SeamEnable,
    seam: Option<&SeamMap>,
    image_index: u16,
    x: u32,
    y: u32,
    memo: &SeamOwnerMemo,
    transition_radius: u32,
) -> f32 {
    if seam_enabled == SeamEnable::Off {
        return 1.0;
    }
    let Some(seam) = seam else {
        return 0.0;
    };
    let owner = seam.label_at(x, y);
    if owner == u16::MAX || image_index == u16::MAX {
        return f32::from(false);
    }
    if transition_radius == 0 {
        return f32::from(owner == image_index);
    }
    let (w, h) = seam.dimensions();
    match memo.owner_other_dist_shared(w, h, x, y) {
        None => f32::from(owner == image_index),
        Some(distance) => {
            if owner == image_index {
                0.5 + 0.5 * (distance as f32 / transition_radius as f32)
            } else {
                seam.nearest_label_distance(x, y, image_index, transition_radius)
                    .map(|distance| 0.5 * (1.0 - distance as f32 / transition_radius as f32))
                    .unwrap_or(0.0)
            }
        }
    }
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
    /// ([`render_quality_to_output`] family, full tile set); the RGB16 /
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
/// [`WORK_PIXELS_IN_FLIGHT`] bounds the pool by work-tile area
/// ([`render_workers_for`]). Bytes never depend on the worker count.
/// NOT read from an environment variable by design.
pub const DEFAULT_RENDER_THREADS_CAP: usize = 8;

/// Halo-expanded work-tile pixels the quality render's tile pool keeps in
/// flight at most: six 1920 px work tiles (VV-015's bright-handoff tiles,
/// where a seventh and eighth worker made the export 13% slower), which
/// leaves the usual 1536 px tiles their eight workers.
pub const WORK_PIXELS_IN_FLIGHT: u64 = 6 * 1920 * 1920;

/// Tile workers for a quality render: the caller's count clamped to
/// `1..=`[`DEFAULT_RENDER_THREADS_CAP`], then limited so that the
/// halo-expanded work tiles (`tile + 2 * halo` per edge, clamped to the
/// output) stay within [`WORK_PIXELS_IN_FLIGHT`]. Always at least one.
pub fn render_workers_for(requested: usize, tile: u32, halo: u32, out_w: u32, out_h: u32) -> usize {
    let span = |extent: u32| {
        u64::from(
            tile.max(1)
                .saturating_add(halo.saturating_mul(2))
                .min(extent)
                .max(1),
        )
    };
    let fit = usize::try_from(WORK_PIXELS_IN_FLIGHT / (span(out_w) * span(out_h)))
        .unwrap_or(usize::MAX)
        .max(1);
    requested
        .clamp(1, DEFAULT_RENDER_THREADS_CAP.max(1))
        .min(fit)
}

/// The deliberate tile-worker count for a quality render: the machine's
/// available parallelism clamped to [`DEFAULT_RENDER_THREADS_CAP`] (1 when
/// parallelism is unknown).
pub fn default_render_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(DEFAULT_RENDER_THREADS_CAP))
}

/// Committed tile edge for final renders of outputs large enough to keep
/// every tile worker busy (see [`final_render_tile_size_for`]). Each tile is warped and blended on a halo-expanded work tile
/// (`tile + 2*halo` per edge; the multiband halo alone is 256 px at the usual
/// 7 levels), so small tiles redo most of their work in the halo: at 512 the
/// work area is ~4x the committed area, at 1024 ~2.3x. Output bytes do not
/// depend on the tile size (verified 2026-12-09 on Brava, Dachterasse,
/// Slovenia, VV-004, VV-006, VV-013 and VV-015 at 512/1024, and VV-015 at
/// 1536/2048). Measured cold, M1 Pro 16 GiB: Brava 11.0 -> 8.1 s, VV-006
/// 20.2 -> 14.4 s, VV-013 15.8 -> 11.4 s, Slovenia 20.3 -> 16.9 s, VV-015
/// (832 px bright-handoff halo) 144 -> 95 s; peak RSS +0.5..2.2 GB.
pub const DEFAULT_FINAL_RENDER_TILE_SIZE: u32 = 1024;

/// Committed tile edge used when an output has too few large tiles to keep
/// the tile workers busy (the historical default).
pub const SMALL_OUTPUT_FINAL_RENDER_TILE_SIZE: u32 = 512;

/// Fewest 1024 px tiles for which [`final_render_tile_size_for`] keeps
/// [`DEFAULT_FINAL_RENDER_TILE_SIZE`]: two per worker of the six-worker
/// pool the rule was measured with (2026-12-09). Kept at twelve when the
/// worker cap rose to eight, so the tile choice did not move.
pub const LARGE_TILE_MIN_TILES: u64 = 12;

/// Default final-render tile edge for an `out_w x out_h` output:
/// [`DEFAULT_FINAL_RENDER_TILE_SIZE`] when that yields at least
/// [`LARGE_TILE_MIN_TILES`] tiles (a constant, so the choice does not
/// depend on the machine), otherwise [`SMALL_OUTPUT_FINAL_RENDER_TILE_SIZE`].
/// Small outputs gain nothing from big tiles and lose parallelism (a
/// 2149x541 render has three 1024 tiles for six workers). Output bytes do
/// not depend on the tile size.
/// A one-thread rayon pool on the calling thread: parallel iterators run
/// inside its `install` execute inline, without the shared pool.
fn inline_rayon_pool() -> Option<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .use_current_thread()
        .build()
        .ok()
}

/// Tile size for halos above this fraction (in tenths) of the default tile.
const WIDE_HALO_TENTHS: u32 = 3;
/// Tile size used for such wide-halo renders.
const WIDE_HALO_TILE_SIZE: u32 = 1536;

/// The wider tile a render with a wide low-texture/handoff halo takes when
/// the caller asked for the default tile size; `None` keeps the request.
fn wide_halo_tile_size(
    requested: u32,
    auto_end: u32,
    expanded_halo: u32,
    out_w: u32,
    out_h: u32,
) -> Option<u32> {
    (auto_end > 0
        && requested == final_render_tile_size_for(out_w, out_h)
        && requested < WIDE_HALO_TILE_SIZE
        && u64::from(expanded_halo) * 10 > u64::from(requested) * u64::from(WIDE_HALO_TENTHS))
    .then_some(WIDE_HALO_TILE_SIZE)
}

pub fn final_render_tile_size_for(out_w: u32, out_h: u32) -> u32 {
    let tile = DEFAULT_FINAL_RENDER_TILE_SIZE;
    let tiles = u64::from(out_w.div_ceil(tile)) * u64::from(out_h.div_ceil(tile));
    if tiles >= LARGE_TILE_MIN_TILES {
        tile
    } else {
        SMALL_OUTPUT_FINAL_RENDER_TILE_SIZE
    }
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

#[derive(Debug, Clone)]
pub struct QualityRenderDebug {
    pub exposure: Option<ExposureResult>,
    pub seam: Option<SeamMap>,
    pub vignette_result: Option<VignettingResult>,
    pub vignette_previews: BTreeMap<String, DynamicImage>,
}

#[derive(Debug, Default, Clone)]
pub struct GpuWarpParityDiagnostics {
    pub enabled: bool,
    pub checked: bool,
    pub tripped: bool,
    pub samples: u32,
    pub max_abs: f32,
    pub mean_abs: f64,
    pub tolerance_max_abs: f32,
    pub tolerance_mean_abs: f64,
    /// Reserved for compatibility; non-opaque sources use the CPU warp.
    pub rgb_alpha_edge_skips: u32,
}

#[derive(Debug, Default, Clone)]
pub struct GpuWarpDiagnostics {
    pub requested: bool,
    pub supported: bool,
    pub enabled: bool,
    pub used: bool,
    pub requested_device_id: Option<String>,
    pub selected_device_id: Option<String>,
    pub selected_device_name: Option<String>,
    pub selected_backend: Option<String>,
    pub vram_cap_bytes: Option<u64>,
    pub cached_inputs_bytes: u64,
    pub worst_streaming_input_bytes: u64,
    pub per_dispatch_fixed_bytes: u64,
    pub per_pixel_bytes: u64,
    pub requested_pixels: u32,
    pub max_dispatch_pixels: u32,
    pub vram_decision: Option<crate::render::GpuWarpVramBudgetDecision>,
    pub parity: Option<GpuWarpParityDiagnostics>,
    pub fallback_reason: Option<String>,
}

/// Per-stage telemetry for the GPU multiband blend stage (the blend sibling
/// of [`GpuWarpDiagnostics`]; same requested/supported/enabled/used/
/// fallback_reason contract, surfaced through
/// `QualityRenderDiagnostics.gpu_blend` -> `run_report.gpu.blend`).
///
/// Parity contract (ADR note, 2026-10-13): the CPU blend accumulates the 5x5
/// convolutions and the cross-image weighted blend in f64 and stores each
/// pyramid level as f32; WGSL has no f64, so the GPU kernels accumulate in
/// f32 with identical operand pairs and tap order. This stage is therefore
/// NOT byte-exact vs the CPU blend by design: the measured kernel residual
/// is f32-accumulation noise (~1e-6 linear, kernel goldens bar 1e-3), which
/// after the u8 encode shows up as an occasional ±1 boundary flip. The
/// end-to-end u8/SSIM bounds are measured and pinned in
/// `crates/aurastitch-core/tests/gpu_parity.rs`. The 16-bit and float render
/// inners keep the byte-exact CPU blend for exactly this reason.
#[derive(Debug, Default, Clone)]
pub struct GpuBlendDiagnostics {
    pub requested: bool,
    pub supported: bool,
    pub enabled: bool,
    pub used: bool,
    pub requested_device_id: Option<String>,
    pub selected_device_id: Option<String>,
    pub selected_device_name: Option<String>,
    pub selected_backend: Option<String>,
    /// Multiband level count the stage ran (and the GPU capacity was
    /// prepared) with. `None` for fusion-multires renders (the pinned
    /// pyramid is fixed at 3 bands; see [`Self::fusion_multires`]).
    pub multiband_levels: Option<u32>,
    /// True when the stage ran the pinned multi-res fusion operator
    /// (`aurastitch_gpu::fusion_multires`, fixed 3 bands, always
    /// score-capable) instead of the seam-multiband kernels — default
    /// fusion-recipe renders. Additive telemetry (2026-11-02).
    pub fusion_multires: bool,
    /// Max work tile (tile_size + 2*halo, clamped to the output) the GPU
    /// buffers were prepared for; real tiles are never larger.
    pub max_work_tile: Option<(u32, u32)>,
    /// Tiles blended on the GPU vs on the CPU fallback within this render.
    pub tiles_gpu: u64,
    pub tiles_cpu: u64,
    pub fallback_reason: Option<String>,
}

/// Per-stage telemetry for the GPU post-blend pixel stages — hole-fill
/// diffusion (`gpu_fill`), tonemap (`gpu_tonemap`) and ordered-Bayer dither
/// (`gpu_dither`), the siblings of [`GpuBlendDiagnostics`] — same
/// requested/supported/enabled/used/tiles/fallback_reason contract
/// (ADR-0027).
///
/// Parity contract (ADR note, 2026-10-13, kernel-library wiring wave): fill
/// diffusion and tonemap are near-exact but NOT byte-exact by design
/// (measured kernel residuals: fill ≤1.2e-7 linear across iteration counts
/// 1..=200; tonemap ~3e-7 vs the f32 CPU arithmetic across all operators;
/// kernel goldens bar 1e-3 like the warp kernel), so they are wired ONLY on
/// the quantized u8 output path — the 16-bit/float render inners keep the
/// byte-exact CPU stages, exactly like the blend stage (ADR-0027/0029).
/// Ordered-Bayer dither is byte-exact vs the CPU quantizer (strict assert in
/// the kernel gates). `tiles_cpu` counts tiles of this stage's work that ran
/// on the CPU because the stage fell back (not tiles where the stage was
/// inapplicable — no holes, tonemap off, dither off/FS); end-to-end u8 bounds
/// are measured and pinned in `crates/aurastitch-core/tests/gpu_parity.rs`.
#[derive(Debug, Default, Clone)]
pub struct GpuPixelStageDiagnostics {
    pub requested: bool,
    pub supported: bool,
    pub enabled: bool,
    pub used: bool,
    pub requested_device_id: Option<String>,
    pub selected_device_id: Option<String>,
    pub selected_device_name: Option<String>,
    pub selected_backend: Option<String>,
    /// Tiles of this stage's work dispatched on the GPU vs run on the CPU
    /// after a fallback within this render.
    pub tiles_gpu: u64,
    pub tiles_cpu: u64,
    pub fallback_reason: Option<String>,
    /// The stage's work ran inside the fused tonemap+encode+dither kernel
    /// (ADR-0029 v2) for the counted tiles, instead of this stage's separable
    /// kernel. The byte/parity contracts are per-path: the fused encode is
    /// byte-exact by construction (threshold tables), the separable path
    /// keeps its documented bounds. On the dedicated `gpu_fused` slot (see
    /// [`QualityRenderDiagnostics`]) the flag is definitionally true whenever
    /// the stage is enabled — that slot exists only for the fused kernel
    /// itself.
    pub fused: bool,
}

#[derive(Debug, Default, Clone)]
pub struct QualityRenderDiagnostics {
    pub gpu_warp: Option<GpuWarpDiagnostics>,
    pub gpu_blend: Option<GpuBlendDiagnostics>,
    pub gpu_fill: Option<GpuPixelStageDiagnostics>,
    pub gpu_tonemap: Option<GpuPixelStageDiagnostics>,
    pub gpu_dither: Option<GpuPixelStageDiagnostics>,
    /// The fused tonemap+encode+dither kernel (ADR-0029 v2) as its own stage.
    /// Recorded whenever the encode is table-eligible (ViewTransform::None +
    /// BT.709 primaries + Off/OrderedBayer8 dither), including the default
    /// render (no tonemap, dither Off) where no separable stage is applicable
    /// and this slot is the only telemetry for the GPU crop-out stage (owner
    /// decision 2026-10-14). The per-stage `fused` markers on
    /// `gpu_tonemap`/`gpu_dither` are unchanged and independent.
    pub gpu_fused: Option<GpuPixelStageDiagnostics>,
}

/// Tile identifier for ordered/partial rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RenderTileId {
    pub tx: u32,
    pub ty: u32,
}

fn maybe_downscale(img: DynamicImage, max_dim: Option<u32>) -> DynamicImage {
    let Some(max_dim) = max_dim else {
        return img;
    };
    let (w, h) = img.dimensions();
    if w <= max_dim && h <= max_dim {
        return img;
    }
    img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
}

fn default_initial_focal_px(w: u32, h: u32) -> f64 {
    (w.max(h) as f64).max(1.0) * 0.8
}

// Callers are in `#[cfg(feature = "gpu")]` blocks; unused in the default build.
#[allow(dead_code)]
fn calculate_v_rmax(cam: &CameraPose, img_w: u32, img_h: u32) -> f32 {
    let (wf, hf) = (img_w as f64, img_h as f64);
    let (cx, cy) = cam
        .lens
        .as_ref()
        .map(|p| (p.cx, p.cy))
        .unwrap_or(((wf - 1.0) * 0.5, (hf - 1.0) * 0.5));
    let r_max = ((cx.max(wf - 1.0 - cx)).powi(2) + (cy.max(hf - 1.0 - cy)).powi(2)).sqrt();
    r_max.max(1e-9) as f32
}

fn image_id_map_from_inputs(inputs: &[PathBuf]) -> BTreeMap<String, u32> {
    let mut full: BTreeMap<String, u32> = BTreeMap::new();
    let mut basenames: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for (idx, p) in inputs.iter().enumerate() {
        full.insert(p.display().to_string(), idx as u32);
        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
            basenames
                .entry(name.to_string())
                .or_default()
                .push(idx as u32);
        }
    }
    for (k, v) in basenames {
        if v.len() == 1 {
            full.insert(k, v[0]);
        }
    }
    full
}

/// Legacy canvas-size fallback for the auto multiband level count: keyed on
/// the canvas max dimension. Only used when no per-image geometry is usable
/// at a call site (see [`auto_multiband_levels`]); behavior is kept stable so
/// degenerate inputs render exactly as before.
fn auto_multiband_levels_canvas(out_w: u32, out_h: u32) -> u32 {
    let m = out_w.max(out_h).max(1);
    if m <= 512 {
        4
    } else if m <= 2048 {
        5
    } else if m <= 8192 {
        6
    } else {
        7
    }
}

/// Per-image horizontal angular width (radians) in the camera frame: the
/// image's own field of view, measured with the exact bearing model the warp
/// path uses. Pinhole (no lens) takes the closed form
/// `2*atan((w-1)/2 / focal)`; lens models are measured from the horizontal
/// center row via [`crate::lens::bearing_from_pixel`] (samples outside a
/// fisheye image circle simply do not contribute). Returns `None` when no
/// usable bearings exist (zero dimensions, invalid focal, invalid lens).
fn camera_angular_width_rad(cam: &CameraPose, img_w: u32, img_h: u32) -> Option<f64> {
    if img_w == 0 || img_h == 0 {
        return None;
    }
    match cam.lens.as_ref() {
        None => {
            let f = cam.focal_length_px;
            if !f.is_finite() || f <= 0.0 {
                return None;
            }
            let width = 2.0 * (((img_w as f64 - 1.0) * 0.5) / f).atan();
            (width.is_finite() && width > 0.0).then_some(width)
        }
        Some(lens) => {
            let cy = (img_h as f64 - 1.0) * 0.5;
            let xe = (img_w - 1) as f64;
            // 17 samples across the center row: exact edges plus an interior
            // sweep so circular fisheyes (edge pixels outside the image
            // circle) still measure close to their true extent.
            let mut min_lon = f64::INFINITY;
            let mut max_lon = f64::NEG_INFINITY;
            let mut valid = 0usize;
            for s in 0..=16u32 {
                let x = xe * (s as f64 / 16.0);
                if let Some(v) = crate::lens::bearing_from_pixel(lens, x, cy) {
                    let lon = v.x.atan2(v.z);
                    min_lon = min_lon.min(lon);
                    max_lon = max_lon.max(lon);
                    valid += 1;
                }
            }
            if valid < 2 {
                return None;
            }
            let width = max_lon - min_lon;
            (width.is_finite() && width > 0.0).then_some(width)
        }
    }
}

/// Mean per-image footprint width in output pixels: each
/// image contributes `min(canvas_px, angular_width_i / Σangular_width *
/// canvas_px)` — its angular share of the canvas width, clamped to the
/// canvas. Returns `None` when no usable widths exist.
fn mean_footprint_px_from_angular(angular_widths: &[f64], canvas_px: f64) -> Option<f64> {
    if angular_widths.is_empty() || !canvas_px.is_finite() || canvas_px <= 0.0 {
        return None;
    }
    let total: f64 = angular_widths.iter().sum();
    if !total.is_finite() || total <= 0.0 {
        return None;
    }
    let mean = angular_widths
        .iter()
        .map(|w| canvas_px.min(w / total * canvas_px))
        .sum::<f64>()
        / angular_widths.len() as f64;
    (mean.is_finite() && mean > 0.0).then_some(mean)
}

/// Multiband level count from the average per-image footprint
/// width in output pixels: the coarsest pyramid level is ~16 output pixels
/// across the average image footprint —
/// `levels = min(8, max(1, round(log2(clamp(mean_footprint_px / 16, 1, canvas_max/8)))))`.
///
/// The final 1..=8 cap bounds memory. User-supplied
/// `multiband_levels` is validated to 1..=8 in `aurastitch-project`, and the
/// planar mosaic path clamps to 8; without the same cap the per-tile halo
/// `2^(L+1)` grows with canvas size — a 2-image 60 000 px wide pano computed
/// 11 levels / a 4096 px halo, so every 256 px work tile warped and blended an
/// 8448² px work rect (~1.1 GB per image tile at 16 B/px) where the cap keeps
/// it at 2304² px (~85 MB).
fn multiband_levels_from_mean_footprint(mean_footprint_px: f64, out_w: u32, out_h: u32) -> u32 {
    let canvas_max = out_w.max(out_h).max(1) as f64;
    // Order matters: min with the canvas cap first, then the 1.0
    // floor — never `clamp`, which panics when canvas_max < 8 makes the cap
    // dip below the floor on thumbnail-sized canvases.
    let x = (mean_footprint_px / 16.0).min(canvas_max / 8.0).max(1.0);
    // `as u32` saturates; the canvas cap plus the 1..=8 clamp keep this far
    // below the halo_for_levels shift guard anyway. The max/min chain (not
    // `clamp`) also pins NaN to 1 level via `max`, matching the line above.
    #[allow(clippy::manual_clamp)] // constant bounds; NaN semantics documented
    let levels = x.log2().round().max(1.0).min(8.0);
    levels as u32
}

/// Auto multiband level count.
///
/// Prefers real per-image output-space footprint widths when the caller has
/// them (currently no call site does: warped bounds are computed during
/// framing in `panorama::compute_optimal_output` and are not retained in the
/// render inners), else measures each image's camera-frame angular width
/// ([`camera_angular_width_rad`]) and takes its share of the set's total
/// angular width as the footprint in output pixels. Falls back to the legacy
/// canvas-size heuristic ([`auto_multiband_levels_canvas`]) only when no
/// per-image geometry is usable at all (no cameras, or every image lacks a
/// valid focal/lens model).
fn auto_multiband_levels(
    cameras: &[CameraPose],
    image_sizes: &[(u32, u32)],
    out_w: u32,
    out_h: u32,
) -> u32 {
    let n = cameras.len().min(image_sizes.len());
    if n == 0 {
        return auto_multiband_levels_canvas(out_w, out_h);
    }
    let widths: Vec<f64> = (0..n)
        .filter_map(|i| camera_angular_width_rad(&cameras[i], image_sizes[i].0, image_sizes[i].1))
        .collect();
    let canvas_px = out_w.max(out_h).max(1) as f64;
    match mean_footprint_px_from_angular(&widths, canvas_px) {
        Some(mean) => multiband_levels_from_mean_footprint(mean, out_w, out_h),
        None => auto_multiband_levels_canvas(out_w, out_h),
    }
}

/// Validate that per-image masks match their image dimensions. Single shared
/// implementation used by every quality render inner (the u16/f32 inners
/// previously skipped this upfront check and only failed mid-render).
fn validate_mask_dimensions(
    masks: &BTreeMap<u32, MaskImage>,
    dims: &[(u32, u32)],
) -> Result<(), Error> {
    for (idx, (img_w, img_h)) in dims.iter().copied().enumerate() {
        if let Some(mask) = masks.get(&(idx as u32)) {
            if mask.width != img_w || mask.height != img_h {
                return Err(Error::InvalidControlPoints {
                    message: format!(
                        "mask for image {idx} has wrong dimensions: {}x{} expected {img_w}x{img_h}",
                        mask.width, mask.height
                    ),
                });
            }
        }
    }
    Ok(())
}

fn halo_for_levels(levels: u32) -> u32 {
    // Multi-band halo requirement (plan): H = 2^(L+1)
    //
    // Using the plan's pinned formula keeps per-tile working sets bounded while still ensuring
    // enough context for pyramid reconstruction near tile edges.
    let exp = (levels + 1).min(30);
    1u32.checked_shl(exp).unwrap_or(u32::MAX)
}

/// Halo for planar-mosaic multiband tiles (clamped variant of
/// [`halo_for_levels`]; the mosaic path shares the same pyramid-context
/// requirement as the quality render). Clamped so absurd level values from
/// project JSON cannot explode the work-tile size.
pub fn mosaic_halo_for_levels(levels: u32) -> u32 {
    halo_for_levels(levels.min(8))
}

fn mask_weights_or_zero(
    masks: &BTreeMap<u32, MaskImage>,
    idx: usize,
    img_w: u32,
    img_h: u32,
    x: f64,
    y: f64,
) -> Result<(f64, f64), Error> {
    if let Some(mask) = masks.get(&(idx as u32)) {
        if mask.width != img_w || mask.height != img_h {
            return Err(Error::InvalidControlPoints {
                message: format!(
                    "mask for image {idx} has wrong dimensions: {}x{} expected {img_w}x{img_h}",
                    mask.width, mask.height
                ),
            });
        }
        Ok(mask.sample_weights(x, y))
    } else {
        Ok((0.0, 0.0))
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
fn effective_zero_overlap_blend(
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

fn low_texture_feather_radius(params: &QualityRenderParams, w: u32, h: u32) -> u16 {
    // The capture-pass blend (`MultibandShadowLimit`) corrects its bright
    // handoffs before the blend instead (`capture_highlight_boost`).
    let has_smooth_area = matches!(
        params.blend,
        BlendMode::MultibandLowTexture { first_motion_row } if first_motion_row > 0
    );
    if !has_smooth_area
        || params.zero_overlap
        || params.feather_radius != 0
        || params.exposure_fusion
        || params.seam == SeamEnable::Off
    {
        return 0;
    }
    (w.min(h) / 38).clamp(6, 96) as u16
}

fn coarse_feather_radius(blend: BlendMode, w: u32, h: u32) -> u16 {
    if blend == BlendMode::MultibandCoarseFeather {
        (w.min(h) / 24).clamp(6, 128) as u16
    } else {
        0
    }
}

/// Whether the capture-pass blend corrects source highlight exposure before
/// blending (`capture_highlight_offsets` + `capture_highlight_boost`).
fn capture_highlight_boost_enabled(blend: BlendMode, params: &QualityRenderParams) -> bool {
    blend == BlendMode::MultibandShadowLimit && !params.exposure_fusion
}

/// Raise the highlights of each source with a source-wide exposure offset
/// (from `capture_highlight_offsets`) before the blend. A darker capture
/// pass then shows its smooth sky at the level of the brighter passes it
/// meets, so their seams carry no exposure step, while its shadows and dark
/// silhouettes keep their own exposure (the boost fades in from luma 0.14).
///
/// 2026-12-10: replaces the per-tile bright handoff (`correct`: sky fits,
/// silhouette evidence and highlight-confidence fields over a 448 px work
/// tile halo, ~18 s of VV-015's 27 s render). Applied per source sample, it
/// needs no tile context and its output does not depend on the tiling.
fn capture_highlight_boost(tiles: &mut [Vec<f32>], validity: &[Vec<u8>], offsets: &[f32]) {
    for ((tile, valid), &offset) in tiles.iter_mut().zip(validity).zip(offsets) {
        if offset <= 0.0 {
            continue;
        }
        for (rgb, &present) in tile.as_chunks_mut::<3>().0.iter_mut().zip(valid) {
            if present != 0 {
                crate::blend::bright_handoff::apply_highlight_offset(rgb, offset);
            }
        }
    }
}

fn capture_highlight_offsets(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    dims: &[(u32, u32)],
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    params: &QualityRenderParams,
) -> Result<Vec<f32>, Error> {
    // Use the same angular grid regardless of crop, output resolution,
    // preview patch or tile schedule.
    let Some(editor) = crate::panorama::spherical_analysis_editor(cameras, dims) else {
        return Ok(Vec::new());
    };
    let (w, h) = editor.output_size();
    let analysis = crate::deghost::DeghostParams {
        enabled: true,
        ghost_res: 760.0 / w.max(h).max(1) as f32,
        ..crate::deghost::DeghostParams::default()
    };
    let maps = crate::deghost::gather_deghost_lumas_with_decode(
        images,
        cameras,
        &editor,
        masks,
        gains,
        params.localwarp.as_ref(),
        &analysis,
        &params.viewpoint_plane_axis,
        params.color_policy.input_decode,
    )?;
    Ok(maps
        .as_ref()
        .map(crate::blend::bright_handoff::highlight_exposure_offsets)
        .unwrap_or_default())
}

fn low_texture_feather_end(
    blend: BlendMode,
    image_height: u32,
    blend_halo: u32,
    radius: u16,
) -> u32 {
    let BlendMode::MultibandLowTexture { first_motion_row } = blend else {
        return u32::MAX;
    };
    if first_motion_row == u16::MAX {
        return u32::MAX;
    }
    let row = (u64::from(first_motion_row) * u64::from(image_height.saturating_sub(1))
        / u64::from(u16::MAX)) as u32;
    // Even the coarse pyramid bands must end before the motion region.
    row.saturating_sub(blend_halo + u32::from(radius))
}

fn extend_low_texture_halo(blend_halo: u32, radius: u16) -> u32 {
    if radius == 0 {
        return blend_halo;
    }
    // Keep the work tile origin on the existing multiband pyramid lattice.
    // The contrast stencil reaches two pixels and its protection blur three.
    let phase = (blend_halo / 4).max(1);
    let align = |support: u32| support.div_ceil(phase) * phase;
    blend_halo + align(u32::from(radius) + 5)
}

/// Effective (blend, feather radius) for the gradient-seam post-corrector:
/// the composite it measures must be a hard seam cut (feather radius 0),
/// exactly the `zero_overlap` composite policy. Returns
/// `(BlendMode::Feather, 0)` with the third element set when the gradient
/// post-pass must run after the tile loop.
fn effective_gradient_seam_composite(
    blend: BlendMode,
    feather_radius: u16,
) -> (BlendMode, u16, bool) {
    if blend == BlendMode::GradientSeam {
        (BlendMode::Feather, 0, true)
    } else {
        (blend, feather_radius, false)
    }
}

/// Full-canvas staging for the gradient-seam post-pass (in-memory RGBA8
/// path only): blended center tiles are collected in linear RGB plus a
/// coverage mask, the correction field is solved once over the whole
/// canvas, and only then are the tiles tonemapped/encoded and written.
/// Memory cost ~15 bytes per output pixel on top of the normal render
/// (12 rgb + 1 coverage + 2 owner).
///
/// The `owner` map records the image that ACTUALLY supplied each staged
/// pixel's color: the seam owner where its sample is valid, otherwise the
/// ownership-fallback donor (see `gradient_ownership_fallback`). The
/// corrector's region model follows it so constraints are always measured
/// between the images whose colors really meet there — at fallback pixels
/// the seam label map names an owner whose sample does not exist, and
/// solving against that label would apply the wrong image's field to the
/// donor's color.
struct GradientSeamStaging {
    w: u32,
    /// Linear RGB, `w * h * 3`.
    rgb: Vec<f32>,
    /// Coverage per pixel (post hole-fill), `w * h`.
    coverage: Vec<u8>,
    /// Actual-source label per pixel, [`crate::blend::gradient::NONE`] where
    /// nothing was staged, `w * h`.
    owner: Vec<u16>,
}

impl GradientSeamStaging {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            rgb: vec![0.0; w as usize * h as usize * 3],
            coverage: vec![0; w as usize * h as usize],
            owner: vec![crate::blend::gradient::NONE; w as usize * h as usize],
        }
    }

    /// Store a blended work tile's center crop (linear RGBA + coverage +
    /// actual-source owner) at its output position.
    #[allow(clippy::too_many_arguments)]
    fn stage(
        &mut self,
        x0: u32,
        y0: u32,
        tw: u32,
        th: u32,
        work_w: u32,
        work_x0: u32,
        work_y0: u32,
        rgba: &[f32],
        coverage: &[u8],
        owner: &[u16],
    ) {
        let crop_x = (x0 - work_x0) as usize;
        let crop_y = (y0 - work_y0) as usize;
        let stride = work_w as usize;
        for row in 0..th as usize {
            let dst = ((y0 as usize + row) * self.w as usize + x0 as usize) * 3;
            let src = ((crop_y + row) * stride + crop_x) * 4;
            let dst_cov = (y0 as usize + row) * self.w as usize + x0 as usize;
            let src_cov = (crop_y + row) * stride + crop_x;
            let n = tw as usize;
            for col in 0..n {
                self.rgb[dst + col * 3] = rgba[src + col * 4];
                self.rgb[dst + col * 3 + 1] = rgba[src + col * 4 + 1];
                self.rgb[dst + col * 3 + 2] = rgba[src + col * 4 + 2];
                self.coverage[dst_cov + col] = coverage[src_cov + col];
                self.owner[dst_cov + col] = owner[src_cov + col];
            }
        }
    }
}

/// Gradient-seam ownership fallback (pure-ownership sampling-hole fix): for
/// every work-tile pixel, record which image actually supplies the color —
/// the highest-weighted contributor, or, when NO image carries weight there
/// (the seam owner's warp sample missed and the hard cut left the pixel with
/// nothing), the lowest-index image holding a valid donor sample. Donor
/// pixels are promoted to full weight so the feather-0 blend emits exactly
/// the donor's sample. Deterministic: the scan runs in ascending pixel order
/// with a lowest-index tie-break. Returns the per-pixel actual-source map
/// (`NONE` where nothing covers).
fn gradient_ownership_fallback(
    weight_tiles: &mut [Vec<f32>],
    donor_valid: &[Vec<u8>],
    len: usize,
) -> Vec<u16> {
    let mut owner = vec![crate::blend::gradient::NONE; len];
    for p in 0..len {
        let mut best_w = 0.0f32;
        let mut best_i = u16::MAX;
        for (i, wt) in weight_tiles.iter().enumerate() {
            let w = wt[p];
            // Strict >: an exact tie keeps the lower image index.
            if w > best_w {
                best_w = w;
                best_i = i as u16;
            }
        }
        if best_w > 0.0 {
            owner[p] = best_i;
            continue;
        }
        if let Some(i) = donor_valid
            .iter()
            .position(|v| v.get(p).copied().unwrap_or(0) != 0)
        {
            weight_tiles[i][p] = 1.0;
            owner[p] = i as u16;
        }
    }
    owner
}

/// Canonical per-pixel mask weight for blending ("red excludes, green prefers").
///
/// Red always wins over green (a fully excluded pixel stays excluded); green
/// otherwise restores the full preference weight regardless of feathering or
/// geometric weight. Only meaningful for `MaskBehavior::Transparent`; SeamOnly
/// leaves the blend weight untouched.
fn mask_adjusted_weight(
    base_weight: f32,
    exclude: f64,
    include: f64,
    behavior: MaskBehavior,
) -> f32 {
    if behavior != MaskBehavior::Transparent {
        return base_weight;
    }
    let keep = 1.0 - exclude as f32;
    keep * base_weight.max(include as f32)
}

fn encode_rgb_to_u8(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [u8; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_u8(rgb)
}

fn encode_rgb_to_u16(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [u16; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_u16(rgb)
}

/// f32 output encoding: identical tonemap + view-transform treatment as the u8/u16
/// paths so all quality variants produce consistent pixels for the same params.
fn encode_rgb_to_f32(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [f32; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_f32(rgb)
}

fn raw_detail_radius(params: &QualityRenderParams, editor: &crate::panorama::EditorState) -> u32 {
    if params.tonemap.is_none() && params.blend != BlendMode::GradientSeam {
        crate::color::local_contrast::radius(params.view_transform, editor)
    } else {
        0
    }
}

/// Reach of the RAW-detail filter around a committed pixel (0 = no filter).
fn raw_detail_support(params: &QualityRenderParams, radius: u32) -> u32 {
    if radius == 0 {
        0
    } else {
        crate::color::local_contrast::support(params.view_transform, radius)
    }
}

/// Single-pass context: the filter's support is added to the work-tile halo,
/// so each tile re-renders the composite under its whole reach. The
/// two-pass render ([`DetailComposite`]) keeps the blend halos instead.
fn raw_detail_tile_context(
    params: &QualityRenderParams,
    editor: &crate::panorama::EditorState,
    pyramid_halo: u32,
    halo: u32,
    upper_halo: u32,
) -> (u32, u32, u32) {
    let radius = raw_detail_radius(params, editor);
    // The contrast and backlight filters consume composed samples. Extend
    // their context beyond the blend halo and keep the pyramid phase aligned.
    let phase = (pyramid_halo / 4).max(1);
    let support = crate::color::local_contrast::support(params.view_transform, radius)
        .div_ceil(phase)
        * phase;
    (
        radius,
        halo.saturating_add(support),
        upper_halo.saturating_add(support),
    )
}

/// True when any Transparent-behavior mask carries green "prefer" values. The
/// GPU warp path only consumes the 8-bit red (exclude) channel, so any green
/// preference must fall back to the CPU path where the full semantics apply.
fn masks_have_green_preference(masks: &BTreeMap<u32, MaskImage>) -> bool {
    masks.values().any(|m| {
        m.values
            .as_chunks::<3>()
            .0
            .iter()
            .any(|px| px.len() >= 2 && px[1] != 0)
    })
}

#[cfg(feature = "gpu")]
struct PhaseEGpuWarp {
    sampler: aurastitch_gpu::warp::WarpSampler,
    info: aurastitch_gpu::wgpu_device::DeviceInfo,
}

#[cfg(feature = "gpu")]
impl PhaseEGpuWarp {
    fn new(preferred_device_id: Option<&str>) -> anyhow::Result<Self> {
        let (device, queue, info) = pollster::block_on(
            aurastitch_gpu::wgpu_device::request_device(preferred_device_id),
        )?;
        Ok(Self {
            sampler: aurastitch_gpu::warp::WarpSampler::new(device, queue)?,
            info,
        })
    }
}

/// GPU multiband/fusion blend stage (per-work-tile). Owns its own
/// device/queue — blend support is independent of warp support
/// (projection/mask conditions), so a shared device would couple two
/// unrelated fallback decisions. Which blender runs is decided by the
/// render's fusion recipe: the pinned multi-res fusion operator
/// (`fusion_multires`, fixed 3 bands, always score-capable) for default
/// fusion renders, the seam-multiband operator for fusion-off multiband
/// renders.
#[cfg(feature = "gpu")]
struct PhaseEGpuBlend {
    blender: PhaseEBlender,
    info: aurastitch_gpu::wgpu_device::DeviceInfo,
}

#[cfg(feature = "gpu")]
enum PhaseEBlender {
    Multiband(Box<aurastitch_gpu::blend::GpuMultiBandBlender>),
    Fusion(Box<aurastitch_gpu::fusion_multires::GpuFusionMultiResBlender>),
}

#[cfg(feature = "gpu")]
impl PhaseEGpuBlend {
    fn new(
        preferred_device_id: Option<&str>,
        n: usize,
        max_work_w: u32,
        max_work_h: u32,
        levels: u32,
        fusion_multires: bool,
    ) -> anyhow::Result<Self> {
        let (device, queue, info) = pollster::block_on(
            aurastitch_gpu::wgpu_device::request_device(preferred_device_id),
        )?;
        // Score planes: the fusion stage always prepares them (the recipe's
        // scores feed the alpha); the multiband arm never does (fusion
        // renders are refused by the gate, so a multiband blender only ever
        // sees fusion-off work).
        let blender = if fusion_multires {
            let mut b = aurastitch_gpu::fusion_multires::GpuFusionMultiResBlender::new(
                device.clone(),
                queue.clone(),
            )?;
            // The pinned pyramid is FIXED at 3 bands — the `levels` arg (the
            // blend-mode multiband level count) is meaningless for it.
            b.ensure_capacity(n, max_work_w, max_work_h)?;
            PhaseEBlender::Fusion(Box::new(b))
        } else {
            let mut b =
                aurastitch_gpu::blend::GpuMultiBandBlender::new(device.clone(), queue.clone())?;
            b.ensure_capacity(n, max_work_w, max_work_h, levels, false)?;
            PhaseEBlender::Multiband(Box::new(b))
        };
        Ok(Self { blender, info })
    }

    /// Per-tile blend dispatch (raw weights + CPU-precomputed scores +
    /// feather radius; both blenders consume the same prepared-inputs
    /// contract: scores from RAW weights, blending on SOFTENED weights).
    fn blend_tile_prepared(
        &mut self,
        inputs: &aurastitch_gpu::blend::PreparedTileInputs,
    ) -> anyhow::Result<Vec<f32>> {
        match &mut self.blender {
            PhaseEBlender::Multiband(b) => b.blend_tile_prepared(inputs),
            PhaseEBlender::Fusion(b) => b.blend_tile_prepared(inputs),
        }
    }
}

/// GPU post-blend pixel stages (u8 output path): hole-fill diffusion, tonemap
/// and ordered-Bayer dither, each mirroring its CPU reference op-for-op
/// (`aurastitch_gpu::render_kernels::*`; ADR-0026/0027 parity discipline).
///
/// Device sharing decision (ADR note, 2026-10-13): the three runners share
/// ONE device request. Unlike warp/blend — whose support conditions are
/// independent of each other (projection/mask semantics vs blend mode), the
/// reason each of those kept its own handle — these three stages key off the
/// same `params.gpu` gate and the same u8 render scope, so a single
/// `request_device` is one less adapter enumeration + device init per render
/// with no support decision coupled to it. Fallback stays per-stage: every
/// runner owns its pipelines on the shared device and its `Err` path only
/// disables that one stage for the remainder of the render (device loss is
/// the only shared failure, and it disables every GPU stage anyway).
///
/// Unlike the blend stage there is no `ensure_capacity` to pre-plan: the
/// three runners allocate their per-tile buffers per dispatch and guard the
/// dispatch shape internally (they return `Err` for over-limit tiles, which
/// routes to the CPU fallback), so the per-stage phase struct carries only
/// the runners plus the shared `DeviceInfo` for telemetry.
#[cfg(feature = "gpu")]
struct PhaseEGpuPixelStages {
    fill: Option<aurastitch_gpu::render_kernels::fill_diffuse::FillDiffusion>,
    tonemap: Option<aurastitch_gpu::render_kernels::tonemap::Tonemap>,
    dither: Option<aurastitch_gpu::render_kernels::dither_bayer::DitherBayer>,
    /// Fused tonemap+encode+dither kernel (ADR-0029 v2 fast-follow): one
    /// dispatch replaces the separable tonemap dispatch + the CPU per-pixel
    /// encode loop + the ordered-Bayer dither dispatch on this u8 path. The
    /// encode half is byte-exact by construction (inverse threshold tables,
    /// `render_kernels::encode_srgb`); the tonemap half carries the
    /// separable tonemap kernel's documented bound. Per-render gates: the
    /// encode config must be table-supported (ViewTransform::None + BT.709
    /// primaries, Off/OrderedBayer8 dither) — otherwise `None` and the
    /// separable stages run exactly as before.
    ///
    /// Owner decision, 2026-10-14: the gate no longer requires the tonemap
    /// or the ordered-Bayer stage to be configured — the fused kernel also
    /// serves the DEFAULT render (no tonemap, dither Off) as a pure
    /// encode+quantize stage (`tm_enabled=false` is the kernel's identity
    /// representation, byte-exact-pinned in the kernel gates; the table's
    /// Off row reproduces the CPU round-to-nearest byte, exhaustively
    /// sweep-proven 0-flip). The encode therefore adds zero flips to the
    /// documented ±1-of-CPU u8 envelope, which stays dominated by the warp
    /// stage's hardware-sRGB decode and the blend stage's f32 accumulation;
    /// `--gpu off` never touches this path and keeps historical bytes.
    /// Floyd–Steinberg still routes the dither stage CPU and never takes the
    /// fused path.
    fused: Option<aurastitch_gpu::render_kernels::fused_pixel::FusedPixelEncode>,
    info: aurastitch_gpu::wgpu_device::DeviceInfo,
}

#[cfg(feature = "gpu")]
impl PhaseEGpuPixelStages {
    /// Build every requested stage's runner on one shared device. A runner
    /// that fails to build records `(stage, reason)` and stays `None`
    /// (per-stage fallback) without killing the others; only a failed device
    /// request is fatal for the whole phase.
    fn new(
        preferred_device_id: Option<&str>,
        want_fill: bool,
        want_tonemap: bool,
        want_dither: bool,
        want_fused_encoding: Option<u32>,
    ) -> anyhow::Result<(Self, Vec<(&'static str, String)>)> {
        let (device, queue, info) = pollster::block_on(
            aurastitch_gpu::wgpu_device::request_device(preferred_device_id),
        )?;
        let mut stage_errors = Vec::new();
        let fill = if want_fill {
            match aurastitch_gpu::render_kernels::fill_diffuse::FillDiffusion::new(
                device.clone(),
                queue.clone(),
            ) {
                Ok(r) => Some(r),
                Err(e) => {
                    stage_errors.push(("fill", format!("{e:#}")));
                    None
                }
            }
        } else {
            None
        };
        let tonemap = if want_tonemap {
            match aurastitch_gpu::render_kernels::tonemap::Tonemap::new(
                device.clone(),
                queue.clone(),
            ) {
                Ok(r) => Some(r),
                Err(e) => {
                    stage_errors.push(("tonemap", format!("{e:#}")));
                    None
                }
            }
        } else {
            None
        };
        let dither = if want_dither {
            match aurastitch_gpu::render_kernels::dither_bayer::DitherBayer::new(
                device.clone(),
                queue.clone(),
            ) {
                Ok(r) => Some(r),
                Err(e) => {
                    stage_errors.push(("dither", format!("{e:#}")));
                    None
                }
            }
        } else {
            None
        };
        let fused = match want_fused_encoding {
            Some(encoding) => {
                match aurastitch_gpu::render_kernels::fused_pixel::FusedPixelEncode::new(
                    device.clone(),
                    queue.clone(),
                    encoding,
                ) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        stage_errors.push(("fused", format!("{e:#}")));
                        None
                    }
                }
            }
            None => None,
        };
        Ok((
            Self {
                fill,
                tonemap,
                dither,
                fused,
                info,
            },
            stage_errors,
        ))
    }
}

/// Map the (already-sanitized, see below) CPU tonemap config plus the
/// application mode to the kernel's C-layout parameter block. Sanitization
/// stays on the CPU (`ToneMapParams::sanitized()`), matching the CPU call
/// site which sanitizes per call inside `apply_tonemap_to_pixel_with_mode`.
#[cfg(feature = "gpu")]
fn tonemap_params_gpu(
    tm: &crate::hdr::ToneMapParams,
    mode: crate::hdr::ToneMapApplicationMode,
) -> aurastitch_gpu::render_kernels::tonemap::TonemapParamsGpu {
    use aurastitch_gpu::render_kernels::tonemap as tk;
    let operator = match tm.operator {
        crate::hdr::ToneMapOperator::Classic => tk::OPERATOR_CLASSIC,
        crate::hdr::ToneMapOperator::ExtendedReinhard => tk::OPERATOR_EXTENDED_REINHARD,
        crate::hdr::ToneMapOperator::FilmicHable => tk::OPERATOR_FILMIC_HABLE,
    };
    let mode_u32 = match mode {
        crate::hdr::ToneMapApplicationMode::Full => tk::MODE_FULL,
        crate::hdr::ToneMapApplicationMode::ExposureOnly => tk::MODE_EXPOSURE_ONLY,
    };
    tk::TonemapParamsGpu {
        exposure: tm.exposure,
        contrast: tm.contrast,
        saturation: tm.saturation,
        gamma: tm.gamma,
        white_point: tm.white_point,
        operator,
        mode: mode_u32,
        // Filled in by Tonemap::apply from the buffer length / dispatch shape.
        pixel_count: 0,
        dispatch_stride: 0,
        _pad0: 0,
        _pad1: 0,
        _pad2: 0,
    }
}

#[cfg(feature = "gpu")]
fn camera_lens_to_gpu(
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
) -> Option<aurastitch_gpu::warp::LensRadtanParamsF32> {
    if let Some(p) = cam.lens.as_ref() {
        let fx = p.fx as f32;
        let fy = p.fy as f32;
        if !(fx.is_finite() && fy.is_finite() && fx > 0.0 && fy > 0.0) {
            return None;
        }
        // Both input lens models are kernel-native (ADR-0022/0023): the
        // fisheye branch mirrors `project_bearing_to_pixel_fisheye` (image
        // circle cull at `fov_theta_max`), the legacy branch is the unchanged
        // pinhole+radtan path. A future model without a kernel port must
        // return None here so the whole-render CPU fallback stays the
        // correctness contract (never a silently wrong sampling).
        let (lens_model, fov_theta_max) = match p.kind {
            crate::lens::LensModelKind::PinholeRadtan => {
                (aurastitch_gpu::warp::LENS_MODEL_PINHOLE_RADTAN, 0.0)
            }
            crate::lens::LensModelKind::FisheyeEquidistant => (
                aurastitch_gpu::warp::LENS_MODEL_FISHEYE_EQUIDISTANT,
                p.fisheye.theta_max_rad() as f32,
            ),
        };
        return Some(aurastitch_gpu::warp::LensRadtanParamsF32 {
            fx,
            fy,
            cx: p.cx as f32,
            cy: p.cy as f32,
            k1: p.k1 as f32,
            k2: p.k2 as f32,
            k3: p.k3 as f32,
            p1: p.p1 as f32,
            p2: p.p2 as f32,
            lens_model,
            fov_theta_max,
            fisheye_factor: p.fisheye.fisheye_factor as f32,
        });
    }

    let f = cam.focal_length_px as f32;
    if !(f.is_finite() && f > 0.0) {
        return None;
    }
    let cx = (img_w.max(2) as f32 - 1.0) * 0.5;
    let cy = (img_h.max(2) as f32 - 1.0) * 0.5;
    Some(aurastitch_gpu::warp::LensRadtanParamsF32 {
        fx: f,
        fy: f,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        lens_model: aurastitch_gpu::warp::LENS_MODEL_PINHOLE_RADTAN,
        fov_theta_max: 0.0,
        fisheye_factor: 0.0,
    })
}

/// The warp kernel's effective hardware bilinear position, in CPU-reference
/// texel coordinates. Since the center-sampling convention fix
/// (`warp_sample.wgsl` feeds the sampler `uv = (sx + 0.5)/dim`; ADR-0026
/// residual removed 2026-10-13), WebGPU linear filtering samples texel-space
/// position `uv·dim − 0.5 = sx` — exactly the CPU reference convention
/// (`render::warp::sample_bilinear_rgba8`, texel i centered at i), so this is
/// the identity. The kernel's bounds cull (`sx ∈ [0, dim−1]`, matching the
/// CPU) means clamp-to-edge is never engaged; the clamps below are kept as an
/// explicit no-op restatement of that equivalence so the runtime parity gate
/// continues to compare lens math (projection, culls, gain, decode) at the
/// position the kernel actually samples. Tolerances (2e-3/5e-4) are retained
/// as a safety net; with conventions matched the measured residual is
/// f32-arithmetic noise, far below them.
#[cfg(feature = "gpu")]
fn gpu_kernel_bilinear_pos(sx: f64, sy: f64, img_w: u32, img_h: u32) -> (f64, f64) {
    let wf = img_w.max(2) as f64;
    let hf = img_h.max(2) as f64;
    let qx = sx.clamp(0.0, wf - 1.0);
    let qy = sy.clamp(0.0, hf - 1.0);
    (qx, qy)
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        None,
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_with_diagnostics(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    diagnostics: &mut QualityRenderDiagnostics,
    tile_progress: Option<&mut dyn FnMut(usize, usize)>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        None,
        None,
        None,
        true,
        Some(diagnostics),
        tile_progress,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_filtered(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        Some(tile_filter),
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_filtered_with_diagnostics(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
    diagnostics: &mut QualityRenderDiagnostics,
    tile_progress: Option<&mut dyn FnMut(usize, usize)>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        Some(tile_filter),
        None,
        None,
        true,
        Some(diagnostics),
        tile_progress,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

/// Render a subset of tiles in the provided order, with optional cancellation.
///
/// If `init_output` is true, the output is initialized. If false, the output must already be
/// initialized and match the editor output size; only the requested tiles are updated.
#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_ordered_tiles_with_cancel(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tiles: &[RenderTileId],
    cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    init_output: bool,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        None,
        Some(tiles),
        cancel,
        init_output,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

/// [`render_quality_to_output_ordered_tiles_with_cancel`] plus the GPU/CPU
/// diagnostics sink (the preview tier's ROI-ordered path): identical pixels,
/// but the caller can observe the requested/used/fallback telemetry the same
/// way the whole-output diagnostics variants report it.
///
/// Takes the hole-area eligibility source explicitly: the preview tier passes
/// [`crate::fill::area::HoleAreaSource::ReachOnly`] (a full-canvas analysis
/// pass per viewport update would defeat the region limit — documented
/// preview divergence); whole-output callers use
/// [`crate::fill::area::HoleAreaSource::Auto`].
#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tiles: &[RenderTileId],
    cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    init_output: bool,
    diagnostics: &mut QualityRenderDiagnostics,
    tile_progress: Option<&mut dyn FnMut(usize, usize)>,
    hole_area: crate::fill::area::HoleAreaSource<'_>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        None,
        Some(tiles),
        cancel,
        init_output,
        Some(diagnostics),
        tile_progress,
        hole_area,
    )
}

/// Shared gate condition of the hole-area analysis: identical
/// in every render inner and in
/// [`compute_hole_area_staging_with_cancel`], so the analysis provably
/// activates for exactly the same parameter set everywhere.
fn hole_area_gate_active(params: &QualityRenderParams) -> bool {
    params.hole_fill.mode == crate::fill::HoleFillMode::Diffuse
        && params.hole_fill.max_area > 0
        && params.hole_fill.max_area < u32::MAX
}

/// Run the full-canvas hole-area analysis pass STANDALONE:
/// the schedule-ordered coverage-only pass over ALL chunks plus the bounded
/// classification — exactly the machinery the render inners use for their
/// in-render `Auto` analysis, so a caller (e.g. the preview tier) can cache
/// a staging that provably agrees with the final render's eligibility.
///
/// - The pass renders each work tile with [`crate::render::NullTiledOutput`]
///   in `Record` mode (coverage final right after sampling; nothing is
///   committed) and then classifies under `params.hole_fill.max_area`.
/// - `cancel` is threaded to BOTH the per-chunk render loop AND the
///   classification (which polls between components, per BFS wavefront and
///   during verdict assignment). Cancellation propagates as
///   [`Error::Cancelled`]; a cancelled staging is reset by the classifier
///   and never published.
/// - [`crate::fill::area::HoleAreaAnalysis::GateInactive`] is returned when
///   the area gate is inactive for these params (fill off, `max_area == 0`,
///   or `u32::MAX`) — callers fall back to
///   [`crate::fill::area::HoleAreaSource::ReachOnly`].
/// - `exposure`/`seam`/`vignetting` are the caller's blend inputs: the
///   seam weights feed the coverage convention (a zero-weight sample is not
///   a coverage donor), so the staging is a function of the SAME inputs the
///   render consults — pass what the paired render would pass.
#[allow(clippy::too_many_arguments)]
pub fn compute_hole_area_staging_with_cancel(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> Result<crate::fill::area::HoleAreaAnalysis, Error> {
    if !hole_area_gate_active(params) {
        return Ok(crate::fill::area::HoleAreaAnalysis::GateInactive);
    }
    let (out_w, out_h) = editor.output_size();
    let mut staging = crate::fill::area::HoleAreaStaging::try_new(out_w, out_h).map_err(|e| {
        Error::InvalidControlPoints {
            message: format!("hole-area staging: {e}"),
        }
    })?;
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(&mut crate::render::NullTiledOutput),
        exposure,
        seam,
        vignetting,
        None,
        None,
        cancel,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Record(&mut staging),
    )?;
    staging
        .classify_with_cancel(
            params.hole_fill.max_area,
            cancel.map(|c| c as &dyn Fn() -> bool),
        )
        .map_err(|_| Error::Cancelled)?;
    Ok(crate::fill::area::HoleAreaAnalysis::Staged(staging))
}

/// Per-render GPU warp precomputation (lens/gain/vignette packs for the
/// sampler uploads). Moved to module scope (2026-12-03 render-speed work) so
/// the per-tile bundle (`GpuTileBundle`) can reference it.
#[cfg(feature = "gpu")]
struct GpuWarpPrecomp {
    input_decode: aurastitch_gpu::warp::InputDecode,
    use_feather: bool,
    lens: Vec<aurastitch_gpu::warp::LensRadtanParamsF32>,
    r_cw: Vec<[[f32; 3]; 3]>,
    gain: Vec<SampleGain>,
    vig: Vec<([f32; 3], f32, f32, u32)>,
}

/// The per-render mutable GPU state the tile body touches. Both tile drivers
/// share it behind one mutex (`GpuShared`); the tile body locks it only
/// around each GPU stage, so CPU work stays parallel. `failed` records any
/// GPU stage failure: the worker pool then re-renders every tile on the CPU
/// so no output depends on which tiles ran before the failure (ADR-0038
/// addendum 2026-12-07); the sequential loop keeps its historical per-tile
/// fallback.
#[cfg(feature = "gpu")]
struct GpuTileBundle<'a, 'd> {
    warp: &'a mut Option<PhaseEGpuWarp>,
    precomp: &'a mut Option<GpuWarpPrecomp>,
    cached_inputs: &'a mut Option<Vec<aurastitch_gpu::warp::WarpInput>>,
    masks_u8: &'a mut Vec<(u32, u32, Vec<u8>)>,
    max_dispatch_pixels: u32,
    blend: &'a mut Option<PhaseEGpuBlend>,
    pixel: &'a mut Option<PhaseEGpuPixelStages>,
    parity_checked: &'a mut bool,
    rgba: &'a Option<Vec<image::RgbaImage>>,
    diag: &'a mut Option<&'d mut QualityRenderDiagnostics>,
    /// Copied `fused_applicable` flag for the fused encode gate.
    fused_applicable: bool,
    /// Set when any GPU stage fails on a tile (see the struct docs).
    failed: bool,
}

/// After a GPU stage failed inside the worker pool every tile is rendered
/// again on the CPU (ADR-0038 addendum 2026-12-07): the per-tile GPU
/// counters of the abandoned pass no longer describe the output, so they are
/// cleared (the fallback reasons stay and a pool-rerun note is added).
#[cfg(feature = "gpu")]
fn reset_gpu_tile_counters_for_cpu_rerun(d: &mut QualityRenderDiagnostics) {
    const NOTE: &str =
        "a gpu stage failed during the parallel render; every tile was rendered again on the CPU";
    if let Some(w) = d.gpu_warp.as_mut() {
        w.used = false;
        w.fallback_reason.get_or_insert_with(|| NOTE.to_string());
    }
    if let Some(b) = d.gpu_blend.as_mut() {
        b.used = false;
        b.tiles_gpu = 0;
        b.tiles_cpu = 0;
        b.fallback_reason.get_or_insert_with(|| NOTE.to_string());
    }
    for stage in [
        d.gpu_fill.as_mut(),
        d.gpu_tonemap.as_mut(),
        d.gpu_dither.as_mut(),
        d.gpu_fused.as_mut(),
    ]
    .into_iter()
    .flatten()
    {
        stage.used = false;
        stage.tiles_gpu = 0;
        stage.tiles_cpu = 0;
        stage.fused = false;
        stage
            .fallback_reason
            .get_or_insert_with(|| NOTE.to_string());
    }
}

#[cfg(feature = "gpu")]
type GpuShared<'a, 'd> = std::sync::Mutex<GpuTileBundle<'a, 'd>>;

#[cfg(feature = "gpu")]
fn lock_gpu<'m, 'a, 'd>(
    shared: Option<&'m GpuShared<'a, 'd>>,
) -> Option<std::sync::MutexGuard<'m, GpuTileBundle<'a, 'd>>> {
    shared.map(|m| m.lock().expect("gpu tile state mutex poisoned"))
}

#[cfg(not(feature = "gpu"))]
struct GpuTileBundle;

/// The quality render's output target. One driver and one tile body serve
/// every output depth: the 8-bit path owns the GPU blend/pixel stages, the
/// gradient-seam post-pass and the hole-area analysis; the 16-bit and float
/// outputs share everything up to the final per-tile tonemap/encode/write
/// (GPU warp on 16-bit only, as before the merge).
pub(crate) enum QualityOutput<'o> {
    Rgba8(&'o mut dyn TiledOutput),
    Rgb16(&'o mut dyn crate::render::TiledOutputRgb16),
    RgbF32(&'o mut dyn crate::render::TiledOutputRgbF32),
}

impl QualityOutput<'_> {
    fn is_wide(&self) -> bool {
        !matches!(self, Self::Rgba8(_))
    }

    fn init(&mut self, w: u32, h: u32) -> Result<(), crate::render::TiledOutputError> {
        match self {
            Self::Rgba8(o) => o.init(w, h),
            Self::Rgb16(o) => o.init(w, h),
            Self::RgbF32(o) => o.init(w, h),
        }
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        match self {
            Self::Rgba8(o) => o.dimensions(),
            Self::Rgb16(o) => o.dimensions(),
            Self::RgbF32(o) => o.dimensions(),
        }
    }

    fn write_tile_rgba8(
        &mut self,
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        data: &[u8],
    ) -> Result<(), crate::render::TiledOutputError> {
        match self {
            Self::Rgba8(o) => o.write_tile_rgba8(x0, y0, w, h, data),
            _ => unreachable!("8-bit tile written to a wide-precision output"),
        }
    }

    /// Tonemap + encode + write the center crop of a linear RGBA work tile
    /// for the 16-bit / float outputs (the 8-bit tail lives in the tile body:
    /// it carries the GPU fused encode and the dither stages). The tonemap
    /// stays CPU here: these outputs have no byte encode to absorb the GPU
    /// kernel's transcendental residual, so their goldens stay exact.
    #[allow(clippy::too_many_arguments)]
    fn write_wide_tile(
        &mut self,
        params: &QualityRenderParams,
        output_view: crate::color::ViewTransform,
        rgba: &[f32],
        work_w: u32,
        crop_x: usize,
        crop_y: usize,
        x0: u32,
        y0: u32,
        tw: u32,
        th: u32,
    ) -> Result<(), Error> {
        let pixel = |row: usize, col: usize| {
            let si = ((crop_y + row) * (work_w as usize) + crop_x + col) * 4;
            let mut rgb = [rgba[si], rgba[si + 1], rgba[si + 2]];
            if let Some(tm) = &params.tonemap {
                rgb = crate::hdr::apply_tonemap_to_pixel_with_mode(rgb, tm, params.tonemap_mode);
            }
            rgb
        };
        let px = (tw as usize) * (th as usize);
        match self {
            Self::Rgba8(_) => unreachable!("wide tile written to an 8-bit output"),
            Self::Rgb16(o) => {
                let mut out_tile = vec![0u16; px * 3];
                for row in 0..th as usize {
                    for col in 0..tw as usize {
                        let c =
                            encode_rgb_to_u16(pixel(row, col), params.color_policy, output_view);
                        let di = (row * (tw as usize) + col) * 3;
                        out_tile[di..di + 3].copy_from_slice(&c);
                    }
                }
                o.write_tile_rgb16(x0, y0, tw, th, &out_tile)
            }
            Self::RgbF32(o) => {
                let mut out_tile = vec![0.0f32; px * 3];
                for row in 0..th as usize {
                    for col in 0..tw as usize {
                        let c =
                            encode_rgb_to_f32(pixel(row, col), params.color_policy, output_view);
                        let di = (row * (tw as usize) + col) * 3;
                        out_tile[di..di + 3].copy_from_slice(&c);
                    }
                }
                o.write_tile_rgb_f32(x0, y0, tw, th, &out_tile)
            }
        }
        .map_err(map_tiled_output_error)
    }
}

/// The per-render gradient-seam staging shared behind one mutex by parallel
/// tile workers (`staged` is the per-chunk completion flags the post-pass
/// checks). Tiles write disjoint center crops; only the mutex ordering of
/// the short copies differs from the sequential loop.
struct GradientTileShared<'a> {
    staging: &'a mut GradientSeamStaging,
    staged: &'a mut Option<Vec<bool>>,
}

/// Two-pass RAW-detail render (the local-contrast view transform). Pass A
/// renders every needed tile with the blend halos only and stores the
/// committed crop of its linear composite here; pass B assembles each output
/// tile plus the filter's support from the stored neighbours, then runs the
/// filter, encode and write. The single-pass form re-rendered (warp, sample,
/// blend) the whole support around every tile: ~6x the committed area on
/// RAW sets.
struct DetailComposite {
    tiles: Vec<std::sync::Mutex<Option<ComposedTile>>>,
}

/// A work window and the committed crop inside it.
#[derive(Clone, Copy)]
struct TileWindow {
    work_w: u32,
    work_h: u32,
    crop_x: u32,
    crop_y: u32,
    x0: u32,
    y0: u32,
    tw: u32,
    th: u32,
}

/// One tile's committed composite (tile-sized, row-major).
struct ComposedTile {
    rgba: Vec<f32>,
    coverage: Vec<u8>,
}

/// Peak bytes the two-pass store may hold; larger renders keep the
/// single-pass form (its memory does not grow with the canvas).
const DETAIL_COMPOSITE_BUDGET_BYTES: u64 = 2 << 30;

#[cfg(test)]
thread_local! {
    /// Tests: force the single-pass form to compare it with the two-pass one.
    static DETAIL_FORCE_SINGLE_PASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn detail_composite_budget() -> u64 {
    #[cfg(test)]
    if DETAIL_FORCE_SINGLE_PASS.with(std::cell::Cell::get) {
        return 0;
    }
    DETAIL_COMPOSITE_BUDGET_BYTES
}

/// Bytes per stored composite pixel: RGBA f32, coverage, sky-edge field.
const DETAIL_COMPOSITE_PIXEL_BYTES: u64 = 16 + 1 + 4;

/// Tiles pass A must render: every tile within the filter's reach of a
/// tile pass B writes. Tile rectangles are the fixed `tile`-grid cells, so
/// this needs no schedule (the schedule depends on the halo).
fn detail_pass_a_tiles(
    out_w: u32,
    out_h: u32,
    tile: u32,
    support: u32,
    writes: impl Fn(u32, u32) -> bool,
) -> Vec<bool> {
    let tiles_x = out_w.div_ceil(tile).max(1);
    let tiles_y = out_h.div_ceil(tile).max(1);
    let reach = support.div_ceil(tile);
    let mut needed = vec![false; (tiles_x * tiles_y) as usize];
    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            if !writes(tx, ty) {
                continue;
            }
            for ny in ty.saturating_sub(reach)..(ty + reach + 1).min(tiles_y) {
                for nx in tx.saturating_sub(reach)..(tx + reach + 1).min(tiles_x) {
                    needed[(ny * tiles_x + nx) as usize] = true;
                }
            }
        }
    }
    needed
}

/// Copy a tile's committed crop of the composite into the two-pass store.
#[allow(clippy::too_many_arguments)]
fn store_composed_tile(
    store: &DetailComposite,
    index: usize,
    rgba: &[f32],
    coverage: &[u8],
    work_w: u32,
    crop_x: u32,
    crop_y: u32,
    tw: u32,
    th: u32,
) {
    let (ww, cx, cy, tw, th) = (
        work_w as usize,
        crop_x as usize,
        crop_y as usize,
        tw as usize,
        th as usize,
    );
    let rows = || (0..th).map(|r| (cy + r) * ww + cx);
    let tile = ComposedTile {
        rgba: rows()
            .flat_map(|p| rgba[p * 4..(p + tw) * 4].iter().copied())
            .collect(),
        coverage: rows()
            .flat_map(|p| coverage[p..p + tw].iter().copied())
            .collect(),
    };
    *store.tiles[index]
        .lock()
        .expect("detail composite mutex poisoned") = Some(tile);
}

/// Pass B work units: each complete 2x2 block of written tiles shares one
/// filter window (the support around a 2048 px block costs ~1.7x less per
/// pixel than around four 1024 px tiles); tiles of partial blocks (edge
/// remainders keep their blocks, but tile subsets and resumes may not) run
/// alone, so pass B never reads composite pass A did not render.
fn detail_pass_b_units(
    writes: &[RenderTileId],
    tiles_x: u32,
    tiles_y: u32,
) -> Vec<Vec<RenderTileId>> {
    let block = |t: &RenderTileId| (t.tx / 2, t.ty / 2);
    let mut members: BTreeMap<(u32, u32), Vec<RenderTileId>> = BTreeMap::new();
    for tid in writes {
        members.entry(block(tid)).or_default().push(*tid);
    }
    let mut units = Vec::with_capacity(writes.len());
    let mut seen = std::collections::BTreeSet::new();
    for tid in writes {
        let key = block(tid);
        let cells =
            tiles_x.saturating_sub(2 * key.0).min(2) * tiles_y.saturating_sub(2 * key.1).min(2);
        let group = &members[&key];
        if group.len() as u32 == cells {
            if seen.insert(key) {
                units.push(group.clone());
            }
        } else {
            units.push(vec![*tid]);
        }
    }
    units
}

/// Pass B input for one output tile: the stored composite over the tile
/// plus `support` on each side (clamped to the canvas).
fn assemble_detail_window(
    store: &DetailComposite,
    out_w: u32,
    out_h: u32,
    tile: u32,
    chunk: &crate::render::RenderChunk,
    support: u32,
) -> Result<(ComposedTile, TileWindow), Error> {
    let rect = [chunk.tile_x0, chunk.tile_y0, chunk.tile_w, chunk.tile_h];
    assemble_detail_rect(store, out_w, out_h, tile, rect, support)
}

/// [`assemble_detail_window`] over a rectangle `[x0, y0, w, h]` of whole
/// tiles; the returned window's crop is that rectangle.
fn assemble_detail_rect(
    store: &DetailComposite,
    out_w: u32,
    out_h: u32,
    tile: u32,
    [x0, y0, rw, rh]: [u32; 4],
    support: u32,
) -> Result<(ComposedTile, TileWindow), Error> {
    let wx0 = x0.saturating_sub(support);
    let wy0 = y0.saturating_sub(support);
    let wx1 = (x0 + rw + support).min(out_w);
    let wy1 = (y0 + rh + support).min(out_h);
    let (ww, wh) = ((wx1 - wx0) as usize, (wy1 - wy0) as usize);
    let mut rgba = vec![0.0f32; ww * wh * 4];
    let mut coverage = vec![0u8; ww * wh];
    let tiles_x = out_w.div_ceil(tile).max(1);
    for ty in wy0 / tile..wy1.div_ceil(tile) {
        for tx in wx0 / tile..wx1.div_ceil(tile) {
            let guard = store.tiles[(ty * tiles_x + tx) as usize]
                .lock()
                .expect("detail composite mutex poisoned");
            let Some(t) = guard.as_ref() else {
                return Err(Error::InvalidControlPoints {
                    message: format!("raw detail pass: composite tile ({tx},{ty}) missing"),
                });
            };
            let (tx0, ty0) = (tx * tile, ty * tile);
            let tw = tile.min(out_w - tx0) as usize;
            let th = tile.min(out_h - ty0);
            for y in ty0.max(wy0)..(ty0 + th).min(wy1) {
                let xa = tx0.max(wx0);
                let xb = (tx0 + tw as u32).min(wx1);
                let src = (y - ty0) as usize * tw + (xa - tx0) as usize;
                let dst = (y - wy0) as usize * ww + (xa - wx0) as usize;
                let len = (xb - xa) as usize;
                rgba[dst * 4..(dst + len) * 4].copy_from_slice(&t.rgba[src * 4..(src + len) * 4]);
                coverage[dst..dst + len].copy_from_slice(&t.coverage[src..src + len]);
            }
        }
    }
    let win = TileWindow {
        work_w: ww as u32,
        work_h: wh as u32,
        crop_x: x0 - wx0,
        crop_y: y0 - wy0,
        x0,
        y0,
        tw: rw,
        th: rh,
    };
    Ok((ComposedTile { rgba, coverage }, win))
}

/// Immutable per-render inputs of one quality-render work tile. Built once
/// before the tile loop; every field is shared read-only by the tile
/// workers. The per-tile seam-weight memo is PRECOMPUTED before the loop
/// (`SeamOwnerMemo::precompute`) so it can be shared immutably.
struct TileLoopCtx<'a> {
    params: &'a QualityRenderParams,
    editor: &'a crate::panorama::EditorState,
    masks: &'a BTreeMap<u32, MaskImage>,
    cameras: &'a [CameraPose],
    rots: &'a [nalgebra::Matrix3<f64>],
    dims: &'a [(u32, u32)],
    gains: &'a [ImageGain],
    sources: &'a [crate::sample::SampleImage<'a>],
    vignetting: Option<&'a VignettingResult>,
    seam: Option<&'a SeamMap>,
    seam_memo: &'a SeamOwnerMemo,
    /// Where each image can influence the blend; `None` = everywhere.
    seam_reach: Option<&'a crate::render::seam_reach::SeamReach>,
    /// Bends that bring the frames of a seam together; `None` = none.
    seam_align: Option<&'a crate::render::seam_align::SeamAlign>,
    blend_priority_factors: Option<&'a [f32]>,
    effective_seam: SeamEnable,
    effective_blend: BlendMode,
    gradient_post: bool,
    n: usize,
    out_w: u32,
    out_h: u32,
    tiles_x: u32,
    feather_radius: u16,
    auto_feather: u16,
    auto_end: u32,
    highlight_offsets: &'a [f32],
    raw_detail_radius: u32,
    detail_store: Option<&'a DetailComposite>,
    legacy_view: bool,
    has_localwarp: bool,
    rot_inv: nalgebra::Matrix3<f64>,
    default_axis: crate::parallax::PlaneAxis,
    depth_hints: Option<&'a crate::parallax::DepthHintAxisMap>,
    parallax_px: Option<&'a crate::parallax::ParallaxSettingsV1>,
    hole_area: &'a crate::fill::area::HoleAreaSource<'a>,
    blender: &'a dyn crate::blend::Blender,
    external_layers_ref: Option<&'a BTreeMap<String, crate::patch::ExternalLayerImage>>,
}

#[allow(clippy::too_many_arguments)]
fn render_quality_to_output_inner(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    mut output: QualityOutput<'_>,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
    tile_order: Option<&[RenderTileId]>,
    cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    init_output: bool,
    mut diagnostics: Option<&mut QualityRenderDiagnostics>,
    // Observation only: (tiles completed, tiles scheduled) reported between
    // chunk iterations. Never influences render output or ordering.
    mut tile_progress: Option<&mut dyn FnMut(usize, usize)>,
    // Hole-area eligibility source (fill/area.rs). The u8 inner is the
    // analysis host: `Auto` runs the coverage-only analysis pass here (this
    // same function in `Record` mode) when the area gate is active; the
    // wide-precision inners delegate their `Auto` to this function.
    hole_area: crate::fill::area::HoleAreaSource<'_>,
) -> Result<(), Error> {
    let wide = output.is_wide();
    if images.is_empty() || cameras.is_empty() {
        return Err(Error::InvalidControlPoints {
            message: "need at least one image and camera".to_string(),
        });
    }
    let (seam_w, seam_h) = seam.map(|s| s.dimensions()).unwrap_or((0, 0));
    let mut seam_memo = SeamOwnerMemo::new(seam_w, seam_h);
    let parallax_px: Option<&crate::parallax::ParallaxSettingsV1> =
        params.parallax.enabled().then_some(&params.parallax);
    if images.len() != cameras.len() {
        return Err(Error::InvalidControlPoints {
            message: format!(
                "images/cameras length mismatch: {} vs {}",
                images.len(),
                cameras.len()
            ),
        });
    }
    let (out_w, out_h) = editor.output_size();
    if out_w == 0 || out_h == 0 {
        return Err(Error::InvalidControlPoints {
            message: "output size must be non-zero".to_string(),
        });
    }

    // Hole-area eligibility (fill/area.rs): the area rule is a full-canvas
    // property, so `Auto` runs the schedule-ordered analysis pass through
    // the shared standalone helper (`compute_hole_area_staging_with_cancel`
    // — this same function in `Record` mode over ALL chunks (subsets/
    // filters ignored), then the bounded classification with the cancellation
    // callback threaded through both the per-chunk loop and the classifier).
    // The staging is recomputed deterministically every render, which keeps
    // interrupted/resumed renders consistent without checkpoint schema
    // changes. `max_area == 0` disables filling entirely and `u32::MAX`
    // disables the area limit, so both skip the analysis pass.
    let analysis_staging: crate::fill::area::HoleAreaStaging;
    let (hole_area_resolved, hole_area_recorder) = match hole_area {
        crate::fill::area::HoleAreaSource::Auto if hole_area_gate_active(params) => {
            match compute_hole_area_staging_with_cancel(
                images, cameras, editor, masks, params, exposure, seam, vignetting, cancel,
            )? {
                crate::fill::area::HoleAreaAnalysis::Staged(staging) => {
                    analysis_staging = staging;
                    (
                        crate::fill::area::HoleAreaSource::Staged(&analysis_staging),
                        None,
                    )
                }
                crate::fill::area::HoleAreaAnalysis::GateInactive => {
                    // Unreachable: this branch is gated on the same
                    // condition the helper checks; treat as reach-only.
                    (crate::fill::area::HoleAreaSource::ReachOnly, None)
                }
            }
        }
        crate::fill::area::HoleAreaSource::Auto => {
            // Area gate inactive (fill off, max_area 0 or u32::MAX): the
            // reach rule alone applies.
            (crate::fill::area::HoleAreaSource::ReachOnly, None)
        }
        crate::fill::area::HoleAreaSource::Staged(s) => {
            (crate::fill::area::HoleAreaSource::Staged(s), None)
        }
        crate::fill::area::HoleAreaSource::ReachOnly => {
            (crate::fill::area::HoleAreaSource::ReachOnly, None)
        }
        crate::fill::area::HoleAreaSource::Record(staging) => {
            (crate::fill::area::HoleAreaSource::ReachOnly, Some(staging))
        }
    };
    // Per-pixel area eligibility consult for the fill gate: the tile body
    // rebuilds this closure from `hole_area_resolved` (shared via the
    // TileLoopCtx) so parallel workers do not capture caller closures.

    let n = images.len().min(cameras.len());
    let rots: Vec<nalgebra::Matrix3<f64>> =
        cameras.iter().take(n).map(camera_rotation_matrix).collect();
    let dims: Vec<(u32, u32)> = images.iter().map(|img| img.dimensions()).collect();
    validate_mask_dimensions(masks, &dims)?;

    let gains: Vec<ImageGain> = exposure
        .map(|e| e.gains.clone())
        .unwrap_or_else(|| vec![ImageGain::default(); n]);

    // Preload any external patch layers once for the whole render.
    let external_layers = match crate::patch::preload_external_layers_for_patches(&params.patches) {
        Ok(v) => v,
        Err(e) => {
            return Err(Error::InvalidControlPoints {
                message: format!("patch preload failed: {e}"),
            });
        }
    };
    let external_layers_ref = (!external_layers.is_empty()).then_some(&external_layers);

    // Wide-precision sources: sampled decode-first to scene-linear, so 16-bit
    // and float inputs keep their precision through warp/blend.
    let sources: Vec<crate::sample::SampleImage> = images
        .iter()
        .map(crate::sample::SampleImage::from_dynamic)
        .collect();

    // Optional depth/plane hints. This is low-res and deterministic.
    let default_axis = crate::parallax::PlaneAxis::from_axis_str(&params.viewpoint_plane_axis);
    let depth_hints = if params.parallax.enabled()
        && params.parallax.mode_is_auto()
        && params.parallax.depth_hints.enabled
    {
        crate::parallax::estimate_depth_hint_axis_map(
            images,
            cameras,
            editor,
            masks,
            &gains,
            &params.parallax.depth_hints,
            params.color_policy.input_decode,
        )
    } else {
        None
    };

    if init_output {
        output
            .init(out_w, out_h)
            .map_err(|e| Error::InvalidControlPoints {
                message: format!("output init failed: {e}"),
            })?;
    } else {
        match output.dimensions() {
            Some((w, h)) if w == out_w && h == out_h => {}
            Some((w, h)) => {
                return Err(Error::InvalidControlPoints {
                    message: format!(
                        "output dimensions mismatch: got {w}x{h} expected {out_w}x{out_h}"
                    ),
                });
            }
            None => {
                return Err(Error::InvalidControlPoints {
                    message: "output not initialized".to_string(),
                });
            }
        }
    }

    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();

    let settings = editor.projection_settings_clamped();
    let settings_inactive = settings.equirectangular_compression == 0.0
        && settings.cylindrical_compression == 0.0
        && settings.mercator_compression == 0.0
        && settings.vedutismo_compression == 0.0;

    let legacy_view = editor.global_yaw_deg == 0.0
        && editor.global_pitch_deg == 0.0
        && editor.global_roll_deg == 0.0
        && editor.view_offset_u == 0.0
        && editor.view_offset_v == 0.0
        && editor.crop_rect.is_none()
        && settings_inactive
        && editor.projection != Projection::Rectilinear;
    let has_localwarp = params.localwarp.as_ref().is_some_and(|lw| !lw.is_empty());
    let seam_align = seam
        .filter(|seam| {
            params.seam_align
                && seam.dimensions() == (out_w, out_h)
                && effective_seam_enabled(params.zero_overlap, params.blend, params.seam)
                    == SeamEnable::On
                && !params.exposure_fusion
                && !has_localwarp
                && parallax_px.is_none()
                && hole_area_recorder.is_none()
        })
        .and_then(|seam| {
            crate::render::seam_align::SeamAlign::estimate(
                seam,
                n,
                &crate::render::seam_align::WarpFrames {
                    editor,
                    legacy_view: legacy_view.then_some((out_w, out_h)),
                    rot_inv: &rot_inv,
                    rots: &rots,
                    cameras,
                    dims: &dims,
                    plane_axis: default_axis.as_str(),
                    sources: &sources,
                    input_decode: params.color_policy.input_decode,
                    gains: (0..n)
                        .map(|i| SampleGain::new(&gains, i, sources[i].clips_at_white()))
                        .collect(),
                    vignetting: (0..n)
                        .map(|i| {
                            let params = vignetting?.vignetting_for_image(i)?;
                            Some((
                                params,
                                crate::photometric::vignetting::RadiusNorm::new(
                                    &cameras[i],
                                    dims[i].0,
                                    dims[i].1,
                                ),
                            ))
                        })
                        .collect(),
                    masks,
                },
            )
        });
    let nonopaque_sources = params.gpu && images.iter().any(has_nonopaque_pixels);
    let gpu_supported = params.gpu
        // The float output has no GPU surface (its radiance goldens stay
        // byte-exact CPU); the 8-bit and 16-bit outputs may warp on the GPU.
        && !matches!(output, QualityOutput::RgbF32(_))
        && editor.projection == Projection::Spherical
        && legacy_view
        && !has_localwarp
        && seam_align.is_none()
        && cameras.iter().all(|c| c.translation.is_none())
        // The GPU warp uploads 8-bit textures; keep CPU (wide sources) as the
        // reference for 16-bit/float inputs instead of silently quantizing.
        && !images
            .iter()
            .any(crate::sample::dynamic_image_needs_wide_source)
        // Hardware interpolation does not alpha-weight RGB like the CPU sampler.
        && !nonopaque_sources
        // The GPU path quantizes masks to 8-bit exclusion only; green
        // preference weights must run on the CPU or the parity gate bails.
        && (params.mask_behavior != MaskBehavior::Transparent
            || !masks_have_green_preference(masks));

    // GPU upload still needs 8-bit buffers; the wide-source guard in
    // `gpu_supported` guarantees the conversion is lossless (8-bit inputs).
    #[cfg(feature = "gpu")]
    let rgba: Option<Vec<image::RgbaImage>> =
        gpu_supported.then(|| images.iter().map(|i| i.to_rgba8()).collect());

    if let Some(diag) = diagnostics.as_deref_mut() {
        let mut g = GpuWarpDiagnostics {
            requested: params.gpu,
            supported: gpu_supported,
            enabled: false,
            used: false,
            requested_device_id: params.gpu_device_id.clone(),
            vram_cap_bytes: params.vram_cap_bytes,
            ..Default::default()
        };
        // These match the core GPU warp planner constants.
        g.per_dispatch_fixed_bytes = 1024 * 1024;
        g.per_pixel_bytes = 32;
        g.max_dispatch_pixels = u32::MAX;
        if params.gpu && !gpu_supported {
            g.fallback_reason = Some(if editor.projection != Projection::Spherical {
                "gpu warp unsupported: projection is not spherical".to_string()
            } else if !legacy_view {
                "gpu warp unsupported: editor view/crop active".to_string()
            } else if has_localwarp {
                "gpu warp unsupported: localwarp enabled".to_string()
            } else if seam_align.is_some() {
                "gpu warp unsupported: frames are bent along the seams".to_string()
            } else if cameras.iter().any(|c| c.translation.is_some()) {
                "gpu warp unsupported: camera translation present".to_string()
            } else if images
                .iter()
                .any(crate::sample::dynamic_image_needs_wide_source)
            {
                "gpu warp unsupported: inputs need >8-bit precision".to_string()
            } else if nonopaque_sources {
                "gpu warp unsupported: source alpha requires CPU interpolation".to_string()
            } else {
                "gpu warp unsupported: unknown".to_string()
            });
        }
        diag.gpu_warp = Some(g);
    }

    #[cfg(feature = "gpu")]
    let mut gpu_warp: Option<PhaseEGpuWarp> = None;
    #[cfg(feature = "gpu")]
    let mut gpu_cached_inputs: Option<Vec<aurastitch_gpu::warp::WarpInput>> = None;
    #[cfg(feature = "gpu")]
    let mut gpu_masks_u8: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    #[cfg(feature = "gpu")]
    let mut gpu_max_dispatch_pixels: u32 = u32::MAX;
    #[cfg(feature = "gpu")]
    let mut gpu_parity_checked: bool = false;

    #[cfg(not(feature = "gpu"))]
    if gpu_supported {
        tracing::warn!("--gpu on requested, but this build lacks `aurastitch-core/gpu`; using CPU");
        if let Some(diag) = diagnostics.as_deref_mut() {
            if let Some(g) = diag.gpu_warp.as_mut() {
                g.fallback_reason = Some("gpu feature not enabled in this build".to_string());
            }
        }
    }

    let levels = params
        .multiband_levels
        .unwrap_or_else(|| auto_multiband_levels(cameras, &dims, out_w, out_h));

    // Zero-overlap mode: force feather blender (no smearing) and a seam (see
    // effective_seam_enabled). Shared helper so all three render loops and the
    // panorama entry point cannot drift.
    let (effective_blend, feather_radius) =
        effective_zero_overlap_blend(params.zero_overlap, params.blend, params.feather_radius);
    let effective_seam = effective_seam_enabled(params.zero_overlap, params.blend, params.seam);
    // Blend Priority share factors (None = neutral: no multiply
    // happens anywhere, keeping the legacy weight path byte-identical).
    let blend_priority_factors =
        QualityRenderParams::blend_priority_factors(params.blend_priorities.as_deref());
    // Gradient-seam mode (prototype): the composite is the same hard cut as
    // zero-overlap; the correction field is solved and applied after the
    // tile loop (staging below). Requires the full in-memory tile set.
    if wide && effective_blend == BlendMode::GradientSeam {
        return Err(Error::InvalidControlPoints {
            message: "gradient seam blending requires the in-memory RGBA8 render path \
                      (8-bit outputs only for the prototype)"
                .to_string(),
        });
    }
    let (effective_blend, feather_radius, gradient_post) =
        effective_gradient_seam_composite(effective_blend, feather_radius);
    let mut gradient_staging = gradient_post.then(|| GradientSeamStaging::new(out_w, out_h));

    let auto_feather = low_texture_feather_radius(params, out_w, out_h);
    let halo = match effective_blend {
        BlendMode::Multiband
        | BlendMode::MultibandShadowLimit
        | BlendMode::MultibandCoarseFeather
        | BlendMode::MultibandLowTexture { .. } => halo_for_levels(levels),
        BlendMode::Feather => 0,
        // GradientSeam folds to a radius-0 hard cut above.
        BlendMode::GradientSeam => 0,
    };
    let auto_end = low_texture_feather_end(params.blend, out_h, halo, auto_feather);
    let highlight_offsets = if capture_highlight_boost_enabled(effective_blend, params)
        && hole_area_recorder.is_none()
    {
        capture_highlight_offsets(images, cameras, &dims, masks, &gains, params)?
    } else {
        Vec::new()
    };
    let pyramid_halo = halo;
    let coarse_feather = coarse_feather_radius(effective_blend, out_w, out_h);
    let expanded_halo = extend_low_texture_halo(halo, auto_feather.max(coarse_feather));
    // A wide low-texture/handoff halo makes the default tiles mostly halo
    // (VV-015: 448 px around 1024 px tiles, 3.5x overdraw). Such renders take
    // wider tiles, with fewer workers in flight (`render_workers_for`) and
    // the warp and blend parallel inside each tile (2026-12-09: VV-015
    // 32.3 -> 26.6 s cold). Bytes never depend on the tile size.
    let wide_tile_params;
    let params = match wide_halo_tile_size(params.tile_size, auto_end, expanded_halo, out_w, out_h)
    {
        Some(tile_size) => {
            wide_tile_params = QualityRenderParams {
                tile_size,
                ..params.clone()
            };
            &wide_tile_params
        }
        None => params,
    };
    let halo = halo.max(u32::from(feather_radius));
    // Diffuse hole fill needs cross-tile context of its own: the Jacobi
    // diffusion runs per work tile, so with the Feather default halo of 0 a
    // hole straddling a tile boundary is filled independently on each side
    // from disjoint valid-pixel sets — a visible rectangular seam through
    // the filled region. A context halo gives neighboring tiles shared
    // boundary conditions. The halo is derived from the iteration count
    // (`fill::context_halo_for_iterations`) so the truncated-boundary
    // influence on committed pixels stays below the documented erfc budget
    // at ANY user-selected iteration count, making the committed fill result
    // independent of the chunk schedule. Fusion-off, fill-off renders keep
    // the blend-mode halo byte-identically.
    let hole_fill_context = params.hole_fill.mode == crate::fill::HoleFillMode::Diffuse;
    let halo = if hole_fill_context {
        halo.max(crate::fill::context_halo_for_iterations(
            params.hole_fill.iterations,
        ))
    } else {
        halo
    };
    // Default-recipe fusion renders run the pinned multi-res operator (a
    // ~±30 px-support pyramid) and need their own minimum work-tile context;
    // fusion-off renders keep the blend-mode halo byte-identically.
    let fusion_multires = params.exposure_fusion
        && params.exposure_fusion_algorithm == crate::blend::score::FusionAlgorithm::Default;
    let halo = if fusion_multires {
        halo.max(crate::blend::fusion_multires::FUSION_MULTIGRES_HALO)
    } else {
        halo
    };
    // RAW-detail filter: two passes when the stored composite fits the
    // budget (see `DetailComposite`), else the single-pass wide halo.
    let detail_tile = params.tile_size.max(1);
    let detail_support = raw_detail_support(params, raw_detail_radius(params, editor));
    let detail_pass_a = (detail_support > 0 && hole_area_recorder.is_none())
        .then(|| {
            detail_pass_a_tiles(out_w, out_h, detail_tile, detail_support, |tx, ty| {
                let (x0, y0) = (tx * detail_tile, ty * detail_tile);
                let (tw, th) = (detail_tile.min(out_w - x0), detail_tile.min(out_h - y0));
                tile_filter.is_none_or(|f| f(x0, y0, tw, th))
            })
        })
        .filter(|needed| {
            let tiles_x = out_w.div_ceil(detail_tile).max(1);
            let pixels: u64 = needed
                .iter()
                .enumerate()
                .filter(|(_, &n)| n)
                .map(|(i, _)| {
                    let (tx, ty) = (i as u32 % tiles_x, i as u32 / tiles_x);
                    let tw = detail_tile.min(out_w - tx * detail_tile);
                    let th = detail_tile.min(out_h - ty * detail_tile);
                    u64::from(tw) * u64::from(th)
                })
                .sum();
            pixels.saturating_mul(DETAIL_COMPOSITE_PIXEL_BYTES) <= detail_composite_budget()
        });
    let (raw_detail_radius, halo, expanded_halo) = if detail_pass_a.is_some() {
        (raw_detail_radius(params, editor), halo, expanded_halo)
    } else {
        raw_detail_tile_context(params, editor, pyramid_halo, halo, expanded_halo)
    };
    let detail_store = detail_pass_a.as_ref().map(|needed| DetailComposite {
        tiles: needed.iter().map(|_| std::sync::Mutex::new(None)).collect(),
    });

    let dispatch_halo = if auto_end > 0 {
        halo.max(expanded_halo)
    } else {
        halo
    };
    let render_workers = render_workers_for(
        params.render_threads,
        params.tile_size,
        dispatch_halo,
        out_w,
        out_h,
    );

    if let Some(diag) = diagnostics.as_deref_mut() {
        if let Some(g) = diag.gpu_warp.as_mut() {
            // Worst-case dispatch tile size (tile + halo on each side, clamped to output).
            let tile = params.tile_size.max(1);
            let max_work_w = tile
                .saturating_add(dispatch_halo.saturating_mul(2))
                .min(out_w)
                .max(1);
            let max_work_h = tile
                .saturating_add(dispatch_halo.saturating_mul(2))
                .min(out_h)
                .max(1);
            g.requested_pixels = max_work_w.saturating_mul(max_work_h);
        }
    }

    let blender: Box<dyn crate::blend::Blender> = if fusion_multires {
        // The pinned multi-res fusion operator replaces the blend-mode
        // composite for this recipe (seams/feather enter through the
        // normalized contract weights; see blend::fusion_multires).
        if wide {
            // The operator works in sRGB-encoded code space and its
            // encode/decode brackets clamp to [0,1]: wide-precision exports
            // saturate at 1.0 linear. Fusion is LDR by design, so
            // the render proceeds, but the truncation must be loud.
            tracing::warn!(
                "exposure fusion on a wide-precision output: the code-space fusion clamps radiance to [0,1]; HDR content above 1.0 is truncated"
            );
        }
        Box::new(crate::blend::fusion_multires::FusionMultiResBlender {
            feather: feather_radius,
        })
    } else {
        match effective_blend {
            BlendMode::Feather => Box::new(FeatherBlender {
                radius: feather_radius,
            }),
            BlendMode::MultibandCoarseFeather => Box::new(CoarseFeatherBlender {
                levels,
                radius: coarse_feather,
            }),
            BlendMode::Multiband
            | BlendMode::MultibandShadowLimit
            | BlendMode::MultibandLowTexture { .. } => Box::new(MultiBandBlender {
                levels,
                feather: feather_radius,
            }),
            // GradientSeam folds to a radius-0 hard cut above; the composite
            // blender is therefore always feather here.
            BlendMode::GradientSeam => Box::new(FeatherBlender {
                radius: feather_radius,
            }),
        }
    };

    // ---- GPU multiband blend stage (u8 path only) ----
    //
    // Blend support is independent of warp support (the blender only sees
    // halo-padded work tiles; projection/mask semantics never reach it), and
    // it stays off the 16-bit/float inners on purpose: those keep the
    // byte-exact CPU blend contract (ADR-0027), which the blend kernels'
    // f32 accumulation would break. Boundary note: this covers the per-tile
    // in-core blend of THIS render loop; the tiled-output spill to disk and
    // the planar-mosaic blender path remain CPU/storage-side.
    let tile = params.tile_size.max(1);
    // GPU blend eligibility (u8 path): default-recipe fusion renders run the
    // pinned-port multi-res fusion kernels (`aurastitch_gpu::fusion_multires`,
    // see `fusion_gpu_parity`); fusion-off multiband renders keep the seam
    // multiband kernels. The `ExposureWeighted` fusion arm stays on the
    // CPU reference blend (no GPU kernel — the refusal is deliberate and
    // recorded), as does every non-multiband blend mode without fusion.
    let fusion_gpu_parity = params.fusion_gpu_parity();
    let multiband = matches!(
        effective_blend,
        BlendMode::Multiband
            | BlendMode::MultibandShadowLimit
            | BlendMode::MultibandLowTexture { .. }
    );
    let gpu_blend_eligible =
        params.gpu && !wide && (fusion_multires || (multiband && fusion_gpu_parity));
    // A multi-worker tile pool blends on the CPU (2026-12-09): every GPU
    // blend call holds the one GPU mutex, so the device serializes the
    // tiles the workers would blend side by side, and since the pyramid
    // kernel rewrites the CPU pool outruns it on every scorecard set
    // (M1, 6 workers, cold export: VV-013 5.0 s CPU vs 6.3 s GPU-prefer,
    // VV-024 9.7 vs 13.2 s, VV-017 13.1 vs 18.1 s, Malaga 2.15 vs 2.30 s).
    // A single-worker render (strict-cancel callers) keeps the GPU blend.
    let gpu_blend_pool_workers = render_workers;
    let gpu_blend_supported = gpu_blend_eligible && gpu_blend_pool_workers == 1;
    if let Some(diag) = diagnostics.as_deref_mut() {
        let mut b = GpuBlendDiagnostics {
            requested: params.gpu,
            supported: gpu_blend_eligible,
            requested_device_id: params.gpu_device_id.clone(),
            // The fusion stage runs the fixed 3-band pinned pyramid — the
            // blend-mode multiband level count is meaningless for it.
            multiband_levels: (!fusion_multires && multiband).then_some(levels),
            fusion_multires,
            ..Default::default()
        };
        if gpu_blend_eligible && !gpu_blend_supported {
            b.fallback_reason = Some(format!(
                "gpu blend skipped: the {gpu_blend_pool_workers}-worker CPU tile pool \
                 outruns the serialized GPU blend"
            ));
        } else if params.gpu && !gpu_blend_supported {
            b.fallback_reason = Some(if fusion_gpu_parity {
                "gpu blend unsupported: effective blend mode is feather (zero-overlap policy)"
                    .to_string()
            } else {
                // NOTE: must contain the phrase "exposure fusion" — the
                // gpu_parity refusal gate asserts on it.
                "gpu blend unsupported: the ptgui12 exposure fusion algorithm stays on \
                 the CPU reference blend (no GPU kernel)"
                    .to_string()
            });
        }
        diag.gpu_blend = Some(b);
    }

    #[cfg(feature = "gpu")]
    let mut gpu_blend: Option<PhaseEGpuBlend> = None;
    #[cfg(feature = "gpu")]
    if gpu_blend_supported {
        let max_work_w = tile
            .saturating_add(dispatch_halo.saturating_mul(2))
            .min(out_w)
            .max(1);
        let max_work_h = tile
            .saturating_add(dispatch_halo.saturating_mul(2))
            .min(out_h)
            .max(1);
        // Score planes are precomputed per tile on the CPU (the fusion
        // score for the selected algorithm — the default recipe or `ExposureWeighted`)
        // and fed to the GPU blender as extra weights; the winning-source
        // image_index the CPU blender computes is not consumed by any
        // render path, so the GPU tile carries rgba only.
        let res = PhaseEGpuBlend::new(
            params.gpu_device_id.as_deref(),
            n,
            max_work_w,
            max_work_h,
            levels,
            fusion_multires,
        );
        match res {
            Ok(phase) => {
                tracing::info!(
                    "gpu blend enabled (device={}, tile={}x{}, operator={}, levels={levels}, scores={})",
                    phase.info.id,
                    max_work_w,
                    max_work_h,
                    if fusion_multires { "fusion-multires" } else { "multiband" },
                    params.exposure_fusion
                );
                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(b) = diag.gpu_blend.as_mut() {
                        b.enabled = true;
                        b.selected_device_id = Some(phase.info.id.clone());
                        b.selected_device_name = Some(phase.info.name.clone());
                        b.selected_backend = Some(phase.info.backend.clone());
                        b.max_work_tile = Some((max_work_w, max_work_h));
                        b.fallback_reason = None;
                    }
                }
                gpu_blend = Some(phase);
            }
            Err(e) => {
                tracing::warn!("gpu blend init failed; blending on CPU: {e:#}");
                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(b) = diag.gpu_blend.as_mut() {
                        b.fallback_reason = Some(format!("gpu blend init failed: {e:#}"));
                    }
                }
            }
        }
    }
    #[cfg(not(feature = "gpu"))]
    if gpu_blend_supported {
        tracing::warn!(
            "--gpu on requested, but this build lacks `aurastitch-core/gpu`; blend on CPU"
        );
        if let Some(diag) = diagnostics.as_deref_mut() {
            if let Some(b) = diag.gpu_blend.as_mut() {
                b.fallback_reason =
                    Some("gpu blend: feature not enabled in this build".to_string());
            }
        }
    }

    // ---- GPU post-blend pixel stages (u8 path): fill / tonemap / dither ----
    //
    // u8-only by design (see [`GpuPixelStageDiagnostics`]): fill diffusion and
    // tonemap are near-exact vs the CPU but not byte-exact, so the 16-bit /
    // float inners (which keep byte-exact CPU contracts, rgb16 gates assert
    // EXACT) stay CPU; ordered-Bayer dither exists only on this path (16-bit /
    // f32 outputs are never dithered), Floyd–Steinberg stays CPU (sequential
    // error diffusion cannot hold the byte goldens under parallel reordering).
    // Each applicable stage counts tiles independently; a stage failure falls
    // back to its CPU call for this tile and disables the stage for the rest
    // of the render, mirroring the blend stage's disable-on-failure.
    // 8-bit output only: the wide outputs keep exact CPU pixel stages.
    let gpu_pixel_requested = params.gpu && !wide;
    let gpu_fill_applicable = params.hole_fill.mode != crate::fill::HoleFillMode::Off;
    let gpu_tonemap_applicable = params.tonemap.is_some();
    let gpu_dither_applicable = params.dither == crate::dither::DitherMode::OrderedBayer8;
    // Fused encode+quantize eligibility (ADR-0029 v2): the threshold-table
    // encode bakes in the output OETF and assumes the working-to-output
    // chain is view=None + BT.709 primaries (the CPU paths the tables were
    // built for); FS dither stays CPU (serial). Owner decision, 2026-10-14:
    // no tonemap/Bayer requirement — when the config qualifies, the fused
    // kernel replaces the separable tonemap dispatch (if any) + the CPU
    // per-pixel encode loop + the Bayer dispatch (if any) per tile, INCLUDING
    // the default render (no tonemap, dither Off), where it runs as a pure
    // encode+quantize stage: `tm_enabled=false` is the kernel's identity
    // representation and the table's Off row reproduces the CPU
    // round-to-nearest byte (both byte-exact-pinned in the kernel gates), so
    // the ±1-of-CPU envelope is unchanged. The config check is
    // feature-independent so the always-recorded telemetry slot carries the
    // same `supported` semantics in both builds.
    let fused_config_eligible = params.view_transform == crate::color::ViewTransform::None
        && params.color_policy.output_primaries == crate::color::spaces::OutputPrimaries::Bt709
        && matches!(
            params.dither,
            crate::dither::DitherMode::Off | crate::dither::DitherMode::OrderedBayer8
        );
    #[cfg(feature = "gpu")]
    let fused_applicable = fused_config_eligible;
    // Which table-eligibility condition failed (telemetry reason; only read
    // when `!fused_config_eligible`, so the catch-all arm is unreachable in
    // practice and exists to keep the value total).
    let fused_unsupported_reason: &str = if params.dither
        == crate::dither::DitherMode::FloydSteinberg
    {
        "gpu fused encode unsupported: FloydSteinberg dither stays CPU (serial)"
    } else if params.view_transform != crate::color::ViewTransform::None {
        "gpu fused encode unsupported: view transform is not None"
    } else if params.color_policy.output_primaries != crate::color::spaces::OutputPrimaries::Bt709 {
        "gpu fused encode unsupported: output primaries are not BT.709"
    } else {
        "gpu fused encode unsupported"
    };
    #[cfg(feature = "gpu")]
    // The runner (and its threshold table + pipeline) is built only when the
    // config is table-eligible; `None` keeps ineligible configs (e.g.
    // FloydSteinberg, non-None view transforms) from compiling an unused
    // fused stage — "runner present" then stays honest in the telemetry.
    let fused_encoding = if fused_applicable {
        Some(
            aurastitch_gpu::render_kernels::fused_pixel::encoding_discriminant(
                params.color_policy.output == crate::color::OutputEncoding::SRGB,
            ),
        )
    } else {
        None
    };

    if let Some(diag) = diagnostics.as_deref_mut() {
        let requested = params.gpu;
        for (slot, applicable, unsupported_msg) in [
            (
                &mut diag.gpu_fill,
                gpu_fill_applicable,
                "gpu fill unsupported: hole_fill mode is off",
            ),
            (
                &mut diag.gpu_tonemap,
                gpu_tonemap_applicable,
                "gpu tonemap unsupported: tonemap params are not set",
            ),
            (
                &mut diag.gpu_dither,
                gpu_dither_applicable,
                "gpu dither unsupported: dither mode is not OrderedBayer8",
            ),
            (
                &mut diag.gpu_fused,
                fused_config_eligible,
                fused_unsupported_reason,
            ),
        ] {
            // `supported` mirrors the blend contract (structural possibility):
            // the stage is feature-available on this path whenever the GPU is
            // requested AND its configuration gives it work at all; per-tile
            // workload (holes in range) is reflected in used/tiles_* instead.
            // Always recorded (like gpu_blend), with the inapplicable reason
            // when a requested stage has no work by configuration.
            let mut stage = GpuPixelStageDiagnostics {
                requested,
                supported: requested && applicable,
                requested_device_id: params.gpu_device_id.clone(),
                ..Default::default()
            };
            if requested && !applicable {
                stage.fallback_reason = Some(unsupported_msg.to_string());
            }
            *slot = Some(stage);
        }
    }

    #[cfg(feature = "gpu")]
    let mut gpu_pixel: Option<PhaseEGpuPixelStages> = None;
    #[cfg(feature = "gpu")]
    if gpu_pixel_requested
        && (gpu_fill_applicable
            || gpu_tonemap_applicable
            || gpu_dither_applicable
            || fused_applicable)
    {
        match PhaseEGpuPixelStages::new(
            params.gpu_device_id.as_deref(),
            gpu_fill_applicable,
            gpu_tonemap_applicable,
            gpu_dither_applicable,
            fused_encoding,
        ) {
            Ok((phase, stage_errors)) => {
                for (stage, err) in &stage_errors {
                    tracing::warn!("gpu {stage} init failed; stage on CPU: {err}");
                    if let Some(diag) = diagnostics.as_deref_mut() {
                        // The fused kernel's init failure is recorded on the
                        // dedicated fused slot (the separable stages that may
                        // keep covering the tonemap/dither work keep their own
                        // telemetry; their `fused` markers simply stay false).
                        let slot = match *stage {
                            "fill" => &mut diag.gpu_fill,
                            "tonemap" => &mut diag.gpu_tonemap,
                            "fused" => &mut diag.gpu_fused,
                            _ => &mut diag.gpu_dither,
                        };
                        if let Some(s) = slot.as_mut() {
                            s.fallback_reason = Some(format!("gpu {stage} init failed: {err}"));
                        }
                    }
                }
                if phase.fill.is_some()
                    || phase.tonemap.is_some()
                    || phase.dither.is_some()
                    || phase.fused.is_some()
                {
                    tracing::info!(
                        "gpu pixel stages enabled (device={}, fill={} tonemap={} dither={} fused={})",
                        phase.info.id,
                        phase.fill.is_some(),
                        phase.tonemap.is_some(),
                        phase.dither.is_some(),
                        phase.fused.is_some()
                    );
                    if let Some(diag) = diagnostics.as_deref_mut() {
                        for (slot, runner_present) in [
                            (&mut diag.gpu_fill, phase.fill.is_some()),
                            (&mut diag.gpu_tonemap, phase.tonemap.is_some()),
                            (&mut diag.gpu_dither, phase.dither.is_some()),
                        ] {
                            if let Some(s) = slot.as_mut().filter(|_| runner_present) {
                                s.enabled = true;
                                s.selected_device_id = Some(phase.info.id.clone());
                                s.selected_device_name = Some(phase.info.name.clone());
                                s.selected_backend = Some(phase.info.backend.clone());
                                s.fallback_reason = None;
                            }
                        }
                        // The dedicated fused slot: enabled ⇒ fused (the stage
                        // only exists as the fused kernel).
                        if let Some(s) = diag.gpu_fused.as_mut().filter(|_| phase.fused.is_some()) {
                            s.enabled = true;
                            s.fused = true;
                            s.selected_device_id = Some(phase.info.id.clone());
                            s.selected_device_name = Some(phase.info.name.clone());
                            s.selected_backend = Some(phase.info.backend.clone());
                            s.fallback_reason = None;
                        }
                    }
                    gpu_pixel = Some(phase);
                } else {
                    // Every requested runner failed to build: drop the phase
                    // entirely (the device itself is likely unusable).
                    if let Some(diag) = diagnostics.as_deref_mut() {
                        for slot in [
                            &mut diag.gpu_fill,
                            &mut diag.gpu_tonemap,
                            &mut diag.gpu_dither,
                            &mut diag.gpu_fused,
                        ] {
                            if let Some(s) = slot.as_mut() {
                                if s.fallback_reason.is_none() {
                                    s.fallback_reason =
                                        Some("gpu pixel stage init failed".to_string());
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!("gpu pixel stages init failed; stages on CPU: {e:#}");
                if let Some(diag) = diagnostics.as_deref_mut() {
                    for slot in [
                        &mut diag.gpu_fill,
                        &mut diag.gpu_tonemap,
                        &mut diag.gpu_dither,
                        &mut diag.gpu_fused,
                    ] {
                        if let Some(s) = slot.as_mut() {
                            s.fallback_reason =
                                Some(format!("gpu pixel stages init failed: {e:#}"));
                        }
                    }
                }
            }
        }
    }
    #[cfg(not(feature = "gpu"))]
    if gpu_pixel_requested {
        tracing::warn!(
            "--gpu on requested, but this build lacks `aurastitch-core/gpu`; pixel stages on CPU"
        );
        if let Some(diag) = diagnostics.as_deref_mut() {
            for (slot, applicable, name) in [
                (&mut diag.gpu_fill, gpu_fill_applicable, "fill"),
                (&mut diag.gpu_tonemap, gpu_tonemap_applicable, "tonemap"),
                (&mut diag.gpu_dither, gpu_dither_applicable, "dither"),
                (&mut diag.gpu_fused, fused_config_eligible, "fused"),
            ] {
                if applicable {
                    if let Some(s) = slot.as_mut() {
                        s.fallback_reason =
                            Some(format!("gpu {name}: feature not enabled in this build"));
                    }
                }
            }
        }
    }

    let tiles_x = out_w.div_ceil(tile).max(1);
    let tiles_y = out_h.div_ceil(tile).max(1);
    let chunk_schedule = match RenderChunkSchedule::new(out_w, out_h, tile, halo) {
        Ok(s) => s.with_upper_halo(expanded_halo, auto_end),
        Err(e) => {
            return Err(Error::InvalidControlPoints {
                message: format!("chunk schedule failed: {e}"),
            })
        }
    };
    let schedule_chunks: Vec<crate::render::RenderChunk> = chunk_schedule.chunks().collect();
    let mut gradient_staged =
        gradient_post.then(|| vec![false; (tiles_x as usize) * (tiles_y as usize)]);

    let mut default_order: Vec<RenderTileId> = Vec::new();
    let order: &[RenderTileId] = if let Some(v) = tile_order {
        v
    } else {
        default_order.reserve((tiles_x as usize).saturating_mul(tiles_y as usize));
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                default_order.push(RenderTileId { tx, ty });
            }
        }
        &default_order
    };

    // Tiles the main loop will actually render (bounds + filter pass); the
    // progress callback's denominator so filtered/resume runs stay honest.
    // Tiles pass B writes (every tile in the single-pass form) and tiles the
    // tile loop renders (two-pass: those plus their filter neighbourhood).
    let writes_tile = |tid: &RenderTileId| {
        tid.tx < tiles_x
            && tid.ty < tiles_y
            && tile_filter.is_none_or(|f| {
                let chunk =
                    schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                f(chunk.tile_x0, chunk.tile_y0, chunk.tile_w, chunk.tile_h)
            })
    };
    let renders_tile = |tid: &RenderTileId| match &detail_pass_a {
        Some(needed) => {
            tid.tx < tiles_x
                && tid.ty < tiles_y
                && needed[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)]
        }
        None => writes_tile(tid),
    };
    let detail_writes: usize = if detail_pass_a.is_some() {
        order.iter().filter(|tid| writes_tile(tid)).count()
    } else {
        0
    };
    let progress_total: usize =
        order.iter().filter(|tid| renders_tile(tid)).count() + detail_writes;
    let mut progress_done: usize = 0;

    #[cfg(feature = "gpu")]
    let mut gpu_precomp: Option<GpuWarpPrecomp> = None;

    #[cfg(feature = "gpu")]
    if gpu_supported {
        let input_decode = match params.color_policy.input_decode {
            crate::color::InputDecodePolicy::AssumeSRGB => {
                aurastitch_gpu::warp::InputDecode::AssumeSRGB
            }
            crate::color::InputDecodePolicy::AssumeLinear => {
                aurastitch_gpu::warp::InputDecode::AssumeLinear
            }
        };

        let use_feather = effective_seam == SeamEnable::Off || seam.is_none();

        let mut lens = Vec::with_capacity(n);
        let mut r_cw = Vec::with_capacity(n);
        let mut gain = Vec::with_capacity(n);
        let mut vig = Vec::with_capacity(n);
        gpu_masks_u8.clear();
        gpu_masks_u8.reserve(n);

        let mut cached_inputs_bytes = 0u64;
        let mut worst_streaming_input_bytes = 0u64;

        let mut ok = true;
        for i in 0..n {
            let (img_w, img_h) = dims[i];
            let Some(l) = camera_lens_to_gpu(&cameras[i], img_w, img_h) else {
                tracing::warn!(
                    "gpu warp unsupported for image {i}: cannot convert lens params; using CPU"
                );
                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.fallback_reason =
                            Some("gpu warp unsupported: lens params conversion failed".to_string());
                    }
                }
                ok = false;
                break;
            };
            lens.push(l);

            let r_cw_f = rots[i].transpose();
            r_cw.push([
                [
                    r_cw_f[(0, 0)] as f32,
                    r_cw_f[(0, 1)] as f32,
                    r_cw_f[(0, 2)] as f32,
                ],
                [
                    r_cw_f[(1, 0)] as f32,
                    r_cw_f[(1, 1)] as f32,
                    r_cw_f[(1, 2)] as f32,
                ],
                [
                    r_cw_f[(2, 0)] as f32,
                    r_cw_f[(2, 1)] as f32,
                    r_cw_f[(2, 2)] as f32,
                ],
            ]);

            // Only 8-bit sources reach the GPU warp, and those clip at white.
            gain.push(SampleGain::new(&gains, i, true));

            // CPU path skips disabled vignetting entirely (`apply_vignetting_correction`
            // returns early); GPU must match or parity drifts between --gpu off/prefer.
            let (v_b, v_rmax, v_strength, v_terms) = if let Some(v_res) = vignetting {
                if let Some(p) = v_res.vignetting_for_image(i) {
                    if p.enabled {
                        (
                            [p.b1 as f32, p.b2 as f32, p.b3 as f32],
                            calculate_v_rmax(&cameras[i], img_w, img_h),
                            p.strength,
                            p.terms as u32,
                        )
                    } else {
                        ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
                    }
                } else {
                    ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
                }
            } else {
                ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
            };
            vig.push((v_b, v_rmax, v_strength, v_terms));

            let (mask_w, mask_h, mask_u8): (u32, u32, Vec<u8>) = if params.mask_behavior
                == MaskBehavior::Transparent
            {
                if let Some(mask) = masks.get(&(i as u32)) {
                    if mask.width != img_w || mask.height != img_h {
                        tracing::warn!(
                                "mask for image {i} has wrong dimensions: {}x{} expected {img_w}x{img_h}; using CPU",
                                mask.width,
                                mask.height
                            );
                        if let Some(diag) = diagnostics.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.fallback_reason = Some(
                                    "gpu warp unsupported: mask dimensions mismatch".to_string(),
                                );
                            }
                        }
                        ok = false;
                        break;
                    }
                    let px = (img_w as usize) * (img_h as usize);
                    let mut u8m = vec![0u8; px];
                    for (p, u8m_p) in u8m.iter_mut().enumerate() {
                        *u8m_p = 255u8.wrapping_sub(mask.values[p * 3]);
                    }
                    (img_w, img_h, u8m)
                } else {
                    (1, 1, vec![255u8])
                }
            } else {
                // SeamOnly: do not apply the exclude mask during warp/blend weighting.
                (1, 1, vec![255u8])
            };
            gpu_masks_u8.push((mask_w, mask_h, mask_u8));

            let src_bytes = (img_w as u64)
                .saturating_mul(img_h as u64)
                .saturating_mul(4);
            let mask_bytes = (mask_w as u64).saturating_mul(mask_h as u64);
            cached_inputs_bytes = cached_inputs_bytes
                .saturating_add(src_bytes)
                .saturating_add(mask_bytes);
            worst_streaming_input_bytes =
                worst_streaming_input_bytes.max(src_bytes.saturating_add(mask_bytes));
        }

        if ok {
            if let Some(diag) = diagnostics.as_deref_mut() {
                if let Some(g) = diag.gpu_warp.as_mut() {
                    g.cached_inputs_bytes = cached_inputs_bytes;
                    g.worst_streaming_input_bytes = worst_streaming_input_bytes;
                }
            }

            let max_work_w = tile
                .saturating_add(dispatch_halo.saturating_mul(2))
                .min(out_w)
                .max(1);
            let max_work_h = tile
                .saturating_add(dispatch_halo.saturating_mul(2))
                .min(out_h)
                .max(1);
            let requested_pixels = max_work_w.saturating_mul(max_work_h);

            let decision =
                crate::render::plan_gpu_warp_vram_budget(crate::render::GpuWarpVramBudgetRequest {
                    cap_bytes: params.vram_cap_bytes,
                    overhead_bytes: 16 * 1024 * 1024,
                    cached_inputs_bytes,
                    worst_streaming_input_bytes,
                    // Conservative headroom for non-pixel buffers.
                    per_dispatch_fixed_bytes: 1024 * 1024,
                    // Output buffer + readback buffer: vec4<f32> each.
                    per_pixel_bytes: 32,
                    requested_pixels,
                });

            if !decision.within_budget {
                tracing::warn!(
                    "gpu warp VRAM cap too small (cap={:?} bytes, need~{} bytes for 1px dispatch); using CPU",
                    decision.cap_bytes,
                    decision.estimated_peak_bytes
                );
                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.vram_decision = Some(decision);
                        g.fallback_reason =
                            Some("gpu warp disabled: VRAM cap too small".to_string());
                    }
                }
            } else {
                gpu_max_dispatch_pixels = if decision.cap_bytes.is_some() {
                    decision.max_dispatch_pixels.max(1)
                } else {
                    u32::MAX
                };

                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.vram_decision = Some(decision);
                        g.max_dispatch_pixels = gpu_max_dispatch_pixels;
                        g.requested_pixels = requested_pixels;
                    }
                }

                match PhaseEGpuWarp::new(params.gpu_device_id.as_deref()) {
                    Ok(ctx) => {
                        let selected_device_id = ctx.info.id.clone();
                        let selected_device_name = ctx.info.name.clone();
                        let selected_backend = ctx.info.backend.clone();
                        tracing::info!(
                            "gpu warp enabled (device={}, residency={:?}, max_dispatch_pixels={}, vram_cap_bytes={:?}, estimated_peak_bytes={})",
                            ctx.info.id,
                            decision.residency,
                            gpu_max_dispatch_pixels,
                            decision.cap_bytes,
                            decision.estimated_peak_bytes
                        );
                        if let Some(diag) = diagnostics.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.enabled = true;
                                g.selected_device_id = Some(selected_device_id);
                                g.selected_device_name = Some(selected_device_name);
                                g.selected_backend = Some(selected_backend);
                                g.fallback_reason = None;
                            }
                        }
                        gpu_warp = Some(ctx);
                        gpu_precomp = Some(GpuWarpPrecomp {
                            input_decode,
                            use_feather,
                            lens,
                            r_cw,
                            gain,
                            vig,
                        });
                    }
                    Err(e) => {
                        tracing::warn!("gpu warp init failed; falling back to CPU: {e:#}");
                        if let Some(diag) = diagnostics.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.fallback_reason = Some("gpu warp init failed".to_string());
                            }
                        }
                    }
                }

                if let Some(gpu) = gpu_warp.as_ref() {
                    if decision.residency == crate::render::GpuWarpInputResidency::CacheAll {
                        let mut cached = Vec::with_capacity(n);
                        let pre = gpu_precomp.as_ref().unwrap();
                        for i in 0..n {
                            let (mask_w, mask_h, mask_u8) = &gpu_masks_u8[i];
                            let (img_w, img_h) = dims[i];
                            let res = gpu.sampler.upload_rgba8_with_mask(
                                img_w,
                                img_h,
                                rgba.as_ref().expect("gpu rgba inputs")[i].as_raw(),
                                pre.input_decode,
                                *mask_w,
                                *mask_h,
                                mask_u8.as_slice(),
                            );
                            match res {
                                Ok(inp) => cached.push(inp),
                                Err(e) => {
                                    tracing::warn!(
                                        "gpu warp input upload failed for image {i}; using CPU: {e:#}"
                                    );
                                    if let Some(diag) = diagnostics.as_deref_mut() {
                                        if let Some(g) = diag.gpu_warp.as_mut() {
                                            g.fallback_reason =
                                                Some("gpu warp input upload failed".to_string());
                                        }
                                    }
                                    cached.clear();
                                    gpu_warp = None;
                                    gpu_precomp = None;
                                    break;
                                }
                            }
                        }
                        if !cached.is_empty() {
                            gpu_cached_inputs = Some(cached);
                        }
                    }
                }
            }
        }
    }

    // ---- One work tile, extracted verbatim from the historical single-
    // threaded loop (2026-12-03 render-speed work) ----
    //
    // Every per-tile input is immutable (schedule chunk, seam map + its
    // precomputed weight memo, weight/blend/tonemap configuration, sources),
    // so a tile's OUTPUT bytes never depend on which tiles ran before it or
    // on which worker ran it. The pieces that historically made the loop
    // order-sensitive are pinned to the sequential path or made shared:
    //   * the GPU stages keep their per-render fallback / parity-gate /
    //     telemetry state through `GpuTileBundle` — `None` (the parallel
    //     driver) can never reach them because parallel tiles only run when
    //     every GPU stage is inactive;
    //   * progress, cancel, tile-filter and the tile ORDER belong to the
    //     drivers below;
    //   * the tiled output, the gradient-seam staging and the hole-area
    //     recorder are shared behind mutexes whose critical sections are
    //     short disjoint-rectangle copies (or atomic counters), so lock
    //     order cannot influence any bytes.
    // Returns `Ok(used_gpu)` (always `false` without the `gpu` feature or on
    // the parallel driver).
    /// Warped canvas blocks shared by the tiles of one render pass
    /// (2026-12-09 render-speed work). A work tile overlaps its neighbours'
    /// cores by its halo, so warping every tile directly warps most canvas
    /// pixels two to three times. The cache warps each aligned block once
    /// with [`warp_rect_cpu`] and copies the tiles out of the blocks; it
    /// frees a block after the last tile that reads it.
    struct WarpBlockCache {
        size: u32,
        cols: u32,
        out_w: u32,
        out_h: u32,
        slots: Vec<std::sync::Mutex<Option<std::sync::Arc<WarpBlockSlot>>>>,
        users: Vec<std::sync::atomic::AtomicU32>,
        /// Whole-block image buffers of freed blocks, reused by later
        /// blocks: fresh allocations were faulted in page by page.
        free: std::sync::Mutex<Vec<WarpBlockImage>>,
        /// Bytes held by live blocks; past `LIVE_BUDGET` tiles warp their
        /// rect directly instead of creating blocks.
        live: std::sync::atomic::AtomicUsize,
    }

    #[derive(Default)]
    struct WarpBlockSlot {
        /// Set by the first tile that starts warping the block.
        claimed: std::sync::atomic::AtomicBool,
        /// `None` when the warp failed; the error waits in `error` for the
        /// first tile that reads the block.
        block: std::sync::OnceLock<Option<WarpBlock>>,
        error: std::sync::Mutex<Option<Error>>,
    }

    #[derive(Default)]
    struct WarpScratch {
        rgb: Vec<Vec<f32>>,
        weight: Vec<Vec<f32>>,
        valid: Vec<Vec<u8>>,
        donor: Vec<Vec<u8>>,
    }

    struct WarpBlock {
        coverage: Vec<u8>,
        images: Vec<Option<WarpBlockImage>>,
    }

    /// One image's warp outputs over the bounding box `(x0, y0, w, h)`
    /// (canvas pixels) of its stored values in a block; every value outside
    /// the box is zero, and images without a stored value are left out
    /// (their tile buffers stay zero). Images that only clip a block keep a
    /// small box, which matters on sets with many overlapping images.
    struct WarpBlockImage {
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        rgb: Vec<f32>,
        weight: Vec<f32>,
        valid: Vec<u8>,
        donor: Vec<u8>,
    }

    impl WarpBlockImage {
        fn bytes(&self) -> usize {
            self.rgb.len() * 4 + self.weight.len() * 4 + self.valid.len() + self.donor.len()
        }
    }

    impl WarpBlockCache {
        const SIZE: u32 = 256;

        /// Estimated live-block bytes past which a pass warps its tiles
        /// directly. The scorecard sets peak at 0.03-1.14 GB; a 25-image set
        /// (12 images per pixel) peaked at 2.9 GB, and the memory pressure
        /// cost more than the shared warp saved (+25% wall).
        const ESTIMATE_LIMIT: f64 = 1_200.0 * 1_048_576.0;
        /// Backstop for a misestimate: past this many bytes of live blocks,
        /// tiles warp their rect directly instead of creating blocks.
        const LIVE_BUDGET: usize = 1_536 << 20;

        /// A cache for the work rects of the tiles this pass renders.
        fn for_pass(
            out_w: u32,
            out_h: u32,
            images_per_pixel: Option<f64>,
            source_pixels: u64,
            rects: impl Iterator<Item = (u32, u32, u32, u32)>,
        ) -> Option<Self> {
            let size = Self::SIZE;
            let cols = out_w.div_ceil(size);
            let rows = out_h.div_ceil(size);
            let mut users = vec![0u32; (cols as usize) * (rows as usize)];
            let mut any = false;
            let (mut lx, mut ly, mut hx, mut hy, mut band) = (u32::MAX, u32::MAX, 0, 0, 0);
            for (x0, y0, w, h) in rects {
                if w == 0 || h == 0 {
                    continue;
                }
                any = true;
                (lx, ly, hx, hy) = (lx.min(x0), ly.min(y0), hx.max(x0 + w), hy.max(y0 + h));
                band = band.max(h);
                for by in y0 / size..=(y0 + h - 1) / size {
                    for bx in x0 / size..=(x0 + w - 1) / size {
                        users[(by * cols + bx) as usize] += 1;
                    }
                }
            }
            if !any {
                return None;
            }
            // Live blocks: one band of work-tile rows across the rendered
            // area, times the images stored per pixel (estimated as source
            // pixels over that area; 17 bytes per stored sample). On the
            // scorecard this tracks the measured peak within -35%..+20%.
            let area = u64::from(hx - lx) * u64::from(hy - ly);
            let per_pixel =
                (source_pixels as f64 / area as f64).min(images_per_pixel.unwrap_or(f64::INFINITY));
            let estimate = f64::from(band + size) * f64::from(hx - lx) * per_pixel * 17.0;
            (estimate <= Self::ESTIMATE_LIMIT).then(|| Self {
                size,
                cols,
                out_w,
                out_h,
                slots: users.iter().map(|_| std::sync::Mutex::new(None)).collect(),
                users: users
                    .into_iter()
                    .map(std::sync::atomic::AtomicU32::new)
                    .collect(),
                free: std::sync::Mutex::new(Vec::new()),
                live: std::sync::atomic::AtomicUsize::new(0),
            })
        }

        fn slot(&self, index: usize) -> std::sync::Arc<WarpBlockSlot> {
            self.slots[index]
                .lock()
                .expect("warp block slot mutex poisoned")
                .get_or_insert_with(Default::default)
                .clone()
        }

        fn warp_block(&self, ctx: &TileLoopCtx<'_>, bx: u32, by: u32) -> Result<WarpBlock, Error> {
            let (x0, y0) = (bx * self.size, by * self.size);
            let (w, h) = (
                self.size.min(self.out_w - x0),
                self.size.min(self.out_h - y0),
            );
            let (n, px) = (ctx.n, (w as usize) * (h as usize));
            let full = (self.size as usize) * (self.size as usize);
            // Per-thread zeroed scratch, sized for a whole block: a fresh
            // allocation per block was faulted in page by page. The warp
            // runs serially here, so the borrow never re-enters.
            thread_local! {
                static SCRATCH: std::cell::RefCell<WarpScratch> =
                    std::cell::RefCell::new(WarpScratch::default());
            }
            SCRATCH.with(|scratch| {
                let mut guard = scratch.borrow_mut();
                let scratch = &mut *guard;
                let donors = if ctx.gradient_post { n } else { 0 };
                if scratch.rgb.len() != n || scratch.donor.len() != donors {
                    scratch.rgb = (0..n).map(|_| vec![0.0; full * 3]).collect();
                    scratch.weight = (0..n).map(|_| vec![0.0; full]).collect();
                    scratch.valid = (0..n).map(|_| vec![0; full]).collect();
                    scratch.donor = (0..donors).map(|_| vec![0; full]).collect();
                }
                // Exact-length views: the band split sizes its last band
                // from the coverage length.
                let mut coverage = vec![0u8; px];
                let status = warp_rect_cpu(
                    ctx,
                    (x0, y0, w, h),
                    &mut scratch.rgb,
                    &mut scratch.weight,
                    &mut scratch.valid,
                    &mut coverage,
                    &mut scratch.donor,
                    false,
                );
                // Move out the bounding box of every image that stored a
                // value and re-zero it in the scratch; an image that stored
                // nothing is still all zero.
                let bw = w as usize;
                let images: Vec<Option<WarpBlockImage>> = (0..n)
                    .map(|i| {
                        let rgb = &mut scratch.rgb[i][..px * 3];
                        let weight = &mut scratch.weight[i][..px];
                        let valid = &mut scratch.valid[i][..px];
                        let donor: &mut [u8] = match scratch.donor.get_mut(i) {
                            Some(donor) => &mut donor[..px],
                            None => &mut [],
                        };
                        let stored = |p: usize| {
                            rgb[3 * p..3 * p + 3].iter().any(|v| v.to_bits() != 0)
                                || weight[p].to_bits() != 0
                                || valid[p] != 0
                                || donor.get(p).is_some_and(|&v| v != 0)
                        };
                        let (mut lx, mut ly, mut hx, mut hy) = (usize::MAX, usize::MAX, 0, 0);
                        for y in 0..h as usize {
                            for x in 0..bw {
                                if stored(y * bw + x) {
                                    lx = lx.min(x);
                                    hx = hx.max(x);
                                    ly = ly.min(y);
                                    hy = hy.max(y);
                                }
                            }
                        }
                        if lx == usize::MAX {
                            return None;
                        }
                        let (iw, ih) = (hx - lx + 1, hy - ly + 1);
                        let mut image = self
                            .free
                            .lock()
                            .expect("warp block pool poisoned")
                            .pop()
                            .unwrap_or_else(|| WarpBlockImage {
                                x0: 0,
                                y0: 0,
                                w: 0,
                                h: 0,
                                rgb: Vec::new(),
                                weight: Vec::new(),
                                valid: Vec::new(),
                                donor: Vec::new(),
                            });
                        image.x0 = x0 + lx as u32;
                        image.y0 = y0 + ly as u32;
                        image.w = iw as u32;
                        image.h = ih as u32;
                        image.rgb.clear();
                        image.weight.clear();
                        image.valid.clear();
                        image.donor.clear();
                        for y in ly..=hy {
                            let row = y * bw + lx;
                            image.rgb.extend_from_slice(&rgb[3 * row..3 * (row + iw)]);
                            image.weight.extend_from_slice(&weight[row..row + iw]);
                            image.valid.extend_from_slice(&valid[row..row + iw]);
                            rgb[3 * row..3 * (row + iw)].fill(0.0);
                            weight[row..row + iw].fill(0.0);
                            valid[row..row + iw].fill(0);
                            if !donor.is_empty() {
                                image.donor.extend_from_slice(&donor[row..row + iw]);
                                donor[row..row + iw].fill(0);
                            }
                        }
                        Some(image)
                    })
                    .collect();
                let bytes = images
                    .iter()
                    .flatten()
                    .map(|image: &WarpBlockImage| image.bytes())
                    .sum::<usize>()
                    + coverage.len();
                status?;
                self.live
                    .fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
                Ok(WarpBlock { coverage, images })
            })
        }

        /// Count one tile off each block; free the blocks it read last.
        fn release(&self, blocks: &[(u32, u32)]) {
            for &(bx, by) in blocks {
                let index = (by * self.cols + bx) as usize;
                if self.users[index].fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
                    let slot = self.slots[index]
                        .lock()
                        .expect("warp block slot mutex poisoned")
                        .take();
                    // Every reader has dropped its handle by now.
                    let block = slot
                        .and_then(|slot| std::sync::Arc::try_unwrap(slot).ok())
                        .and_then(|slot| slot.block.into_inner().flatten());
                    if let Some(block) = block {
                        let bytes = block
                            .images
                            .iter()
                            .flatten()
                            .map(WarpBlockImage::bytes)
                            .sum::<usize>()
                            + block.coverage.len();
                        self.live
                            .fetch_sub(bytes, std::sync::atomic::Ordering::Relaxed);
                        self.free
                            .lock()
                            .expect("warp block pool poisoned")
                            .extend(block.images.into_iter().flatten());
                    }
                }
            }
        }

        /// Fill the zeroed buffers of the work rect `(x0, y0, w, h)` from
        /// the blocks it overlaps, warping the blocks no tile has warped yet.
        #[allow(clippy::too_many_arguments)]
        fn fill(
            &self,
            ctx: &TileLoopCtx<'_>,
            (x0, y0, w, h): (u32, u32, u32, u32),
            image_tiles_rgb: &mut [Vec<f32>],
            weight_tiles: &mut [Vec<f32>],
            validity_tiles: &mut [Vec<u8>],
            coverage: &mut [u8],
            donor_valid: &mut [Vec<u8>],
        ) -> Result<(), Error> {
            use rayon::prelude::*;
            if w == 0 || h == 0 {
                return Ok(());
            }
            let size = self.size;
            let blocks: Vec<(u32, u32)> = (y0 / size..=(y0 + h - 1) / size)
                .flat_map(|by| (x0 / size..=(x0 + w - 1) / size).map(move |bx| (bx, by)))
                .collect();
            if self.live.load(std::sync::atomic::Ordering::Relaxed) > Self::LIVE_BUDGET {
                let result = warp_rect_cpu(
                    ctx,
                    (x0, y0, w, h),
                    image_tiles_rgb,
                    weight_tiles,
                    validity_tiles,
                    coverage,
                    donor_valid,
                    true,
                );
                self.release(&blocks);
                return result;
            }
            let slots: Vec<std::sync::Arc<WarpBlockSlot>> = blocks
                .iter()
                .map(|&(bx, by)| self.slot((by * self.cols + bx) as usize))
                .collect();
            let init = |slot: &WarpBlockSlot, (bx, by): (u32, u32)| {
                slot.block
                    .get_or_init(|| match self.warp_block(ctx, bx, by) {
                        Ok(block) => Some(block),
                        Err(e) => {
                            *slot.error.lock().expect("warp block error mutex poisoned") = Some(e);
                            None
                        }
                    });
            };
            // Warp the blocks no other tile has started, then wait for the
            // ones a neighbour is still warping.
            slots.par_iter().zip(&blocks).for_each(|(slot, &block)| {
                if !slot.claimed.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    init(slot, block);
                }
            });
            for (slot, &block) in slots.iter().zip(&blocks) {
                init(slot, block);
            }
            let result = (|| {
                let mut ready = Vec::with_capacity(slots.len());
                for (&(bx, by), slot) in blocks.iter().zip(&slots) {
                    match slot.block.get().and_then(Option::as_ref) {
                        Some(block) => ready.push((bx, by, block)),
                        None => {
                            return Err(slot
                                .error
                                .lock()
                                .expect("warp block error mutex poisoned")
                                .take()
                                .unwrap_or_else(|| Error::InvalidControlPoints {
                                    message: "warp of a shared canvas block failed".to_string(),
                                }))
                        }
                    }
                }
                // Copy the overlap of each block with the work rect, row by
                // row: per-image buffers in parallel, then the coverage.
                // All-zero row segments are skipped: the tile buffers start
                // zeroed, and writing them would fault in pages the direct
                // warp never touches.
                // Copy rows of the box `(bx0, by0, bw, bh)` (canvas pixels,
                // `k` values per pixel) that fall inside the work rect.
                // "Zero" is all bits clear: a -0.0 is copied.
                trait Bits: Copy {
                    fn is_clear(&self) -> bool;
                }
                impl Bits for f32 {
                    fn is_clear(&self) -> bool {
                        self.to_bits() == 0
                    }
                }
                impl Bits for u8 {
                    fn is_clear(&self) -> bool {
                        *self == 0
                    }
                }
                fn copy_box<T: Bits>(
                    dst: &mut [T],
                    src: &[T],
                    (bx0, by0, bw, bh): (u32, u32, u32, u32),
                    (x0, y0, w, h): (u32, u32, u32, u32),
                    k: usize,
                ) {
                    let (cx0, cy0) = (bx0.max(x0), by0.max(y0));
                    let (cx1, cy1) = ((bx0 + bw).min(x0 + w), (by0 + bh).min(y0 + h));
                    if cx0 >= cx1 {
                        return;
                    }
                    let len = (cx1 - cx0) as usize * k;
                    for y in cy0..cy1 {
                        let s = (((y - by0) * bw + (cx0 - bx0)) as usize) * k;
                        let d = (((y - y0) * w + (cx0 - x0)) as usize) * k;
                        let src = &src[s..s + len];
                        if !src.iter().all(Bits::is_clear) {
                            dst[d..d + len].copy_from_slice(src);
                        }
                    }
                }
                let rect = (x0, y0, w, h);
                let mut donor_rest = donor_valid.iter_mut();
                let per_image: Vec<_> = image_tiles_rgb
                    .iter_mut()
                    .zip(weight_tiles.iter_mut())
                    .zip(validity_tiles.iter_mut())
                    .map(|((rgb, weight), valid)| (rgb, weight, valid, donor_rest.next()))
                    .enumerate()
                    .collect();
                per_image
                    .into_par_iter()
                    .for_each(|(i, (rgb, weight, valid, mut donor))| {
                        for &(_, _, block) in &ready {
                            let Some(image) = &block.images[i] else {
                                continue;
                            };
                            let area = (image.x0, image.y0, image.w, image.h);
                            copy_box(rgb, &image.rgb, area, rect, 3);
                            copy_box(weight, &image.weight, area, rect, 1);
                            copy_box(valid, &image.valid, area, rect, 1);
                            if let Some(donor) = donor.as_mut() {
                                copy_box(donor, &image.donor, area, rect, 1);
                            }
                        }
                    });
                for &(bx, by, block) in &ready {
                    let (bx0, by0) = (bx * size, by * size);
                    let area = (
                        bx0,
                        by0,
                        size.min(self.out_w - bx0),
                        size.min(self.out_h - by0),
                    );
                    copy_box(coverage, &block.coverage, area, rect, 1);
                }
                Ok(())
            })();
            drop(slots);
            self.release(&blocks);
            result
        }
    }

    /// CPU warp of the canvas rect `(x0, y0, w, h)` into zeroed buffers of
    /// that rect. Every stored value depends only on the canvas pixel (the
    /// warp grid and its cell checks are canvas-aligned, the seam memo is
    /// render-wide), so a tile warped directly and a tile copied out of
    /// warped blocks hold the same bytes.
    #[allow(clippy::too_many_arguments)]
    fn warp_rect_cpu(
        ctx: &TileLoopCtx<'_>,
        (work_x0, work_y0, work_w, work_h): (u32, u32, u32, u32),
        image_tiles_rgb: &mut [Vec<f32>],
        weight_tiles: &mut [Vec<f32>],
        validity_tiles: &mut [Vec<u8>],
        coverage: &mut [u8],
        donor_valid: &mut [Vec<u8>],
        parallel: bool,
    ) -> Result<(), Error> {
        let TileLoopCtx {
            params,
            editor,
            masks,
            cameras,
            rots,
            dims,
            gains,
            sources,
            vignetting,
            seam,
            seam_memo,
            seam_reach,
            seam_align,
            blend_priority_factors,
            effective_seam,
            gradient_post,
            n,
            out_w,
            out_h,
            legacy_view,
            has_localwarp,
            rot_inv,
            default_axis,
            depth_hints,
            parallax_px,
            ..
        } = *ctx;
        let output_dir = |x: u32, y: u32| {
            if legacy_view {
                world_direction_for_output(editor.projection, out_w, out_h, x, y)
            } else {
                world_direction_for_output_with_editor(editor, &rot_inv, x, y)
            }
        };
        let bent_dir = |bend: &crate::render::seam_align::Bend, x: u32, y: u32| {
            let (x, y) = bend.source_of(x, y);
            if legacy_view {
                world_direction_for_output_f64(editor.projection, out_w, out_h, x, y)
            } else {
                world_direction_for_output_with_editor_f64(editor, &rot_inv, x, y)
            }
        };
        let needed = |i: usize| {
            seam_reach.is_none_or(|reach| reach.needs_in(i, (work_x0, work_y0, work_w, work_h)))
        };
        // Coarse-grid warp (render::warp_grid): interpolate source
        // coordinates between exactly projected canvas-aligned nodes.
        // Needs a per-image map that depends only on the output pixel:
        // no localwarp displacement, no per-pixel parallax plane axis.
        let warp_grid = (!has_localwarp && !parallax_px.is_some_and(|p| p.enabled())).then(|| {
            crate::render::warp_grid::WarpGrid::build_subset(
                &crate::render::warp_grid::WarpGridInputs {
                    rots,
                    cameras,
                    dims,
                    plane_axis: default_axis.as_str(),
                },
                n,
                needed,
                work_x0,
                work_y0,
                work_w,
                work_h,
                out_w,
                out_h,
                output_dir,
            )
        });
        // Per-image vignetting parameters and radius constants, looked
        // up once per tile instead of per pixel and image (same values).
        let vignette_per_image: Vec<
            Option<(
                crate::photometric::vignetting::VignettingParams,
                crate::photometric::vignetting::RadiusNorm,
            )>,
        > = (0..n)
            .map(|i| {
                let params = vignetting?.vignetting_for_image(i)?;
                let (img_w, img_h) = dims[i];
                Some((
                    params,
                    crate::photometric::vignetting::RadiusNorm::new(&cameras[i], img_w, img_h),
                ))
            })
            .collect();
        let sample_gains: Vec<SampleGain> = (0..n)
            .map(|i| SampleGain::new(gains, i, sources[i].clips_at_white()))
            .collect();
        // Images the grid rules out for the whole tile (every cell Skip)
        // never yield a sample; dropping them once per tile instead of
        // testing them at every pixel leaves the samples unchanged.
        let tile_images: Vec<usize> = (0..n)
            .filter(|&i| needed(i) && warp_grid.as_ref().is_none_or(|grid| grid.samples_image(i)))
            .collect();
        // The per-sample body, shared by both loop orders below. It
        // writes only pixel `p` of each tile, so the visiting order of
        // (pixel, image) pairs does not change the result.
        let sample_into = |band: &mut WarpBand<'_>,
                           i: usize,
                           ox: u32,
                           oy: u32,
                           wx: u32,
                           wy: u32,
                           sx: f64,
                           sy: f64|
         -> Result<(), Error> {
            let (img_w, img_h) = dims[i];
            let (exclude, include) = mask_weights_or_zero(masks, i, img_w, img_h, sx, sy)?;

            if params.mask_behavior == MaskBehavior::Transparent && exclude >= 0.999 {
                return Ok(());
            }

            // A forced seam only applies when a seam map was actually
            // built by the caller; otherwise fall back to feather
            // weights (degenerate caller, not a broken render).
            let seam_active = effective_seam == SeamEnable::On && seam.is_some();
            let mut w = if seam_active {
                seam_weight_for_output_pixel_shared(
                    SeamEnable::On,
                    seam,
                    i as u16,
                    ox,
                    oy,
                    seam_memo,
                    u32::from(!gradient_post) * DEFAULT_TRANSITION_RADIUS_PX,
                )
            } else {
                feather_weight(img_w, img_h, sx, sy) as f32
            };

            // Red excludes, green prefers (red wins when both are set).
            w = mask_adjusted_weight(w, exclude, include, params.mask_behavior);

            // Blend Priority (seam finding off): the
            // crossfade share scales by blend_priority/100, applied
            // after the mask adjustment so the green-preference
            // floor lives in feather space and the priority scales
            // the final share. Fusion scores (computed below from
            // these weights) still multiply the crossfade, and the
            // feather-radius softening passes the constant factor
            // through linearly.
            if !seam_active {
                if let Some(factors) = blend_priority_factors.as_ref() {
                    w *= factors[i];
                }
            }

            // Gradient ownership-fallback validity (gradient_post
            // only): a sample is usable iff the projection lands
            // inside the source — the bilinear samplers return
            // black for out-of-bounds coordinates, so recording an
            // out-of-bounds "sample" would poison the staged
            // composite with a fake black pixel. Under the hard
            // cut such a pixel previously rendered black (or, when
            // the projection failed outright, transparent) with no
            // repair; the post-loop fallback now promotes a
            // covering neighbor's valid sample instead. Valid
            // zero-weight samples are kept as donors with an exact
            // zero blend weight.
            //
            // Coverage convention (blend::mod docs): in EVERY
            // mode a sample is stored for every covered pixel —
            // also where the blend weight is 0 (non-owner under
            // the seam crossfade, blend priority 0, seam_only
            // mask) — so the multiband/pyramid plates hold real
            // content over each image's full coverage instead of
            // an artificial content→black step at the weight
            // support boundary. The blend weight stays exact 0
            // there; `validity_tiles` records "sample present" for
            // the blenders (softening clip + fusion-score
            // contrast), and `coverage` keeps its historical
            // meaning (a weighted contributor exists) so hole
            // semantics are unchanged. narrows "covered":
            // source alpha ≤ ALPHA_MIN_COVERAGE is NOT a sample
            // (see the store site below).
            if gradient_post {
                let sample_in_bounds = sx >= 0.0
                    && sy >= 0.0
                    && sx <= f64::from(img_w - 1)
                    && sy <= f64::from(img_h - 1);
                if !sample_in_bounds {
                    return Ok(());
                }
                // A fully red-masked sample must not become a
                // repair donor either: the ownership fallback
                // promotes donors into the composite, which would
                // smuggle an excluded image's pixels back in
                // (transparent mode already skipped these above;
                // seam_only mode only zeroes the weight).
                if exclude >= 0.999 {
                    return Ok(());
                }
            }

            let (sampled, src_alpha) =
                sources[i].sample_bilinear_linear_rgba(sx, sy, params.color_policy.input_decode);

            // Source alpha is coverage (blend::mod docs): at
            // or below the threshold the pixel is NOT a sample —
            // nothing is stored (the plate keeps its zero-fill:
            // garbage RGB under transparency must never become
            // pyramid content or a gradient donor), validity and
            // coverage are untouched, exactly as if the
            // projection had missed the source.
            if !crate::sample::alpha_is_coverage(src_alpha) {
                return Ok(());
            }
            // Weights-only model: the alpha enters exactly once,
            // as a multiplier on the effective blend weight (the
            // plate stays straight). Opaque sources sample alpha
            // == 1.0 exactly, so this multiply is exact and the
            // render is byte-identical to the previous behavior.
            w *= src_alpha;

            // Apply vignetting correction
            let mut rgb = sampled;
            if let Some((vig_params, radius)) = &vignette_per_image[i] {
                rgb = apply_vignetting_correction(rgb, *vig_params, radius.at(sx, sy));
            }

            rgb = sample_gains[i].apply(sampled, rgb);

            let p = ((wy - band.y0) as usize) * (work_w as usize) + (wx as usize);
            let bi = p * 3;
            band.rgb[i][bi] = rgb[0];
            band.rgb[i][bi + 1] = rgb[1];
            band.rgb[i][bi + 2] = rgb[2];
            if w <= 1e-6 {
                // Zero-weight sample: keep it (pyramid content +
                // softening-validity donor), force the blend
                // weight to exact zero. A seam_only fully-excluded
                // sample is stored but is NOT a softening donor
                // (the mask excludes the image's contribution
                // there); transparent mode never reaches this
                // point for those pixels.
                band.weight[i][p] = 0.0;
                if !(params.mask_behavior == MaskBehavior::SeamOnly && exclude >= 0.999) {
                    band.valid[i][p] = 1;
                }
            } else {
                band.weight[i][p] = w;
                band.valid[i][p] = 1;
                band.coverage[p] = 1;
            }
            if gradient_post {
                band.donor[i][p] = 1;
                band.coverage[p] = 1;
            }
            Ok(())
        };
        if let Some(grid) = warp_grid.as_ref() {
            // Cell-major order (2026-12-09 render-speed work): each image's
            // mode and corner nodes are read once per 8x8 grid cell
            // instead of per pixel, and a skipped image skips the whole
            // cell. Same coordinates as `source_xy_at` per pixel
            // (`cell_major_lookup_matches_the_pixel_lookup`).
            let cols = grid.locate_columns(work_x0, work_w);
            let rows = grid.locate_rows(work_y0, work_h);
            let runs = |located: &[(u32, f64)]| {
                let mut out: Vec<(u32, std::ops::Range<u32>)> = Vec::new();
                for (k, &(cell, _)) in located.iter().enumerate() {
                    match out.last_mut() {
                        Some((last, range)) if *last == cell => range.end = k as u32 + 1,
                        _ => out.push((cell, k as u32..k as u32 + 1)),
                    }
                }
                out
            };
            let (col_runs, row_runs) = (runs(&cols), runs(&rows));
            // 2026-12-09: each run of grid rows writes only its own
            // pixel rows, so the runs are warped in parallel over split
            // row slices of the tile buffers. Errors keep their order
            // (the first failing run in row order wins).
            use rayon::prelude::*;
            let bands = split_warp_bands(
                image_tiles_rgb,
                weight_tiles,
                validity_tiles,
                coverage,
                donor_valid,
                work_w,
                row_runs.iter().map(|(_, ys)| ys.start),
            );
            let warp_band = |(mut band, (cj, ys)): (
                WarpBand<'_>,
                &(u32, std::ops::Range<u32>),
            )|
             -> Result<(), Error> {
                    let band = &mut band;
                    // Exact output directions, memoized per pixel of the cell
                    // across images (the pixel-major loop's `wdir_memo`).
                    let mut wdir_memo: Vec<Option<nalgebra::Vector3<f64>>> = Vec::new();
                    for (ci, xs) in &col_runs {
                        let run_w = xs.len();
                        wdir_memo.clear();
                        wdir_memo.resize(run_w * ys.len(), None);
                        for &i in &tile_images {
                            let mut cell = grid.cell(i, *ci, *cj);
                            let (x, y) = (work_x0 + xs.start, work_y0 + ys.start);
                            if cell.skips()
                                || seam_reach.is_some_and(|reach| !reach.needs(i, x, y))
                            {
                                continue;
                            }
                            let (img_w, img_h) = dims[i];
                            let bend = seam_align.and_then(|align| align.cell(i, x, y));
                            if let Some(bend) = &bend {
                                cell = cell.moved(bend.corners(out_w, out_h).map(|(x, y)| {
                                    crate::render::project_world_dir_to_pixel_unbounded(
                                        &rots[i],
                                        &cameras[i],
                                        img_w,
                                        img_h,
                                        bent_dir(bend, x, y),
                                        default_axis.as_str(),
                                    )
                                }));
                            }
                            for wy in ys.clone() {
                                let ty = rows[wy as usize].1;
                                let oy = work_y0 + wy;
                                for wx in xs.clone() {
                                    let tx = cols[wx as usize].1;
                                    let ox = work_x0 + wx;
                                    let memo = &mut wdir_memo[(wy - ys.start) as usize * run_w
                                        + (wx - xs.start) as usize];
                                    let projected =
                                        crate::render::warp_grid::WarpGrid::cell_source_xy(
                                            &cell,
                                            tx,
                                            ty,
                                            img_w,
                                            img_h,
                                            || {
                                                project_world_dir_to_pixel(
                                                    &rots[i],
                                                    &cameras[i],
                                                    img_w,
                                                    img_h,
                                                    match &bend {
                                                        Some(bend) => bent_dir(bend, ox, oy),
                                                        None => *memo.get_or_insert_with(|| {
                                                            output_dir(ox, oy)
                                                        }),
                                                    },
                                                    default_axis.as_str(),
                                                )
                                            },
                                        );
                                    let Some((sx, sy)) = projected else {
                                        continue;
                                    };
                                    sample_into(band, i, ox, oy, wx, wy, sx, sy)?;
                                }
                            }
                        }
                    }
                    Ok(())
                };
            // Blocks of the warp cache are warped serially: a rayon wait
            // inside the block's one-time init could steal a task that
            // waits on that same block.
            let results: Vec<Result<(), Error>> = if parallel {
                bands
                    .into_par_iter()
                    .zip(row_runs.par_iter())
                    .map(warp_band)
                    .collect()
            } else {
                bands
                    .into_iter()
                    .zip(row_runs.iter())
                    .map(warp_band)
                    .collect()
            };
            results.into_iter().collect::<Result<(), Error>>()?;
        } else {
            let mut bands = split_warp_bands(
                image_tiles_rgb,
                weight_tiles,
                validity_tiles,
                coverage,
                donor_valid,
                work_w,
                std::iter::once(0),
            );
            let band = &mut bands[0];
            for wy in 0..work_h {
                for wx in 0..work_w {
                    let ox = work_x0 + wx;
                    let oy = work_y0 + wy;

                    // No-localwarp projection is identical for every image: compute it
                    // once per output pixel instead of n times (trig-heavy), and
                    // only when some image projects this pixel exactly.
                    let mut wdir_memo: Option<nalgebra::Vector3<f64>> = None;
                    let mut wdir_no_lw = || *wdir_memo.get_or_insert_with(|| output_dir(ox, oy));
                    // The parallax plane axis is likewise a pure function of
                    // the OUTPUT pixel (it never uses the localwarp
                    // displacement): once per pixel instead of n times.
                    let plane_axis = if warp_grid.is_some() {
                        default_axis
                    } else {
                        crate::parallax::axis_for_output_pixel(
                            parallax_px,
                            default_axis,
                            ox,
                            oy,
                            out_w,
                            out_h,
                            depth_hints,
                        )
                    };

                    let grid_px = warp_grid.as_ref().map(|g| g.pixel(ox, oy));
                    for &i in &tile_images {
                        if seam_reach.is_some_and(|reach| !reach.needs(i, ox, oy)) {
                            continue;
                        }
                        let (img_w, img_h) = dims[i];
                        let projected = if let (Some(grid), Some(px)) =
                            (warp_grid.as_ref(), grid_px.as_ref())
                        {
                            grid.source_xy_at(px, i, img_w, img_h, || {
                                project_world_dir_to_pixel(
                                    &rots[i],
                                    &cameras[i],
                                    img_w,
                                    img_h,
                                    wdir_no_lw(),
                                    plane_axis.as_str(),
                                )
                            })
                        } else {
                            let wdir = if has_localwarp {
                                let (dx, dy) = params
                                    .localwarp
                                    .as_ref()
                                    .and_then(|lw| lw.get(i as u32))
                                    .map(|m| m.disp_at(ox as f64, oy as f64))
                                    .unwrap_or((0.0, 0.0));
                                let x = (ox as f64) + dx;
                                let y = (oy as f64) + dy;
                                if legacy_view {
                                    world_direction_for_output_f64(
                                        editor.projection,
                                        out_w,
                                        out_h,
                                        x,
                                        y,
                                    )
                                } else {
                                    world_direction_for_output_with_editor_f64(
                                        editor, &rot_inv, x, y,
                                    )
                                }
                            } else {
                                wdir_no_lw()
                            };
                            project_world_dir_to_pixel(
                                &rots[i],
                                &cameras[i],
                                img_w,
                                img_h,
                                wdir,
                                plane_axis.as_str(),
                            )
                        };
                        let Some((sx, sy)) = projected else {
                            continue;
                        };

                        sample_into(band, i, ox, oy, wx, wy, sx, sy)?;
                    }
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tile_rgba8(
        ctx: &TileLoopCtx<'_>,
        out_mux: &std::sync::Mutex<QualityOutput<'_>>,
        gradient: Option<&std::sync::Mutex<GradientTileShared<'_>>>,
        hole_recorder: Option<&std::sync::Mutex<&mut crate::fill::area::HoleAreaStaging>>,
        #[cfg(feature = "gpu")] gpu_shared: Option<&GpuShared<'_, '_>>,
        #[cfg(not(feature = "gpu"))] gpu: Option<&GpuTileBundle>,
        tid: RenderTileId,
        chunk: &crate::render::RenderChunk,
        warp_cache: Option<&WarpBlockCache>,
    ) -> Result<bool, Error> {
        let TileLoopCtx {
            params,
            editor,
            masks,
            cameras,
            rots,
            dims,
            gains,
            sources,
            vignetting,
            seam,
            seam_memo,
            blend_priority_factors,
            effective_seam,
            effective_blend,
            gradient_post,
            n,
            out_w,
            out_h,
            tiles_x,
            feather_radius,
            auto_feather,
            auto_end,
            highlight_offsets,
            raw_detail_radius,
            detail_store,
            default_axis,
            depth_hints,
            parallax_px,
            hole_area,
            blender,
            external_layers_ref,
            ..
        } = *ctx;
        let hole_area_eligible = |x: u32, y: u32| match hole_area {
            crate::fill::area::HoleAreaSource::Staged(s) => s.area_eligible(x, y),
            _ => true,
        };
        #[cfg(not(feature = "gpu"))]
        let _ = gpu;
        #[cfg(not(feature = "gpu"))]
        let _ = feather_radius;
        // Only the GPU warp reads these here; the CPU warp takes them from
        // `ctx` in `warp_rect_cpu`.
        #[cfg(not(feature = "gpu"))]
        let _ = (
            masks,
            rots,
            dims,
            seam,
            seam_memo,
            blend_priority_factors,
            effective_seam,
            out_w,
            out_h,
            default_axis,
            depth_hints,
            parallax_px,
        );
        let x0 = chunk.tile_x0;
        let y0 = chunk.tile_y0;
        let tw = chunk.tile_w;
        let th = chunk.tile_h;

        let work_x0 = chunk.work_x0;
        let work_y0 = chunk.work_y0;
        let work_w = chunk.work_w;
        let work_h = chunk.work_h;

        let mut image_tiles_rgb: Vec<Vec<f32>> = (0..n)
            .map(|_| vec![0.0f32; (work_w as usize) * (work_h as usize) * 3])
            .collect();
        let mut weight_tiles: Vec<Vec<f32>> = (0..n)
            .map(|_| vec![0.0f32; (work_w as usize) * (work_h as usize)])
            .collect();
        // Coverage convention (blend::mod docs): per-image "sample present"
        // masks — 1 where the plate holds a real sample — consumed by the
        // blenders (feather-softening clip) and the fusion score (contrast
        // blur validity).
        let mut validity_tiles: Vec<Vec<u8>> = (0..n)
            .map(|_| vec![0u8; (work_w as usize) * (work_h as usize)])
            .collect();
        let mut coverage: Vec<u8> = vec![0u8; (work_w as usize) * (work_h as usize)];
        // Gradient-seam ownership-fallback buffers (gradient_post only):
        // per-image "valid sample available" marks for donor promotion, and
        // the per-pixel actual-source map the staging carries into the
        // corrector solve.
        let mut donor_valid: Vec<Vec<u8>> = if gradient_post {
            (0..n)
                .map(|_| vec![0u8; (work_w as usize) * (work_h as usize)])
                .collect()
        } else {
            Vec::new()
        };
        let mut staged_owner: Vec<u16> =
            vec![crate::blend::gradient::NONE; (work_w as usize) * (work_h as usize)];

        #[cfg(feature = "gpu")]
        let mut used_gpu = false;
        #[cfg(not(feature = "gpu"))]
        let used_gpu = false;
        #[cfg(feature = "gpu")]
        let mut warp_guard = lock_gpu(gpu_shared).filter(|b| b.warp.is_some());
        #[cfg(feature = "gpu")]
        if let Some(gpu) = warp_guard.as_deref_mut() {
            let res: anyhow::Result<()> = (|| {
                let gpu_ctx = gpu
                    .warp
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("gpu warp ctx missing"))?;
                let pre = gpu
                    .precomp
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("gpu warp precomp missing"))?;

                let max_rows = if gpu.max_dispatch_pixels == u32::MAX {
                    work_h
                } else {
                    (gpu.max_dispatch_pixels / work_w).max(1).min(work_h)
                };

                for i in 0..n {
                    let (img_w, img_h) = dims[i];
                    let (mask_w, mask_h, mask_u8) = &gpu.masks_u8[i];
                    let (v_b, v_rmax, v_strength, v_terms) = pre.vig[i];

                    #[allow(unused_assignments)]
                    let mut tmp_input: Option<aurastitch_gpu::warp::WarpInput> = None;
                    let input: &aurastitch_gpu::warp::WarpInput =
                        if let Some(cached) = gpu.cached_inputs.as_ref() {
                            &cached[i]
                        } else {
                            tmp_input = Some(gpu_ctx.sampler.upload_rgba8_with_mask(
                                img_w,
                                img_h,
                                gpu.rgba.as_ref().expect("gpu rgba inputs")[i].as_raw(),
                                pre.input_decode,
                                *mask_w,
                                *mask_h,
                                mask_u8.as_slice(),
                            )?);
                            tmp_input.as_ref().unwrap()
                        };

                    let mut y_off = 0u32;
                    while y_off < work_h {
                        let band_h = (work_h - y_off).min(max_rows);
                        let band_y0 = work_y0 + y_off;
                        let tile_rgba = gpu_ctx.sampler.sample_tile_spherical_from_cached(
                            input,
                            out_w,
                            out_h,
                            work_x0,
                            band_y0,
                            work_w,
                            band_h,
                            pre.r_cw[i],
                            pre.lens[i],
                            pre.gain[i].gain,
                            pre.gain[i].white,
                            v_b,
                            v_rmax,
                            v_strength,
                            v_terms,
                            pre.use_feather,
                        )?;

                        for (p_band, tile_px) in tile_rgba.iter().enumerate() {
                            let mut w = tile_px[3];
                            if w <= 0.0 {
                                continue;
                            }
                            let wx = (p_band as u32) % work_w;
                            let wy = (p_band as u32) / work_w;
                            let p = ((y_off + wy) as usize) * (work_w as usize) + (wx as usize);

                            if effective_seam == SeamEnable::On && seam.is_some() {
                                let ox = work_x0 + wx;
                                let oy = band_y0 + wy;
                                let seam_weight = seam_weight_for_output_pixel_shared(
                                    effective_seam,
                                    seam,
                                    i as u16,
                                    ox,
                                    oy,
                                    seam_memo,
                                    u32::from(!gradient_post) * DEFAULT_TRANSITION_RADIUS_PX,
                                );
                                w *= seam_weight;
                            } else if let Some(factors) = blend_priority_factors.as_ref() {
                                // Blend Priority (seam finding is
                                // off here: the GPU warp alpha is the feather
                                // crossfade weight). Must match the parity
                                // reference below.
                                w *= factors[i];
                            }
                            // Coverage convention (blend::mod docs): every
                            // sampled pixel is stored, also at zero blend
                            // weight (the tile alpha above is the sampler's
                            // own validity mark — fully-masked pixels never
                            // reach this point, and the kernel folds
                            // the source alpha (thresholded at
                            // ALPHA_MIN_COVERAGE) into it, so transparent
                            // source pixels never reach it either). Zero-weight
                            // samples are kept as pyramid content / gradient
                            // donors with an exact zero blend weight;
                            // `coverage` (a weighted contributor exists) is
                            // unchanged.

                            let bi = p * 3;
                            image_tiles_rgb[i][bi] = tile_rgba[p_band][0];
                            image_tiles_rgb[i][bi + 1] = tile_rgba[p_band][1];
                            image_tiles_rgb[i][bi + 2] = tile_rgba[p_band][2];
                            if w <= 1e-6 {
                                // Zero-weight sample: keep it, force the blend
                                // weight to exact zero.
                                weight_tiles[i][p] = 0.0;
                                validity_tiles[i][p] = 1;
                            } else {
                                weight_tiles[i][p] = w;
                                validity_tiles[i][p] = 1;
                                coverage[p] = 1;
                            }
                            if gradient_post {
                                donor_valid[i][p] = 1;
                                coverage[p] = 1;
                            }
                        }
                        y_off += band_h;
                    }
                }

                let parity_env = std::env::var("AURASTITCH_GPU_PARITY").ok();
                let parity_cfg_on =
                    parity_env.as_deref() != Some("0") && parity_env.as_deref() != Some("off");
                let parity_enabled = !*gpu.parity_checked && parity_cfg_on;
                if !*gpu.parity_checked && !parity_cfg_on {
                    if let Some(diag) = gpu.diag.as_deref_mut() {
                        if let Some(g) = diag.gpu_warp.as_mut() {
                            if g.parity.is_none() {
                                g.parity = Some(GpuWarpParityDiagnostics {
                                    enabled: false,
                                    checked: false,
                                    tripped: false,
                                    samples: 0,
                                    max_abs: 0.0,
                                    mean_abs: 0.0,
                                    tolerance_max_abs: 2e-3,
                                    tolerance_mean_abs: 5e-4,
                                    rgb_alpha_edge_skips: 0,
                                });
                            }
                        }
                    }
                }
                if parity_enabled {
                    let samples = 16usize;
                    let mut pts: Vec<(u32, u32)> = Vec::with_capacity(samples);
                    let mut seed: u64 = (work_w as u64) << 32 | (work_h as u64);
                    for _ in 0..samples {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        let x = (seed as u32) % work_w;
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        let y = (seed as u32) % work_h;
                        pts.push((x, y));
                    }

                    let mut max_abs = 0.0f32;
                    let mut sum_abs = 0.0f64;
                    let mut count = 0u64;

                    for i in 0..n {
                        let (img_w, img_h) = dims[i];
                        for (wx, wy) in pts.iter().copied() {
                            let ox = work_x0 + wx;
                            let oy = work_y0 + wy;
                            let p = (wy as usize) * (work_w as usize) + (wx as usize);

                            let seam_weight = seam_weight_for_output_pixel_shared(
                                effective_seam,
                                seam,
                                i as u16,
                                ox,
                                oy,
                                seam_memo,
                                u32::from(!gradient_post) * DEFAULT_TRANSITION_RADIUS_PX,
                            );
                            if effective_seam == SeamEnable::On
                                && seam.is_some()
                                && seam_weight <= 1e-6
                            {
                                let w_g = weight_tiles[i][p];
                                max_abs = max_abs.max(w_g.abs());
                                sum_abs += (w_g as f64).abs();
                                count += 1;
                                continue;
                            }

                            let wdir = crate::render::world_direction_for_output(
                                editor.projection,
                                out_w,
                                out_h,
                                ox,
                                oy,
                            );
                            let plane_axis = crate::parallax::axis_for_output_pixel(
                                parallax_px,
                                default_axis,
                                ox,
                                oy,
                                out_w,
                                out_h,
                                depth_hints,
                            );
                            let Some((sx, sy)) = crate::render::project_world_dir_to_pixel(
                                &rots[i],
                                &cameras[i],
                                img_w,
                                img_h,
                                wdir,
                                plane_axis.as_str(),
                            ) else {
                                let w_g = weight_tiles[i][p];
                                max_abs = max_abs.max(w_g.abs());
                                sum_abs += (w_g as f64).abs();
                                count += 1;
                                continue;
                            };

                            let (exclude, include) =
                                mask_weights_or_zero(masks, i, img_w, img_h, sx, sy)?;
                            if params.mask_behavior == MaskBehavior::Transparent && exclude >= 0.999
                            {
                                let w_g = weight_tiles[i][p];
                                max_abs = max_abs.max(w_g.abs());
                                sum_abs += (w_g as f64).abs();
                                count += 1;
                                continue;
                            }

                            let mut w_ref = if effective_seam == SeamEnable::Off || seam.is_none() {
                                let mut wf =
                                    crate::render::feather_weight(img_w, img_h, sx, sy) as f32;
                                // Blend Priority parity: must match the GPU
                                // band loop's feather-branch multiply above.
                                if let Some(factors) = blend_priority_factors.as_ref() {
                                    wf *= factors[i];
                                }
                                wf
                            } else {
                                seam_weight
                            };
                            // Red excludes, green prefers (red wins when both
                            // are set) -- must match mask_adjusted_weight.
                            w_ref =
                                mask_adjusted_weight(w_ref, exclude, include, params.mask_behavior);
                            if w_ref <= 1e-6 {
                                w_ref = 0.0;
                            }

                            // Compare at the kernel's effective hardware
                            // bilinear position (see `gpu_kernel_bilinear_pos`):
                            // since the center-sampling convention fix this is
                            // the CPU position itself; parity judges the lens
                            // math plus f32 arithmetic noise. The kernel
                            // folds the sampled source alpha (thresholded at
                            // ALPHA_MIN_COVERAGE) into its output alpha, so the
                            // reference folds the same sampled alpha into both
                            // the weight and the kernel's sampling mark.
                            let (qx, qy) = gpu_kernel_bilinear_pos(sx, sy, img_w, img_h);
                            let (rgb_s, a_s) = sources[i].sample_bilinear_linear_rgba(
                                qx,
                                qy,
                                params.color_policy.input_decode,
                            );
                            let a_ref = if crate::sample::alpha_is_coverage(a_s) {
                                a_s
                            } else {
                                0.0f32
                            };
                            w_ref *= a_ref;

                            // The kernel samples (and the coverage convention
                            // stores) whenever the KERNEL's own output alpha is
                            // positive — feather × (transparent-mode) mask ×
                            // source alpha when the seam is off, mask × source
                            // alpha when it is on — independently of the blend
                            // weight. The reference compares the real sample at
                            // those pixels too.
                            let kernel_alpha = if effective_seam == SeamEnable::On && seam.is_some()
                            {
                                if params.mask_behavior == MaskBehavior::Transparent {
                                    (1.0 - exclude) as f32
                                } else {
                                    1.0f32
                                }
                            } else {
                                crate::render::feather_weight(img_w, img_h, sx, sy) as f32
                                    * if params.mask_behavior == MaskBehavior::Transparent {
                                        (1.0 - exclude) as f32
                                    } else {
                                        1.0f32
                                    }
                            } * a_ref;
                            let rgb_ref = if kernel_alpha > 0.0 {
                                let mut rgb = rgb_s;
                                if let Some(vignette_res) = vignetting {
                                    if let Some(vig_params) = vignette_res.vignetting_for_image(i) {
                                        let r_norm =
                                            crate::photometric::vignetting::radius_norm_for_pixel(
                                                &cameras[i],
                                                img_w,
                                                img_h,
                                                sx,
                                                sy,
                                            );
                                        rgb = apply_vignetting_correction(rgb, vig_params, r_norm);
                                    }
                                }
                                rgb = SampleGain::new(gains, i, sources[i].clips_at_white())
                                    .apply(rgb_s, rgb);
                                rgb
                            } else {
                                [0.0f32, 0.0, 0.0]
                            };

                            let w_g = weight_tiles[i][p];
                            let bi = p * 3;
                            let rgb_g = [
                                image_tiles_rgb[i][bi],
                                image_tiles_rgb[i][bi + 1],
                                image_tiles_rgb[i][bi + 2],
                            ];

                            let diffs = [
                                (w_g - w_ref).abs(),
                                (rgb_g[0] - rgb_ref[0]).abs(),
                                (rgb_g[1] - rgb_ref[1]).abs(),
                                (rgb_g[2] - rgb_ref[2]).abs(),
                            ];
                            for d in diffs {
                                max_abs = max_abs.max(d);
                                sum_abs += d as f64;
                                count += 1;
                            }
                        }
                    }

                    let mean_abs = if count == 0 {
                        0.0
                    } else {
                        sum_abs / count as f64
                    };
                    let tol_max_abs: f32 = 2e-3;
                    let tol_mean_abs: f64 = 5e-4;
                    let tripped = max_abs > tol_max_abs || mean_abs > tol_mean_abs;

                    if let Some(diag) = gpu.diag.as_deref_mut() {
                        if let Some(g) = diag.gpu_warp.as_mut() {
                            g.parity = Some(GpuWarpParityDiagnostics {
                                enabled: true,
                                checked: true,
                                tripped,
                                samples: samples as u32,
                                max_abs,
                                mean_abs,
                                tolerance_max_abs: tol_max_abs,
                                tolerance_mean_abs: tol_mean_abs,
                                rgb_alpha_edge_skips: 0,
                            });
                        }
                    }

                    if tripped {
                        anyhow::bail!(
                            "gpu warp parity gate failed: max_abs={max_abs} mean_abs={mean_abs}"
                        );
                    }
                    *gpu.parity_checked = true;
                }

                Ok(())
            })();

            match res {
                Ok(()) => {
                    used_gpu = true;
                }
                Err(e) => {
                    gpu.failed = true;
                    let msg = format!("{e:#}");
                    if msg.contains("gpu warp parity gate failed") {
                        tracing::warn!(
                            "gpu warp parity gate tripped; disabling GPU for remainder of render"
                        );
                        *gpu.warp = None;
                        *gpu.cached_inputs = None;
                        *gpu.precomp = None;
                        if let Some(diag) = gpu.diag.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.fallback_reason =
                                    Some("gpu warp disabled: parity gate tripped".to_string());
                            }
                        }
                    }
                    tracing::warn!("gpu warp tile failed; falling back to CPU: {msg}");

                    // IMPORTANT: the GPU path writes into the same per-tile buffers that the
                    // CPU path uses. If the GPU attempt partially populated these buffers
                    // before failing, we must clear them to avoid blending stale/incorrect
                    // values after we fall back to CPU.
                    for t in image_tiles_rgb.iter_mut() {
                        t.fill(0.0);
                    }
                    for t in weight_tiles.iter_mut() {
                        t.fill(0.0);
                    }
                    coverage.fill(0);
                    // Gradient donors too: the GPU loop marks donor_valid for
                    // every sample it staged, and the ownership fallback
                    // trusts those marks — stale marks after a fallback would
                    // promote donors whose RGB was just zeroed above.
                    for t in donor_valid.iter_mut() {
                        t.fill(0);
                    }
                }
            }
        }
        #[cfg(feature = "gpu")]
        drop(warp_guard);

        if !used_gpu {
            match warp_cache {
                Some(cache) => cache.fill(
                    ctx,
                    (work_x0, work_y0, work_w, work_h),
                    &mut image_tiles_rgb,
                    &mut weight_tiles,
                    &mut validity_tiles,
                    &mut coverage,
                    &mut donor_valid,
                )?,
                None => warp_rect_cpu(
                    ctx,
                    (work_x0, work_y0, work_w, work_h),
                    &mut image_tiles_rgb,
                    &mut weight_tiles,
                    &mut validity_tiles,
                    &mut coverage,
                    &mut donor_valid,
                    true,
                )?,
            }
        }

        // Hole-area analysis pass (fill/area.rs): the per-tile coverage is
        // final right after sampling (blending does not touch it), so the
        // analysis records this tile's CENTER-crop hole bits here and
        // commits nothing — the blend/tonemap/encode/write tail is skipped.
        // Center crops of the chunk schedule tile the canvas exactly, so
        // the staging is schedule-independent by construction.
        if let Some(rec) = hole_recorder {
            rec.lock()
                .expect("hole-area recorder mutex poisoned")
                .record_tile_center(chunk, work_w, &coverage);
            // The warp stage already ran above; keep reporting that it ran
            // on the GPU (the sequential driver folds this into
            // `gpu_warp.used`), exactly as the pre-extraction loop did.
            return Ok(used_gpu);
        }

        // Gradient-seam ownership fallback: repair pixels whose every
        // weighted contributor missed (the pure hard cut leaves them with no
        // sample at all — exactly the pixels the multiband 8px crossfade used
        // to mask) by promoting the lowest-index image holding a valid
        // sample, and build the per-pixel actual-source map the staging
        // carries into the corrector solve. Weighted pixels are untouched:
        // where the owner covers, the blend inputs are byte-identical to the
        // pre-fallback composite.
        if gradient_post {
            staged_owner = gradient_ownership_fallback(
                &mut weight_tiles,
                &donor_valid,
                (work_w as usize) * (work_h as usize),
            );
        }

        let score_tiles = if params.exposure_fusion && params.exposure_fusion_single {
            // Fusion-single (`exposurefusesinglebrackets`): collapse
            // each image's 0/-1/+1 EV variants into one blend input — fused
            // colors go back into the image tiles, the summed normalized
            // variant score becomes the score tile. The variants inherit the
            // parent's (already seam-weighted) weight tile, so seams and
            // ownership are untouched; only the fusion weighting/compositing
            // inside each image's own footprint sees them.
            Some(crate::blend::score::fusion_single_fuse_tiles_and_validity(
                &mut image_tiles_rgb,
                &weight_tiles,
                Some(&validity_tiles),
                work_w,
                work_h,
                params.fusion_score_params(),
            ))
        } else {
            params.exposure_fusion.then(|| {
                crate::blend::score::fusion_score_tiles_with_params_and_validity(
                    &image_tiles_rgb,
                    &weight_tiles,
                    work_w,
                    work_h,
                    params.fusion_score_params(),
                    Some(&validity_tiles),
                )
            })
        };
        // Default fusion recipe: the fusion runs in gamma
        // (code) space, so the tiles are sRGB-encoded in place BEFORE the
        // blend (scores above were computed from the linear tiles — the
        // recipe's score encodes internally). Paired with the code-space
        // post-step below. Only this recipe's renders encode; `ExposureWeighted` tiles
        // are untouched. The GPU blend path consumes the SAME encoded tiles
        // and CPU-computed scores (the kernels are domain-agnostic weighted
        // averages).
        let fusion_code_space = params.exposure_fusion
            && params.exposure_fusion_algorithm == crate::blend::score::FusionAlgorithm::Default;
        if fusion_code_space {
            crate::blend::score::fusion_tiles_linear_to_code_space(&mut image_tiles_rgb);
        }
        if !highlight_offsets.is_empty() {
            capture_highlight_boost(&mut image_tiles_rgb, &validity_tiles, highlight_offsets);
        }
        crate::blend::soften_low_texture_seams(
            &image_tiles_rgb,
            &mut weight_tiles,
            &validity_tiles,
            work_w,
            work_h,
            auto_feather,
            auto_end.saturating_sub(work_y0),
        );
        let blend_ctx = BlendTileContext {
            tile_w: work_w,
            tile_h: work_h,
            image_tiles_rgb: &image_tiles_rgb,
            weight_tiles: &weight_tiles,
            score_tiles: score_tiles.as_deref(),
            validity_tiles: Some(&validity_tiles),
        };

        // GPU multiband blend attempt. Any failure (device loss, capacity
        // mismatch, dispatch error) records its reason and falls back to the
        // CPU blender for this tile AND the rest of the render (the CPU
        // blender is the reference and the fallback; --gpu off never enters
        // this branch because gpu_blend_supported requires params.gpu).
        #[cfg(feature = "gpu")]
        let mut blended = {
            let mut gpu_rgb: Option<Vec<f32>> = None;
            let mut gpu_guard = lock_gpu(gpu_shared);
            if let Some(b) = gpu_guard.as_deref_mut() {
                if let Some(phase) = b.blend.as_mut() {
                    // The RAW weights go to the device for the feather-radius
                    // softening; the score tiles (present for every fusion
                    // render — the default recipe's pinned-port fusion kernels
                    // consume them for the alpha) are uploaded alongside. Blend
                    // order matches the CPU exactly: scores from RAW weights,
                    // blending on SOFTENED weights. The fused tiles are already
                    // sRGB-encoded for the default recipe (`fusion_code_space`
                    // above) — the GPU operator runs in code space like the CPU
                    // one, and the post-blend gain + decode below is unchanged.
                    let inputs = aurastitch_gpu::blend::PreparedTileInputs {
                        tile_w: work_w,
                        tile_h: work_h,
                        image_tiles_rgb: &image_tiles_rgb,
                        weight_tiles: &weight_tiles,
                        score_tiles: score_tiles.as_deref(),
                        validity_tiles: Some(&validity_tiles),
                        feather_radius,
                    };
                    match phase.blend_tile_prepared(&inputs) {
                        Ok(rgb) => {
                            gpu_rgb = Some(rgb);
                            if let Some(diag) = b.diag.as_deref_mut() {
                                if let Some(b) = diag.gpu_blend.as_mut() {
                                    b.used = true;
                                    b.tiles_gpu += 1;
                                }
                            }
                        }
                        Err(e) => {
                            b.failed = true;
                            let msg = format!("{e:#}");
                            tracing::warn!("gpu blend tile failed; blending on CPU: {msg}");
                            if let Some(diag) = b.diag.as_deref_mut() {
                                if let Some(b) = diag.gpu_blend.as_mut() {
                                    if b.fallback_reason.is_none() {
                                        b.fallback_reason =
                                            Some(format!("gpu blend tile failed: {msg}"));
                                    }
                                }
                            }
                            // Disable for the remainder of the render (mirrors the
                            // warp stage's disable-on-failure behavior).
                            *b.blend = None;
                        }
                    }
                }
            }
            if gpu_rgb.is_none() {
                if let Some(diag) = gpu_guard.as_deref_mut().and_then(|b| b.diag.as_deref_mut()) {
                    if let Some(b) = diag.gpu_blend.as_mut() {
                        b.tiles_cpu += 1;
                    }
                }
            }
            // Release the GPU state before any CPU work on this tile.
            drop(gpu_guard);
            match gpu_rgb {
                Some(rgb) => {
                    let mut rgba = Vec::with_capacity(rgb.len() / 3 * 4);
                    for px in rgb.as_chunks::<3>().0 {
                        rgba.extend_from_slice(&[px[0], px[1], px[2], 1.0]);
                    }
                    crate::blend::TileRGBA {
                        w: work_w,
                        h: work_h,
                        rgba,
                        image_index: None,
                    }
                }
                None => blender.blend_tile(&blend_ctx)?,
            }
        };
        #[cfg(not(feature = "gpu"))]
        let mut blended = blender.blend_tile(&blend_ctx)?;

        if effective_blend == BlendMode::MultibandShadowLimit && !params.exposure_fusion {
            crate::blend::limit_blend_shadow_undershoot(
                &mut blended.rgba,
                &image_tiles_rgb,
                &validity_tiles,
                &coverage,
            );
        }

        // Output gain of the `ExposureWeighted` arm: its fused result carries a
        // 0.730 linear-light gain, applied here — the earliest shared point
        // where the fused tile exists as a whole (before hole
        // fill/patches/tonemap/encode). Only this arm's renders are scaled; the
        // default recipe's gain is the code-space constant below. RGB channels
        // only: alpha is coverage, not fused content.
        if params.exposure_fusion
            && params.exposure_fusion_algorithm
                == crate::blend::score::FusionAlgorithm::ExposureWeighted
        {
            for px in blended.rgba.as_chunks_mut::<4>().0 {
                px[0] *= crate::blend::score::EXPOSURE_WEIGHT_GAIN as f32;
                px[1] *= crate::blend::score::EXPOSURE_WEIGHT_GAIN as f32;
                px[2] *= crate::blend::score::EXPOSURE_WEIGHT_GAIN as f32;
            }
        }

        // Default fusion recipe post-step: the blended
        // result left the blender in gamma (code) space; fold the recipe's
        // 0.925 code-space gain in and decode back to linear here — the
        // earliest shared point where the fused tile exists as a whole (the
        // same site as the `ExposureWeighted` gain above). Only this recipe's renders
        // pass through it. RGB channels only: alpha is coverage, not fused
        // content.
        if fusion_code_space {
            crate::blend::score::fusion_output_code_space_to_linear(&mut blended.rgba);
        }

        // CPU-stays (GPU wiring note, 2026-10-13): the tested GPU fill kernel
        // (`aurastitch_gpu::render_kernels::fill_diffuse`) is near-exact but
        // NOT byte-exact vs this CPU reference (f32 neighbor sums vs the CPU's
        // f64; measured ≤1.2e-7 linear). The u8 path absorbs that residual in
        // the byte encode; these wide-precision inners keep byte-exact
        // contracts (the rgb16 GPU gate asserts EXACT), so the diffusion here
        // stays CPU this pass.
        if params.hole_fill.mode != crate::fill::HoleFillMode::Off
            && params.hole_fill.max_area != 0
            && coverage.contains(&0)
        {
            // Eligibility is per PIXEL and schedule-independent: a hole pixel
            // fills iff a valid (non-hole) pixel lies within the fill reach of
            // it — exactly the region the Jacobi diffusion can influence — AND
            // its global connected hole component's pixel area is within
            // `hole_fill.max_area` (`HoleAreaSource::Staged`; region-limited
            // preview renders run reach-only, a documented preview divergence).
            // The reach equals the iteration count and the halo is `max(128,
            // iterations)`, so the reach ball of every CENTER-crop pixel lies
            // fully inside the work tile and every tile commits the same
            // decision for the same pixel. The historical per-tile count could
            // disagree across a tile boundary inside one connected hole (one
            // side filled, the other stayed) — an alpha seam aligned to the
            // tile grid. Halo holes still diffuse (they are cropped; filling
            // them only improves neighboring tiles' boundary conditions), but
            // only reachable, area-eligible pixels commit.
            let reach = crate::fill::fill_reach_for_iterations(params.hole_fill.iterations);
            let cx0 = (chunk.tile_x0 - chunk.work_x0) as usize;
            let cy0 = (chunk.tile_y0 - chunk.work_y0) as usize;
            let cw = blended.w as usize;
            let mut is_hole = vec![0u8; coverage.len()];
            for (dst, src) in is_hole.iter_mut().zip(coverage.iter()) {
                *dst = if *src == 0 { 1 } else { 0 };
            }
            let mut reachable = vec![0u8; coverage.len()];
            crate::fill::reachable_hole_mask(blended.w, blended.h, &is_hole, reach, &mut reachable);
            let fillable = (0..chunk.tile_h as usize).any(|row| {
                let base = (cy0 + row) * cw + cx0;
                (0..chunk.tile_w as usize).any(|col| {
                    reachable[base + col] == 1
                        && hole_area_eligible(
                            chunk.tile_x0 + col as u32,
                            chunk.tile_y0 + row as u32,
                        )
                })
            });
            if fillable {
                // GPU fill attempt (u8 path): the kernel mirrors
                // `fill::diffuse_fill_rgba` op-for-op (Jacobi ping-pong,
                // near-exact ≤1.2e-7 measured) and returns a fresh RGBA f32
                // buffer that replaces `blended.rgba`. Any Err records its
                // reason, counts this tile as CPU fallback, and disables the
                // stage for the remainder of the render — the CPU call below
                // stays the reference and the fallback.
                #[cfg(feature = "gpu")]
                let filled_on_gpu = if let Some(b) = lock_gpu(gpu_shared).as_deref_mut() {
                    if let Some(phase) = b.pixel.as_mut() {
                        match phase.fill.as_ref() {
                            Some(runner) => {
                                match runner.run(
                                    blended.w,
                                    blended.h,
                                    &blended.rgba,
                                    &is_hole,
                                    params.hole_fill.iterations,
                                ) {
                                    Ok(out) => {
                                        blended.rgba = out;
                                        if let Some(diag) = b.diag.as_deref_mut() {
                                            if let Some(f) = diag.gpu_fill.as_mut() {
                                                f.used = true;
                                                f.tiles_gpu += 1;
                                            }
                                        }
                                        true
                                    }
                                    Err(e) => {
                                        b.failed = true;
                                        let msg = format!("{e:#}");
                                        tracing::warn!(
                                            "gpu fill tile failed; filling on CPU: {msg}"
                                        );
                                        if let Some(diag) = b.diag.as_deref_mut() {
                                            if let Some(f) = diag.gpu_fill.as_mut() {
                                                if f.fallback_reason.is_none() {
                                                    f.fallback_reason = Some(format!(
                                                        "gpu fill tile failed: {msg}"
                                                    ));
                                                }
                                                f.tiles_cpu += 1;
                                            }
                                        }
                                        phase.fill = None;
                                        false
                                    }
                                }
                            }
                            None => false,
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                #[cfg(not(feature = "gpu"))]
                let filled_on_gpu = false;
                if !filled_on_gpu {
                    crate::fill::diffuse_fill_rgba(
                        blended.w,
                        blended.h,
                        &mut blended.rgba,
                        &is_hole,
                        params.hole_fill.iterations,
                    );
                }
                // Diffused pixels are real content now; without this the
                // alpha pass below would punch holes exactly where the
                // fill just repaired them. Only reachable, area-eligible
                // pixels commit: what the diffusion cannot influence — or
                // what belongs to an over-limit connected component — stays
                // unfilled instead of committing a near-black patch (the
                // schedule-independent eligibility contract above).
                for (idx, ((c, h), r)) in coverage
                    .iter_mut()
                    .zip(is_hole.iter())
                    .zip(reachable.iter())
                    .enumerate()
                {
                    if *h == 1
                        && *r == 1
                        && hole_area_eligible(
                            chunk.work_x0 + (idx % cw) as u32,
                            chunk.work_y0 + (idx / cw) as u32,
                        )
                    {
                        *c = 1;
                    }
                }
            }
        }

        // Apply patches after blending and hole fill.
        if !params.patches.is_empty() {
            let patch_ctx = crate::patch::PatchContext {
                images: sources,
                cameras,
                localwarp: params.localwarp.as_ref(),
                editor,
                color_policy: params.color_policy,
                vignetting,
                gains,
                plane_axis: &params.viewpoint_plane_axis,
                external_layers: external_layers_ref,
            };
            crate::patch::apply_patches_to_tile(
                &patch_ctx,
                &params.patches,
                work_x0,
                work_y0,
                work_w,
                work_h,
                &mut blended.rgba,
            )
            .map_err(|e| Error::InvalidControlPoints {
                message: format!("patch application failed: {e}"),
            })?;
        }

        // Gradient-seam staging (prototype): skip the tonemap/encode/write
        // stages — the linear tile is collected, the correction field is
        // solved once over the whole canvas, and the skipped stages run in
        // the post-pass below (CPU-only: GPU pixel stages never see this
        // path; GPU blend is already Multiband-only, and warp GPU stays
        // active above).
        if gradient_post {
            let grad = gradient.expect("gradient staging missing");
            let mut grad = grad.lock().expect("gradient staging mutex poisoned");
            grad.staging.stage(
                x0,
                y0,
                tw,
                th,
                work_w,
                work_x0,
                work_y0,
                &blended.rgba,
                &coverage,
                &staged_owner,
            );
            let ci = (tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize);
            if let Some(staged) = grad.staged.as_mut() {
                staged[ci] = true;
            }
            // Same as the hole-recorder return above: the GPU warp result
            // must still reach the diagnostics.
            return Ok(used_gpu);
        }

        let crop_x = x0 - work_x0;
        let crop_y = y0 - work_y0;
        // Two-pass RAW detail: store the committed composite; pass B runs
        // the filter and the output stages over the assembled neighbourhood.
        if let Some(store) = detail_store {
            store_composed_tile(
                store,
                (tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize),
                &blended.rgba,
                &coverage,
                work_w,
                crop_x,
                crop_y,
                tw,
                th,
            );
            return Ok(used_gpu);
        }
        finish_tile_rgba8(
            params,
            out_mux,
            #[cfg(feature = "gpu")]
            gpu_shared,
            &mut blended.rgba,
            &coverage,
            TileWindow {
                work_w,
                work_h,
                crop_x,
                crop_y,
                x0,
                y0,
                tw,
                th,
            },
            raw_detail_radius,
            None,
        )?;
        Ok(used_gpu)
    }

    /// Output stages of one tile: RAW-detail filter, tonemap, encode,
    /// dither, write. `rgba`/`coverage` cover the work window; only the
    /// crop is written.
    #[allow(clippy::too_many_arguments)]
    fn finish_tile_rgba8(
        params: &QualityRenderParams,
        out_mux: &std::sync::Mutex<QualityOutput<'_>>,
        #[cfg(feature = "gpu")] gpu_shared: Option<&GpuShared<'_, '_>>,
        rgba: &mut [f32],
        coverage: &[u8],
        win: TileWindow,
        raw_detail_radius: u32,
        filtered: Option<crate::color::ViewTransform>,
    ) -> Result<(), Error> {
        let TileWindow {
            work_w,
            work_h,
            crop_x,
            crop_y,
            x0,
            y0,
            tw,
            th,
        } = win;
        // Crop out the center tile and write. A window shared by several
        // tiles arrives filtered once, with the view still left to apply.
        let output_view = filtered.unwrap_or_else(|| {
            crate::color::local_contrast::apply(
                rgba,
                coverage,
                work_w,
                work_h,
                raw_detail_radius,
                params.view_transform,
            )
        });
        let crop_x = crop_x as usize;
        let crop_y = crop_y as usize;
        {
            let mut out = out_mux.lock().expect("tile output mutex poisoned");
            if out.is_wide() {
                out.write_wide_tile(
                    params,
                    output_view,
                    rgba,
                    work_w,
                    crop_x,
                    crop_y,
                    x0,
                    y0,
                    tw,
                    th,
                )?;
                return Ok(());
            }
        }
        let mut out_tile = vec![0u8; (tw as usize) * (th as usize) * 4];
        // Fused attempt (ADR-0029 v2, u8 path): one dispatch computes
        // tonemap -> threshold-table encode -> Bayer/round byte -> packed
        // RGBA8 (alpha from coverage) over the crop window, replacing the
        // separable tonemap dispatch + the per-pixel CPU encode loop + the
        // ordered-Bayer dither dispatch. With no tonemap and dither Off (the
        // default render) the
        // `tm_enabled=false` identity plus the table's Off row make this a
        // pure encode+quantize stage, byte-identical to the CPU encode loop.
        // The encode half is byte-exact by construction (inverse threshold
        // tables built from the CPU encoder; exhaustive-sweep gated), the
        // tonemap half carries the separable tonemap kernel's documented
        // bound. Err disables the fused path for the remainder of the render
        // and falls through to the unchanged separable stages below (which
        // keep their own per-stage telemetry and tile counting).
        #[cfg(feature = "gpu")]
        let fused_packed: Option<Vec<u32>> = if let Some(mut fused_guard) =
            lock_gpu(gpu_shared).filter(|b| b.fused_applicable)
        {
            let mut gpu = Some(&mut *fused_guard);
            let tm_params = params
                .tonemap
                .as_ref()
                .map(|tm| tonemap_params_gpu(&tm.sanitized(), params.tonemap_mode));
            let attempt = gpu
                .as_mut()
                .and_then(|b| b.pixel.as_mut())
                .and_then(|phase| {
                    phase.fused.as_ref().map(|runner| {
                        let (exposure, contrast, saturation, gamma, white_point, operator, mode) =
                            match &tm_params {
                                Some(t) => (
                                    t.exposure,
                                    t.contrast,
                                    t.saturation,
                                    t.gamma,
                                    t.white_point,
                                    t.operator,
                                    t.mode,
                                ),
                                None => (0.0, 0.0, 0.0, 0.0, 0.0, 0, 0),
                            };
                        runner.render_tile(
                        rgba,
                        coverage,
                        aurastitch_gpu::render_kernels::fused_pixel::FusedTileParams {
                            exposure,
                            contrast,
                            saturation,
                            gamma,
                            white_point,
                            operator,
                            mode,
                            tm_enabled: tm_params.is_some(),
                            dither_mode: if params.dither
                                == crate::dither::DitherMode::OrderedBayer8
                            {
                                aurastitch_gpu::render_kernels::fused_pixel::DITHER_ORDERED_BAYER8
                            } else {
                                aurastitch_gpu::render_kernels::fused_pixel::DITHER_OFF
                            },
                            work_w,
                            crop_x0: crop_x as u32,
                            crop_y0: crop_y as u32,
                            out_w: tw,
                            out_h: th,
                            full_x0: x0,
                            full_y0: y0,
                        },
                    )
                    })
                });
            match attempt {
                Some(Ok(packed)) => {
                    if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                        if let Some(f) = diag.gpu_fused.as_mut() {
                            f.used = true;
                            f.tiles_gpu += 1;
                        }
                        if params.tonemap.is_some() {
                            if let Some(t) = diag.gpu_tonemap.as_mut() {
                                t.used = true;
                                t.tiles_gpu += 1;
                                t.fused = true;
                            }
                        }
                        if params.dither == crate::dither::DitherMode::OrderedBayer8 {
                            if let Some(d) = diag.gpu_dither.as_mut() {
                                d.used = true;
                                d.tiles_gpu += 1;
                                d.fused = true;
                            }
                        }
                    }
                    Some(packed)
                }
                Some(Err(e)) => {
                    if let Some(b) = gpu.as_mut() {
                        b.failed = true;
                    }
                    let msg = format!("{e:#}");
                    tracing::warn!(
                        "gpu fused pixel tile failed; tile on the separable stages: {msg}"
                    );
                    if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                        // The fused slot counts the tile's encode work as CPU
                        // (the encode loop below has no other stage to count
                        // it); the tonemap/dither slots only record why the
                        // fused path dropped out — their own tiles_cpu is
                        // counted by the separable path that actually covers
                        // their work below.
                        let reason = format!("gpu fused pixel kernel failed: {msg}");
                        if let Some(f) = diag.gpu_fused.as_mut() {
                            if f.fallback_reason.is_none() {
                                f.fallback_reason = Some(reason.clone());
                            }
                            f.tiles_cpu += 1;
                        }
                        if params.tonemap.is_some() {
                            if let Some(t) = diag.gpu_tonemap.as_mut() {
                                if t.fallback_reason.is_none() {
                                    t.fallback_reason = Some(reason.clone());
                                }
                            }
                        }
                        if params.dither == crate::dither::DitherMode::OrderedBayer8 {
                            if let Some(d) = diag.gpu_dither.as_mut() {
                                if d.fallback_reason.is_none() {
                                    d.fallback_reason = Some(reason);
                                }
                            }
                        }
                    }
                    if let Some(phase) = gpu.as_mut().and_then(|b| b.pixel.as_mut()) {
                        phase.fused = None;
                    }
                    None
                }
                None => None,
            }
        } else {
            None
        };
        #[cfg(not(feature = "gpu"))]
        let fused_packed: Option<Vec<u32>> = None;
        // Dithered path only: output-encoded f32 values for the tile, quantized
        // (with the requested dither) after the loop. Off keeps the historical
        // per-pixel round-to-nearest code path untouched (byte-identity gate).
        // The fused path produces the quantized bytes directly.
        let mut dither_tile_f32 =
            if params.dither == crate::dither::DitherMode::Off || fused_packed.is_some() {
                Vec::new()
            } else {
                vec![0.0f32; (tw as usize) * (th as usize) * 3]
            };
        // GPU tonemap attempt (u8 path): tonemap is a pure per-pixel function,
        // so running it over the whole work tile before the crop-out is
        // exactly the CPU's per-pixel call inside the loop; the returned RGB
        // feeds the unchanged encode/dither loop below. Built from
        // `sanitized()` params (sanitization stays CPU, like the CPU call).
        // Err falls back to the CPU call with a recorded reason and disables
        // the stage for the remainder of the render. Skipped on the tiles the
        // fused kernel covered (it tonemaps inline).
        #[cfg(feature = "gpu")]
        let tonemapped_rgba: Option<Vec<f32>> = if fused_packed.is_some() {
            None
        } else if let Some(tm) = &params.tonemap {
            let mut tm_guard = lock_gpu(gpu_shared);
            let mut gpu = tm_guard.as_deref_mut();
            let gpu_attempt = gpu
                .as_mut()
                .and_then(|b| b.pixel.as_mut())
                .and_then(|phase| {
                    phase.tonemap.as_ref().map(|runner| {
                        runner.apply(
                            rgba,
                            tonemap_params_gpu(&tm.sanitized(), params.tonemap_mode),
                        )
                    })
                });
            match gpu_attempt {
                Some(Ok(out)) => {
                    if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                        if let Some(t) = diag.gpu_tonemap.as_mut() {
                            t.used = true;
                            t.tiles_gpu += 1;
                        }
                    }
                    Some(out)
                }
                Some(Err(e)) => {
                    if let Some(b) = gpu.as_mut() {
                        b.failed = true;
                    }
                    let msg = format!("{e:#}");
                    tracing::warn!("gpu tonemap tile failed; tonemapping on CPU: {msg}");
                    if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                        if let Some(t) = diag.gpu_tonemap.as_mut() {
                            if t.fallback_reason.is_none() {
                                t.fallback_reason = Some(format!("gpu tonemap tile failed: {msg}"));
                            }
                            t.tiles_cpu += 1;
                        }
                    }
                    if let Some(phase) = gpu.as_mut().and_then(|b| b.pixel.as_mut()) {
                        phase.tonemap = None;
                    }
                    None
                }
                None => None,
            }
        } else {
            None
        };
        #[cfg(not(feature = "gpu"))]
        let tonemapped_rgba: Option<Vec<f32>> = None;
        if let Some(packed) = fused_packed {
            // The fused kernel produced the finished tile: unpack the packed
            // RGBA8 words straight into out_tile (arithmetic shifts, not a
            // byte-cast — same byte-order-safe convention as the dither
            // kernel's packed words; this replaces the whole per-pixel CPU
            // encode loop with one shift per byte).
            for (dst, &w) in out_tile
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(packed.iter())
            {
                dst[0] = (w & 0xFF) as u8;
                dst[1] = ((w >> 8) & 0xFF) as u8;
                dst[2] = ((w >> 16) & 0xFF) as u8;
                dst[3] = ((w >> 24) & 0xFF) as u8;
            }
        } else {
            for row in 0..th as usize {
                for col in 0..tw as usize {
                    let sx = crop_x + col;
                    let sy = crop_y + row;
                    let sp = sy * (work_w as usize) + sx;
                    let si = sp * 4;
                    let rgb = if let Some(buf) = &tonemapped_rgba {
                        [buf[si], buf[si + 1], buf[si + 2]]
                    } else {
                        let mut rgb = [rgba[si], rgba[si + 1], rgba[si + 2]];
                        if let Some(tm) = &params.tonemap {
                            rgb = crate::hdr::apply_tonemap_to_pixel_with_mode(
                                rgb,
                                tm,
                                params.tonemap_mode,
                            );
                        }
                        rgb
                    };
                    let di = (row * (tw as usize) + col) * 4;
                    if dither_tile_f32.is_empty() {
                        let c = encode_rgb_to_u8(rgb, params.color_policy, output_view);
                        out_tile[di] = c[0];
                        out_tile[di + 1] = c[1];
                        out_tile[di + 2] = c[2];
                    } else {
                        let e = encode_rgb_to_f32(rgb, params.color_policy, output_view);
                        let fi = (row * (tw as usize) + col) * 3;
                        dither_tile_f32[fi] = e[0];
                        dither_tile_f32[fi + 1] = e[1];
                        dither_tile_f32[fi + 2] = e[2];
                    }
                    // Transparent where no source contributes: the coverage
                    // margin (outside the warped images) must not read as a dark
                    // opaque band in viewers.
                    out_tile[di + 3] = if coverage[sp] != 0 { 255 } else { 0 };
                }
            }
            if !dither_tile_f32.is_empty() {
                // GPU ordered-Bayer attempt (u8 path): byte-exact vs the CPU
                // quantizer (strict kernel gate); the packed-u32 output unpacks
                // straight into out_tile's RGB8 (alpha is written by the coverage
                // loop above and untouched here). Off never reaches this branch;
                // FloydSteinberg keeps the CPU (sequential serpentine error
                // diffusion is a CPU-stay by design). Err falls back to the CPU
                // call with a recorded reason and disables the stage.
                #[cfg(feature = "gpu")]
                let rgb8 = if params.dither == crate::dither::DitherMode::OrderedBayer8 {
                    let gpu_packed = {
                        let mut dither_guard = lock_gpu(gpu_shared);
                        let mut gpu = dither_guard.as_deref_mut();
                        let gpu_attempt =
                            gpu.as_mut()
                                .and_then(|b| b.pixel.as_mut())
                                .and_then(|phase| {
                                    phase.dither.as_ref().map(|runner| {
                                        runner.quantize_tile(&dither_tile_f32, tw, th, x0, y0)
                                    })
                                });
                        match gpu_attempt {
                            Some(Ok(packed)) => {
                                if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut())
                                {
                                    if let Some(d) = diag.gpu_dither.as_mut() {
                                        d.used = true;
                                        d.tiles_gpu += 1;
                                    }
                                }
                                Some(packed)
                            }
                            Some(Err(e)) => {
                                if let Some(b) = gpu.as_mut() {
                                    b.failed = true;
                                }
                                let msg = format!("{e:#}");
                                tracing::warn!("gpu dither tile failed; dithering on CPU: {msg}");
                                if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut())
                                {
                                    if let Some(d) = diag.gpu_dither.as_mut() {
                                        if d.fallback_reason.is_none() {
                                            d.fallback_reason =
                                                Some(format!("gpu dither tile failed: {msg}"));
                                        }
                                        d.tiles_cpu += 1;
                                    }
                                }
                                if let Some(phase) = gpu.as_mut().and_then(|b| b.pixel.as_mut()) {
                                    phase.dither = None;
                                }
                                None
                            }
                            None => None,
                        }
                    };
                    // CPU quantization runs with the GPU state released.
                    gpu_packed.unwrap_or_else(|| {
                        crate::dither::quantize_rgb_f32_tile(
                            &dither_tile_f32,
                            tw,
                            th,
                            x0,
                            y0,
                            params.dither,
                        )
                    })
                } else {
                    // FloydSteinberg (the only non-Off mode left here): CPU-stays
                    // by design — sequential serpentine error diffusion cannot
                    // hold the byte goldens under any parallel reordering.
                    crate::dither::quantize_rgb_f32_tile(
                        &dither_tile_f32,
                        tw,
                        th,
                        x0,
                        y0,
                        params.dither,
                    )
                };
                #[cfg(not(feature = "gpu"))]
                let rgb8 = crate::dither::quantize_rgb_f32_tile(
                    &dither_tile_f32,
                    tw,
                    th,
                    x0,
                    y0,
                    params.dither,
                );
                for p in 0..(tw as usize) * (th as usize) {
                    out_tile[p * 4..p * 4 + 3].copy_from_slice(&rgb8[p * 3..p * 3 + 3]);
                }
            }
        }

        out_mux
            .lock()
            .expect("tile output mutex poisoned")
            .write_tile_rgba8(x0, y0, tw, th, &out_tile)
            .map_err(|e| Error::InvalidControlPoints {
                message: format!("tile write failed: {e}"),
            })?;
        Ok(())
    }
    #[cfg_attr(not(feature = "gpu"), allow(unused_mut))]
    let mut gpu_used_any = false;

    // ---- Tile execution drivers (2026-12-03 render-speed work) ----
    //
    // The seam-weight memo is precomputed once (pure function of the seam
    // map; identical values to the historical lazy fills) so the workers can
    // share it immutably, and the render either runs the legacy sequential
    // loop (any GPU stage active, or `render_threads <= 1`) or a worker pool
    // over the same schedule order. Both drivers call the same extracted
    // per-tile fn, so a tile's bytes are identical either way; only the GPU
    // stages' stateful behavior is pinned to the sequential loop.
    if let Some(seam_map) = seam.filter(|_| effective_seam == SeamEnable::On && !gradient_post) {
        seam_memo.precompute(seam_map);
    }
    let seam_memo = seam_memo;

    // Samples that the seam blend multiplies by zero are not taken. Every other
    // reader of the plates (fusion scores, the gradient corrector's donors, the
    // capture-pass shadow floor, green mask preference, feather softening)
    // needs them wherever the image covers the canvas.
    let seam_reach = seam
        .filter(|seam| {
            effective_seam == SeamEnable::On
                && seam.dimensions() == (out_w, out_h)
                && !gradient_post
                && !params.exposure_fusion
                && feather_radius == 0
                && !masks_have_green_preference(masks)
                && matches!(
                    effective_blend,
                    BlendMode::Multiband
                        | BlendMode::MultibandCoarseFeather
                        | BlendMode::MultibandLowTexture { .. }
                )
        })
        .map(|seam| {
            // The low-texture test compares samples two pixels apart.
            let softening = 2 + u32::from(auto_feather) + u32::from(coarse_feather);
            crate::render::seam_reach::SeamReach::new(
                seam,
                n,
                DEFAULT_TRANSITION_RADIUS_PX
                    + softening
                    + crate::render::seam_reach::multiband_reach(levels),
            )
        });

    let source_pixels: u64 = dims.iter().map(|&(w, h)| u64::from(w) * u64::from(h)).sum();
    let tile_ctx = TileLoopCtx {
        params,
        editor,
        masks,
        cameras,
        rots: &rots,
        dims: &dims,
        gains: &gains,
        sources: &sources,
        vignetting,
        seam,
        seam_memo: &seam_memo,
        seam_reach: seam_reach.as_ref(),
        seam_align: seam_align.as_ref(),
        blend_priority_factors: blend_priority_factors.as_deref(),
        effective_seam,
        effective_blend,
        gradient_post,
        n,
        out_w,
        out_h,
        tiles_x,
        feather_radius,
        auto_feather,
        auto_end,
        highlight_offsets: &highlight_offsets,
        raw_detail_radius,
        detail_store: detail_store.as_ref(),
        legacy_view,
        has_localwarp,
        rot_inv,
        default_axis,
        depth_hints: depth_hints.as_ref(),
        parallax_px,
        hole_area: &hole_area_resolved,
        blender: blender.as_ref(),
        external_layers_ref,
    };

    {
        // The shared-output/staging mutexes live only for the tile loop; the
        // gradient-seam post-pass below takes the staging back afterwards.
        let out_mux = std::sync::Mutex::new(output);
        let gradient_mux = gradient_post.then(|| {
            std::sync::Mutex::new(GradientTileShared {
                staging: gradient_staging.as_mut().expect("gradient staging missing"),
                staged: &mut gradient_staged,
            })
        });
        let hole_mux = hole_area_recorder.map(std::sync::Mutex::new);

        // 0 means the legacy sequential loop; the pool size is also capped at
        // the deliberate constant so a struct built directly by an SDK/cabi
        // consumer can never spawn an unbounded pool (each worker multiplies
        // the per-tile working set). Values 1..=CAP are unchanged.
        let render_threads = render_workers;
        #[cfg(feature = "gpu")]
        let gpu_stages_active = gpu_warp.is_some() || gpu_blend.is_some() || gpu_pixel.is_some();

        // The GPU stages' mutable state, shared by both drivers behind one
        // mutex; the tile body locks it only around each GPU stage.
        #[cfg(feature = "gpu")]
        let mut gpu_mux: Option<GpuShared<'_, '_>> = gpu_stages_active.then(|| {
            std::sync::Mutex::new(GpuTileBundle {
                warp: &mut gpu_warp,
                precomp: &mut gpu_precomp,
                cached_inputs: &mut gpu_cached_inputs,
                masks_u8: &mut gpu_masks_u8,
                max_dispatch_pixels: gpu_max_dispatch_pixels,
                blend: &mut gpu_blend,
                pixel: &mut gpu_pixel,
                parity_checked: &mut gpu_parity_checked,
                rgba: &rgba,
                diag: &mut diagnostics,
                fused_applicable,
                failed: false,
            })
        });
        #[cfg(not(feature = "gpu"))]
        let gpu_mux: Option<GpuTileBundle> = None;

        if render_threads > 1 {
            // ---- parallel driver: a worker pool over the schedule order ----
            // One pre-dispatched tile list with the bounds and tile-filter
            // checks applied once here (the filter is a caller `&dyn Fn` and
            // must not run on workers). Workers pull indices from an atomic;
            // per-tile results are pure, so tile ORDER never influences output
            // bytes, diagnostics counters or progress VALUES (the counter is
            // monotonic and truthful: it reports completed tiles).
            //
            // GPU stages run inside the pool (ADR-0038 addendum 2026-12-07):
            // the first dispatched tile renders alone on the calling thread
            // (it is the tile the GPU warp parity gate checks, as in the
            // sequential loop), then the workers share the GPU state. If any
            // GPU stage fails, the pool stops and every tile is rendered
            // again on the CPU, so the output is all-GPU or all-CPU per stage
            // and never depends on which tiles ran before the failure.
            let dispatch: Vec<usize> = order
                .iter()
                .enumerate()
                .filter(|(_, tid)| renders_tile(tid))
                .map(|(index, _)| index)
                .collect();
            // The caller-owned `tile_progress` (`&mut dyn FnMut`) stays on
            // the calling thread. `cancel` is `&(dyn Fn + Send + Sync)` and
            // is polled on every pull attempt by whichever worker pulls it:
            // once per dispatched tile, plus one final attempt per worker
            // when the dispatch is exhausted. Callers that need a strict
            // call-count contract should pass `render_threads = 1`.
            #[cfg(feature = "gpu")]
            let gpu_failed = || lock_gpu(gpu_mux.as_ref()).is_some_and(|b| b.failed);
            #[cfg(not(feature = "gpu"))]
            let gpu_failed = || false;
            // One pass over the dispatch; returns (tiles rendered, any tile
            // used a GPU stage).
            let mut run_pass = |use_gpu: bool| -> Result<(usize, bool), Error> {
                let gpu = if use_gpu { gpu_mux.as_ref() } else { None };
                let next_index = std::sync::atomic::AtomicUsize::new(0);
                let tiles_done = std::sync::atomic::AtomicUsize::new(0);
                let any_gpu = std::sync::atomic::AtomicBool::new(false);
                let cancel_hit = std::sync::atomic::AtomicBool::new(false);
                let stop_flag = std::sync::atomic::AtomicBool::new(false);
                let first_error: std::sync::Mutex<Option<Error>> = std::sync::Mutex::new(None);
                let warp_cache = WarpBlockCache::for_pass(
                    out_w,
                    out_h,
                    seam_reach.as_ref().map(|reach| reach.mean_images()),
                    source_pixels,
                    dispatch.iter().map(|&slot| {
                        let tid = order[slot];
                        let chunk = &schedule_chunks
                            [(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                        (chunk.work_x0, chunk.work_y0, chunk.work_w, chunk.work_h)
                    }),
                );
                let render_one = |slot: usize| -> Result<bool, Error> {
                    let tid = order[slot];
                    let chunk = &schedule_chunks
                        [(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                    render_tile_rgba8(
                        &tile_ctx,
                        &out_mux,
                        gradient_mux.as_ref(),
                        hole_mux.as_ref(),
                        gpu,
                        tid,
                        chunk,
                        warp_cache.as_ref(),
                    )
                };
                let record = |res: Result<bool, Error>| match res {
                    Ok(used) => {
                        tiles_done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if used {
                            any_gpu.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        if use_gpu && gpu_failed() {
                            stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    Err(e) => {
                        stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                        let mut q = first_error.lock().expect("tile error mutex poisoned");
                        if q.is_none() {
                            *q = Some(e);
                        }
                    }
                };
                let pull_slot = || -> Option<usize> {
                    if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                        return None;
                    }
                    if cancel.is_some_and(|c| c()) {
                        cancel_hit.store(true, std::sync::atomic::Ordering::Relaxed);
                        return None;
                    }
                    let index = next_index.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    dispatch.get(index).copied()
                };
                // A pool that already fills the cores runs each tile's
                // nested parallel loops inline on its own worker thread
                // (2026-12-09: the shared rayon pool cost 5-7% there); fewer,
                // wider tiles (`wide_halo_tile_size`) share the rayon pool.
                let inline_nested =
                    render_threads >= std::thread::available_parallelism().map_or(1, |n| n.get());
                let render_tile = |pool: &Option<rayon::ThreadPool>, slot| match pool {
                    Some(pool) => pool.install(|| render_one(slot)),
                    None => render_one(slot),
                };
                let tile_pool = || inline_nested.then(inline_rayon_pool).flatten();
                let worker = || {
                    let pool = tile_pool();
                    while let Some(slot) = pull_slot() {
                        record(render_tile(&pool, slot));
                    }
                };
                // Drained counts stay strictly below the scheduled total:
                // the caller's stage move owns that final transition.
                let drained = || {
                    tiles_done
                        .load(std::sync::atomic::Ordering::Relaxed)
                        .min(progress_total.saturating_sub(1))
                };
                // GPU passes: the first tile renders alone (warp parity gate).
                if gpu.is_some() {
                    if let Some(cb) = tile_progress.as_mut() {
                        cb(drained(), progress_total);
                    }
                    if let Some(slot) = pull_slot() {
                        record(render_one(slot));
                    }
                }
                std::thread::scope(|scope| {
                    for _ in 1..render_threads {
                        scope.spawn(worker);
                    }
                    // The calling thread joins the pool as one worker and
                    // carries the caller-owned progress plumbing.
                    let pool = tile_pool();
                    loop {
                        if let Some(cb) = tile_progress.as_mut() {
                            cb(drained(), progress_total);
                        }
                        let Some(slot) = pull_slot() else {
                            break;
                        };
                        record(render_tile(&pool, slot));
                    }
                });
                if cancel_hit.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                if let Some(e) = first_error.into_inner().expect("tile error mutex poisoned") {
                    return Err(e);
                }
                Ok((
                    tiles_done.load(std::sync::atomic::Ordering::Relaxed),
                    any_gpu.load(std::sync::atomic::Ordering::Relaxed),
                ))
            };
            let (gpu_pass_tiles, gpu_pass_used) = run_pass(gpu_mux.is_some())?;
            let cpu_tiles = if gpu_mux.is_none() {
                Some(gpu_pass_tiles)
            } else if gpu_failed() {
                tracing::warn!(
                    "a gpu stage failed during the parallel render; rendering every tile again on the CPU"
                );
                Some(run_pass(false)?.0)
            } else {
                None
            };
            #[cfg(feature = "gpu")]
            let gpu_rerun = gpu_mux.take().is_some_and(|m| {
                m.into_inner()
                    .expect("gpu tile state mutex poisoned")
                    .failed
            });
            #[cfg(not(feature = "gpu"))]
            let gpu_rerun = false;
            #[cfg(feature = "gpu")]
            {
                gpu_used_any = gpu_pass_used && !gpu_rerun;
                if let Some(d) = diagnostics.as_deref_mut() {
                    if gpu_rerun {
                        reset_gpu_tile_counters_for_cpu_rerun(d);
                    }
                    // CPU-only passes count blend tiles after the join, so
                    // the same all-CPU render reports the same `tiles_cpu`
                    // with one worker or several (GPU passes count per tile).
                    if let (Some(tiles), Some(b)) = (cpu_tiles, d.gpu_blend.as_mut()) {
                        b.tiles_cpu += tiles as u64;
                    }
                }
            }
            #[cfg(not(feature = "gpu"))]
            let _ = (gpu_pass_used, cpu_tiles, gpu_rerun);
        } else {
            // ---- legacy sequential loop (render_threads <= 1) ----
            let mut rendered_tiles = 0u64;
            let sequential_chunk = |tid: &RenderTileId| {
                (tid.tx < tiles_x && tid.ty < tiles_y && renders_tile(tid)).then(|| {
                    &schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)]
                })
            };
            let warp_cache = WarpBlockCache::for_pass(
                out_w,
                out_h,
                seam_reach.as_ref().map(|reach| reach.mean_images()),
                source_pixels,
                order.iter().filter_map(|tid| {
                    sequential_chunk(tid)
                        .map(|chunk| (chunk.work_x0, chunk.work_y0, chunk.work_w, chunk.work_h))
                }),
            );
            for tid in order {
                if cancel.is_some_and(|c| c()) {
                    return Err(Error::Cancelled);
                }
                if tid.tx >= tiles_x || tid.ty >= tiles_y {
                    continue;
                }
                let chunk =
                    &schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                if !renders_tile(tid) {
                    continue;
                }
                // Report before starting the tile so the count reflects completed work
                // (the last tile's completion is reported by the caller moving on).
                if let Some(cb) = tile_progress.as_mut() {
                    cb(progress_done, progress_total);
                }
                progress_done += 1;
                let used = render_tile_rgba8(
                    &tile_ctx,
                    &out_mux,
                    gradient_mux.as_ref(),
                    hole_mux.as_ref(),
                    gpu_mux.as_ref(),
                    *tid,
                    chunk,
                    warp_cache.as_ref(),
                )?;
                rendered_tiles += 1;
                #[cfg(feature = "gpu")]
                if used {
                    gpu_used_any = true;
                }
                #[cfg(not(feature = "gpu"))]
                let _ = used;
            }
            // Without an active GPU stage no tile body sees the diagnostics,
            // so the CPU blend tiles are counted here (as the pool does).
            #[cfg(feature = "gpu")]
            if gpu_mux.is_none() {
                if let Some(b) = diagnostics
                    .as_deref_mut()
                    .and_then(|d| d.gpu_blend.as_mut())
                {
                    b.tiles_cpu += rendered_tiles;
                }
            }
            #[cfg(not(feature = "gpu"))]
            let _ = rendered_tiles;
        }
        // Two-pass RAW detail, pass B: filter + output stages per written
        // tile over the stored composite (CPU; per-tile results are pure, so
        // worker order never changes bytes).
        if let Some(store) = detail_store.as_ref() {
            let writes: Vec<RenderTileId> = order
                .iter()
                .filter(|tid| writes_tile(tid))
                .copied()
                .collect();
            let rendered = progress_total - writes.len();
            let units = detail_pass_b_units(&writes, tiles_x, tiles_y);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let done = std::sync::atomic::AtomicUsize::new(0);
            let stop = std::sync::atomic::AtomicBool::new(false);
            let cancel_hit = std::sync::atomic::AtomicBool::new(false);
            let first_error: std::sync::Mutex<Option<Error>> = std::sync::Mutex::new(None);
            let chunk_of = |tid: &RenderTileId| {
                &schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)]
            };
            let finish_one = |unit: &[RenderTileId]| -> Result<(), Error> {
                if let [tid] = unit {
                    let (mut window, win) = assemble_detail_window(
                        store,
                        out_w,
                        out_h,
                        tile,
                        chunk_of(tid),
                        detail_support,
                    )?;
                    return finish_tile_rgba8(
                        params,
                        &out_mux,
                        #[cfg(feature = "gpu")]
                        None,
                        &mut window.rgba,
                        &window.coverage,
                        win,
                        raw_detail_radius,
                        None,
                    );
                }
                // A block of tiles shares one filter window: the filter's
                // output does not depend on the window (the same property
                // that makes it independent of the tile size), and the
                // support is paid once per block instead of once per tile.
                let x0 = unit.iter().map(|t| chunk_of(t).tile_x0).min().unwrap_or(0);
                let y0 = unit.iter().map(|t| chunk_of(t).tile_y0).min().unwrap_or(0);
                let x1 = unit
                    .iter()
                    .map(|t| chunk_of(t).tile_x0 + chunk_of(t).tile_w)
                    .max()
                    .unwrap_or(0);
                let y1 = unit
                    .iter()
                    .map(|t| chunk_of(t).tile_y0 + chunk_of(t).tile_h)
                    .max()
                    .unwrap_or(0);
                let (mut window, block) = assemble_detail_rect(
                    store,
                    out_w,
                    out_h,
                    tile,
                    [x0, y0, x1 - x0, y1 - y0],
                    detail_support,
                )?;
                let view = crate::color::local_contrast::apply(
                    &mut window.rgba,
                    &window.coverage,
                    block.work_w,
                    block.work_h,
                    raw_detail_radius,
                    params.view_transform,
                );
                for tid in unit {
                    let chunk = chunk_of(tid);
                    let win = TileWindow {
                        crop_x: block.crop_x + (chunk.tile_x0 - x0),
                        crop_y: block.crop_y + (chunk.tile_y0 - y0),
                        x0: chunk.tile_x0,
                        y0: chunk.tile_y0,
                        tw: chunk.tile_w,
                        th: chunk.tile_h,
                        ..block
                    };
                    finish_tile_rgba8(
                        params,
                        &out_mux,
                        #[cfg(feature = "gpu")]
                        None,
                        &mut window.rgba,
                        &window.coverage,
                        win,
                        raw_detail_radius,
                        Some(view),
                    )?;
                }
                Ok(())
            };
            let pull = || -> Option<&[RenderTileId]> {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    return None;
                }
                if cancel.is_some_and(|c| c()) {
                    cancel_hit.store(true, std::sync::atomic::Ordering::Relaxed);
                    return None;
                }
                units
                    .get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    .map(Vec::as_slice)
            };
            let run = |unit: &[RenderTileId]| match finish_one(unit) {
                Ok(()) => {
                    done.fetch_add(unit.len(), std::sync::atomic::Ordering::Relaxed);
                }
                Err(e) => {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    let mut q = first_error.lock().expect("tile error mutex poisoned");
                    if q.is_none() {
                        *q = Some(e);
                    }
                }
            };
            std::thread::scope(|scope| {
                for _ in 1..render_threads {
                    scope.spawn(|| {
                        while let Some(tid) = pull() {
                            run(tid);
                        }
                    });
                }
                loop {
                    if let Some(cb) = tile_progress.as_mut() {
                        let finished = rendered + done.load(std::sync::atomic::Ordering::Relaxed);
                        cb(
                            finished.min(progress_total.saturating_sub(1)),
                            progress_total,
                        );
                    }
                    let Some(tid) = pull() else {
                        break;
                    };
                    run(tid);
                }
            });
            if cancel_hit.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if let Some(e) = first_error.into_inner().expect("tile error mutex poisoned") {
                return Err(e);
            }
        }
        // The gradient-seam post-pass runs inside the driver block so the
        // shared-output/staging borrows stay scoped; the staging mutex is
        // released before the staging is taken back. (`map`, not `drop`: the
        // Linux mutex has no destructor and clippy rejects the drop there.)
        let _ = gradient_mux.map(std::sync::Mutex::into_inner);
        let _ = hole_mux.map(std::sync::Mutex::into_inner);
        if let Some(mut staging) = gradient_staging.take() {
            let staged = gradient_staged
                .as_deref()
                .expect("gradient staged marker missing");
            if staged.iter().any(|v| !v) {
                return Err(Error::InvalidControlPoints {
                    message: "gradient seam blending requires the full in-memory render path \
                          (no partial/resume tile subsets or tile filters)"
                        .to_string(),
                });
            }
            // Owner map = the actual-source labels recorded by the tile loop's
            // ownership fallback: the image that really supplied each staged
            // pixel's color (seam owner, or the promoted fallback donor where the
            // owner's warp sample missed), NONE where nothing was staged.
            // Uncovered pixels contribute no constraints (a fake delta of 0
            // between two zero-composite owners would drag the field toward zero
            // — the documented uncovered-pixel behavior in `blend::gradient`).
            // Following the actual source (rather than the raw seam label map)
            // keeps the interface constraints measured between the images whose
            // colors really meet at every pixel, including the fallback pixels.
            let owner = std::mem::take(&mut staging.owner);
            let correction = crate::blend::gradient::GradientSeamCorrection::solve(
                out_w,
                out_h,
                &staging.rgb,
                &owner,
                &crate::blend::gradient::GradientSeamParams::default(),
            )?;
            correction.apply(&mut staging.rgb, &owner);
            let gradient_progress_total = order
                .iter()
                .filter(|tid| tid.tx < tiles_x && tid.ty < tiles_y)
                .count();
            let mut gradient_progress_done: usize = 0;
            for tid in order {
                if tid.tx >= tiles_x || tid.ty >= tiles_y {
                    continue;
                }
                let chunk =
                    schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                let x0 = chunk.tile_x0;
                let y0 = chunk.tile_y0;
                let tw = chunk.tile_w;
                let th = chunk.tile_h;
                if let Some(cb) = tile_progress.as_mut() {
                    cb(gradient_progress_done, gradient_progress_total);
                }
                gradient_progress_done += 1;
                let mut out_tile = vec![0u8; (tw as usize) * (th as usize) * 4];
                let mut dither_tile_f32 = if params.dither == crate::dither::DitherMode::Off {
                    Vec::new()
                } else {
                    vec![0.0f32; (tw as usize) * (th as usize) * 3]
                };
                for row in 0..th as usize {
                    for col in 0..tw as usize {
                        let sp = ((y0 as usize + row) * out_w as usize + x0 as usize + col) * 3;
                        let mut rgb = [staging.rgb[sp], staging.rgb[sp + 1], staging.rgb[sp + 2]];
                        if let Some(tm) = &params.tonemap {
                            rgb = crate::hdr::apply_tonemap_to_pixel_with_mode(
                                rgb,
                                tm,
                                params.tonemap_mode,
                            );
                        }
                        let di = (row * (tw as usize) + col) * 4;
                        if dither_tile_f32.is_empty() {
                            let c =
                                encode_rgb_to_u8(rgb, params.color_policy, params.view_transform);
                            out_tile[di] = c[0];
                            out_tile[di + 1] = c[1];
                            out_tile[di + 2] = c[2];
                        } else {
                            let e =
                                encode_rgb_to_f32(rgb, params.color_policy, params.view_transform);
                            let fi = (row * (tw as usize) + col) * 3;
                            dither_tile_f32[fi] = e[0];
                            dither_tile_f32[fi + 1] = e[1];
                            dither_tile_f32[fi + 2] = e[2];
                        }
                        out_tile[di + 3] = if staging.coverage
                            [(y0 as usize + row) * out_w as usize + x0 as usize + col]
                            != 0
                        {
                            255
                        } else {
                            0
                        };
                    }
                }
                if !dither_tile_f32.is_empty() {
                    let rgb8 = crate::dither::quantize_rgb_f32_tile(
                        &dither_tile_f32,
                        tw,
                        th,
                        x0,
                        y0,
                        params.dither,
                    );
                    for p in 0..(tw as usize) * (th as usize) {
                        out_tile[p * 4..p * 4 + 3].copy_from_slice(&rgb8[p * 3..p * 3 + 3]);
                    }
                }
                out_mux
                    .lock()
                    .expect("tile output mutex poisoned")
                    .write_tile_rgba8(x0, y0, tw, th, &out_tile)
                    .map_err(|e| Error::InvalidControlPoints {
                        message: format!("tile write failed: {e}"),
                    })?;
            }
        }
    }

    if let Some(diag) = diagnostics {
        if let Some(g) = diag.gpu_warp.as_mut() {
            g.used = gpu_used_any;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_rgb16(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn crate::render::TiledOutputRgb16,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgb16(output),
        exposure,
        seam,
        vignetting,
        None,
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_rgb16_filtered(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn crate::render::TiledOutputRgb16,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgb16(output),
        exposure,
        seam,
        vignetting,
        Some(tile_filter),
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

/// Map output-write failures into core errors, keeping caller-driven
/// cancellation / stop requests structured instead of stringly-typed.
pub(crate) fn map_tiled_output_error(e: crate::render::TiledOutputError) -> Error {
    match e {
        crate::render::TiledOutputError::Cancelled => Error::Cancelled,
        crate::render::TiledOutputError::StoppedEarly => Error::StoppedEarly,
        other => Error::InvalidControlPoints {
            message: format!("tile write failed: {other}"),
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_rgb_f32(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn crate::render::TiledOutputRgbF32,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::RgbF32(output),
        exposure,
        seam,
        vignetting,
        None,
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_rgb_f32_filtered(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn crate::render::TiledOutputRgbF32,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::RgbF32(output),
        exposure,
        seam,
        vignetting,
        Some(tile_filter),
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

/// Full “quality” final render pipeline (runs alignment/BA + photometric + seam/blend + tiled render).
///
/// Historical note: this corresponds to the Phase E implementation slice.
pub fn render_quality_panorama_to_output(
    inputs: &[PathBuf],
    params: StitchParams,
    quality: QualityRenderParams,
    output: &mut dyn TiledOutput,
) -> Result<(StitchMetrics, Vec<CameraPose>, QualityRenderDebug), Error> {
    if inputs.len() < 2 {
        return Err(Error::NotEnoughInputs);
    }

    let total_started = std::time::Instant::now();
    let exif_started = std::time::Instant::now();
    let analysis = crate::exif::analyze_inputs(inputs, params.force, params.allow_fisheye)?;
    let exif_ms = exif_started.elapsed().as_millis() as u64;

    let mut warnings = analysis.warnings;
    let exif = analysis.exif;
    let lens = analysis.lens;

    let decode_started = std::time::Instant::now();
    let mut images = Vec::with_capacity(inputs.len());
    for (idx, input) in inputs.iter().enumerate() {
        let mut img = if quality.color_policy.input_decode
            == crate::color::InputDecodePolicy::AssumeLinear
            && !crate::raw::RawProcessor::is_raw(input)
        {
            crate::input::load_image(input)?
        } else {
            crate::input::load_any_image(input, None, None)?
        };
        img = maybe_downscale(img, params.preview_max_dimension);

        if params.allow_fisheye && lens.get(idx).is_some_and(|h| h.likely_fisheye_or_ultrawide) {
            let fov_diag = exif
                .get(idx)
                .and_then(|s| s.as_ref())
                .and_then(|s| s.fov_diag_deg_35mm)
                .unwrap_or(160.0);
            let output_fov = params.fisheye_output_fov_deg.unwrap_or(90.0);
            img = crate::lens::undistort_fisheye_equidistant_to_rectilinear(
                &img,
                crate::lens::FisheyeEquidistantParams {
                    fov_diag_deg: fov_diag,
                },
                crate::lens::RectilinearParams {
                    fov_horiz_deg: output_fov,
                },
                img.width(),
                img.height(),
            )?;
        }
        images.push(img);
    }
    let decode_ms = decode_started.elapsed().as_millis() as u64;

    let stitch_started = std::time::Instant::now();

    let image_sizes: Vec<(u32, u32)> = images.iter().map(|i| (i.width(), i.height())).collect();
    let initial_cameras: Vec<CameraPose> = image_sizes
        .iter()
        .map(|(w, h)| CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: default_initial_focal_px(*w, *h),
            lens: None,
            ca: None,
            translation: None,
        })
        .collect();

    let mut candidates = observations::BuildTracksResult {
        tracks: Vec::new(),
        rejected: Vec::new(),
    };

    if let Some(cps) = params.control_points.as_ref() {
        if let Err(e) = cps.validate_basic() {
            warnings.push(format!(
                "control points invalid; ignoring for quality render: {e}"
            ));
        } else {
            let image_id_map = image_id_map_from_inputs(inputs);
            let opts = BuildTracksOptions {
                image_id_map: Some(image_id_map),
                ..Default::default()
            };
            candidates = observations::build_manual_tracks_from_control_points(cps, opts);
            if !candidates.rejected.is_empty() {
                warnings.push(format!(
                    "some control point tracks were rejected: {}",
                    candidates.rejected.len()
                ));
            }
        }
    }

    let graph = observations::build_observations_graph(
        image_sizes.clone(),
        initial_cameras.clone(),
        candidates,
    );
    let schema_v1 = graph.to_schema_v1();
    let lens_exif: Vec<Option<crate::exif::ExifSummary>> =
        exif.iter().map(|v| v.as_ref().cloned()).collect();
    let (lens_groups, image_lens_group_ids) = crate::lens::grouping::infer_lens_groups(
        &image_sizes,
        &lens_exif,
        &crate::lens::grouping::LensGroupingOptions::default(),
    );
    let mut cam_with_lens = initial_cameras.clone();
    let mut group_by_id = std::collections::BTreeMap::new();
    for g in &lens_groups {
        group_by_id.insert(g.id.clone(), g.params);
    }
    for (idx, cam) in cam_with_lens.iter_mut().enumerate() {
        if let Some(gid) = image_lens_group_ids.get(idx) {
            if let Some(p) = group_by_id.get(gid).copied() {
                cam.focal_length_px = p.fx.max(1.0);
                cam.lens = Some(p);
            }
        }
    }
    let optimize = crate::observations::schema::OptimizeV1 {
        viewpoint_plane_axis: params.viewpoint_plane_axis.clone(),
        ..Default::default()
    };
    let schema = crate::observations::schema::ObservationsV2 {
        version: 2,
        observations: schema_v1.observations,
        image_sizes: schema_v1.image_sizes,
        initial_cameras: cam_with_lens,
        lens_groups: lens_groups.clone(),
        image_lens_group_ids: image_lens_group_ids.clone(),
        optimize,
        viewpoint_images: vec![],
        rig: None,
    };

    let ba_res = match quality.ba_backend.clone() {
        crate::ba_backend::BaBackend::InProcess => {
            crate::ba::solve_observations_tracks_v2(&schema, crate::ba::BaOptions::default())?
        }
        crate::ba_backend::BaBackend::ExternalProcess { cmd, timeout_ms } => {
            let ba = ExternalProcessBundleAdjuster { cmd, timeout_ms };
            ba.optimize(&schema)?
        }
        crate::ba_backend::BaBackend::Noop => {
            let ba = NoopBundleAdjuster;
            ba.optimize(&schema)?
        }
    };

    let cameras = ba_res.cameras.clone();

    // Exposure compensation.
    let mut debug = QualityRenderDebug {
        exposure: None,
        seam: None,
        vignette_result: None,
        vignette_previews: BTreeMap::new(),
    };

    let mut gains: Vec<ImageGain> = match params.exposure_comp.strength {
        ExposureCompStrength::Off => vec![ImageGain::default(); images.len()],
        _ => {
            let exp_ctx = ExposureContext {
                images: &images,
                cameras: &cameras,
                masks: &quality.masks,
                projection: quality.editor.projection,
                params: &params.exposure_comp,
                image_group_ids: Some(&params.exposure_group_ids),
                sample_grid: 32,
                samples_per_edge: 2000,
                overlap_threshold: 0.01,
                input_decode: quality.color_policy.input_decode,
                viewpoint_plane_axis: quality.viewpoint_plane_axis.clone(),
                // The standalone path has no project-level exclusion set;
                // pipeline-driven renders precompute gains via the pipeline
                // compute_exposure, which honors photometric.excluded_images.
                excluded_images: None,

                sensor_clip_levels: None,

                sensor_clipping: None,
            };
            let res = CpuExposureCompensator.compute_gains(&exp_ctx)?;
            warnings.extend(res.warnings.iter().cloned());
            debug.exposure = Some(res.clone());
            res.gains
        }
    };

    // White balance.
    apply_white_balance_to_gains(
        &params.white_balance,
        &params.per_image_white_balance,
        Some(&params.white_balance_group_ids),
        &mut gains,
    );

    // Vignetting estimation.
    if let Some(ref vig_params) = params.vignetting {
        let vig_ctx = VignettingEstimationContext {
            images: &images,
            cameras: &cameras,
            masks: &quality.masks,
            gains: &gains,
            image_lens_group_ids: image_lens_group_ids.clone(),
            enabled: true,
            terms: vig_params.terms,
            lambda: 0.1,
            samples_per_pair: 2000,
            input_decode: quality.color_policy.input_decode,
            // Same plane axis the render path uses (only translated
            // viewpoint-corrected cameras consult it).
            viewpoint_plane_axis: quality.viewpoint_plane_axis.clone(),
            regularization: vig_params.regularization,
            saturation_threshold: vig_params.saturation_threshold,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        match estimate_vignetting(&vig_ctx) {
            Ok(res) => {
                warnings.extend(res.warnings.iter().cloned());
                for (gid, vig_params) in &res.by_lens_group {
                    debug.vignette_previews.insert(
                        gid.clone(),
                        DynamicImage::ImageRgba8(
                            crate::photometric::vignetting::render_vignetting_curve_preview(
                                vig_params,
                            ),
                        ),
                    );
                }
                debug.vignette_result = Some(res);
            }
            Err(e) => {
                warnings.push(format!("vignetting estimation failed: {e}"));
            }
        }
    }

    // Seam finding (optional, but forced if zero_overlap is on) -- shared helper.
    let effective_seam = effective_seam_enabled(quality.zero_overlap, quality.blend, quality.seam);

    let seam_map = match effective_seam {
        SeamEnable::Off => None,
        SeamEnable::On => {
            let seam_ctx = SeamContext {
                images: &images,
                cameras: &cameras,
                editor: &quality.editor,
                viewpoint_plane_axis: &quality.viewpoint_plane_axis,
                parallax: Some(&quality.parallax),
                masks: &quality.masks,
                gains: &gains,
                priorities: quality.priorities.as_deref(),
                seam_params: Some(crate::seam::SeamParams {
                    mask_seam_only: quality.mask_behavior == MaskBehavior::SeamOnly,
                    ..quality.seam_params
                }),
                localwarp: quality.localwarp.as_ref(),
                deghost: None,
                input_decode: quality.color_policy.input_decode,
                // The standalone path has no project context to load the
                // constraint sidecar from; constraints reach renders through
                // the pipeline's precomputed seam (ADR-0032).
                constraints: None,
            };
            let mode = if quality.zero_overlap && quality.seam == SeamEnable::Off {
                SeamMode::Simple
            } else {
                quality.seam_mode
            };
            let seam = match mode {
                SeamMode::Simple => SimpleSeamFinder.compute_seam(&seam_ctx)?,
                SeamMode::GraphCut => OptimumSeamFinder.compute_seam(&seam_ctx)?,
            };
            debug.seam = Some(seam.clone());
            Some(seam)
        }
    };

    render_quality_to_output(
        &images,
        &cameras,
        &quality.editor,
        &quality.masks,
        &quality,
        output,
        debug.exposure.as_ref(),
        seam_map.as_ref(),
        debug.vignette_result.as_ref(),
    )?;

    let stitch_ms = stitch_started.elapsed().as_millis() as u64;
    let total_ms = total_started.elapsed().as_millis() as u64;

    let observation_count: u32 = graph
        .tracks
        .iter()
        .map(|t| t.observations.len() as u32)
        .sum();

    let metrics = StitchMetrics {
        backend: "final-quality".to_string(),
        detector: match params.feature_detector {
            FeatureDetector::Akaze => "akaze".to_string(),
            FeatureDetector::Orb => "orb".to_string(),
            FeatureDetector::Sift => "sift".to_string(),
            FeatureDetector::OrbRust => "orb_rust".to_string(),
        },
        projection: quality.editor.projection.as_str().to_string(),
        input_images: inputs.len(),
        warnings,
        lens,
        exif,
        reprojection: ReprojectionStats {
            mean_px: ba_res.mean_reprojection_error,
            // True per-pair median from the in-process solver; backends that
            // only carry a mean (external/noop) leave the field at the
            // default 0.0 and fall back to the mean here.
            median_px: if ba_res.median_reprojection_error > 0.0 {
                ba_res.median_reprojection_error
            } else {
                ba_res.mean_reprojection_error
            },
            points: observation_count,
        },
        tracks: None,
        optimizer_report: None,
        timings: StitchTimings {
            exif_ms,
            decode_ms,
            stitch_ms,
            total_ms,
        },
    };

    Ok((metrics, cameras, debug))
}

pub fn render_quality_panorama(
    inputs: &[PathBuf],
    params: StitchParams,
    quality: QualityRenderParams,
) -> Result<(StitchOutput, QualityRenderDebug), Error> {
    let mut tiled = crate::render::InMemoryTiledOutput::default();
    let (metrics, cameras, debug) =
        render_quality_panorama_to_output(inputs, params, quality, &mut tiled)?;
    let pano = DynamicImage::ImageRgba8(tiled.into_image_rgba8().map_err(|e| {
        Error::InvalidControlPoints {
            message: format!("final render output invalid: {e}"),
        }
    })?);

    Ok((
        StitchOutput {
            preview_image: pano,
            metrics,
            cameras,
        },
        debug,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blend::gradient::NONE;
    use crate::render::InMemoryTiledOutput;

    /// The pool is capped at eight workers and bounded by work-tile area:
    /// the usual 1536 px work tiles get all eight, VV-015's 1920 px
    /// bright-handoff tiles six, and huge halos still keep one worker.
    #[test]
    fn wide_halo_renders_take_wider_default_tiles() {
        // VV-015: 448 px handoff halo around default 1024 px tiles.
        assert_eq!(wide_halo_tile_size(1024, 1, 448, 8438, 6442), Some(1536));
        // Usual halos keep the default tile.
        assert_eq!(wide_halo_tile_size(1024, 1, 256, 7350, 3274), None);
        // No low-texture/handoff halo, or a caller-chosen tile: unchanged.
        assert_eq!(wide_halo_tile_size(1024, 0, 448, 8438, 6442), None);
        assert_eq!(wide_halo_tile_size(768, 1, 448, 8438, 6442), None);
        // Small outputs default to 512 px tiles.
        assert_eq!(wide_halo_tile_size(512, 1, 160, 2000, 1500), Some(1536));
    }

    #[test]
    fn render_workers_follow_the_cap_and_the_work_area() {
        assert_eq!(render_workers_for(8, 1024, 256, 7350, 3274), 8);
        assert_eq!(render_workers_for(8, 1024, 448, 8438, 6442), 6);
        assert_eq!(render_workers_for(64, 1024, 176, 6902, 6463), 8);
        assert_eq!(render_workers_for(0, 1024, 176, 6902, 6463), 1);
        assert_eq!(render_workers_for(3, 1024, 448, 8438, 6442), 3);
        assert_eq!(render_workers_for(8, 4096, 4096, 100_000, 100_000), 1);
        // Work tiles clamp to the output: a small canvas fits every worker.
        assert_eq!(render_workers_for(8, 1024, 448, 900, 700), 8);
        assert_eq!(final_render_tile_size_for(4096, 3072), 1024);
        assert_eq!(final_render_tile_size_for(4096, 2048), 512);
    }

    /// The van Herk/Gil-Werman window extrema equal the direct clipped scan.
    #[test]
    fn window_min_max_matches_the_direct_scan() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut scratch = WindowMinMaxScratch::default();
        for n in [1usize, 2, 7, 16, 17, 18, 33, 100] {
            for r in [0usize, 1, 3, 8] {
                let row: Vec<u16> = (0..n)
                    .map(|_| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        match state % 7 {
                            0 => u16::MAX,
                            v => (v % 4) as u16,
                        }
                    })
                    .collect();
                let (mut mins, mut maxs) = (vec![0u16; n], vec![0u16; n]);
                window_min_max_real(&row, r, &mut mins, &mut maxs, &mut scratch);
                for i in 0..n {
                    let win = &row[i.saturating_sub(r)..=(i + r).min(n - 1)];
                    let real = win.iter().copied().filter(|&l| l != u16::MAX);
                    let want_min = real.clone().min().unwrap_or(u16::MAX);
                    let want_max = real.max().unwrap_or(0);
                    assert_eq!(
                        (mins[i], maxs[i]),
                        (want_min, want_max),
                        "n {n} r {r} i {i}"
                    );
                }
            }
        }
    }

    /// The prefiltered memo equals the direct ray search at every pixel:
    /// large uniform regions, empty (`u16::MAX`) holes, one-pixel slivers,
    /// seams at the canvas edges and across the 64-row band boundaries.
    #[test]
    fn seam_owner_memo_matches_the_direct_search() {
        let (w, h) = (157u32, 203u32);
        let mut labels = vec![0u16; (w * h) as usize];
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for y in 0..h {
            for x in 0..w {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let base = if x < 60 {
                    0
                } else if y < 64 {
                    1
                } else if x + y < 230 {
                    2
                } else {
                    3
                };
                // Noise only right of x = 60, so the left region (with its
                // empty hole) exercises the seam-free fast path.
                let noise = if x < 60 { 50 } else { state % 97 };
                let label = match noise {
                    0 => u16::MAX,
                    1 => 4,
                    _ if (x == 100 || y == 130) && base != 0 => 5,
                    _ if x == w - 1 && y % 9 == 0 => 6,
                    _ => base,
                };
                labels[(y * w + x) as usize] = label;
            }
        }
        for y in 30..50 {
            for x in 10..40 {
                labels[(y * w + x) as usize] = u16::MAX;
            }
        }
        let seam = SeamMap::LabelMap {
            width: w,
            height: h,
            labels,
        };
        let mut memo = SeamOwnerMemo::new(w, h);
        memo.precompute(&seam);
        let mut settled = 0usize;
        for y in 0..h {
            for x in 0..w {
                let owner = seam.label_at(x, y);
                let want = if owner == u16::MAX {
                    0
                } else {
                    match seam.nearest_other_distance(x, y, owner, DEFAULT_TRANSITION_RADIUS_PX) {
                        None => 1,
                        Some(d) => d as u16 + 2,
                    }
                };
                assert_eq!(memo.dist[(y * w + x) as usize], want, "({x},{y})");
                settled += usize::from(want == 1);
            }
        }
        assert!(settled > 5000, "too few seam-free pixels: {settled}");
    }

    #[test]
    fn gpu_warp_requires_opaque_source_pixels() {
        let opaque = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([10, 20, 30, 255]),
        ));
        assert!(!has_nonopaque_pixels(&opaque));
        let transparent =
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(2, 1, |x, _| {
                image::Rgba([10, 20, 30, if x == 0 { 255 } else { 254 }])
            }));
        assert!(has_nonopaque_pixels(&transparent));
        assert!(!has_nonopaque_pixels(&image::DynamicImage::new_rgb8(1, 1)));
    }

    #[test]
    fn ownership_fallback_promotes_lowest_index_donor() {
        // 4 pixels, 3 images. Pixel 0: owner (0) covered. Pixel 1: nobody
        // weighted, only image 2 holds a valid sample. Pixel 2: nobody
        // weighted, images 1 AND 2 valid — the lower index (1) wins.
        // Pixel 3: nothing valid — stays NONE.
        let mut weights = vec![
            vec![1.0, 0.0, 0.0, 0.0],
            vec![0.0, 0.0, 0.0, 0.0],
            vec![0.0, 0.0, 0.0, 0.0],
        ];
        let donors = vec![vec![1, 0, 0, 0], vec![0, 0, 1, 0], vec![0, 1, 1, 0]];
        let owner = gradient_ownership_fallback(&mut weights, &donors, 4);
        assert_eq!(owner, vec![0, 2, 1, NONE]);
        // Weighted pixels untouched.
        assert_eq!(weights[0][0], 1.0);
        // Promoted donors carry full weight; the losing donor stays at zero.
        assert_eq!(weights[2][1], 1.0);
        assert_eq!(weights[1][2], 1.0);
        assert_eq!(weights[2][2], 0.0);
        // Nothing valid: no promotion anywhere.
        assert_eq!(weights[0][3], 0.0);
        assert_eq!(weights[1][3], 0.0);
        assert_eq!(weights[2][3], 0.0);
    }

    #[test]
    fn ownership_fallback_exact_weight_tie_keeps_lower_index() {
        // Two covered images with equal weights (green-mask case): the
        // actual-source record must be deterministic (lower index).
        let mut weights = vec![vec![0.5, 0.5], vec![0.5, 0.5]];
        let donors = vec![vec![0, 0], vec![0, 0]];
        let owner = gradient_ownership_fallback(&mut weights, &donors, 2);
        assert_eq!(owner, vec![0, 0]);
    }

    #[test]
    fn ownership_fallback_valid_owner_sample_marks_donor() {
        // An owner with a valid sample at zero weight (partial mask) is its
        // own valid donor: promotion returns the owner's sample at full
        // weight rather than leaving the pixel empty.
        let mut weights = vec![vec![0.0], vec![0.0]];
        let donors = vec![vec![1, 0], vec![0, 0]];
        let owner = gradient_ownership_fallback(&mut weights, &donors, 1);
        assert_eq!(owner, vec![0]);
        assert_eq!(weights[0][0], 1.0);
    }

    #[derive(Default)]
    struct RecordingRgb16Output {
        dims: Option<(u32, u32)>,
        writes: Vec<(u32, u32, u32, u32)>,
    }

    impl crate::render::TiledOutputRgb16 for RecordingRgb16Output {
        fn init(&mut self, width: u32, height: u32) -> Result<(), crate::render::TiledOutputError> {
            self.dims = Some((width, height));
            Ok(())
        }

        fn dimensions(&self) -> Option<(u32, u32)> {
            self.dims
        }

        fn write_tile_rgb16(
            &mut self,
            x: u32,
            y: u32,
            w: u32,
            h: u32,
            rgb16: &[u16],
        ) -> Result<(), crate::render::TiledOutputError> {
            let expected = (w as usize) * (h as usize) * 3;
            if rgb16.len() != expected {
                return Err(crate::render::TiledOutputError::TileSizeMismatch {
                    expected: expected * 2,
                    got: rgb16.len() * 2,
                });
            }
            self.writes.push((x, y, w, h));
            Ok(())
        }
    }

    fn cam_yaw(yaw: f64, focal: f64) -> CameraPose {
        let (s, c) = yaw.sin_cos();
        let r = nalgebra::Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    #[test]
    fn camera_angular_width_pinhole_matches_closed_form() {
        // w=101, focal=50 -> 2*atan(50/50) = 90deg.
        let cam = cam_yaw(0.0, 50.0);
        let width = camera_angular_width_rad(&cam, 101, 51).unwrap();
        let expected = 2.0 * (50.0f64 / 50.0).atan();
        assert!((width - expected).abs() < 1e-12);
    }

    #[test]
    fn camera_angular_width_rejects_invalid_geometry() {
        assert!(camera_angular_width_rad(&cam_yaw(0.0, 0.0), 101, 51).is_none());
        assert!(camera_angular_width_rad(&cam_yaw(0.0, f64::NAN), 101, 51).is_none());
        let cam = cam_yaw(0.0, 50.0);
        assert!(camera_angular_width_rad(&cam, 0, 51).is_none());
        assert!(camera_angular_width_rad(&cam, 101, 0).is_none());
    }

    #[test]
    fn camera_angular_width_fisheye_matches_published_fov() {
        // 180deg circular fisheye on a square frame: the center-row extent
        // measured through the lens bearing model must land close to 180deg
        // (the sampled extremes stop just inside the image circle).
        let fisheye = crate::lens::FisheyeCircleParams {
            format: crate::lens::FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        };
        let lens = crate::lens::LensParams::from_fisheye_circle(101, 101, fisheye);
        let cam = CameraPose {
            lens: Some(lens),
            ..cam_yaw(0.0, 50.0)
        };
        let width = camera_angular_width_rad(&cam, 101, 101).unwrap();
        assert!(
            width > 170.0f64.to_radians() && width < 180.5f64.to_radians(),
            "width_deg={}",
            width.to_degrees()
        );
    }

    #[test]
    fn mean_footprint_equal_shares_and_none_cases() {
        let canvas = 4096.0f64;
        let mean = mean_footprint_px_from_angular(&[90f64.to_radians(); 4], canvas).unwrap();
        assert!((mean - canvas / 4.0).abs() < 1e-9);
        // Shares normalize over the set's total angular width (overlap-aware),
        // not over 360deg.
        let mean = mean_footprint_px_from_angular(&[90f64.to_radians(); 5], canvas).unwrap();
        assert!((mean - canvas / 5.0).abs() < 1e-9);
        assert!(mean_footprint_px_from_angular(&[], canvas).is_none());
        assert!(mean_footprint_px_from_angular(&[0.0, 0.0], canvas).is_none());
        assert!(mean_footprint_px_from_angular(&[1.0], 0.0).is_none());
        assert!(mean_footprint_px_from_angular(&[1.0], f64::NAN).is_none());
        // A single image claims the whole canvas width (min clamp saturated).
        let mean = mean_footprint_px_from_angular(&[1.0], canvas).unwrap();
        assert!((mean - canvas).abs() < 1e-9);
    }

    #[test]
    fn levels_from_mean_footprint_of_three_wide_images() {
        // Example: 3 x 120deg images on a 16384px canvas
        // -> mean footprint 16384/3 px -> log2(mean/16) = 8.4 -> 8 levels
        // (the legacy canvas heuristic gives 7 here).
        let canvas = 16384.0f64;
        let mean = mean_footprint_px_from_angular(&[120f64.to_radians(); 3], canvas).unwrap();
        assert!((mean - canvas / 3.0).abs() < 1e-6);
        assert_eq!(multiband_levels_from_mean_footprint(mean, 16384, 8192), 8);
    }

    #[test]
    fn levels_from_mean_footprint_clamps_and_rounds() {
        // Lower clamp: tiny footprints collapse to 1 level, never 0.
        assert_eq!(multiband_levels_from_mean_footprint(1e-6, 4096, 2048), 1);
        // Thumbnail canvas (canvas_max < 8 makes the cap dip below the 1.0
        // floor): must not panic and must floor at 1 level.
        assert_eq!(multiband_levels_from_mean_footprint(64.0, 4, 2), 1);
        // Upper clamp: absurd footprints cap at the 1..=8 level cap
        // (previously log2(canvas_max/8) = 10 here).
        assert_eq!(multiband_levels_from_mean_footprint(1e12, 8192, 4096), 8);
        // 1..=8 cap boundary: mean/16 = 256 -> exactly 8 levels, and
        // anything larger stays at 8.
        assert_eq!(multiband_levels_from_mean_footprint(4096.0, 32768, 4096), 8);
        assert_eq!(multiband_levels_from_mean_footprint(8192.0, 32768, 4096), 8);
        // Just below the cap: mean/16 = 128 -> 7 levels (cap inactive).
        assert_eq!(multiband_levels_from_mean_footprint(2048.0, 32768, 4096), 7);
        // Code-review 2026-10-31 example: 2-image 60 000 px pano (mean
        // footprint ~30 000 px) used to compute 11 levels / a 4096 px halo.
        assert_eq!(
            multiband_levels_from_mean_footprint(30000.0, 60000, 6000),
            8
        );
        // The fullres boat render (6 images, ~1816 px mean footprint on a
        // 10895 px canvas) sits at 7 levels, inside the cap: unchanged.
        assert_eq!(
            multiband_levels_from_mean_footprint(1815.8333, 10895, 2659),
            7
        );
        // Power-of-two boundaries: mean/16 = 1 -> log2 = 0 -> floor of 1.
        assert_eq!(multiband_levels_from_mean_footprint(16.0, 4096, 2048), 1);
        assert_eq!(multiband_levels_from_mean_footprint(32.0, 4096, 2048), 1);
        assert_eq!(multiband_levels_from_mean_footprint(64.0, 4096, 2048), 2);
        // Round-half-away pins: log2(sqrt(2)) = 0.5 rounds up.
        assert_eq!(
            multiband_levels_from_mean_footprint(16.0 * 2.0f64.sqrt(), 4096, 2048),
            1
        );
        assert_eq!(
            multiband_levels_from_mean_footprint(32.0 * 2.0f64.sqrt(), 4096, 2048),
            2
        );
    }

    #[test]
    fn auto_multiband_levels_uses_footprints_and_falls_back() {
        // 4 x 90deg pinhole images (w=101, f=50): mean footprint = canvas/4.
        // 4096px canvas: log2(1024/16) = 6 (same as the legacy heuristic);
        // 512px canvas: log2(128/16) = 3, where the legacy heuristic still
        // gave 4 — the footprint path keys on image coverage, not canvas.
        let cams = vec![cam_yaw(0.0, 50.0); 4];
        let sizes = vec![(101u32, 51u32); 4];
        assert_eq!(auto_multiband_levels(&cams, &sizes, 4096, 2048), 6);
        assert_eq!(auto_multiband_levels(&cams, &sizes, 512, 256), 3);
        // No cameras / no usable geometry -> legacy canvas fallback.
        assert_eq!(auto_multiband_levels(&[], &[], 16384, 8192), 7);
        let bad = vec![cam_yaw(0.0, 0.0); 2];
        let szs = vec![(101u32, 51u32); 2];
        assert_eq!(auto_multiband_levels(&bad, &szs, 16384, 8192), 7);
        // Mixed set: the usable images still drive the footprint path
        // (one usable image -> share 1 -> footprint = canvas -> log2(4096/16)).
        let mixed = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 0.0)];
        let msz = vec![(101u32, 51u32); 2];
        assert_eq!(auto_multiband_levels(&mixed, &msz, 4096, 2048), 8);
    }

    #[test]
    fn multiband_has_no_tile_boundary_seams_on_constant_regions() {
        let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([255, 0, 0, 255]),
        ));
        let green = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([0, 255, 0, 255]),
        ));
        let images = vec![red, green];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(std::f64::consts::PI, 50.0)];
        let gains = vec![ImageGain::default(); 2];
        let seam = None;

        let base_params = QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: 513,
                output_height: 257,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 128,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Multiband,
            multiband_levels: Some(4),
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        };

        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &base_params.editor,
            &base_params.masks,
            &base_params,
            &mut out,
            Some(&ExposureResult {
                gains: gains.clone(),
                warnings: Vec::new(),
                edges_used: Vec::new(),
            }),
            seam.as_ref(),
            None,
        )
        .unwrap();

        let img = out.into_image_rgba8().unwrap();

        // The center of the panorama (lon=0) should see only the red camera (index 0).
        let sample_y = img.height() / 2;
        let center_x = img.width() / 2;
        let center = img.get_pixel(center_x, sample_y).0;
        assert_eq!(center[0], 255);
        assert_eq!(center[1], 0);

        // Scan tile boundaries near the center; values should remain consistent across boundaries.
        let tile = base_params.tile_size.max(1);
        let window = 120u32.min(center_x);
        let x_lo = center_x - window;
        let x_hi = (center_x + window).min(img.width() - 1);
        let mut max_step = 0u8;
        for x in x_lo..=x_hi {
            if x == 0 {
                continue;
            }
            if x % tile == 0 {
                let a = img.get_pixel(x - 1, sample_y).0;
                let b = img.get_pixel(x, sample_y).0;
                for c in 0..3 {
                    max_step = max_step.max(a[c].abs_diff(b[c]));
                }
            }
        }
        assert!(max_step <= 2, "max_step={max_step}");
    }

    /// Renderer-level regression: two identical constant sources with a
    /// seam crossfade render to a CONSTANT panorama (the multiband pyramid
    /// sees full-coverage plates), genuinely uncovered canvas regions stay
    /// holes (alpha 0), and nothing blends to black. Complements the exact
    /// blender-level flat-field tests with the real warp/blend/encode path.
    #[test]
    fn multiband_flat_field_render_is_constant_and_preserves_holes() {
        let gray = || {
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                32,
                image::Rgba([128, 128, 128, 255]),
            ))
        };
        let images = vec![gray(), gray()];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];

        let out_w = 513u32;
        let out_h = 257u32;
        let split_x = 276u32;
        let labels = (0..out_h)
            .flat_map(|_| (0..out_w).map(move |x| if x < split_x { 0u16 } else { 1u16 }))
            .collect::<Vec<u16>>();
        let seam = crate::seam::SeamMap::LabelMap {
            width: out_w,
            height: out_h,
            labels,
        };

        let params = QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: out_w,
                output_height: out_h,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 128,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::On,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Multiband,
            multiband_levels: Some(6),
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        };

        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam),
            None,
        )
        .unwrap();
        let pano = out.into_image_rgba8().unwrap();

        let y = pano.height() / 2;
        // Coverage probe: the covered span of the mid row (alpha 1 columns).
        let mut covered: Vec<usize> = Vec::new();
        let mut holes: Vec<usize> = Vec::new();
        for x in 0..pano.width() as usize {
            if pano.get_pixel(x as u32, y).0[3] == 255 {
                covered.push(x);
            } else {
                holes.push(x);
            }
        }
        assert!(
            !covered.is_empty() && !holes.is_empty(),
            "fixture must produce both covered pixels and genuine holes:              covered={} holes={}",
            covered.len(),
            holes.len()
        );
        // Genuine holes stay holes (the blend inputs' alpha convention is
        // unchanged by the coverage fix).
        for &x in &holes {
            assert_eq!(pano.get_pixel(x as u32, y).0[3], 0, "hole at x={x}");
        }
        // The covered span is constant: identical constant sources with any
        // weight distribution blend to that constant (the pyramid
        // reconstruction of a full-coverage constant plate is exact; near
        // each image's true coverage edge the documented coarse-Gaussian
        // residual of partially-covered plates applies — see blend::mod).
        let vals: Vec<u8> = covered
            .iter()
            .map(|&x| pano.get_pixel(x as u32, y).0[0])
            .collect();
        let min = *vals.iter().min().unwrap();
        let max = *vals.iter().max().unwrap();
        let median = {
            let mut v = vals.clone();
            v.sort_unstable();
            v[v.len() / 2]
        };
        eprintln!(
            "flat-field render: median={median} min={min} max={max} covered={}",
            covered.len()
        );
        assert!(
            u16::from(max) - u16::from(min) <= 4,
            "flat field must render constant: median={median} min={min} max={max}"
        );
        assert!(min > 32, "no black bleed allowed: min={min}");
    }

    // ---- source-alpha-coverage regressions (blend::mod docs) ----

    fn f10_params(blend: BlendMode, seam: SeamEnable) -> QualityRenderParams {
        QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: 513,
                output_height: 257,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 128,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend,
            multiband_levels: Some(4),
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        }
    }

    #[test]
    fn capture_highlight_analysis_samples_the_render_sources() {
        let images = [0.27, 0.60].map(|luma| {
            DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(
                128,
                96,
                image::Rgb([luma; 3]),
            ))
        });
        let yaw = 15.0_f64.to_radians();
        let cameras = [cam_yaw(-yaw, 112.0), cam_yaw(yaw, 112.0)];
        let params = f10_params(BlendMode::MultibandShadowLimit, SeamEnable::On);
        let offsets = capture_highlight_offsets(
            &images,
            &cameras,
            &[(128, 96); 2],
            &BTreeMap::new(),
            &[ImageGain::default(), ImageGain::default()],
            &params,
        )
        .unwrap();
        assert!(offsets[0] > 0.9);
        assert_eq!(offsets[1], 0.0);
    }

    #[test]
    fn detail_pass_b_shares_windows_only_across_complete_blocks() {
        let t = |tx, ty| RenderTileId { tx, ty };
        // A 3x3 grid: one 2x2 block, two edge pairs and a corner tile.
        let all: Vec<_> = (0..3)
            .flat_map(|ty| (0..3).map(move |tx| t(tx, ty)))
            .collect();
        let units = detail_pass_b_units(&all, 3, 3);
        let mut sizes: Vec<_> = units.iter().map(Vec::len).collect();
        sizes.sort_unstable();
        assert_eq!(sizes, [1, 2, 2, 4]);
        // Without (1, 1) its block's tiles run alone: pass A only rendered
        // composite around the tiles actually written.
        let subset: Vec<_> = all.iter().copied().filter(|&x| x != t(1, 1)).collect();
        let units = detail_pass_b_units(&subset, 3, 3);
        assert_eq!(units.iter().map(Vec::len).sum::<usize>(), 8);
        assert!(units
            .iter()
            .filter(|u| u.iter().any(|x| x.tx < 2 && x.ty < 2))
            .all(|u| u.len() == 1));
    }

    #[test]
    fn capture_highlight_boost_raises_only_bright_valid_samples_of_offset_sources() {
        // Two sources, one sample each of sky (0.5), shadow (0.05) and an
        // uncovered pixel. Only source 0 carries an offset.
        let sky = [0.5f32; 3];
        let shadow = [0.05f32; 3];
        let mut tiles = vec![[sky, shadow, sky].concat(), [sky, shadow, sky].concat()];
        let validity = vec![vec![1, 1, 0], vec![1, 1, 1]];
        capture_highlight_boost(&mut tiles, &validity, &[1.0, 0.0]);
        assert!(tiles[0][..3].iter().all(|&v| (v - 1.0).abs() < 1e-6));
        assert_eq!(&tiles[0][3..6], &shadow);
        assert_eq!(&tiles[0][6..9], &sky);
        assert_eq!(tiles[1], [sky, shadow, sky].concat());
    }

    #[test]
    fn low_texture_halo_adds_the_softening_reach_on_the_pyramid_lattice() {
        assert_eq!(extend_low_texture_halo(128, 0), 128);
        assert_eq!(extend_low_texture_halo(128, 96), 256);
        assert_eq!(extend_low_texture_halo(256, 6), 320);
    }

    /// Image B: opaque green with a central square whose ALPHA IS 0 but whose
    /// RGB is garbage magenta. A correct pipeline never lets those RGB values
    /// reach the composite.
    fn f10_transparent_square_source() -> DynamicImage {
        let mut img = image::RgbaImage::from_pixel(64, 32, image::Rgba([0, 255, 0, 255]));
        for y in 8..24 {
            for x in 16..48 {
                img.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    fn f10_count_magenta(img: &image::RgbaImage) -> usize {
        img.pixels()
            .filter(|p| {
                let [r, g, b, _] = p.0;
                // Gray=128 and green=0/255 never satisfy this; only a
                // magenta blend does.
                i32::from(r) > i32::from(g) + 20 && i32::from(b) > i32::from(g) + 20
            })
            .count()
    }

    /// Repro (durable in-tree version of
    /// a partially
    /// transparent RGBA source's alpha-0 garbage RGB must not blend into the
    /// panorama. Pre-fix: 1250/131841 magenta-contaminated pixels.
    #[test]
    fn transparent_source_garbage_rgb_is_excluded_feather() {
        let images = vec![
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                32,
                image::Rgba([128, 128, 128, 255]),
            )),
            f10_transparent_square_source(),
        ];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
        let params = f10_params(BlendMode::Feather, SeamEnable::Off);
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let img = out.into_image_rgba8().unwrap();
        assert_eq!(
            f10_count_magenta(&img),
            0,
            "alpha-0 garbage RGB must never reach the composite"
        );
    }

    /// Same geometry through the multiband pyramid, with BOTH sources gray:
    /// gray-only content cannot produce a magenta-leaning pixel by Laplacian
    /// ringing, so any flagged pixel is alpha-0 garbage leaking through the
    /// plates. The alpha-0 square must not be stored as plate content
    /// (validity 0), so no coarse-level garbage bleed either.
    #[test]
    fn transparent_source_garbage_rgb_is_excluded_multiband() {
        let images = vec![
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                32,
                image::Rgba([128, 128, 128, 255]),
            )),
            // Gray with the alpha-0 garbage-magenta square (garbage stands
            // out against gray-only content).
            {
                let mut img =
                    image::RgbaImage::from_pixel(64, 32, image::Rgba([128, 128, 128, 255]));
                for y in 8..24 {
                    for x in 16..48 {
                        img.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
                    }
                }
                DynamicImage::ImageRgba8(img)
            },
        ];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
        let params = f10_params(BlendMode::Multiband, SeamEnable::Off);
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let img = out.into_image_rgba8().unwrap();
        assert_eq!(
            f10_count_magenta(&img),
            0,
            "alpha-0 garbage RGB must never reach the pyramid composite"
        );
    }

    /// Seam mode ON: the seam data cost must keep the seam out of image B's
    /// transparent square (a transparent sample is treated like a fully
    /// red-masked one), so ownership there stays with the opaque image and no
    /// garbage/black band appears.
    #[test]
    fn transparent_source_garbage_rgb_is_excluded_with_seam() {
        let images = vec![
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                32,
                image::Rgba([128, 128, 128, 255]),
            )),
            f10_transparent_square_source(),
        ];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
        let params = f10_params(BlendMode::Feather, SeamEnable::On);
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let img = out.into_image_rgba8().unwrap();
        assert_eq!(
            f10_count_magenta(&img),
            0,
            "alpha-0 garbage RGB must never reach the seam-mode composite"
        );
    }

    /// Regression pin: a fully-opaque RGBA render is byte-identical to the same
    /// content supplied WITHOUT an alpha channel (the alpha multiply is an
    /// exact ×1.0).
    #[test]
    fn fully_opaque_render_is_byte_identical_to_alpha_free_input() {
        let mut rgb_a = image::RgbImage::new(64, 32);
        let mut rgb_b = image::RgbImage::new(64, 32);
        for (x, y, p) in rgb_a.enumerate_pixels_mut() {
            let v = ((x * 7 + y * 13) % 251) as u8;
            *p = image::Rgb([v, 255 - v, (v / 2) + 40]);
        }
        for (x, y, p) in rgb_b.enumerate_pixels_mut() {
            let v = ((x * 3 + y * 29) % 244) as u8;
            *p = image::Rgb([255 - v, (v / 3) + 30, v]);
        }
        let rgba = |img: &image::RgbImage| {
            DynamicImage::ImageRgba8(image::RgbaImage::from_fn(
                img.width(),
                img.height(),
                |x, y| {
                    let c = img.get_pixel(x, y).0;
                    image::Rgba([c[0], c[1], c[2], 255])
                },
            ))
        };
        let images_rgb = vec![
            DynamicImage::ImageRgb8(rgb_a.clone()),
            DynamicImage::ImageRgb8(rgb_b.clone()),
        ];
        let images_rgba = vec![rgba(&rgb_a), rgba(&rgb_b)];
        let cameras = vec![cam_yaw(0.0, 60.0), cam_yaw(0.6, 60.0)];

        for blend in [BlendMode::Feather, BlendMode::Multiband] {
            let params = f10_params(blend, SeamEnable::Off);
            let mut out_rgb = InMemoryTiledOutput::default();
            let mut out_rgba = InMemoryTiledOutput::default();
            for (images, out) in [(&images_rgb, &mut out_rgb), (&images_rgba, &mut out_rgba)] {
                render_quality_to_output(
                    images,
                    &cameras,
                    &params.editor,
                    &params.masks,
                    &params,
                    out,
                    None,
                    None,
                    None,
                )
                .unwrap();
            }
            let a = out_rgb.into_image_rgba8().unwrap();
            let b = out_rgba.into_image_rgba8().unwrap();
            assert_eq!(
                a.as_raw(),
                b.as_raw(),
                "opaque alpha channel must be byte-identical to no alpha (blend={blend:?})"
            );
        }
    }

    /// Complementary alpha: where one image's alpha is 0 (garbage RGB
    /// underneath), the other image's real sample fills the pixel — no hole
    /// where at least one valid sample exists, no garbage either. The two
    /// images share one camera and split the frame's alpha coverage down the
    /// middle; a fully-opaque control render with the same geometry pins the
    /// set of pixels that have valid geometric coverage, and the
    /// complementary-alpha render must be opaque on (almost exactly) that
    /// set.
    #[test]
    fn complementary_alpha_overlap_fills_from_valid_samples() {
        let a_ctrl = image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 60, 60, 255]));
        let b_ctrl = image::RgbaImage::from_pixel(64, 32, image::Rgba([60, 200, 60, 255]));
        let mut a = a_ctrl.clone();
        let mut b = b_ctrl.clone();
        for y in 0..32 {
            for x in 32..64 {
                // A transparent on its right half, B transparent on its left
                // half — garbage magenta under every transparent texel.
                a.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
                b.put_pixel(x - 32, y, image::Rgba([255, 0, 255, 0]));
            }
        }
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];
        let params = f10_params(BlendMode::Feather, SeamEnable::Off);
        let render = |images: &[DynamicImage]| {
            let mut out = InMemoryTiledOutput::default();
            render_quality_to_output(
                images,
                &cameras,
                &params.editor,
                &params.masks,
                &params,
                &mut out,
                None,
                None,
                None,
            )
            .unwrap();
            out.into_image_rgba8().unwrap()
        };
        let control = render(&[
            DynamicImage::ImageRgba8(a_ctrl),
            DynamicImage::ImageRgba8(b_ctrl),
        ]);
        let img = render(&[DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)]);
        assert_eq!(f10_count_magenta(&img), 0, "garbage RGB must not bleed");
        // Opaque-pixel sets: the complementary render covers a subset of the
        // control (weights are scaled by alpha <= 1) and misses at most the
        // one-texel boundary band where BOTH alphas are partial and the
        // feather weight is at the 1e-6 coverage floor (a few rim pixels).
        let mut test_only = 0usize;
        let mut control_only = 0usize;
        let mut control_opaque = 0usize;
        for (pt, pc) in img.pixels().zip(control.pixels()) {
            let t = pt.0[3] == 255;
            let c = pc.0[3] == 255;
            if c {
                control_opaque += 1;
            }
            if t && !c {
                test_only += 1;
            }
            if c && !t {
                control_only += 1;
            }
        }
        assert!(control_opaque > 0, "control must cover something");
        assert_eq!(test_only, 0, "alpha must not create coverage");
        assert!(
            control_only <= 8,
            "complementary alpha must fill every pixel with a valid sample \
             (control-only holes: {control_only})"
        );
    }

    /// Sole-contributor partial alpha renders at FULL color (weights-only
    /// model: alpha is ownership in overlaps, not brightness — the same
    /// semantics the RGB masks have), and alpha-0 regions of a lone source
    /// become transparent holes.
    #[test]
    fn partial_alpha_sole_contributor_renders_full_color_and_zero_alpha_is_hole() {
        // One image: uniform semi-transparent (alpha 128) red on the left
        // half, alpha-0 garbage on the right half.
        let mut img_src = image::RgbaImage::new(64, 32);
        for y in 0..32 {
            for x in 0..64 {
                if x < 32 {
                    img_src.put_pixel(x, y, image::Rgba([220, 40, 40, 128]));
                } else {
                    img_src.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
                }
            }
        }
        let images = vec![DynamicImage::ImageRgba8(img_src)];
        let cameras = vec![cam_yaw(0.0, 50.0)];
        let mut params = f10_params(BlendMode::Feather, SeamEnable::Off);
        // Narrow canvas so the single camera covers (most of) it.
        params.editor.output_width = 97;
        params.editor.output_height = 49;
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let img = out.into_image_rgba8().unwrap();
        assert_eq!(
            f10_count_magenta(&img),
            0,
            "alpha-0 garbage RGB must never render"
        );
        // Every covered pixel renders the source's full color (normalized
        // weights), whether its alpha was 128 or 255; only genuinely
        // uncovered pixels stay transparent.
        let mut covered = 0usize;
        let mut full_color = 0usize;
        for p in img.pixels() {
            if p.0[3] == 255 {
                covered += 1;
                // Red-dominant within encode tolerance of (220,40,40).
                if p.0[0] >= 200 && p.0[1] <= 70 && p.0[2] <= 70 {
                    full_color += 1;
                }
            }
        }
        assert!(covered > 0, "expected covered pixels");
        assert_eq!(
            full_color, covered,
            "sole contributors render at full color regardless of alpha"
        );
    }

    /// Mask + alpha compose: a red mask excludes where alpha would not (and
    /// vice versa); the pixel is excluded when EITHER excludes it.
    #[test]
    fn mask_and_alpha_compose() {
        let images = vec![
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                32,
                image::Rgba([128, 128, 128, 255]),
            )),
            f10_transparent_square_source(),
        ];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
        let mut params = f10_params(BlendMode::Feather, SeamEnable::Off);
        // Fully red-mask image B: transparent mode skips its samples
        // entirely — the render must equal image A alone.
        let mask = crate::render::MaskImage {
            width: 64,
            height: 32,
            values: vec![255; 64 * 32 * 3],
        };
        let mut masks = BTreeMap::new();
        masks.insert(1u32, mask);
        params.masks = masks;
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let img = out.into_image_rgba8().unwrap();
        assert_eq!(
            f10_count_magenta(&img),
            0,
            "fully masked image contributes nothing"
        );
        // Masked-out B means the transparent square now shows image A's gray
        // (the only remaining contributor) — every non-hole pixel in the
        // square region is gray.
        let mut gray = 0usize;
        let mut checked = 0usize;
        for p in img.pixels() {
            if p.0[3] == 255 {
                checked += 1;
                if p.0[0] == 128 && p.0[1] == 128 && p.0[2] == 128 {
                    gray += 1;
                }
            }
        }
        assert!(checked > 0);
        assert_eq!(gray, checked, "image A alone must cover the panorama");
    }

    /// Wide sources (RGB16) take the same alpha-coverage path: garbage RGB
    /// under u16 alpha 0 never renders.
    #[test]
    fn transparent_source_garbage_rgb_is_excluded_rgb16() {
        let mut b =
            crate::sample::Rgba16Buf::from_pixel(64, 32, image::Rgba([0, u16::MAX, 0, u16::MAX]));
        for y in 8..24 {
            for x in 16..48 {
                b.put_pixel(x, y, image::Rgba([u16::MAX, 0, u16::MAX, 0]));
            }
        }
        let images = vec![
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                32,
                image::Rgba([128, 128, 128, 255]),
            )),
            DynamicImage::ImageRgba16(b),
        ];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
        let params = f10_params(BlendMode::Feather, SeamEnable::Off);
        let mut out = crate::render::InMemoryTiledOutputRgb16::default();
        crate::final_render_quality::render_quality_to_output_rgb16(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let (_w, _h, buf) = out.into_rgb16().unwrap();
        // RGB16 output has no alpha channel here; count magenta-ish pixels
        // (r and b clearly above g) — only a garbage blend produces them.
        let contaminated = buf
            .chunks(3)
            .filter(|c| {
                i32::from(c[0]) > i32::from(c[1]) + 20 && i32::from(c[2]) > i32::from(c[1]) + 20
            })
            .count();
        assert_eq!(
            contaminated, 0,
            "alpha-0 garbage RGB must never render (rgb16)"
        );
    }

    #[test]
    fn feather_radius_widens_seam_transition() {
        fn params_with_radius(radius: u16) -> QualityRenderParams {
            QualityRenderParams {
                render_threads: default_render_threads(),
                ba_backend: crate::ba_backend::BaBackend::Noop,
                editor: crate::panorama::EditorState {
                    global_yaw_deg: 0.0,
                    global_pitch_deg: 0.0,
                    global_roll_deg: 0.0,
                    projection: Projection::Spherical,
                    projection_settings: Default::default(),
                    crop_rect: None,
                    view_offset_u: 0.0,
                    view_offset_v: 0.0,
                    output_width: 513,
                    output_height: 257,
                    rectilinear_hfov_deg: Some(90.0),
                },
                masks: BTreeMap::new(),
                mask_behavior: MaskBehavior::Transparent,
                tile_size: 128,
                gpu: false,
                gpu_device_id: None,
                vram_cap_bytes: None,
                // Seam ON (owner weights + the 8px crossfade): the feather
                // radius genuinely widens the crossfade inside the overlap,
                // where both images hold samples. (The historical seam-off
                // variant of this test measured its widening through the
                // zero-fill black-bleed artifact the fix removes: with
                // smooth ramp weights the softened spread is clipped to each
                // image's sampled coverage and the seam-off band is
                // unchanged — see `feather_softening_never_bleeds_black`.)
                seam: SeamEnable::On,
                seam_mode: SeamMode::Simple,
                seam_align: false,
                seam_params: crate::seam::SeamParams::default(),
                priorities: None,
                blend_priorities: None,
                blend: BlendMode::Feather,
                multiband_levels: None,
                feather_radius: radius,
                exposure_fusion: false,
                exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
                exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
                exposure_fusion_single: false,
                zero_overlap: false,
                color_policy: crate::color::ColorPolicy::with_strings(
                    "linear-srgb",
                    "srgb",
                    "srgb",
                ),
                view_transform: crate::color::ViewTransform::None,
                localwarp: None,
                hole_fill: crate::fill::HoleFillParams::default(),
                vignetting: None,
                viewpoint_plane_axis: "z".to_string(),
                parallax: Default::default(),
                patches: Vec::new(),
                tonemap: None,
                tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
                dither: crate::dither::DitherMode::Off,
            }
        }

        let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([255, 0, 0, 255]),
        ));
        let green = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([0, 255, 0, 255]),
        ));
        let images = vec![red, green];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];

        let out_w = 513u32;
        let out_h = 257u32;
        let split_x = 276u32;
        let labels = (0..out_h)
            .flat_map(|_| (0..out_w).map(move |x| if x < split_x { 0u16 } else { 1u16 }))
            .collect::<Vec<u16>>();
        let seam = crate::seam::SeamMap::LabelMap {
            width: out_w,
            height: out_h,
            labels,
        };

        fn mixed_columns(img: &DynamicImage, y: u32) -> (usize, bool) {
            let mut n = 0;
            let mut saw_blend = false;
            for x in 0..img.width() {
                let p = img.get_pixel(x, y).0;
                let pure_red = p[0] == 255 && p[1] == 0;
                let pure_green = p[0] == 0 && p[1] == 255;
                let black = p[0] == 0 && p[1] == 0;
                if !pure_red && !pure_green && !black {
                    n += 1;
                    if p[0] > 0 && p[1] > 0 {
                        saw_blend = true;
                    }
                }
            }
            (n, saw_blend)
        }

        let render = |params: &QualityRenderParams| -> DynamicImage {
            let mut out = InMemoryTiledOutput::default();
            render_quality_to_output(
                &images,
                &cameras,
                &params.editor,
                &params.masks,
                params,
                &mut out,
                None,
                Some(&seam),
                None,
            )
            .unwrap();
            DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap())
        };

        let sharp = render(&params_with_radius(0));
        let soft = render(&params_with_radius(8));
        let sample_y = sharp.height() / 2;
        let (band_sharp, _) = mixed_columns(&sharp, sample_y);
        let (band_soft, saw_blend) = mixed_columns(&soft, sample_y);
        assert!(
            band_soft > band_sharp + 8,
            "band_sharp={band_sharp} band_soft={band_soft}, expected radius to widen transition"
        );
        assert!(
            saw_blend,
            "expected intermediate colors with feather radius"
        );
    }

    #[test]
    fn exposure_fusion_score_shifts_overlap_toward_well_exposed_image() {
        fn params_with_fusion(exposure_fusion: bool) -> QualityRenderParams {
            QualityRenderParams {
                render_threads: default_render_threads(),
                ba_backend: crate::ba_backend::BaBackend::Noop,
                editor: crate::panorama::EditorState {
                    global_yaw_deg: 0.0,
                    global_pitch_deg: 0.0,
                    global_roll_deg: 0.0,
                    projection: Projection::Spherical,
                    projection_settings: Default::default(),
                    crop_rect: None,
                    view_offset_u: 0.0,
                    view_offset_v: 0.0,
                    output_width: 513,
                    output_height: 257,
                    rectilinear_hfov_deg: Some(90.0),
                },
                masks: BTreeMap::new(),
                mask_behavior: MaskBehavior::Transparent,
                tile_size: 128,
                gpu: false,
                gpu_device_id: None,
                vram_cap_bytes: None,
                seam: SeamEnable::Off,
                seam_mode: SeamMode::Simple,
                seam_align: false,
                seam_params: crate::seam::SeamParams::default(),
                priorities: None,
                blend_priorities: None,
                blend: BlendMode::Feather,
                multiband_levels: None,
                feather_radius: 0,
                exposure_fusion,
                exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
                exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
                exposure_fusion_single: false,
                zero_overlap: false,
                color_policy: crate::color::ColorPolicy::with_strings(
                    "linear-srgb",
                    "srgb",
                    "srgb",
                ),
                view_transform: crate::color::ViewTransform::None,
                localwarp: None,
                hole_fill: crate::fill::HoleFillParams::default(),
                vignetting: None,
                viewpoint_plane_axis: "z".to_string(),
                parallax: Default::default(),
                patches: Vec::new(),
                tonemap: None,
                tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
                dither: crate::dither::DitherMode::Off,
            }
        }

        fn solid_gray(gray: u8) -> DynamicImage {
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                128,
                64,
                image::Rgba([gray, gray, gray, 255]),
            ))
        }

        fn render_two_exposures(
            images: &[DynamicImage],
            params: &QualityRenderParams,
        ) -> DynamicImage {
            let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
            let mut out = InMemoryTiledOutput::default();
            render_quality_to_output(
                images,
                &cameras,
                &params.editor,
                &params.masks,
                params,
                &mut out,
                None,
                None,
                None,
            )
            .unwrap();
            DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap())
        }

        // Equal exposures: the recipe's weights are equal, so the fused
        // value is the input pushed through the operator's coarse
        // amplification — the level-2 mean gain γ=1.313 with vanishing
        // excursion — and the 0.925 code-space gain: gray 128 encodes to
        // ~0.502 and the fused output is srgb_u8(decode(0.925·1.313·0.502))
        // ≈ 155 (vs 128 fusion-off). Pins the multi-res operator as
        // render-visible even on perfectly matched inputs (×1.215
        // effective coarse gain).
        let equal = [solid_gray(128), solid_gray(128)];
        let off_equal = render_two_exposures(&equal, &params_with_fusion(false));
        let on_equal = render_two_exposures(&equal, &params_with_fusion(true));
        let ye = off_equal.height() / 2;
        let covered_equal: Vec<u32> = (0..off_equal.width())
            .filter(|&x| off_equal.get_pixel(x, ye).0[3] == 255)
            .collect();
        let eq_x = covered_equal[covered_equal.len() / 2];
        assert_eq!(off_equal.get_pixel(eq_x, ye).0[0], 128);
        let on_equal_code = on_equal.get_pixel(eq_x, ye).0[0];
        assert!(
            (i32::from(on_equal_code) - 155).abs() <= 2,
            "equal-input fusion must apply the 0.925 code-space gain on the γ-amplified \
             coarse mean: got {on_equal_code}, expected ≈155"
        );

        // Unequal exposures (gray 64 vs 200): the recipe's Gaussian runs on
        // sRGB-ENCODED luma centered at 0.5 ≈ mid-gray, so the fused
        // overlap must move TOWARD mid-gray (128) relative to the brighter
        // source's raw pass-through.
        let unequal = [solid_gray(64), solid_gray(200)];
        let off = render_two_exposures(&unequal, &params_with_fusion(false));
        let on = render_two_exposures(&unequal, &params_with_fusion(true));
        let y = off.height() / 2;
        let mut differing = 0usize;
        for x in 0..off.width() {
            if off.get_pixel(x, y).0 != on.get_pixel(x, y).0 {
                differing += 1;
            }
        }
        assert!(differing > 0, "expected fusion to move overlap pixels");
        // Sample deep inside the overlap (the operator's pyramid needs
        // ~30 px of context; the 128-px fixture keeps the midpoint ≥40 px
        // from the content boundary).
        let overlap_x = covered_equal[covered_equal.len() / 2] as usize;
        let baseline = off.get_pixel(overlap_x as u32, y).0;
        let fused = on.get_pixel(overlap_x as u32, y).0;
        assert_ne!(baseline, fused, "overlap pixel unchanged");
        // The per-pixel contract pulls the mix toward mid gray; the
        // operator's coarse gain (×1.215 net) then amplifies it — the net
        // result sits ABOVE the linear blend baseline here but still
        // clearly below the brighter source's 200 pass-through and far
        // from it (the encoded-space well-exposedness pull).
        let d_mid_fused = (fused[0] as i32 - 128).abs();
        let d_mid_bright = (200i32 - 128).abs();
        assert!(
            d_mid_fused < d_mid_bright,
            "fused overlap must stay well inside the blown pass-through: \
             baseline={baseline:?} fused={fused:?}"
        );
        assert!(
            (fused[0] as i32 - 162).abs() <= 5,
            "flat 64/200 pair must land at the analytic γ-amplified contract mix \
             (≈162): got {}",
            fused[0]
        );
    }

    /// Fusion-single (`exposurefusesinglebrackets`) render-level
    /// behavior: on a lone image with a blown-highlight half and a
    /// crushed-shadow half, the ±1 EV variant fusing pulls both halves
    /// toward their better-exposed copies (then the pinned operator's
    /// coarse gain amplifies the composite); the mode must be inert when
    /// exposure fusion is off; and the default recipe stays GPU
    /// parity-eligible with fusion-single on (the pinned-port fusion
    /// kernels take the fused variant tiles like any other blend input).
    #[test]
    fn fusion_single_recovers_shadows_and_highlights_and_is_inert_without_fusion() {
        fn params_with(exposure_fusion: bool, single: bool) -> QualityRenderParams {
            QualityRenderParams {
                render_threads: default_render_threads(),
                ba_backend: crate::ba_backend::BaBackend::Noop,
                editor: crate::panorama::EditorState {
                    global_yaw_deg: 0.0,
                    global_pitch_deg: 0.0,
                    global_roll_deg: 0.0,
                    projection: Projection::Spherical,
                    projection_settings: Default::default(),
                    crop_rect: None,
                    view_offset_u: 0.0,
                    view_offset_v: 0.0,
                    output_width: 513,
                    output_height: 257,
                    rectilinear_hfov_deg: Some(90.0),
                },
                masks: BTreeMap::new(),
                mask_behavior: MaskBehavior::Transparent,
                tile_size: 128,
                gpu: false,
                gpu_device_id: None,
                vram_cap_bytes: None,
                seam: SeamEnable::Off,
                seam_mode: SeamMode::Simple,
                seam_align: false,
                seam_params: crate::seam::SeamParams::default(),
                priorities: None,
                blend_priorities: None,
                blend: BlendMode::Feather,
                multiband_levels: None,
                feather_radius: 0,
                exposure_fusion,
                exposure_fusion_single: single,
                exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
                exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
                zero_overlap: false,
                color_policy: crate::color::ColorPolicy::with_strings(
                    "linear-srgb",
                    "srgb",
                    "srgb",
                ),
                view_transform: crate::color::ViewTransform::None,
                localwarp: None,
                hole_fill: crate::fill::HoleFillParams::default(),
                vignetting: None,
                viewpoint_plane_axis: "z".to_string(),
                parallax: Default::default(),
                patches: Vec::new(),
                tonemap: None,
                tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
                dither: crate::dither::DitherMode::Off,
            }
        }

        // One image: left half blown-ish (gray 210 ≈ 0.64 linear, the -1EV
        // copy lands near mid gray), right half crushed (gray 100 ≈ 0.127
        // linear, the +1EV copy lands near mid gray). 192 px wide so the
        // probe points (1/4 and 3/4 of the covered span) sit ≥40 px from
        // the content boundary and the half split — the multi-res pyramid
        // needs ~30 px of context.
        let mut img = image::RgbaImage::new(192, 96);
        for (x, _y, px) in img.enumerate_pixels_mut() {
            let v = if x < 96 { 210u8 } else { 100u8 };
            *px = image::Rgba([v, v, v, 255]);
        }
        let images = vec![DynamicImage::ImageRgba8(img)];
        let cameras = vec![cam_yaw(0.0, 50.0)];
        let render = |params: &QualityRenderParams| {
            let mut out = InMemoryTiledOutput::default();
            render_quality_to_output(
                &images,
                &cameras,
                &params.editor,
                &params.masks,
                params,
                &mut out,
                None,
                None,
                None,
            )
            .unwrap();
            DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap())
        };

        // GPU gate: the default recipe is parity-eligible (both with and
        // without fusion-single — the pinned-port fusion kernels take the
        // fused variant tiles like any other blend input); fusion-off
        // remains eligible.
        assert!(params_with(true, false).fusion_gpu_parity());
        assert!(params_with(true, true).fusion_gpu_parity());
        assert!(params_with(false, true).fusion_gpu_parity());

        // Inert without fusion: identical bytes with the modifier on or off.
        let plain = render(&params_with(false, false));
        let plain_single = render(&params_with(false, true));
        assert_eq!(plain.as_bytes(), plain_single.as_bytes());

        let base = render(&params_with(true, false));
        let fused = render(&params_with(true, true));
        let y = base.height() / 2;
        // The lone camera's footprint is centered in the output; find the
        // covered span on the sample row and probe its interior left (blown
        // image half) and right (crushed image half).
        let covered: Vec<usize> = (0..base.width() as usize)
            .filter(|&x| base.get_pixel(x as u32, y).0[3] == 255)
            .collect();
        assert!(!covered.is_empty(), "expected covered output pixels");
        let blown_x = covered[covered.len() / 4];
        let crushed_x = covered[3 * covered.len() / 4];
        let blown_base = base.get_pixel(blown_x as u32, y).0[0];
        let blown_fused = fused.get_pixel(blown_x as u32, y).0[0];
        let crushed_base = base.get_pixel(crushed_x as u32, y).0[0];
        let crushed_fused = fused.get_pixel(crushed_x as u32, y).0[0];
        // The variant collapse pulls the blown half's composite to
        // enc ≈ 0.696 (toward its -1EV copy) and the crushed half to
        // enc ≈ 0.451 (toward its +1EV copy); the operator's coarse gain
        // then multiplies both by 0.925·1.313 ≈ 1.215. The crushed half
        // lands at ≈ 140 (lifted, still short of its +1EV target); the
        // blown half's amplified composite lands at ≈ 215 — slightly ABOVE
        // the 210 parent (the coarse amplification overshoots the
        // well-exposed mix). Both moves are
        // the analytic single-candidate values (k=1: fused = 0.925·γ·code).
        assert!(
            (i32::from(blown_fused) - 215).abs() <= 3,
            "blown half must land at the analytic γ-amplified composite (≈215): \
             base={blown_base} fused={blown_fused}"
        );
        assert!(
            blown_fused > 128,
            "blown half must not fuse past the mid-gray target: fused={blown_fused}"
        );
        assert!(
            (i32::from(crushed_fused) - 140).abs() <= 3,
            "crushed half must land at the analytic γ-amplified composite (≈140): \
             base={crushed_base} fused={crushed_fused}"
        );
        assert!(
            crushed_fused < 160,
            "crushed half must not overshoot: fused={crushed_fused}"
        );
        // Both moves must be material (fusion actually changed pixels).
        assert!((blown_base as i32 - blown_fused as i32).abs() > 4);
        assert!((crushed_base as i32 - crushed_fused as i32).abs() > 4);
    }

    /// QualityRenderParams for the fusion render-level tests (default
    /// recipe / `ExposureWeighted`): feather blend, seam off, fusion on with the
    /// requested algorithm (mirrors the fusion-single test's params
    /// builder).
    fn fusion_arm_test_params(
        algorithm: crate::blend::score::FusionAlgorithm,
    ) -> QualityRenderParams {
        QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: 513,
                output_height: 257,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 128,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Feather,
            multiband_levels: None,
            feather_radius: 0,
            exposure_fusion: true,
            exposure_fusion_single: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: algorithm,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        }
    }

    /// `ExposureWeighted` render-level behavior: on a
    /// flat two-shot bracket pair the fused output must equal
    /// `srgb_encode(0.730 · Σw·I/Σw)` with `w = exp(0.890 · L)` — i.e. the
    /// pure exposure-weight mix scaled by the arm's linear-light output
    /// gain — and the Default arm on the same brackets must land elsewhere
    /// (the slot actually switches). The GPU blend gate must still refuse
    /// the arm (CPU-only; the default recipe is the parity-eligible one).
    #[test]
    fn exposure_weighted_arm_fuses_brackets_with_output_gain_and_refuses_gpu() {
        use crate::color::transfer::{linear_f32_to_srgb_u8, srgb_u8_to_linear_f32};

        // GPU gate: the compat arm has no GPU kernel and stays CPU-blend
        // (fusion-off parity checked on a throwaway params so the render
        // below keeps fusion on).
        let parity_probe =
            fusion_arm_test_params(crate::blend::score::FusionAlgorithm::ExposureWeighted);
        assert!(!parity_probe.fusion_gpu_parity());
        let mut fusion_off = parity_probe.clone();
        fusion_off.exposure_fusion = false;
        assert!(fusion_off.fusion_gpu_parity());
        let exposure_weighted_params =
            fusion_arm_test_params(crate::blend::score::FusionAlgorithm::ExposureWeighted);

        // Flat bracket pair, 4 EV apart in linear light: bright 160 —
        // deliberately AWAY from the arms' crossover near 190 (they agree
        // within a few codes there), so the slot-switch check below has margin
        // — dark = the same scene at /16 linear. Flat tiles make the
        // warp/resample a no-op, so the render must reproduce the analytic
        // fusion exactly.
        let bright_code = 160u8;
        let l_b = f64::from(srgb_u8_to_linear_f32(bright_code));
        let l_d = l_b / 16.0;
        let dark_code = linear_f32_to_srgb_u8(l_d as f32);
        let w_b = (crate::blend::score::EXPOSURE_WEIGHT_BETA * l_b).exp();
        let w_d = (crate::blend::score::EXPOSURE_WEIGHT_BETA * l_d).exp();
        let fused_lin =
            crate::blend::score::EXPOSURE_WEIGHT_GAIN * (w_b * l_b + w_d * l_d) / (w_b + w_d);
        let expected = linear_f32_to_srgb_u8(fused_lin as f32);

        let mk = |code: u8| {
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                32,
                image::Rgba([code, code, code, 255]),
            ))
        };
        let images = vec![mk(bright_code), mk(dark_code)];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &exposure_weighted_params.editor,
            &exposure_weighted_params.masks,
            &exposure_weighted_params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let rendered = DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap());
        let y = rendered.height() / 2;
        let covered: Vec<usize> = (0..rendered.width() as usize)
            .filter(|&x| rendered.get_pixel(x as u32, y).0[3] == 255)
            .collect();
        assert!(!covered.is_empty(), "expected covered output pixels");
        for &x in &covered {
            let got = rendered.get_pixel(x as u32, y).0[0];
            assert!(
                (i32::from(got) - i32::from(expected)).abs() <= 1,
                "exposure-weighted output must match the analytic Σw·I/Σw × gain model: \
                 x={x} got={got} expected={expected}"
            );
        }

        // The default fusion recipe on the same brackets must land clearly
        // elsewhere (the arms cross: the recipe's encoded-space Gaussian +
        // multi-res coarse gain vs the arm's linear mix × 0.730 — contract
        // §4.3). The default recipe is GPU parity-eligible (the pinned-port
        // fusion kernels); the arm is not.
        let default_params = fusion_arm_test_params(crate::blend::score::FusionAlgorithm::Default);
        assert!(default_params.fusion_gpu_parity());
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &default_params.editor,
            &default_params.masks,
            &default_params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let rendered_default = DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap());
        let mid_x = covered[covered.len() / 2] as u32;
        let default_code = rendered_default.get_pixel(mid_x, y).0[0];
        let exposure_weighted_code = rendered.get_pixel(mid_x, y).0[0];
        assert!(
            (i32::from(default_code) - i32::from(exposure_weighted_code)).abs() > 10,
            "arms must disagree on the same brackets: default={default_code} exposure-weighted={exposure_weighted_code}"
        );
    }

    /// Default fusion recipe (per-pixel weights + the
    /// multi-res operator) render-level behavior: the fusion
    /// runs in gamma (code) space, and on a FLAT two-shot bracket pair the
    /// output must equal the analytic operator value
    /// `srgb_encode_u8(srgb_decode(0.925 · (γ·0.5·(v_b+v_d) +
    /// s·(α−0.5)·(v_b−v_d))))` — the coarse band replaces the whole
    /// pyramid on flat plates (all laplacian bands vanish), with
    /// `α = w_b/(w_b+w_d)`, `w = Gaussian(code/255, σ) · (code/255 +
    /// floor)^0.35` — and the `ExposureWeighted` arm on the same brackets must
    /// land elsewhere (the slot actually switches). The default recipe is
    /// GPU parity-eligible (`fusion_gpu_parity` true — the pinned-port
    /// fusion kernels); the `ExposureWeighted` arm stays CPU-blend.
    #[test]
    fn default_fusion_fuses_in_code_space_multires_and_exposure_weighted_stays_on_cpu() {
        use crate::blend::fusion_multires::{FUSION_MULTIGRES_GAMMA2, FUSION_MULTIGRES_S2};
        use crate::blend::score::{DEFAULT_FUSION_CONTRAST_FLOOR, DEFAULT_FUSION_WC};
        use crate::color::transfer::{
            linear_f32_to_srgb_f32, linear_f32_to_srgb_u8, srgb_f32_to_linear_f32,
            srgb_u8_to_linear_f32,
        };

        // GPU gate: the default recipe is parity-eligible, the
        // `ExposureWeighted` arm and fusion-off (trivially) keep their own
        // eligibility as before.
        let parity_probe = fusion_arm_test_params(crate::blend::score::FusionAlgorithm::Default);
        assert!(parity_probe.fusion_gpu_parity());
        let mut fusion_off = parity_probe.clone();
        fusion_off.exposure_fusion = false;
        assert!(fusion_off.fusion_gpu_parity());
        assert!(
            !fusion_arm_test_params(crate::blend::score::FusionAlgorithm::ExposureWeighted)
                .fusion_gpu_parity()
        );
        let default_params = fusion_arm_test_params(crate::blend::score::FusionAlgorithm::Default);

        // Flat bracket pair, 4 EV apart in linear light (bright 160, away from
        // the arms' crossover near 190, so the slot-switch check has margin).
        // Flat tiles make the warp/resample a no-op, the box blur a
        // pass-through, and every laplacian band zero — the render must
        // reproduce the analytic coarse-band fusion exactly.
        let bright_code = 160u8;
        let l_b = f64::from(srgb_u8_to_linear_f32(bright_code));
        let l_d = l_b / 16.0;
        let dark_code = linear_f32_to_srgb_u8(l_d as f32);
        let v_b = f64::from(linear_f32_to_srgb_f32(l_b as f32));
        let v_d = f64::from(linear_f32_to_srgb_f32(l_d as f32));
        let sigma = crate::blend::score::WELL_EXPOSED_SIGMA;
        let gauss = |v: f64| (-(v - 0.5) * (v - 0.5) / (2.0 * sigma * sigma)).exp();
        let contrast = |v: f64| (v + DEFAULT_FUSION_CONTRAST_FLOOR).powf(DEFAULT_FUSION_WC);
        let w_b = gauss(v_b) * contrast(v_b);
        let w_d = gauss(v_d) * contrast(v_d);
        let alpha = w_b / (w_b + w_d);
        let fused_code = crate::blend::score::DEFAULT_FUSION_GAIN
            * (FUSION_MULTIGRES_GAMMA2 * 0.5 * (v_b + v_d)
                + FUSION_MULTIGRES_S2 * (alpha - 0.5) * (v_b - v_d));
        let expected = linear_f32_to_srgb_u8(srgb_f32_to_linear_f32(fused_code as f32));

        // 160 px wide so the interior sample window (center ±25%) stays
        // ≥40 px from the content boundary — the pyramid's ~30 px support.
        let mk = |code: u8| {
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                160,
                80,
                image::Rgba([code, code, code, 255]),
            ))
        };
        let images = vec![mk(bright_code), mk(dark_code)];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &default_params.editor,
            &default_params.masks,
            &default_params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let rendered = DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap());
        let y = rendered.height() / 2;
        let covered: Vec<usize> = (0..rendered.width() as usize)
            .filter(|&x| rendered.get_pixel(x as u32, y).0[3] == 255)
            .collect();
        assert!(!covered.is_empty(), "expected covered output pixels");
        let center = covered.len() / 2;
        for &xi in &[(center / 2), center, (center + covered.len()) / 2] {
            let &x = &covered[xi.min(covered.len() - 1)];
            let got = rendered.get_pixel(x as u32, y).0[0];
            assert!(
                (i32::from(got) - i32::from(expected)).abs() <= 1,
                "default fused output must match the analytic coarse-band value: \
                 x={x} got={got} expected={expected}"
            );
        }

        // Slot-switch pin: the `ExposureWeighted` arm on the same brackets must
        // reproduce ITS OWN analytic output exactly (linear-domain Σw·I/Σw
        // of the pure exposure weight, × the 0.730 linear-light gain) and
        // land clearly away from the default recipe.
        let exposure_weighted_params =
            fusion_arm_test_params(crate::blend::score::FusionAlgorithm::ExposureWeighted);
        assert!(!exposure_weighted_params.fusion_gpu_parity());
        let beta = crate::blend::score::EXPOSURE_WEIGHT_BETA;
        let g12 = crate::blend::score::EXPOSURE_WEIGHT_GAIN;
        let e_b = (beta * l_b).exp();
        let e_d = (beta * l_d).exp();
        let exposure_weighted_fused_lin = g12 * (e_b * l_b + e_d * l_d) / (e_b + e_d);
        let exposure_weighted_expected = linear_f32_to_srgb_u8(exposure_weighted_fused_lin as f32);
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &exposure_weighted_params.editor,
            &exposure_weighted_params.masks,
            &exposure_weighted_params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        let rendered_exposure_weighted = DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap());
        let mid_x = covered[covered.len() / 2] as u32;
        let exposure_weighted_code = rendered_exposure_weighted.get_pixel(mid_x, y).0[0];
        assert!(
            (i32::from(exposure_weighted_code) - i32::from(exposure_weighted_expected)).abs() <= 1,
            "exposure-weighted render must match its own analytic linear-gain fusion: \
             got={exposure_weighted_code} expected={exposure_weighted_expected}"
        );
        let default_code = rendered.get_pixel(mid_x, y).0[0];
        assert!(
            (i32::from(default_code) - i32::from(exposure_weighted_code)).abs() > 10,
            "algorithms must disagree on the same brackets: default={default_code} \
             exposure-weighted={exposure_weighted_code}"
        );
    }

    #[test]
    fn raw_detail_two_pass_matches_single_pass_with_filters_and_threads() {
        // Two textured, overlapping views under the RAW-detail view (local
        // contrast). The filter's support (11 px) spans two 8 px tiles, so
        // pass B reads composite from tiles two cells away.
        let noise = |x: u32, y: u32, seed: u32| -> u8 {
            let mut v = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ seed;
            v ^= v >> 15;
            v = v.wrapping_mul(0x2C1B_3C6D);
            v ^= v >> 12;
            (v & 0xFF) as u8
        };
        let image = |seed: u32| {
            DynamicImage::ImageRgb8(image::RgbImage::from_fn(256, 192, |x, y| {
                let n = noise(x / 3, y / 3, seed);
                let g = (x + y) as u8;
                image::Rgb([n / 2 + g / 2, n / 3 + 60, g / 2 + n / 4])
            }))
        };
        let images = vec![image(1), image(2)];
        let cameras = vec![cam_yaw(-0.35, 220.0), cam_yaw(0.35, 220.0)];
        let mut params = QualityRenderParams {
            render_threads: 4,
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                projection: Projection::Spherical,
                output_width: 512,
                output_height: 256,
                ..Default::default()
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 8,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Multiband,
            multiband_levels: Some(3),
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::RawSdrDetail {
                gain_q8: 300,
                global_mix_q8: 128,
                shadow_display_q8: 20,
                compress_shadows: false,
                preserve_highlights: true,
            },
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        };
        assert_eq!(
            raw_detail_support(&params, raw_detail_radius(&params, &params.editor)),
            11
        );
        let render = |params: &QualityRenderParams,
                      filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>|
         -> Vec<u8> {
            let mut out = crate::render::InMemoryTiledOutput::default();
            match filter {
                Some(f) => render_quality_to_output_filtered(
                    &images,
                    &cameras,
                    &params.editor,
                    &params.masks,
                    params,
                    &mut out,
                    None,
                    None,
                    None,
                    f,
                ),
                None => render_quality_to_output(
                    &images,
                    &cameras,
                    &params.editor,
                    &params.masks,
                    params,
                    &mut out,
                    None,
                    None,
                    None,
                ),
            }
            .unwrap();
            out.read_to_vec_rgba8().unwrap()
        };
        let two_pass = render(&params, None);
        DETAIL_FORCE_SINGLE_PASS.with(|c| c.set(true));
        let single_pass = render(&params, None);
        DETAIL_FORCE_SINGLE_PASS.with(|c| c.set(false));
        assert!(two_pass.chunks(4).filter(|p| p[3] != 0).count() > 5_000);
        assert!(
            two_pass == single_pass,
            "two-pass RAW detail must match the single pass"
        );

        params.render_threads = 1;
        assert!(
            render(&params, None) == two_pass,
            "sequential driver differs"
        );

        // A tile subset (resume/preview): written tiles match the full render.
        let filter = |x0: u32, y0: u32, _w: u32, _h: u32| (x0 / 8 + y0 / 8).is_multiple_of(7);
        params.render_threads = 4;
        let subset = render(&params, Some(&filter));
        let mut checked = 0;
        for y in 0..256u32 {
            for x in 0..512u32 {
                if filter(x / 8 * 8, y / 8 * 8, 8, 8) {
                    let i = ((y * 512 + x) * 4) as usize;
                    assert_eq!(&subset[i..i + 4], &two_pass[i..i + 4], "pixel ({x},{y})");
                    checked += 1;
                }
            }
        }
        assert!(checked > 10_000);
    }

    #[test]
    fn tile_filter_skips_unrequested_tiles_in_rgb16_renderer() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([255, 0, 0, 255]),
        ));
        let images = vec![img];
        let cameras = vec![cam_yaw(0.0, 50.0)];
        let params = QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                projection: Projection::Spherical,
                output_width: 64,
                output_height: 32,
                rectilinear_hfov_deg: Some(90.0),
                ..Default::default()
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 32,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Feather,
            multiband_levels: None,
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        };

        let mut out = RecordingRgb16Output::default();
        let filter = |x0: u32, y0: u32, _w: u32, _h: u32| x0 == 0 && y0 == 0;
        render_quality_to_output_rgb16_filtered(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
            &filter,
        )
        .unwrap();
        assert_eq!(out.writes.len(), 1);
        assert_eq!(out.writes[0], (0, 0, 32, 32));
    }

    #[test]
    fn wide_input_precision_is_preserved_in_rgb16_and_f32_renders() {
        // A 16-bit horizontal gradient rendered with an identity camera mapping
        // onto an equally sized spherical canvas: output pixels land on exact
        // input pixels, so the rgb16/f32 outputs must reproduce the 16-bit
        // input values instead of quantizing through an 8-bit copy.
        let w = 64u32;
        let h = 32u32;
        let input_at = |x: u32| -> u16 { (((x as u64) * 65535) / (w as u64 - 1)) as u16 };
        let mut grad = crate::sample::Rgb16Buf::new(w, h);
        for x in 0..w {
            for y in 0..h {
                let v = input_at(x);
                grad.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        let images = vec![DynamicImage::ImageRgb16(grad)];
        // Rectilinear output at hfov=90 with focal=(w-1)/2 maps output pixels
        // 1:1 onto input pixels (projection and pinhole cancel exactly).
        let cameras = vec![cam_yaw(0.0, (w as f64 - 1.0) / 2.0)];
        let params = QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                projection: Projection::Rectilinear,
                output_width: w,
                output_height: h,
                rectilinear_hfov_deg: Some(90.0),
                ..Default::default()
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 32,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Feather,
            multiband_levels: None,
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            // Linear decode + linear encode: the values round-trip exactly.
            color_policy: crate::color::ColorPolicy::with_strings(
                "linear-srgb",
                "linear",
                "linear",
            ),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        };

        // Skip the border ring: feather weight is zero at the outermost pixels.
        let interior = |x: u32, y: u32| x > 0 && x < w - 1 && y > 0 && y < h - 1;

        let mut out16 = crate::render::InMemoryTiledOutputRgb16::default();
        render_quality_to_output_rgb16(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out16,
            None,
            None,
            None,
        )
        .unwrap();
        let (ow, oh, buf16) = out16.into_rgb16().unwrap();
        assert_eq!((ow, oh), (w, h));
        let mut max_diff = 0u32;
        for y in 0..h {
            for x in 0..w {
                if !interior(x, y) {
                    continue;
                }
                let got = buf16[((y as usize) * (w as usize) + (x as usize)) * 3];
                max_diff = max_diff.max(got.abs_diff(input_at(x)) as u32);
            }
        }
        assert!(
            max_diff <= 1,
            "rgb16 output drifted from the 16-bit input by {max_diff} lsb \
             (the u8-copy path drifts by up to ~128 lsb)"
        );

        let mut outf = crate::render::InMemoryTiledOutputRgbF32::default();
        render_quality_to_output_rgb_f32(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut outf,
            None,
            None,
            None,
        )
        .unwrap();
        let (_, _, buff) = outf.into_rgb_f32().unwrap();
        let mut max_fdiff = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                if !interior(x, y) {
                    continue;
                }
                let want = input_at(x) as f32 / 65535.0;
                let got = buff[((y as usize) * (w as usize) + (x as usize)) * 3];
                max_fdiff = max_fdiff.max((got - want).abs());
            }
        }
        assert!(
            max_fdiff < 1e-4,
            "f32 output drifted from the 16-bit input by {max_fdiff}"
        );
    }
}

/// Render-level dither tests (8-bit RGBA8 quantization boundary).
#[cfg(test)]
mod dither_render_tests {
    use super::*;
    use crate::render::InMemoryTiledOutput;

    fn cam_yaw(yaw: f64, focal: f64) -> CameraPose {
        let (s, c) = yaw.sin_cos();
        let r = nalgebra::Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    fn gradient_source() -> DynamicImage {
        DynamicImage::ImageRgba8(image::RgbaImage::from_fn(64, 32, |x, y| {
            image::Rgba([
                (90 + (x * 60 / 63)) as u8,
                (100 + (y * 50 / 31)) as u8,
                (120 + ((x + y) * 30 / 94)) as u8,
                255,
            ])
        }))
    }

    fn dither_params(mode: crate::dither::DitherMode) -> QualityRenderParams {
        QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: 97,
                output_height: 49,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            // Deliberately small: several tiles per axis exercise the
            // tile-origin Bayer phase and the tile-local FS reset policy.
            tile_size: 32,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Feather,
            multiband_levels: None,
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: mode,
        }
    }

    fn render_gradient(mode: crate::dither::DitherMode) -> image::RgbaImage {
        let images = vec![gradient_source()];
        // Short focal = wide FOV on the sphere, so the gradient covers a
        // large share of the 97x49 output (dither must have pixels to act on).
        let cameras = vec![cam_yaw(0.0, 25.0)];
        let params = dither_params(mode);
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            Some(&ExposureResult {
                gains: vec![ImageGain::default()],
                warnings: Vec::new(),
                edges_used: Vec::new(),
            }),
            None,
            None,
        )
        .unwrap();
        out.into_image_rgba8().unwrap()
    }

    #[test]
    fn dither_off_render_is_deterministic_and_dithered_differs() {
        let off_a = render_gradient(crate::dither::DitherMode::Off);
        let off_b = render_gradient(crate::dither::DitherMode::Off);
        assert_eq!(
            off_a.as_raw(),
            off_b.as_raw(),
            "Off render must be deterministic"
        );

        for (mode, max_step) in [
            (crate::dither::DitherMode::OrderedBayer8, 1u8),
            (crate::dither::DitherMode::FloydSteinberg, 2u8),
        ] {
            let a = render_gradient(mode);
            let b = render_gradient(mode);
            assert_eq!(
                a.as_raw(),
                b.as_raw(),
                "{mode:?} render must be deterministic"
            );
            assert_ne!(
                a.as_raw(),
                off_a.as_raw(),
                "{mode:?} must change dithered pixels vs Off"
            );

            let mut differing = 0usize;
            let mut max_diff = 0u8;
            for (pa, pb) in a.as_raw().iter().zip(off_a.as_raw().iter()) {
                let d = pa.abs_diff(*pb);
                if d > 0 {
                    differing += 1;
                }
                max_diff = max_diff.max(d);
            }
            assert!(
                differing > 120,
                "{mode:?} changed too few pixels ({differing})"
            );
            assert!(
                max_diff <= max_step,
                "{mode:?} deviated by {max_diff} (expected <= {max_step})"
            );

            // Alpha (coverage) is never dithered.
            for (pa, pb) in a
                .as_raw()
                .iter()
                .skip(3)
                .step_by(4)
                .zip(off_a.as_raw().iter().skip(3).step_by(4))
            {
                assert_eq!(pa, pb, "alpha must be identical between Off and {mode:?}");
            }
        }
    }
    #[test]
    fn tile_progress_callback_reports_monotone_completed_counts() {
        // ux-review follow-up: the render loop reports (completed, scheduled)
        // between chunk iterations. Observation only — the rendered pixels
        // must be identical with and without a reporter attached.
        use crate::render::InMemoryTiledOutput;

        let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([255, 0, 0, 255]),
        ));
        let green = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([0, 255, 0, 255]),
        ));
        let images = vec![red, green];
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(std::f64::consts::PI, 50.0)];
        let params = QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: 513,
                output_height: 257,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 64,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Multiband,
            multiband_levels: Some(4),
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        };

        let mut reports: Vec<(usize, usize)> = Vec::new();
        let mut out_plain = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out_plain,
            None,
            None,
            None,
        )
        .unwrap();
        let plain = out_plain.into_image_rgba8().unwrap();

        let mut out = InMemoryTiledOutput::default();
        let mut diag = QualityRenderDiagnostics::default();
        {
            let mut report = |done: usize, total: usize| reports.push((done, total));
            render_quality_to_output_with_diagnostics(
                &images,
                &cameras,
                &params.editor,
                &params.masks,
                &params,
                &mut out,
                None,
                None,
                None,
                &mut diag,
                Some(&mut report),
            )
            .unwrap();
        }
        let tracked = out.into_image_rgba8().unwrap();

        assert!(
            !reports.is_empty(),
            "progress callback must fire at least once"
        );
        let total = reports[0].1;
        assert!(total > 0, "scheduled tile count must be positive");
        let mut last_done = 0usize;
        for (done, t) in &reports {
            assert_eq!(*t, total, "total must stay constant within one render");
            assert!(
                *done >= last_done,
                "completed count must be monotone: {reports:?}"
            );
            assert!(
                *done < total,
                "completion reports strictly precede the total"
            );
            last_done = *done;
        }
        // Pixel identity: attaching the reporter changes nothing.
        assert_eq!(plain.as_raw(), tracked.as_raw());
    }
}
