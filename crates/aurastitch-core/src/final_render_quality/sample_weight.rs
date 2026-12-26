//! Seam ownership and mask weights of a single source sample.

use std::collections::BTreeMap;

use crate::render::MaskImage;
use crate::seam::{SeamMap, DEFAULT_TRANSITION_RADIUS_PX};
use crate::Error;

use super::params::{MaskBehavior, SeamEnable};

/// Reusable buffers for [`window_min_max_pre`].
#[derive(Default)]
pub(super) struct WindowMinMaxScratch {
    pre_min: Vec<u16>,
    suf_min: Vec<u16>,
    pre_max: Vec<u16>,
    suf_max: Vec<u16>,
}

/// Windowed min/max over the real labels of `row` (`u16::MAX` = empty,
/// neutral for both), window `[x - r, x + r]` clipped to the row.
pub(super) fn window_min_max_real(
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
pub(super) struct SeamOwnerMemo {
    pub(super) dist: Vec<u16>,
}

impl SeamOwnerMemo {
    pub(super) fn new(width: u32, height: u32) -> Self {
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
    pub(super) fn precompute(&mut self, seam: &SeamMap) {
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
    pub(super) fn owner_other_dist_shared(&self, w: u32, h: u32, x: u32, y: u32) -> Option<u32> {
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

/// Per-pixel seam ownership weight for one image, against a PRECOMPUTED
/// [`SeamOwnerMemo`] (`SeamOwnerMemo::precompute`) shared immutably by the
/// tile workers. `transition_radius = 0` is a pure hard cut (`1.0` for the
/// owner, `0.0` for every other image) — the composite policy the
/// gradient-seam corrector requires. Any other radius cross-fades
/// owner/neighbor symmetrically, as shipped.
#[allow(clippy::too_many_arguments)]
pub(super) fn seam_weight_for_output_pixel_shared(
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

/// Validate that per-image masks match their image dimensions. Single shared
/// implementation used by every quality render inner (the u16/f32 inners
/// previously skipped this upfront check and only failed mid-render).
pub(super) fn validate_mask_dimensions(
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

pub(super) fn mask_weights_or_zero(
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

/// Canonical per-pixel mask weight for blending ("red excludes, green prefers").
///
/// Red always wins over green (a fully excluded pixel stays excluded); green
/// otherwise restores the full preference weight regardless of feathering or
/// geometric weight. Only meaningful for `MaskBehavior::Transparent`; SeamOnly
/// leaves the blend weight untouched.
pub(super) fn mask_adjusted_weight(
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

/// True when any Transparent-behavior mask carries green "prefer" values. The
/// GPU warp path only consumes the 8-bit red (exclude) channel, so any green
/// preference must fall back to the CPU path where the full semantics apply.
pub(super) fn masks_have_green_preference(masks: &BTreeMap<u32, MaskImage>) -> bool {
    masks.values().any(|m| {
        m.values
            .as_chunks::<3>()
            .0
            .iter()
            .any(|px| px.len() >= 2 && px[1] != 0)
    })
}
