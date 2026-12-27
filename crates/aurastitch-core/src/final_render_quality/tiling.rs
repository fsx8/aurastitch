//! Tile size, tile workers, pyramid levels and the context around each tile.

use crate::render::{RenderChunk, RenderChunkSchedule};
use crate::types::CameraPose;
use crate::Error;

use super::params::{BlendMode, QualityRenderParams, SeamEnable, DEFAULT_RENDER_THREADS_CAP};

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

/// Tile size for halos above this fraction (in tenths) of the default tile.
const WIDE_HALO_TENTHS: u32 = 3;

/// Tile size used for such wide-halo renders.
const WIDE_HALO_TILE_SIZE: u32 = 1536;

/// The wider tile a render with a wide low-texture/handoff halo takes when
/// the caller asked for the default tile size; `None` keeps the request.
pub(super) fn wide_halo_tile_size(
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

/// Default final-render tile edge for an `out_w x out_h` output:
/// [`DEFAULT_FINAL_RENDER_TILE_SIZE`] when that yields at least
/// [`LARGE_TILE_MIN_TILES`] tiles (a constant, so the choice does not
/// depend on the machine), otherwise [`SMALL_OUTPUT_FINAL_RENDER_TILE_SIZE`].
/// Small outputs gain nothing from big tiles and lose parallelism (a
/// 2149x541 render has three 1024 tiles for six workers). Output bytes do
/// not depend on the tile size.
pub fn final_render_tile_size_for(out_w: u32, out_h: u32) -> u32 {
    let tile = DEFAULT_FINAL_RENDER_TILE_SIZE;
    let tiles = u64::from(out_w.div_ceil(tile)) * u64::from(out_h.div_ceil(tile));
    if tiles >= LARGE_TILE_MIN_TILES {
        tile
    } else {
        SMALL_OUTPUT_FINAL_RENDER_TILE_SIZE
    }
}

/// Tile identifier for ordered/partial rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RenderTileId {
    pub tx: u32,
    pub ty: u32,
}

/// The tiles of a render, row by row, with the context each one needs.
pub(super) struct TileGrid {
    pub(super) tiles_x: u32,
    pub(super) tiles_y: u32,
    chunks: Vec<RenderChunk>,
}

impl TileGrid {
    /// Tiles reaching above row `upper_end` get `upper_halo` instead of `halo`.
    pub(super) fn new(
        out_w: u32,
        out_h: u32,
        tile: u32,
        halo: u32,
        upper_halo: u32,
        upper_end: u32,
    ) -> Result<Self, Error> {
        let tiles_x = out_w.div_ceil(tile).max(1);
        let tiles_y = out_h.div_ceil(tile).max(1);
        let chunk_schedule = match RenderChunkSchedule::new(out_w, out_h, tile, halo) {
            Ok(s) => s.with_upper_halo(upper_halo, upper_end),
            Err(e) => {
                return Err(Error::InvalidControlPoints {
                    message: format!("chunk schedule failed: {e}"),
                })
            }
        };
        let chunks = chunk_schedule.chunks().collect();
        Ok(Self {
            tiles_x,
            tiles_y,
            chunks,
        })
    }

    pub(super) fn len(&self) -> usize {
        (self.tiles_x as usize) * (self.tiles_y as usize)
    }

    pub(super) fn contains(&self, tid: &RenderTileId) -> bool {
        tid.tx < self.tiles_x && tid.ty < self.tiles_y
    }

    pub(super) fn index(&self, tid: &RenderTileId) -> usize {
        (tid.ty as usize) * (self.tiles_x as usize) + (tid.tx as usize)
    }

    /// The chunk of a tile that the grid contains.
    pub(super) fn chunk(&self, tid: &RenderTileId) -> &RenderChunk {
        &self.chunks[self.index(tid)]
    }

    pub(super) fn row_major_order(&self) -> Vec<RenderTileId> {
        let mut order = Vec::with_capacity(self.len());
        for ty in 0..self.tiles_y {
            for tx in 0..self.tiles_x {
                order.push(RenderTileId { tx, ty });
            }
        }
        order
    }
}

