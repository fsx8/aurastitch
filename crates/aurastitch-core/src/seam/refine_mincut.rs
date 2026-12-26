use crate::seam::graphcut::GridGraph;

const QUANT_SCALE: f64 = 64.0;

pub struct MincutRefineParams {
    pub band: u32,
    pub lambda: f64,
}

impl Default for MincutRefineParams {
    fn default() -> Self {
        Self {
            band: 0,
            lambda: 8.0,
        }
    }
}

fn quantize(v: f64) -> i64 {
    let q = (v * QUANT_SCALE).round() as i64;
    q.clamp(i32::MIN as i64, i32::MAX as i64)
}

/// Terminal capacity used to saturate a pinned pixel in the min-cut refine
/// (ADR-0032). Pin mechanism decision and overflow analysis:
///
/// **Mechanism: saturated terminals** (the principled graph-cut pin), not
/// band exclusion. A pinned pixel keeps its band edges, so the cut optimizes
/// *around* the pin while smoothness across the pin boundary still applies.
///
/// - `quantize` clamps every caller-supplied terminal and edge capacity to
///   ±(i32::MAX) (< 2^31). A component graph over `n` pixels therefore has a
///   total non-pin arc capacity below `3n·2^31` (one terminal + one
///   horizontal + one vertical edge slot per pixel), which bounds the cost
///   of every pin-respecting cut.
/// - `PIN_CAP = 3n·2^31 + 1` strictly exceeds that bound, so any cut that
///   flips even one pinned pixel pays more than every other arc combined:
///   the minimum cut provably respects all pins. Pins are exact hard
///   constraints of the cut problem, not a heuristic bias.
/// - The capacity is computed with checked arithmetic and clamped to
///   `i64::MAX / 4` as a defensive fallback (the clamp needs `n > ~1.5e9`
///   component pixels to engage — a `GridGraph` that size cannot be allocated:
///   24 B/px graph plus ~120 B/px flow arcs). Max-flow arc capacities stay
///   bounded by the sum of each arc pair's initial capacities, so no i64
///   overflow is reachable in the solver. Pin *respect* additionally never
///   depends on this capacity: `collect_cut` refuses to write pinned pixels
///   regardless (belt-and-braces), so the saturated terminal only governs
///   optimality, never correctness.
fn pin_capacity(component_pixels: u64) -> i64 {
    let cap = component_pixels
        .checked_mul(3)
        .and_then(|v| v.checked_shl(31))
        .and_then(|v| i64::try_from(v).ok())
        .and_then(|v| v.checked_add(1));
    cap.map(|v| v.min(i64::MAX / 4)).unwrap_or(i64::MAX / 4)
}

/// Exact Chebyshev (L-infinity) distance transform via the classic two-pass
/// unit-weight chamfer over the 8-neighborhood, which is exact for L-infinity.
/// Seeds are the pixels carrying `seed_label`; every other pixel gets its
/// chessboard distance to the nearest seed (capped below `w + h`, which is a
/// strict upper bound on any in-canvas distance).
/// `out[i] != 0` iff some pixel labeled `seed` lies within Chebyshev
/// radius `r` of pixel `i` (`max(|dx|, |dy|) <= r`) inside the `w x h`
/// field. Separable sliding-window counts: a row pass marks pixels with a
/// seed within `r` columns, a column pass then counts marked rows within `r`
/// rows. O(w*h) independent of `r`, and the column pass runs across whole
/// rows so it vectorises (2026-12-08 seam-speed work; replaces two serial
/// chamfer sweeps whose `<= r` test it reproduces exactly — in a rectangle
/// the 8-connected unit chamfer distance IS the Chebyshev distance).
fn seed_within_radius(labels: &[u16], w: usize, h: usize, seed: u16, r: usize) -> Vec<u8> {
    let mut row_near = vec![0u8; w * h];
    let mut prefix = vec![0u32; w + 1];
    for (row, near) in labels.chunks_exact(w).zip(row_near.chunks_exact_mut(w)) {
        for (x, &l) in row.iter().enumerate() {
            prefix[x + 1] = prefix[x] + u32::from(l == seed);
        }
        for (x, slot) in near.iter_mut().enumerate() {
            let hi = (x + r + 1).min(w);
            let lo = x.saturating_sub(r);
            *slot = u8::from(prefix[hi] > prefix[lo]);
        }
    }
    let mut out = vec![0u8; w * h];
    let mut count = vec![0u32; w];
    for y in 0..=r.min(h - 1) {
        for (c, &v) in count.iter_mut().zip(&row_near[y * w..(y + 1) * w]) {
            *c += u32::from(v);
        }
    }
    for y in 0..h {
        for (o, &c) in out[y * w..(y + 1) * w].iter_mut().zip(&count) {
            *o = u8::from(c > 0);
        }
        let add = y + r + 1;
        if add < h {
            for (c, &v) in count.iter_mut().zip(&row_near[add * w..(add + 1) * w]) {
                *c += u32::from(v);
            }
        }
        if y >= r {
            let sub = y - r;
            for (c, &v) in count.iter_mut().zip(&row_near[sub * w..(sub + 1) * w]) {
                *c -= u32::from(v);
            }
        }
    }
    out
}

/// Pixels of label `a` or `b` within Chebyshev radius `band` of a pixel with
/// the other label, as a full-canvas mask. Test reference for [`pair_band`]
/// (the solver's windowed form): semantically identical to the historical
/// per-pixel box search (verified by test), O(w*h) via two separable radius
/// tests ([`seed_within_radius`]) instead of O(w*h*band^2).
#[cfg(test)]
pub(crate) fn band_mask(labels: &[u16], w: u32, h: u32, a: u16, b: u16, band: u32) -> Vec<bool> {
    let mut mask = vec![false; labels.len()];
    if band == 0 || w == 0 || h == 0 {
        return mask;
    }
    let pair = pair_band(
        labels,
        w,
        h,
        a,
        b,
        band,
        label_box(labels, w, a),
        label_box(labels, w, b),
    );
    for y in 0..pair.h {
        for x in 0..pair.w {
            if pair.mask[(y * pair.w + x) as usize] {
                mask[(pair.y0 + y) as usize * w as usize + (pair.x0 + x) as usize] = true;
            }
        }
    }
    mask
}

/// Inclusive pixel bounding box `(x0, y0, x1, y1)`.
pub(crate) type LabelBox = (u32, u32, u32, u32);

/// Tight bounding box of the pixels carrying `label`; `None` when absent.
fn label_box(labels: &[u16], w: u32, label: u16) -> Option<LabelBox> {
    let mut out: Option<LabelBox> = None;
    for (y, row) in labels.chunks_exact(w as usize).enumerate() {
        let (Some(x0), Some(x1)) = (
            row.iter().position(|&l| l == label),
            row.iter().rposition(|&l| l == label),
        ) else {
            continue;
        };
        let (x0, x1, y) = (x0 as u32, x1 as u32, y as u32);
        out = Some(match out {
            None => (x0, y, x1, y),
            Some((bx0, by0, bx1, _)) => (bx0.min(x0), by0, bx1.max(x1), y),
        });
    }
    out
}

