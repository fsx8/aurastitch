//! Deterministic marker-based watershed initialization for the optimum seam
//! solver (`SeamInit::Watershed`).
//!
//! The input is the per-pixel minimum of the data cost the greedy init
//! evaluates; labels grow from its minima as in a classical marker-based
//! watershed.
//!
//! Determinism contract: the whole computation is a pure function of the
//! cost closure, `pins`, and the canvas size. Every ambiguous choice is
//! pinned:
//! - markers are detected in row-major scan order, with plateau ties
//!   resolved by the row-major-first pixel;
//! - the flood uses a priority queue ordered by (pixel cost, row-major
//!   index) via `f32::total_cmp` — a total order, so no NaN/platform drift;
//! - unreached covered pixels (and the degenerate no-marker field) fall
//!   back to the greedy per-pixel argmin.

use std::collections::BinaryHeap;

use crate::Error;

/// Window radius of the marker prominence filter (fixed parameter).
///
/// A local minimum qualifies as a marker only if it is cost-minimal within
/// its `(2R+1)^2` window. `R = 2` is the documented prominence scale: any
/// dip that is not the deepest within two pixels is treated as noise and
/// suppressed, which keeps one marker per basin instead of one per pixel
/// on textured cost fields.
pub(crate) const WATERSHED_MARKER_WINDOW_RADIUS: u32 = 2;

/// Priority-queue cost wrapper: `f32` with a total, platform-independent
/// order (`f32::total_cmp`).
#[derive(Clone, Copy, PartialEq)]
struct Cost(f32);

impl Eq for Cost {}

impl Ord for Cost {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl PartialOrd for Cost {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Marker-based watershed over the per-pixel data cost.
///
/// `cost(x, y, label)` must be the SAME per-pixel data cost the greedy init
/// evaluates (`None` = the label's source does not visibly cover the pixel;
/// errors propagate). `pins` is the level's sanitized pin field (`0` = free,
/// `v >= 1` = pinned to image `v - 1`) or `None`; pinned pixels seed the
/// flood with their pinned label in addition to the detected minima, so the
/// seam constraints steer the watershed exactly like the greedy init.
///
/// Stages:
/// 1. Scalar field: `c(x, y) = min_label cost(x, y, label)` with the
///    row-major-first argmin (the greedy init's own tie-break).
/// 2. Markers: local minima (4-neighborhood) with plateau dedup — a pixel is
///    a candidate only if no neighbor has a strictly smaller cost and no
///    row-major-earlier neighbor has an equal cost (one marker per flat
///    minimum) — filtered by the fixed window prominence.
/// 3. Flood: seeds (markers with their argmin label, pins with their pinned
///    label) grow with the priority queue; when a pixel is popped, its label
///    spreads to unlabeled, covered 4-neighbors.
/// 4. Fallback: every still-unlabeled covered pixel takes the greedy argmin,
///    which also makes a markerless (e.g. strictly monotone) cost field
///    degenerate to the greedy init.
pub(crate) fn watershed_init(
    n: usize,
    w: u32,
    h: u32,
    pins: Option<&[u16]>,
    labels: &mut [u16],
    cost: impl Fn(u32, u32, u16) -> Result<Option<f32>, Error>,
) -> Result<(), Error> {
    let n_px = (w as usize) * (h as usize);
    debug_assert_eq!(labels.len(), n_px);
    if n_px == 0 {
        return Ok(());
    }

    // 1. Scalar field + argmin (strict `<` over ascending labels reproduces
    //    the greedy init's tie-break: the lowest label index wins ties).
    let mut best = vec![f32::INFINITY; n_px];
    let mut arg = vec![u16::MAX; n_px];
    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + x as usize;
            for i in 0..n {
                let Some(c) = cost(x, y, i as u16)? else {
                    continue;
                };
                if c < best[idx] {
                    best[idx] = c;
                    arg[idx] = i as u16;
                }
            }
        }
    }

    // 2. Markers.
    let r = WATERSHED_MARKER_WINDOW_RADIUS as i64;
    let mut seeds: Vec<usize> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + x as usize;
            if best[idx] == f32::INFINITY {
                continue;
            }
            if !is_plateau_local_min(&best, w, h, x, y) {
                continue;
            }
            if !is_window_minimum(&best, w, h, x, y, r) {
                continue;
            }
            seeds.push(idx);
        }
    }

    // 3. Flood.
    for &idx in &seeds {
        labels[idx] = arg[idx];
    }
    if let Some(pins) = pins {
        debug_assert_eq!(pins.len(), n_px);
        for (idx, &p) in pins.iter().enumerate() {
            if p != 0 {
                labels[idx] = p - 1;
            }
        }
    }
    let mut heap: BinaryHeap<std::cmp::Reverse<(Cost, u64)>> = BinaryHeap::new();
    for &idx in &seeds {
        heap.push(std::cmp::Reverse((Cost(best[idx]), idx as u64)));
    }
    if let Some(pins) = pins {
        for (idx, &p) in pins.iter().enumerate() {
            if p != 0 {
                heap.push(std::cmp::Reverse((Cost(best[idx]), idx as u64)));
            }
        }
    }
    while let Some(std::cmp::Reverse((_, idx))) = heap.pop() {
        let idx = idx as usize;
        let lab = labels[idx];
        let x = (idx % w as usize) as u32;
        let y = (idx / w as usize) as u32;
        for (nx, ny) in neighbor4(x, y) {
            if nx >= w || ny >= h {
                continue;
            }
            let nb = (ny as usize) * (w as usize) + nx as usize;
            if labels[nb] != u16::MAX || best[nb] == f32::INFINITY {
                continue;
            }
            labels[nb] = lab;
            heap.push(std::cmp::Reverse((Cost(best[nb]), nb as u64)));
        }
    }

    // 4. Fallback: unreached covered pixels take the greedy argmin.
    for idx in 0..n_px {
        if labels[idx] == u16::MAX && best[idx] != f32::INFINITY {
            labels[idx] = arg[idx];
        }
    }
    Ok(())
}