/// Which tiles a render has to work on. The filter is a caller's closure and
/// must not run on worker threads.
pub(super) struct TileSelection<'a> {
    pub(super) grid: &'a TileGrid,
    pub(super) filter: Option<&'a dyn Fn(u32, u32, u32, u32) -> bool>,
    /// Tiles whose composite the RAW-detail pass reads; `None` = one pass.
    pub(super) detail_pass_a: Option<&'a [bool]>,
}

impl TileSelection<'_> {
    /// Tiles that end up in the output.
    pub(super) fn writes(&self, tid: &RenderTileId) -> bool {
        self.grid.contains(tid)
            && self.filter.is_none_or(|f| {
                let chunk = self.grid.chunk(tid);
                f(chunk.tile_x0, chunk.tile_y0, chunk.tile_w, chunk.tile_h)
            })
    }

    /// Tiles the tile loop renders (two passes: those that are written plus
    /// their filter neighbourhood).
    pub(super) fn renders(&self, tid: &RenderTileId) -> bool {
        match self.detail_pass_a {
            Some(needed) => self.grid.contains(tid) && needed[self.grid.index(tid)],
            None => self.writes(tid),
        }
    }

    /// The progress callback's denominator: what the passes really work on, so
    /// filtered and resumed renders stay honest.
    pub(super) fn progress_total(&self, order: &[RenderTileId]) -> usize {
        let detail_writes = if self.detail_pass_a.is_some() {
            order.iter().filter(|tid| self.writes(tid)).count()
        } else {
            0
        };
        order.iter().filter(|tid| self.renders(tid)).count() + detail_writes
    }
}

/// A work window and the committed crop inside it.
#[derive(Clone, Copy)]
pub(super) struct TileWindow {
    pub(super) work_w: u32,
    pub(super) work_h: u32,
    pub(super) crop_x: u32,
    pub(super) crop_y: u32,
    pub(super) x0: u32,
    pub(super) y0: u32,
    pub(super) tw: u32,
    pub(super) th: u32,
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
pub(super) fn camera_angular_width_rad(cam: &CameraPose, img_w: u32, img_h: u32) -> Option<f64> {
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
pub(super) fn mean_footprint_px_from_angular(
    angular_widths: &[f64],
    canvas_px: f64,
) -> Option<f64> {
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
pub(super) fn multiband_levels_from_mean_footprint(
    mean_footprint_px: f64,
    out_w: u32,
    out_h: u32,
) -> u32 {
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
pub(super) fn auto_multiband_levels(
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

pub(super) fn halo_for_levels(levels: u32) -> u32 {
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

pub(super) fn low_texture_feather_radius(params: &QualityRenderParams, w: u32, h: u32) -> u16 {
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

pub(super) fn coarse_feather_radius(blend: BlendMode, w: u32, h: u32) -> u16 {
    if blend == BlendMode::MultibandCoarseFeather {
        (w.min(h) / 24).clamp(6, 128) as u16
    } else {
        0
    }
}

pub(super) fn low_texture_feather_end(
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

pub(super) fn extend_low_texture_halo(blend_halo: u32, radius: u16) -> u32 {
    if radius == 0 {
        return blend_halo;
    }
    // Keep the work tile origin on the existing multiband pyramid lattice.
    // The contrast stencil reaches two pixels and its protection blur three.
    let phase = (blend_halo / 4).max(1);
    let align = |support: u32| support.div_ceil(phase) * phase;
    blend_halo + align(u32::from(radius) + 5)
}

pub(super) fn raw_detail_radius(
    params: &QualityRenderParams,
    editor: &crate::panorama::EditorState,
) -> u32 {
    if params.tonemap.is_none() && params.blend != BlendMode::GradientSeam {
        crate::color::local_contrast::radius(params.view_transform, editor)
    } else {
        0
    }
}

/// Reach of the RAW-detail filter around a committed pixel (0 = no filter).
pub(super) fn raw_detail_support(params: &QualityRenderParams, radius: u32) -> u32 {
    if radius == 0 {
        0
    } else {
        crate::color::local_contrast::support(params.view_transform, radius)
    }
}

/// Single-pass context: the filter's support is added to the work-tile halo,
/// so each tile re-renders the composite under its whole reach. The
/// two-pass render ([`super::detail_pass::DetailComposite`]) keeps the blend halos instead.
pub(super) fn raw_detail_tile_context(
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