/// Tight bounding box of every label `< count` (index = label), in one pass.
/// Labels `>= count` (including `u16::MAX`, "no source") are ignored.
pub(crate) fn label_boxes(labels: &[u16], w: u32, count: usize) -> Vec<Option<LabelBox>> {
    let mut boxes: Vec<Option<LabelBox>> = vec![None; count];
    if w == 0 {
        return boxes;
    }
    for (y, row) in labels.chunks_exact(w as usize).enumerate() {
        let y = y as u32;
        for (x, &l) in row.iter().enumerate() {
            let Some(slot) = boxes.get_mut(l as usize) else {
                continue;
            };
            let x = x as u32;
            *slot = Some(match *slot {
                None => (x, y, x, y),
                Some((x0, y0, x1, _)) => (x0.min(x), y0, x1.max(x), y),
            });
        }
    }
    boxes
}

/// Grow `slot` to include pixel `(x, y)`.
pub(crate) fn extend_label_box(slot: &mut Option<LabelBox>, x: u32, y: u32) {
    *slot = Some(match *slot {
        None => (x, y, x, y),
        Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
    });
}

/// The min-cut band of one label pair over a window of the canvas: the
/// tight bounding box `(x0, y0, w, h)` of the band pixels plus the band mask
/// inside it (row-major, `w * h`). Empty (`w == 0`) when the pair has no band.
#[derive(Debug, Clone)]
pub(crate) struct PairBand {
    pub(crate) x0: u32,
    pub(crate) y0: u32,
    pub(crate) w: u32,
    pub(crate) h: u32,
    pub(crate) mask: Vec<bool>,
}

impl PairBand {
    fn empty() -> Self {
        Self {
            x0: 0,
            y0: 0,
            w: 0,
            h: 0,
            mask: Vec::new(),
        }
    }

    /// Canvas indexes of the band pixels in row-major order.
    pub(crate) fn pixels(&self, canvas_w: u32) -> impl Iterator<Item = (u32, u32, usize)> + '_ {
        (0..self.h).flat_map(move |ly| {
            (0..self.w)
                .filter(move |lx| self.mask[(ly * self.w + lx) as usize])
                .map(move |lx| {
                    let (x, y) = (self.x0 + lx, self.y0 + ly);
                    (x, y, y as usize * canvas_w as usize + x as usize)
                })
        })
    }
}