fn neighbor4(x: u32, y: u32) -> [(u32, u32); 4] {
    [
        (x.wrapping_sub(1), y),
        (x + 1, y),
        (x, y.wrapping_sub(1)),
        (x, y + 1),
    ]
}

/// A pixel is a plateau-deduped local minimum of the 4-neighborhood: no
/// covered neighbor may be strictly lower, and no row-major-earlier neighbor
/// may be equal (that one is the flat region's marker instead).
fn is_plateau_local_min(best: &[f32], w: u32, h: u32, x: u32, y: u32) -> bool {
    let idx = (y as usize) * (w as usize) + x as usize;
    for (nx, ny) in neighbor4(x, y) {
        if nx >= w || ny >= h {
            continue;
        }
        let nb = (ny as usize) * (w as usize) + nx as usize;
        if best[nb] == f32::INFINITY {
            continue;
        }
        if best[nb] < best[idx] || (best[nb] == best[idx] && nb < idx) {
            return false;
        }
    }
    true
}

/// The pixel's cost is minimal over its `(2R+1)^2` window (window
/// prominence; see `WATERSHED_MARKER_WINDOW_RADIUS`).
fn is_window_minimum(best: &[f32], w: u32, h: u32, x: u32, y: u32, r: i64) -> bool {
    let idx = (y as usize) * (w as usize) + x as usize;
    for dy in -r..=r {
        for dx in -r..=r {
            let nx = x as i64 + dx;
            let ny = y as i64 + dy;
            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                continue;
            }
            let nb = (ny as usize) * (w as usize) + nx as usize;
            if best[nb] < best[idx] {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two-label cost closure: `cost0`/`cost1` per pixel.
    fn costs(
        w: u32,
        h: u32,
        cost0: impl Fn(u32, u32) -> f32,
        cost1: impl Fn(u32, u32) -> f32,
    ) -> impl Fn(u32, u32, u16) -> Result<Option<f32>, Error> {
        move |x, y, label| {
            debug_assert!(x < w && y < h);
            Ok(Some(match label {
                0 => cost0(x, y),
                1 => cost1(x, y),
                _ => unreachable!(),
            }))
        }
    }

    #[test]
    fn watershed_connects_what_greedy_fragments() {
        // Greedy: scattered deep-ish label-1 dips inside the label-0 plateau
        // fragment the labeling (per-pixel argmin claims them for label 1).
        // Watershed: each dip is not cost-minimal within its window (the
        // deeper arg-0 pixels win), so it is not a marker, and the flood
        // absorbs it into the connected label-0 basin — while the genuine
        // label-1 region on the right keeps its own connected basin.
        let (w, h) = (16u32, 8u32);
        // Position (x, y) flattened.
        let dips = [3usize * w as usize + 6, 5 * w as usize + 4]; // label-1 noise dots
        let wells = [3 * w as usize + 7, 5 * w as usize + 5]; // deeper arg-0 pixels
        let cost = costs(
            w,
            h,
            |x, y| {
                let i = (y * w + x) as usize;
                if wells.contains(&i) {
                    0.1
                } else {
                    1.0
                }
            },
            |x, y| {
                let i = (y * w + x) as usize;
                if dips.contains(&i) {
                    0.3 // deeper than the 1.0 plateau, shallower than the wells
                } else if x >= 12 {
                    0.2 // the real label-1 region
                } else {
                    2.0
                }
            },
        );

        // Greedy: the two dips come out as fragmented label-1 pixels.
        let mut greedy = vec![u16::MAX; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) as usize;
                greedy[idx] = if cost(x, y, 0).unwrap().unwrap() <= cost(x, y, 1).unwrap().unwrap()
                {
                    0
                } else {
                    1
                };
            }
        }
        for &d in &dips {
            assert_eq!(greedy[d], 1, "greedy must fragment the dip at {d}");
        }

        // Watershed: connected basins — the label-1 noise dots are absorbed
        // into the label-0 basin, and the surviving label-1 set is one
        // connected region on the right.
        let mut labels = vec![u16::MAX; (w * h) as usize];
        watershed_init(2, w, h, None, &mut labels, cost).unwrap();
        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) as usize;
                assert_ne!(labels[idx], u16::MAX, "fully covered field must be labeled");
            }
        }
        for &d in &dips {
            assert_eq!(labels[d], 0, "watershed must absorb the dip at {d}");
        }
        // The label-1 set must be 4-connected (one basin).
        let ones: Vec<usize> = (0..labels.len()).filter(|&i| labels[i] == 1).collect();
        assert!(!ones.is_empty(), "the real label-1 region must survive");
        let mut connected = std::collections::BTreeSet::new();
        connected.insert(ones[0]);
        loop {
            let before = connected.len();
            for &i in &ones {
                let x = (i % w as usize) as u32;
                let y = (i / w as usize) as u32;
                for (nx, ny) in neighbor4(x, y) {
                    if nx >= w || ny >= h {
                        continue;
                    }
                    let nb = (ny as usize) * (w as usize) + nx as usize;
                    if labels[nb] == 1 {
                        connected.insert(nb);
                    }
                }
            }
            if connected.len() == before {
                break;
            }
        }
        assert_eq!(
            connected.len(),
            ones.len(),
            "watershed label-1 set must be connected"
        );
    }

    #[test]
    fn watershed_is_deterministic() {
        let (w, h) = (24u32, 12u32);
        let cost = costs(
            w,
            h,
            |x, y| {
                // Smooth-ish deterministic pseudo-noise field.
                ((x as u64 * 31 + y as u64 * 17) % 23) as f32 * 0.1
            },
            |x, y| {
                if x >= 16 {
                    // A genuine label-1 region so both labels appear.
                    0.0
                } else {
                    let v = ((x as u64 * 13 + y as u64 * 5) % 19) as f32 * 0.1;
                    v + 0.5
                }
            },
        );
        let run = || {
            let mut labels = vec![u16::MAX; (w * h) as usize];
            watershed_init(2, w, h, None, &mut labels, &cost).unwrap();
            labels
        };
        let a = run();
        let b = run();
        assert_eq!(a, b);
        assert!(a.iter().all(|&l| l != u16::MAX));
        // Both labels present on this field.
        assert!(a.contains(&0));
        assert!(a.contains(&1));
    }

    #[test]
    fn watershed_seeds_pins_and_grows_them() {
        // Pinned pixels seed the flood with their pinned label. On a fully
        // tied field the wave moves in row-major order from the (0,0)
        // marker, so the label-1 pin sits at idx 1: it pops immediately
        // after the marker and its label visibly grows rightward.
        let (w, h) = (12u32, 6u32);
        let cost = costs(w, h, |_, _| 1.0, |_, _| 1.0);
        let mut pins = vec![0u16; (w * h) as usize];
        let pin_idx = 3usize * w as usize + 5;
        pins[pin_idx] = 1; // pinned to image 0
        let pin2_idx = 1usize;
        pins[pin2_idx] = 2; // pinned to image 1

        let mut labels = vec![u16::MAX; (w * h) as usize];
        watershed_init(2, w, h, Some(&pins), &mut labels, cost).unwrap();
        assert_eq!(labels[pin_idx], 0);
        assert_eq!(labels[pin2_idx], 1);
        // The flood grew: every pixel labeled, and the label-1 seed's right
        // neighbor carries label 1.
        assert!(labels.iter().all(|&l| l != u16::MAX));
        assert_eq!(labels[pin2_idx + 1], 1);
    }

    #[test]
    fn watershed_degenerates_to_greedy_on_monotone_fields() {
        // A strictly decreasing scalar field has no local minima, hence no
        // markers: the fallback must reproduce the greedy per-pixel argmin
        // exactly (all label 0 — label 1 is never the cheapest anywhere).
        let (w, h) = (10u32, 6u32);
        let cost = costs(w, h, |x, _| (w - 1 - x) as f32, |_, _| 1000.0);
        let mut labels = vec![u16::MAX; (w * h) as usize];
        watershed_init(2, w, h, None, &mut labels, cost).unwrap();
        for y in 0..h {
            for x in 0..w {
                assert_eq!(
                    labels[(y * w + x) as usize],
                    0,
                    "markerless field must fall back to greedy at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn watershed_labels_match_their_basin_minima() {
        // Two plain wells of opposite labels on a tied plateau: the markers
        // carry their argmin labels and the flood keeps the basins apart
        // along the middle.
        let (w, h) = (16u32, 4u32);
        let cost = costs(
            w,
            h,
            |x, _| if x < 3 { 0.0 } else { 1.0 },
            |x, _| if x >= 13 { 0.0 } else { 1.0 },
        );
        let mut labels = vec![u16::MAX; (w * h) as usize];
        watershed_init(2, w, h, None, &mut labels, cost).unwrap();
        assert_eq!(labels[0], 0);
        assert_eq!(labels[w as usize - 1], 1);
        // Deterministic split point, identical on every row.
        for y in 0..h {
            let row: Vec<u16> = (0..w).map(|x| labels[(y * w + x) as usize]).collect();
            assert_eq!(row, (0..w).map(|x| labels[x as usize]).collect::<Vec<_>>());
        }
    }
}