/// [`band_mask`] restricted to a window (2026-12-08 seam-speed work: the
/// full-canvas form cost ~40 ms of scans and allocations per pair on an
/// 8.8 MP solve while the bands held 1k-28k pixels).
///
/// `box_a`/`box_b` must CONTAIN every pixel labeled `a`/`b` (a superset is
/// fine; `None` = label absent). Exactness: a band pixel of label `a` has a
/// `b` pixel within Chebyshev `band`, so it lies in
/// `box_a ∩ (box_b ⊕ band)`; symmetrically for `b`. Every band pixel is in
/// the core window (the bounding box of those two intersections), and the
/// radius tests run on the core expanded by `band`, which holds every seed
/// within `band` of a core pixel — so they are exact on the core.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pair_band(
    labels: &[u16],
    w: u32,
    h: u32,
    a: u16,
    b: u16,
    band: u32,
    box_a: Option<LabelBox>,
    box_b: Option<LabelBox>,
) -> PairBand {
    let (Some(ba), Some(bb)) = (box_a, box_b) else {
        return PairBand::empty();
    };
    if band == 0 || w == 0 || h == 0 || a == b {
        return PairBand::empty();
    }
    let grow = |(x0, y0, x1, y1): LabelBox| -> LabelBox {
        (
            x0.saturating_sub(band),
            y0.saturating_sub(band),
            x1.saturating_add(band).min(w - 1),
            y1.saturating_add(band).min(h - 1),
        )
    };
    let meet = |(ax0, ay0, ax1, ay1): LabelBox, (bx0, by0, bx1, by1): LabelBox| {
        let r = (ax0.max(bx0), ay0.max(by0), ax1.min(bx1), ay1.min(by1));
        (r.0 <= r.2 && r.1 <= r.3).then_some(r)
    };
    let core = match (meet(ba, grow(bb)), meet(bb, grow(ba))) {
        (None, None) => return PairBand::empty(),
        (Some(r), None) | (None, Some(r)) => r,
        (Some(p), Some(q)) => (p.0.min(q.0), p.1.min(q.1), p.2.max(q.2), p.3.max(q.3)),
    };
    let (wx0, wy0, wx1, wy1) = grow(core);
    let ww = (wx1 - wx0 + 1) as usize;
    let wh = (wy1 - wy0 + 1) as usize;
    let w_us = w as usize;
    let mut crop = vec![0u16; ww * wh];
    for cy in 0..wh {
        let src = (wy0 as usize + cy) * w_us + wx0 as usize;
        crop[cy * ww..(cy + 1) * ww].copy_from_slice(&labels[src..src + ww]);
    }
    let (near_b, near_a) = rayon::join(
        || seed_within_radius(&crop, ww, wh, b, band as usize),
        || seed_within_radius(&crop, ww, wh, a, band as usize),
    );
    let (cx0, cy0, cx1, cy1) = core;
    let cw = (cx1 - cx0 + 1) as usize;
    let ch = (cy1 - cy0 + 1) as usize;
    let mut core_mask = vec![false; cw * ch];
    let (mut tx0, mut ty0, mut tx1, mut ty1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    for ly in 0..ch {
        let wy = (cy0 - wy0) as usize + ly;
        for lx in 0..cw {
            let ci = wy * ww + (cx0 - wx0) as usize + lx;
            let l = crop[ci];
            let in_band = if l == a {
                near_b[ci] != 0
            } else if l == b {
                near_a[ci] != 0
            } else {
                false
            };
            if in_band {
                core_mask[ly * cw + lx] = true;
                tx0 = tx0.min(lx);
                ty0 = ty0.min(ly);
                tx1 = tx1.max(lx);
                ty1 = ty1.max(ly);
            }
        }
    }
    if tx0 == usize::MAX {
        return PairBand::empty();
    }
    let tw = tx1 - tx0 + 1;
    let th = ty1 - ty0 + 1;
    let mut mask = vec![false; tw * th];
    for ly in 0..th {
        let src = (ty0 + ly) * cw + tx0;
        mask[ly * tw..(ly + 1) * tw].copy_from_slice(&core_mask[src..src + tw]);
    }
    PairBand {
        x0: cx0 + tx0 as u32,
        y0: cy0 + ty0 as u32,
        w: tw as u32,
        h: th as u32,
        mask,
    }
}

/// 4-connected components of the band mask with per-component tight bounding
/// boxes. Discovery is deterministic: components are numbered in row-major
/// order of their first pixel; the BFS expands each component with a fixed
/// neighbor order (left, right, up, down) from a FIFO queue.
#[derive(Debug, Clone)]
pub(crate) struct BandComponents {
    /// Per-pixel component tag: 0 = not in band, k >= 1 = k-th discovered
    /// component (order matches `boxes`).
    pub(crate) tag: Vec<u32>,
    /// Tight bounding boxes `(x0, y0, w, h)` in canvas coordinates, in
    /// discovery order.
    pub(crate) boxes: Vec<(u32, u32, u32, u32)>,
}

fn band_components(in_band: &[bool], w: u32, h: u32) -> BandComponents {
    let w_us = w as usize;
    let mut tag = vec![0u32; in_band.len()];
    let mut boxes: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut queue: Vec<usize> = Vec::new();
    for start in 0..in_band.len() {
        if !in_band[start] || tag[start] != 0 {
            continue;
        }
        let k = boxes.len() as u32 + 1;
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (u32::MAX, u32::MAX, u32::MIN, u32::MIN);
        tag[start] = k;
        queue.push(start);
        let mut head = 0usize;
        while head < queue.len() {
            let cur = queue[head];
            head += 1;
            let x = (cur % w_us) as u32;
            let y = (cur / w_us) as u32;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            // Fixed neighbor order: left, right, up, down. Guards before the
            // arithmetic — `x - 1` must not be evaluated at x == 0.
            let mut visit = |nx: u32, ny: u32| {
                let ni = ny as usize * w_us + nx as usize;
                if in_band[ni] && tag[ni] == 0 {
                    tag[ni] = k;
                    queue.push(ni);
                }
            };
            if x > 0 {
                visit(x - 1, y);
            }
            if x + 1 < w {
                visit(x + 1, y);
            }
            if y > 0 {
                visit(x, y - 1);
            }
            if y + 1 < h {
                visit(x, y + 1);
            }
        }
        debug_assert_eq!(head, queue.len());
        queue.clear();
        boxes.push((min_x, min_y, max_x - min_x + 1, max_y - min_y + 1));
    }
    BandComponents { tag, boxes }
}

/// Build the max-flow graph for one band component over its tight bounding
/// box. Terminals carry `cost(b) - cost(a)` plus the cost of a seam against
/// the pair's pixels next to the band; neighbor edges carry `lambda` plus the
/// mean `edge_weight` of the two pixels. Components are 4-connected and
/// edge-disjoint, so together their graphs equal one graph over the band.
///
/// `edge_weight` is asked for band pixels and their direct neighbors.
///
/// `pins` (ADR-0032; `None` = unconstrained): a pixel pinned to `a`
/// gets a saturated positive terminal (forced to the label-`a` side of the
/// cut) and a pixel pinned to `b` a saturated negative terminal (forced to
/// the label-`b` side); see `pin_capacity` for the capacity and overflow
/// analysis. Pins to any other label never reach this pair (the field only
/// carries `a`/`b` pixels in the band).
#[allow(clippy::too_many_arguments)]
fn build_component_graph<F, G>(
    labels: &[u16],
    tag: &TagView<'_>,
    k: u32,
    bx: u32,
    by: u32,
    bw: u32,
    bh: u32,
    (w, h): (u32, u32),
    a: u16,
    b: u16,
    params: &MincutRefineParams,
    pins: Option<&[u16]>,
    data_cost: &F,
    edge_weight: &G,
) -> GridGraph
where
    F: Fn(u32, u32, u16) -> f64,
    G: Fn(u32, u32) -> f64,
{
    let w_us = w as usize;
    let pin_cap = pins.map(|_| pin_capacity(bw as u64 * bh as u64));
    // Cost of a seam between two neighbours, the same from either side.
    let edge = |x: u32, y: u32, nx: u32, ny: u32| -> f64 {
        params.lambda + 0.5 * (edge_weight(x, y) + edge_weight(nx, ny))
    };
    let mut graph = GridGraph::new(bw, bh);
    for ly in 0..bh {
        for lx in 0..bw {
            let x = bx + lx;
            let y = by + ly;
            let gi = y as usize * w_us + x as usize;
            if tag.at(x, y) != k {
                continue;
            }
            let pin = pins.map_or(0u16, |p| p[gi]);
            // The seam may also run between the band and the pixels of the two
            // labels outside it. Without this cost the cheapest cut is none at
            // all: the whole band takes one label and the seam jumps to the
            // rim for free.
            let mut free = data_cost(x, y, b) - data_cost(x, y, a);
            for (nx, ny) in [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ] {
                if nx >= w || ny >= h || tag.contains(nx, ny, k) {
                    continue;
                }
                let outside = labels[ny as usize * w_us + nx as usize];
                if outside == a {
                    free += edge(x, y, nx, ny);
                } else if outside == b {
                    free -= edge(x, y, nx, ny);
                }
            }
            let cap = if pin == 0 {
                quantize(free)
            } else {
                let pinned = pin - 1;
                match pin_cap {
                    // Pinned to `a`: saturate toward the label-`a` (sink) side.
                    Some(pc) if pinned == a => pc,
                    // Pinned to `b`: saturate toward the label-`b` (source) side.
                    Some(pc) if pinned == b => -pc,
                    // Pinned to a third label: this pair never flips it
                    // (`collect_cut` refuses all pinned writes); treat the
                    // terminal as unpinned.
                    _ => quantize(free),
                }
            };
            graph.set_terminal(lx, ly, cap);
        }
    }
    for ly in 0..bh {
        for lx in 0..bw {
            let x = bx + lx;
            let y = by + ly;
            if tag.at(x, y) != k {
                continue;
            }
            if lx + 1 < bw && tag.at(x + 1, y) == k {
                graph.set_edge_h(lx, ly, quantize(edge(x, y, x + 1, y)));
            }
            if ly + 1 < bh && tag.at(x, y + 1) == k {
                graph.set_edge_v(lx, ly, quantize(edge(x, y, x, y + 1)));
            }
        }
    }
    graph
}

/// Component tags of a window of the canvas: `tag` is row-major over the
/// `w`-wide window whose top-left canvas pixel is `(x0, y0)`. Readers only
/// address pixels inside the window (component boxes lie inside it).
struct TagView<'t> {
    tag: &'t [u32],
    x0: u32,
    y0: u32,
    w: u32,
}

impl TagView<'_> {
    /// Whether a canvas pixel, inside the window or not, is in component `k`.
    fn contains(&self, x: u32, y: u32, k: u32) -> bool {
        x >= self.x0
            && x - self.x0 < self.w
            && y >= self.y0
            && ((y - self.y0) as usize) < self.tag.len() / self.w as usize
            && self.at(x, y) == k
    }

    #[inline]
    fn at(&self, x: u32, y: u32) -> u32 {
        self.tag[(y - self.y0) as usize * self.w as usize + (x - self.x0) as usize]
    }
}

/// Apply one component's cut to the label field. Returns whether any label
/// flipped.
///
/// `pins` (ADR-0032; `None` = unconstrained): pinned pixels are never
/// written. With saturated terminals the minimum cut already keeps them (see
/// `pin_capacity`); the write refusal is the belt-and-braces guarantee that
/// pin respect never depends on the capacity arithmetic.
#[allow(clippy::too_many_arguments)]
fn collect_cut(
    labels: &[u16],
    tag: &TagView<'_>,
    k: u32,
    (bx, by, bw, bh): (u32, u32, u32, u32),
    w: u32,
    cut: &[bool],
    a: u16,
    b: u16,
    pins: Option<&[u16]>,
    changes: &mut Vec<(usize, u16)>,
) {
    let w_us = w as usize;
    let bw_us = bw as usize;
    for ly in 0..bh {
        for lx in 0..bw {
            let x = bx + lx;
            let y = by + ly;
            let idx = y as usize * w_us + x as usize;
            if tag.at(x, y) != k {
                continue;
            }
            if pins.is_some_and(|p| p[idx] != 0) {
                continue;
            }
            let cur = labels[idx];
            if cut[ly as usize * bw_us + lx as usize] {
                if cur == a {
                    changes.push((idx, b));
                }
            } else if cur == b {
                changes.push((idx, a));
            }
        }
    }
}

/// Refine the boundary between two labels with a graph-cut min-cut over the
/// opt-in band. The band is decomposed into its 4-connected components and
/// each component is solved over its own tight bounding box with its own
/// max-flow (Boykov-Kolmogorov, see `GridGraph::min_cut`). Components are
/// solved in deterministic discovery order (row-major first pixel), so the
/// whole refinement is a pure function of its inputs.
///
/// `pins` (ADR-0032; `None` = unconstrained): hard per-pixel label
/// pins (`0` = free, `v >= 1` = pinned to image `v - 1`). Pinned pixels enter
/// the graph with saturated terminals (the cut optimizes around them) and are
/// additionally never written by `collect_cut`. An all-zero pin field produces
/// byte-identical behavior to `None`.
#[allow(clippy::too_many_arguments)]
pub fn refine_label_pair<F, G>(
    labels: &mut [u16],
    w: u32,
    h: u32,
    a: u16,
    b: u16,
    params: &MincutRefineParams,
    pins: Option<&[u16]>,
    data_cost: F,
    edge_weight: G,
) -> bool
where
    F: Fn(u32, u32, u16) -> f64,
    G: Fn(u32, u32) -> f64,
{
    let changes =
        refine_label_pair_changes(labels, w, h, a, b, params, pins, data_cost, edge_weight);
    for &(idx, label) in &changes {
        labels[idx] = label;
    }
    !changes.is_empty()
}

/// [`refine_label_pair`] as a change list against a read-only label field.
///
/// The refine reads only pixels labeled `a` or `b` (band, components,
/// edge field) and rewrites only those pixels, to `a` or `b`; components are
/// disjoint and their graphs never read labels, so collecting every
/// component's cut from the snapshot and applying them afterwards equals
/// applying them one by one. Pairs with no label in common therefore
/// commute, which lets the seam solver run them concurrently.
#[allow(clippy::too_many_arguments)]
pub fn refine_label_pair_changes<F, G>(
    labels: &[u16],
    w: u32,
    h: u32,
    a: u16,
    b: u16,
    params: &MincutRefineParams,
    pins: Option<&[u16]>,
    data_cost: F,
    edge_weight: G,
) -> Vec<(usize, u16)>
where
    F: Fn(u32, u32, u16) -> f64,
    G: Fn(u32, u32) -> f64,
{
    if a == b || params.band == 0 || w == 0 || h == 0 || labels.len() != w as usize * h as usize {
        return Vec::new();
    }
    let band = pair_band(
        labels,
        w,
        h,
        a,
        b,
        params.band,
        label_box(labels, w, a),
        label_box(labels, w, b),
    );
    refine_pair_band_changes(
        labels,
        w,
        h,
        a,
        b,
        params,
        pins,
        &band,
        data_cost,
        edge_weight,
    )
}

/// [`refine_label_pair_changes`] over a precomputed band (see [`pair_band`];
/// it must be the band of this pair in `labels`). Components, graphs and the
/// cut walk only the band's window, so the cost scales with the band, not
/// the canvas. Component discovery runs row-major over the window, which is
/// the canvas row-major order restricted to it — the same components in the
/// same order as the full-canvas form.
#[allow(clippy::too_many_arguments)]
pub(crate) fn refine_pair_band_changes<F, G>(
    labels: &[u16],
    w: u32,
    h: u32,
    a: u16,
    b: u16,
    params: &MincutRefineParams,
    pins: Option<&[u16]>,
    band: &PairBand,
    data_cost: F,
    edge_weight: G,
) -> Vec<(usize, u16)>
where
    F: Fn(u32, u32, u16) -> f64,
    G: Fn(u32, u32) -> f64,
{
    let mut changes = Vec::new();
    if a == b || params.band == 0 || w == 0 || h == 0 || labels.len() != w as usize * h as usize {
        return changes;
    }
    if band.w == 0 || band.h == 0 {
        return changes;
    }
    let comps = band_components(&band.mask, band.w, band.h);
    let tag = TagView {
        tag: &comps.tag,
        x0: band.x0,
        y0: band.y0,
        w: band.w,
    };
    for (k, &(lx, ly, bw, bh)) in comps.boxes.iter().enumerate() {
        let k = (k + 1) as u32;
        let (bx, by) = (band.x0 + lx, band.y0 + ly);
        let graph = build_component_graph(
            labels,
            &tag,
            k,
            bx,
            by,
            bw,
            bh,
            (w, h),
            a,
            b,
            params,
            pins,
            &data_cost,
            &edge_weight,
        );
        let cut = graph.min_cut();
        collect_cut(
            labels,
            &tag,
            k,
            (bx, by, bw, bh),
            w,
            &cut,
            a,
            b,
            pins,
            &mut changes,
        );
    }
    changes
}

/// Test harness: the per-component graphs exactly as `refine_label_pair`
/// builds them, without solving — used by the energy-equality gates.
#[cfg(test)]
type ComponentGraph = (u32, u32, u32, u32, GridGraph);

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn component_graphs_for_test<F, G>(
    labels: &[u16],
    w: u32,
    h: u32,
    a: u16,
    b: u16,
    params: &MincutRefineParams,
    pins: Option<&[u16]>,
    data_cost: F,
    edge_weight: G,
) -> (BandComponents, Vec<ComponentGraph>)
where
    F: Fn(u32, u32, u16) -> f64,
    G: Fn(u32, u32) -> f64,
{
    let in_band = band_mask(labels, w, h, a, b, params.band);
    let comps = band_components(&in_band, w, h);
    let graphs = comps
        .boxes
        .iter()
        .enumerate()
        .map(|(k, &(bx, by, bw, bh))| {
            let tag = TagView {
                tag: &comps.tag,
                x0: 0,
                y0: 0,
                w,
            };
            let graph = build_component_graph(
                labels,
                &tag,
                (k + 1) as u32,
                bx,
                by,
                bw,
                bh,
                (w, h),
                a,
                b,
                params,
                pins,
                &data_cost,
                &edge_weight,
            );
            (bx, by, bw, bh, graph)
        })
        .collect();
    (comps, graphs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_label_field(w: u32, h: u32, a: u16, b: u16, boundary_x: u32) -> Vec<u16> {
        let mut labels = vec![a; (w * h) as usize];
        for y in 0..h {
            for x in boundary_x..w {
                labels[(y * w + x) as usize] = b;
            }
        }
        labels
    }

    fn wall_field(x: u32, y: u32, label: u16) -> f64 {
        let gap = (6..=9).contains(&y);
        match label {
            0 => {
                if x == 15 {
                    if gap {
                        0.0
                    } else {
                        500.0
                    }
                } else if x < 15 {
                    0.0
                } else {
                    1000.0
                }
            }
            1 => {
                if x == 15 {
                    100.0
                } else if x < 15 {
                    1000.0
                } else {
                    0.0
                }
            }
            _ => 1.0e9,
        }
    }

    fn field_energy(labels: &[u16], w: u32, h: u32) -> f64 {
        let mut e = 0.0;
        for y in 0..h {
            for x in 0..w {
                let l = labels[(y * w + x) as usize];
                e += wall_field(x, y, l);
                if x + 1 < w {
                    let r = labels[(y * w + x + 1) as usize];
                    if r != l {
                        e += 8.0;
                    }
                }
                if y + 1 < h {
                    let d = labels[((y + 1) * w + x) as usize];
                    if d != l {
                        e += 8.0;
                    }
                }
            }
        }
        e
    }

    struct Lcg(u64);

    impl Lcg {
        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0
        }

        fn below(&mut self, bound: u64) -> u64 {
            (self.next_u64() >> 11) % bound
        }
    }

    // ---- Historical (pre-fix) behavior, replicated verbatim for the gates ----

    /// The historical band marking: per-pixel Chebyshev box search.
    fn historical_band_mask(
        labels: &[u16],
        w: u32,
        h: u32,
        a: u16,
        b: u16,
        band: u32,
    ) -> Vec<bool> {
        let w_us = w as usize;
        let band_r = band as i64;
        let mut in_band = vec![false; labels.len()];
        for y in 0..h {
            for x in 0..w {
                let idx = y as usize * w_us + x as usize;
                let l = labels[idx];
                if l != a && l != b {
                    continue;
                }
                let other = if l == a { b } else { a };
                let xi = x as i64;
                let yi = y as i64;
                let x0 = (xi - band_r).max(0);
                let x1 = (xi + band_r).min(w as i64 - 1);
                let y0 = (yi - band_r).max(0);
                let y1 = (yi + band_r).min(h as i64 - 1);
                let mut found = false;
                'search: for ny in y0..=y1 {
                    for nx in x0..=x1 {
                        if labels[ny as usize * w_us + nx as usize] == other {
                            found = true;
                            break 'search;
                        }
                    }
                }
                if found {
                    in_band[idx] = true;
                }
            }
        }
        in_band
    }

    /// Historical whole-canvas-bbox graph solved with the historical
    /// Edmonds-Karp solver. Returns the optimal cut energy (the constant
    /// label-cost baseline cancels in comparisons).
    #[allow(clippy::too_many_arguments)]
    fn historical_refine_energy<F, G>(
        labels: &[u16],
        w: u32,
        h: u32,
        a: u16,
        b: u16,
        params: &MincutRefineParams,
        data_cost: F,
        edge_weight: G,
    ) -> i64
    where
        F: Fn(u32, u32, u16) -> f64,
        G: Fn(u32, u32) -> f64,
    {
        let w_us = w as usize;
        let in_band = historical_band_mask(labels, w, h, a, b, params.band);
        let mut min_x = i64::MAX;
        let mut min_y = i64::MAX;
        let mut max_x = i64::MIN;
        let mut max_y = i64::MIN;
        for y in 0..h as i64 {
            for x in 0..w as i64 {
                if in_band[y as usize * w_us + x as usize] {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        assert!(min_x <= max_x && min_y <= max_y, "fixture has empty band");
        let bx0 = min_x as u32;
        let by0 = min_y as u32;
        let bw = (max_x - min_x + 1) as u32;
        let bh = (max_y - min_y + 1) as u32;
        let label_index = |x: u32, y: u32| -> usize { y as usize * w_us + x as usize };
        let edge = |x: u32, y: u32, nx: u32, ny: u32| {
            params.lambda + 0.5 * (edge_weight(x, y) + edge_weight(nx, ny))
        };
        let mut graph = GridGraph::new(bw, bh);
        for ly in 0..bh {
            for lx in 0..bw {
                let x = bx0 + lx;
                let y = by0 + ly;
                if !in_band[label_index(x, y)] {
                    continue;
                }
                let mut cap = data_cost(x, y, b) - data_cost(x, y, a);
                for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let (nx, ny) = (nx as u32, ny as u32);
                    let i = label_index(nx, ny);
                    if !in_band[i] && labels[i] == a {
                        cap += edge(x, y, nx, ny);
                    } else if !in_band[i] && labels[i] == b {
                        cap -= edge(x, y, nx, ny);
                    }
                }
                graph.set_terminal(lx, ly, quantize(cap));
            }
        }
        for ly in 0..bh {
            for lx in 0..bw {
                let x = bx0 + lx;
                let y = by0 + ly;
                if !in_band[label_index(x, y)] {
                    continue;
                }
                if lx + 1 < bw && in_band[label_index(x + 1, y)] {
                    graph.set_edge_h(lx, ly, quantize(edge(x, y, x + 1, y)));
                }
                if ly + 1 < bh && in_band[label_index(x, y + 1)] {
                    graph.set_edge_v(lx, ly, quantize(edge(x, y, x, y + 1)));
                }
            }
        }
        let cut = graph.min_cut_edmonds_karp();
        graph.cut_energy(&cut)
    }

    /// New path: per-component graphs solved with the current `min_cut`
    /// (Boykov-Kolmogorov). Returns the summed optimal cut energy.
    #[allow(clippy::too_many_arguments)]
    fn component_refine_energy<F, G>(
        labels: &[u16],
        w: u32,
        h: u32,
        a: u16,
        b: u16,
        params: &MincutRefineParams,
        pins: Option<&[u16]>,
        data_cost: F,
        edge_weight: G,
    ) -> i64
    where
        F: Fn(u32, u32, u16) -> f64,
        G: Fn(u32, u32) -> f64,
    {
        let (_, graphs) =
            component_graphs_for_test(labels, w, h, a, b, params, pins, data_cost, edge_weight);
        graphs
            .iter()
            .map(|(_, _, _, _, g)| {
                let cut = g.min_cut();
                g.cut_energy(&cut)
            })
            .sum()
    }

    // ---- Fixtures ----

    /// Thin snake: a wiggly vertical boundary whose band snakes across the
    /// whole canvas as one (or few) elongated component(s).
    fn snake_field(w: u32, h: u32) -> Vec<u16> {
        let mut labels = vec![0u16; (w * h) as usize];
        for y in 0..h {
            let boundary = 16 + 10 * ((y / 4) % 2) + 6 * ((y / 9) % 2) + ((y * 5) % 3);
            for x in 0..w {
                if x > boundary {
                    labels[(y * w + x) as usize] = 1;
                }
            }
        }
        labels
    }

    /// Wide blob: a large elliptical island of label 0 inside label 1 — the
    /// band forms a single connected ring.
    fn blob_field(w: u32, h: u32) -> Vec<u16> {
        let mut labels = vec![1u16; (w * h) as usize];
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let (rx, ry) = (w as f64 / 4.0, h as f64 / 4.0);
        for y in 0..h {
            for x in 0..w {
                let dx = (x as f64 - cx) / rx;
                let dy = (y as f64 - cy) / ry;
                if dx * dx + dy * dy < 1.0 {
                    labels[(y * w + x) as usize] = 0;
                }
            }
        }
        labels
    }

    /// Multi-component: two disjoint label-0 islands far apart inside label 1,
    /// plus an independent straight boundary strip — the band decomposes into
    /// several well-separated components.
    fn multi_island_field(w: u32, h: u32) -> Vec<u16> {
        let mut labels = vec![1u16; (w * h) as usize];
        let islands = [
            (w / 6, h / 4, w / 12, h / 8),
            (5 * w / 6, 3 * h / 4, w / 12, h / 8),
        ];
        for y in 0..h {
            for x in 0..w {
                for &(cx, cy, rx, ry) in &islands {
                    let dx = (x as f64 - cx as f64) / rx as f64;
                    let dy = (y as f64 - cy as f64) / ry as f64;
                    if dx * dx + dy * dy < 1.0 {
                        labels[(y * w + x) as usize] = 0;
                    }
                }
                // A straight a-strip in the middle-left, vertically separated
                // from both islands.
                if x >= w / 2 - 2 && x <= w / 2 + 2 && y >= h / 5 && y <= 2 * h / 5 {
                    labels[(y * w + x) as usize] = 0;
                }
            }
        }
        labels
    }

    /// Random three-label field (label 2 present but irrelevant to the pair):
    /// produces many small components of every shape.
    fn random_field(w: u32, h: u32, seed: u64) -> Vec<u16> {
        let mut rng = Lcg(seed);
        let mut labels = Vec::with_capacity((w * h) as usize);
        for _ in 0..w * h {
            labels.push(rng.below(3) as u16);
        }
        labels
    }

    /// Deterministic noisy two-term data cost shared by the energy fixtures.
    fn fixture_data_cost(x: u32, y: u32, label: u16) -> f64 {
        let base = ((x as u64 * 31 + y as u64 * 17) % 97) as f64 * 0.25 - 12.0;
        let flip = if (x + y).is_multiple_of(5) { 3.5 } else { 0.0 };
        match label {
            0 => base + flip,
            1 => base - flip,
            _ => 1.0e9,
        }
    }

    /// Deterministic edge weight shared by the energy fixtures.
    fn fixture_edge_weight(x: u32, y: u32) -> f64 {
        ((x as u64 * 13 + y as u64 * 7) % 11) as f64 * 0.7
    }

    #[test]
    fn reroutes_boundary_through_low_cost_detour() {
        let w = 32u32;
        let h = 16u32;
        let mut labels = two_label_field(w, h, 0, 1, 16);
        let before = labels.clone();
        let params = MincutRefineParams {
            band: 4,
            ..Default::default()
        };
        let changed = refine_label_pair(
            &mut labels,
            w,
            h,
            0,
            1,
            &params,
            None,
            wall_field,
            |_, _| 0.0,
        );
        assert!(changed);
        assert_eq!(labels[15], 1);
        assert_eq!(labels[(12 * w + 15) as usize], 1);
        assert_eq!(labels[(7 * w + 15) as usize], 0);
        assert_eq!(labels[14], 0);
        assert_eq!(labels[16], 1);
        assert_eq!(labels[31], 1);
        assert!(field_energy(&labels, w, h) < field_energy(&before, w, h));
    }

    #[test]
    fn absent_pair_returns_false_and_keeps_labels() {
        let w = 8u32;
        let h = 4u32;
        let mut labels = two_label_field(w, h, 0, 1, 4);
        let before = labels.clone();
        let params = MincutRefineParams {
            band: 2,
            ..Default::default()
        };
        let changed = refine_label_pair(
            &mut labels,
            w,
            h,
            5,
            7,
            &params,
            None,
            wall_field,
            |_, _| 0.0,
        );
        assert!(!changed);
        assert_eq!(labels, before);
    }

    #[test]
    fn repeated_runs_are_identical() {
        let w = 32u32;
        let h = 16u32;
        let params = MincutRefineParams {
            band: 4,
            ..Default::default()
        };
        let mut first = two_label_field(w, h, 0, 1, 16);
        let mut second = two_label_field(w, h, 0, 1, 16);
        let c1 = refine_label_pair(&mut first, w, h, 0, 1, &params, None, wall_field, |_, _| {
            0.0
        });
        let c2 = refine_label_pair(
            &mut second,
            w,
            h,
            0,
            1,
            &params,
            None,
            wall_field,
            |_, _| 0.0,
        );
        assert!(c1);
        assert!(c2);
        assert_eq!(first, second);
    }

    #[test]
    fn band_mask_matches_historical_box_search() {
        let sizes = [(24u32, 16u32), (40, 24), (33, 21)];
        let mut rng = Lcg(0xBA0D_BAD5_0001);
        for &(w, h) in &sizes {
            for band in [1u32, 2, 3, 5, 8] {
                for trial in 0..6u32 {
                    let mut labels = Vec::with_capacity((w * h) as usize);
                    let density = match trial % 3 {
                        0 => 2, // mostly label 0 vs 1, sparse third label
                        1 => 3,
                        _ => 8, // rare third label
                    };
                    for _ in 0..w * h {
                        labels.push(rng.below(density) as u16);
                    }
                    let got = band_mask(&labels, w, h, 0, 1, band);
                    let want = historical_band_mask(&labels, w, h, 0, 1, band);
                    assert_eq!(
                        got, want,
                        "band mask mismatch w={w} h={h} band={band} trial={trial}"
                    );
                }
            }
        }
    }

    type FieldCase = (
        &'static str,
        u32,
        u32,
        u32,
        Box<dyn Fn(u32, u32) -> Vec<u16>>,
    );

    #[test]
    fn energy_equality_snake_blob_multi_and_random() {
        let cases: [FieldCase; 5] = [
            (
                "straight",
                64,
                40,
                4,
                Box::new(|w, h| two_label_field(w, h, 0, 1, 32)),
            ),
            ("snake", 72, 40, 5, Box::new(snake_field)),
            ("blob", 80, 64, 6, Box::new(blob_field)),
            ("multi", 96, 64, 6, Box::new(multi_island_field)),
            (
                "random",
                48,
                32,
                4,
                Box::new(|w, h| random_field(w, h, 0xFEED_0001)),
            ),
        ];
        for (name, w, h, band, gen) in cases {
            let labels = gen(w, h);
            let params = MincutRefineParams { band, lambda: 8.0 };
            let old = historical_refine_energy(
                &labels,
                w,
                h,
                0,
                1,
                &params,
                fixture_data_cost,
                fixture_edge_weight,
            );
            let new = component_refine_energy(
                &labels,
                w,
                h,
                0,
                1,
                &params,
                None,
                fixture_data_cost,
                fixture_edge_weight,
            );
            assert_eq!(
                new, old,
                "fixture '{name}': per-component BK energy != historical whole-bbox EK energy"
            );
        }
    }

    #[test]
    fn energy_equality_per_component_bk_vs_edmonds_karp() {
        // Stronger gate: on every individual component graph the BK solve and
        // the historical EK solve must reach the same exact integer energy.
        type ComponentCase = (u32, u32, u32, Box<dyn Fn(u32, u32) -> Vec<u16>>);
        let cases: [ComponentCase; 3] = [
            (72, 40, 5, Box::new(snake_field)),
            (80, 64, 6, Box::new(blob_field)),
            (48, 32, 4, Box::new(|w, h| random_field(w, h, 0xFEED_00B0))),
        ];
        for (w, h, band, gen) in cases {
            let labels = gen(w, h);
            let params = MincutRefineParams { band, lambda: 8.0 };
            let data_cost = |x: u32, y: u32, label: u16| -> f64 {
                let base = ((x as u64 * 23 + y as u64 * 41) % 89) as f64 * 0.3 - 13.0;
                match label {
                    0 => base,
                    1 => -base,
                    _ => 1.0e9,
                }
            };
            let edge_weight =
                |x: u32, y: u32| -> f64 { ((x as u64 + y as u64 * 3) % 7) as f64 * 0.5 };
            let (_, graphs) = component_graphs_for_test(
                &labels,
                w,
                h,
                0,
                1,
                &params,
                None,
                data_cost,
                edge_weight,
            );
            assert!(!graphs.is_empty());
            for (bi, &(bx, by, _, _, ref g)) in graphs.iter().enumerate() {
                let bk = g.cut_energy(&g.min_cut());
                let ek = g.cut_energy(&g.min_cut_edmonds_karp());
                assert_eq!(
                    bk, ek,
                    "component {bi} at ({bx},{by}) w={w} h={h}: BK energy != EK energy"
                );
            }
        }
    }

    #[test]
    fn components_get_tight_boxes_and_decompose_multi_region_bands() {
        let w = 96u32;
        let h = 64u32;
        let labels = multi_island_field(w, h);
        let params = MincutRefineParams {
            band: 6,
            ..Default::default()
        };
        let (comps, graphs) = component_graphs_for_test(
            &labels,
            w,
            h,
            0,
            1,
            &params,
            None,
            |_, _, _| 0.0,
            |_, _| 0.0,
        );
        // The two islands + the straight strip produce at least three
        // separated band regions.
        assert!(comps.boxes.len() >= 3, "components: {:?}", comps.boxes);
        assert_eq!(graphs.len(), comps.boxes.len());
        // Tight boxes: the union of the component boxes must be far smaller
        // than the whole-canvas bbox that the historical code would build
        // (which here spans essentially the full canvas).
        let bbox_area: u64 = comps
            .boxes
            .iter()
            .map(|&(_, _, bw, bh)| bw as u64 * bh as u64)
            .sum();
        assert!(
            bbox_area * 2 < (w as u64) * (h as u64),
            "component boxes not tight: total bbox area {bbox_area} vs canvas {}",
            w as u64 * h as u64
        );
        // Discovery order is row-major: first-pixel tags ascending.
        let mut firsts = Vec::new();
        for k in 1..=comps.boxes.len() as u32 {
            let pos = comps.tag.iter().position(|&t| t == k).expect("tag present");
            firsts.push(pos);
        }
        let mut sorted = firsts.clone();
        sorted.sort_unstable();
        assert_eq!(firsts, sorted, "component discovery must be row-major");
    }

    #[test]
    fn snake_fixture_components_shrink_the_bbox() {
        // The snake's band spans the full canvas as one component, but its
        // tight bbox must exclude the corners far from the seam, unlike the
        // historical whole-canvas bbox.
        let w = 72u32;
        let h = 40u32;
        let labels = snake_field(w, h);
        let params = MincutRefineParams {
            band: 5,
            ..Default::default()
        };
        let (comps, graphs) = component_graphs_for_test(
            &labels,
            w,
            h,
            0,
            1,
            &params,
            None,
            |_, _, _| 0.0,
            |_, _| 0.0,
        );
        let bbox_area: u64 = comps
            .boxes
            .iter()
            .map(|&(_, _, bw, bh)| bw as u64 * bh as u64)
            .sum();
        assert!(bbox_area < (w as u64) * (h as u64) * 3 / 4);
        // And solving still yields optimal, repeatable energy on every component.
        for (_, _, _, _, g) in &graphs {
            let cut = g.min_cut();
            assert_eq!(g.cut_energy(&cut), g.cut_energy(&g.min_cut()));
        }
    }

    #[test]
    fn refine_matches_historical_energy_on_wall_fixture() {
        let w = 32u32;
        let h = 16u32;
        let labels = two_label_field(w, h, 0, 1, 16);
        let params = MincutRefineParams {
            band: 4,
            ..Default::default()
        };
        let old = historical_refine_energy(&labels, w, h, 0, 1, &params, wall_field, |_, _| 0.0);
        let new =
            component_refine_energy(&labels, w, h, 0, 1, &params, None, wall_field, |_, _| 0.0);
        assert_eq!(new, old);
    }

    // ---- ADR-0032: pin gates ----

    #[test]
    fn pin_capacity_dominates_and_cannot_overflow() {
        // Overflow-analysis test (pin mechanism decision, see pin_capacity):
        // for every component size whose GridGraph + flow network could
        // actually be allocated, the saturated pin capacity must strictly
        // exceed 3n*2^31 — the total possible non-pin arc capacity, i.e. the
        // cost upper bound of any pin-respecting cut. Above ~3.6e8 component
        // pixels the checked arithmetic clamps to i64::MAX/4; such a graph
        // needs >50 GB of arcs alone and cannot be built, and pin respect
        // never depends on the capacity anyway (collect_cut write refusal).
        for &n in &[1u64, 1_000, 1_000_000, 100_000_000] {
            let cap = pin_capacity(n);
            assert!(cap > 0);
            let total_non_pin = (n as i128) * 3 * (1i128 << 31);
            assert!(
                (cap as i128) > total_non_pin,
                "pin capacity must dominate the non-pin cut budget at n={n}"
            );
        }
        // The exact dominance threshold: 3n*2^31 + 1 <= i64::MAX/4.
        let n_dom = ((i64::MAX as i128 / 4 - 1) / (3i128 << 31)) as u64;
        let cap = pin_capacity(n_dom);
        assert!((cap as i128) > (n_dom as i128) * 3 * (1i128 << 31));
        // Checked arithmetic: absurd sizes clamp instead of overflowing.
        assert_eq!(pin_capacity(u64::MAX), i64::MAX / 4);
    }

    #[test]
    fn mincut_respects_pins_that_block_the_cheap_detour() {
        // The wall fixture's free solve opens a gap at rows 6..9 of column 15
        // (cheap detour). Pinning those pixels to label 0 removes the detour
        // from the feasible set: pins stay respected and the constrained
        // result's energy is higher than the free refine's, while remaining
        // no worse than the initial (straight-boundary) labeling.
        let w = 32u32;
        let h = 16u32;
        let params = MincutRefineParams {
            band: 4,
            ..Default::default()
        };

        let initial = two_label_field(w, h, 0, 1, 16);

        let mut pinned = initial.clone();
        let mut pins = vec![0u16; (w * h) as usize];
        // Pin the non-gap pixels of the boundary column to image 0. The free
        // solve flips exactly these pixels to 1 (400 cheaper each), so the
        // pins remove the free optimum from the feasible set.
        for y in 0..h {
            if (6..=9).contains(&y) {
                continue;
            }
            let i = (y * w + 15) as usize;
            pins[i] = 1; // pinned to image 0
        }
        let changed = refine_label_pair(
            &mut pinned,
            w,
            h,
            0,
            1,
            &params,
            Some(&pins),
            wall_field,
            |_, _| 0.0,
        );
        for y in 0..h {
            if (6..=9).contains(&y) {
                continue;
            }
            assert_eq!(pinned[(y * w + 15) as usize], 0, "pin at y={y} must hold");
        }
        let e_constrained = field_energy(&pinned, w, h);
        let e_initial = field_energy(&initial, w, h);

        // Free solve for comparison: the detour is taken.
        let mut free = initial.clone();
        let changed_free =
            refine_label_pair(&mut free, w, h, 0, 1, &params, None, wall_field, |_, _| 0.0);
        assert!(changed_free);
        let e_free = field_energy(&free, w, h);

        // The constrained refine may still improve elsewhere in the band.
        assert!(
            e_constrained <= e_initial,
            "constrained refine {e_constrained} must not exceed initial energy {e_initial}"
        );
        assert!(
            e_constrained > e_free,
            "pins must restrict the feasible set: constrained {e_constrained} > free {e_free}"
        );
        // `changed` reflects only unpinned flips; both outcomes are legal.
        let _ = changed;
    }

    #[test]
    fn mincut_with_all_zero_pins_is_identical_to_none() {
        let w = 48u32;
        let h = 32u32;
        let params = MincutRefineParams {
            band: 4,
            lambda: 8.0,
        };
        let data_cost = |x: u32, y: u32, label: u16| -> f64 {
            ((x as u64 * 31 + y as u64 * 17 + label as u64 * 13) % 97) as f64 * 0.25 - 12.0
        };
        let edge_weight =
            |x: u32, y: u32| -> f64 { ((x as u64 * 13 + y as u64 * 7) % 11) as f64 * 0.7 };
        let mut a = random_field(w, h, 0xFEED_00C0);
        let mut b = a.clone();
        let zeros = vec![0u16; (w * h) as usize];
        let ca = refine_label_pair(&mut a, w, h, 0, 1, &params, None, data_cost, edge_weight);
        let cb = refine_label_pair(
            &mut b,
            w,
            h,
            0,
            1,
            &params,
            Some(&zeros),
            data_cost,
            edge_weight,
        );
        assert_eq!(ca, cb);
        assert_eq!(a, b, "all-zero pins must be byte-identical to None");
    }

    #[test]
    fn constrained_refine_is_deterministic_and_pin_respecting_on_random_fields() {
        let w = 48u32;
        let h = 32u32;
        let params = MincutRefineParams {
            band: 4,
            lambda: 8.0,
        };
        let data_cost = |x: u32, y: u32, label: u16| -> f64 {
            ((x as u64 * 31 + y as u64 * 17 + label as u64 * 13) % 97) as f64 * 0.25 - 12.0
        };
        let edge_weight =
            |x: u32, y: u32| -> f64 { ((x as u64 * 13 + y as u64 * 7) % 11) as f64 * 0.7 };
        // Deterministic pin subset from the same LCG pattern. Pins are
        // pre-aligned with the field exactly as the solver pipeline does
        // (pins are re-enforced onto the labeling before refinement), so the
        // pair refinement sees a consistent constrained problem.
        let mut rng = Lcg(0x51EA_0001);
        let mut labels = random_field(w, h, 0xFEED_00D1);
        let pins: Vec<u16> = (0..(w * h) as usize)
            .map(|i| {
                if rng.below(7) == 0 {
                    1 + labels[i] // pin each pixel to its own label
                } else {
                    0
                }
            })
            .collect();
        let mut second = labels.clone();
        let c1 = refine_label_pair(
            &mut labels,
            w,
            h,
            0,
            1,
            &params,
            Some(&pins),
            data_cost,
            edge_weight,
        );
        let c2 = refine_label_pair(
            &mut second,
            w,
            h,
            0,
            1,
            &params,
            Some(&pins),
            data_cost,
            edge_weight,
        );
        assert_eq!(c1, c2);
        assert_eq!(labels, second, "constrained refine must be deterministic");
        for (i, (&l, &p)) in labels.iter().zip(pins.iter()).enumerate() {
            if p != 0 {
                assert_eq!(l, p - 1, "pin at {i} must hold");
            }
        }
    }

    #[test]
    fn saturated_terminal_pins_match_constrained_brute_force() {
        // Strongest pin gate: on tiny graphs, the min cut over the graph with
        // saturated-terminal pins equals the exhaustive minimum over
        // pin-respecting labelings, and the returned cut respects every pin.
        let sizes = [(3u32, 3u32), (4, 3), (3, 4)];
        let mut rng = Lcg(0x0B15_EED1);
        for &(w, h) in &sizes {
            for trial in 0..10u32 {
                let n = (w * h) as usize;
                let mut g = GridGraph::new(w, h);
                let mut pins: Vec<Option<bool>> = Vec::with_capacity(n);
                for y in 0..h {
                    for x in 0..w {
                        let t = (rng.below(2 * 5000 + 1) as i64) - 5000;
                        // A third of the pixels are pinned, alternating sides.
                        let pin = if rng.below(3) == 0 {
                            let to_b = rng.below(2) == 1;
                            pins.push(Some(to_b));
                            if to_b {
                                -pin_capacity(n as u64)
                            } else {
                                pin_capacity(n as u64)
                            }
                        } else {
                            pins.push(None);
                            t
                        };
                        g.set_terminal(x, y, pin);
                    }
                }
                for y in 0..h {
                    for x in 0..w {
                        if x + 1 < w {
                            g.set_edge_h(x, y, rng.below(400) as i64);
                        }
                        if y + 1 < h {
                            g.set_edge_v(x, y, rng.below(400) as i64);
                        }
                    }
                }
                let cut = g.min_cut();
                // Pins respected by the cut.
                for (i, pin) in pins.iter().enumerate() {
                    if let Some(to_b) = pin {
                        assert_eq!(cut[i], *to_b, "pin {i} trial {trial}");
                    }
                }
                // Brute force over pin-respecting labelings.
                let mut best = i64::MAX;
                for mask in 0u64..(1u64 << n) {
                    let mut ok = true;
                    for (i, pin) in pins.iter().enumerate() {
                        if let Some(to_b) = pin {
                            if ((mask >> i) & 1 == 1) != *to_b {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if !ok {
                        continue;
                    }
                    let labels: Vec<bool> = (0..n).map(|i| (mask >> i) & 1 == 1).collect();
                    best = best.min(g.cut_energy(&labels));
                }
                assert_eq!(
                    g.cut_energy(&cut),
                    best,
                    "saturated-pin min cut must equal the constrained optimum (w={w} h={h} trial={trial})"
                );
            }
        }
    }

    #[test]
    fn refine_label_pair_is_deterministic_on_random_field() {
        let w = 48u32;
        let h = 32u32;
        let params = MincutRefineParams {
            band: 4,
            lambda: 8.0,
        };
        let data_cost = |x: u32, y: u32, label: u16| -> f64 {
            ((x as u64 * 31 + y as u64 * 17 + label as u64 * 13) % 97) as f64 * 0.25 - 12.0
        };
        let edge_weight =
            |x: u32, y: u32| -> f64 { ((x as u64 * 13 + y as u64 * 7) % 11) as f64 * 0.7 };
        let mut first = random_field(w, h, 0xFEED_0002);
        let mut second = random_field(w, h, 0xFEED_0002);
        let c1 = refine_label_pair(
            &mut first,
            w,
            h,
            0,
            1,
            &params,
            None,
            data_cost,
            edge_weight,
        );
        let c2 = refine_label_pair(
            &mut second,
            w,
            h,
            0,
            1,
            &params,
            None,
            data_cost,
            edge_weight,
        );
        assert_eq!(c1, c2);
        assert_eq!(first, second);
    }
}
