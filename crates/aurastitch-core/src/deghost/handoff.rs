//! Move a capture-pass handoff away from its projected frame boundary where
//! the overlapping passes have more compatible samples farther inside.

use super::DeghostGatherMaps;
use crate::seam::graphcut::GridGraph;
use std::collections::VecDeque;

const NO_DONOR: u16 = u16::MAX;
const FIXED: i64 = 1 << 32;
const QUANTIZATION: f32 = 64.0;
const MIN_EDGE_DISAGREEMENT: f32 = 0.16;

pub(super) fn refine(
    maps: &DeghostGatherMaps,
    smoothed: &[Vec<f32>],
    views: &[Vec<u16>],
    pass: usize,
    region: &[usize],
    donors: &mut [u16],
) {
    let stride = maps.gw as usize;
    let short_side = maps.gw.min(maps.gh) as f32;
    let radius = (0.18 * short_side).round() as u16 * 3;
    if radius < 9 {
        return;
    }
    let mut x_min = stride;
    let mut x_max = 0;
    let mut y_min = maps.gh as usize;
    let mut y_max = 0;
    for &p in region {
        x_min = x_min.min(p % stride);
        x_max = x_max.max(p % stride);
        y_min = y_min.min(p / stride);
        y_max = y_max.max(p / stride);
    }
    x_min = x_min.saturating_sub(1);
    y_min = y_min.saturating_sub(1);
    let w = (x_max + 2).min(stride) - x_min;
    let h = (y_max + 2).min(maps.gh as usize) - y_min;
    let cell = |p| (y_min + p / w) * stride + x_min + p % w;
    let mut owned = vec![false; w * h];
    for &p in region {
        owned[(p / stride - y_min) * w + p % stride - x_min] = views[pass][p] != NO_DONOR;
    }
    let alternatives: Vec<_> = (0..w * h)
        .map(|i| {
            let p = cell(i);
            views
                .iter()
                .enumerate()
                .filter_map(|(index, view)| {
                    (index != pass && view[p] != NO_DONOR).then_some(view[p])
                })
                .max_by_key(|&label| (maps.vis[label as usize][p], std::cmp::Reverse(label)))
                .unwrap_or(NO_DONOR)
        })
        .collect();
    let luma = |label: u16, p: usize| {
        maps.lumas
            .get(label as usize)
            .map_or(f32::NAN, |v| v[p].max(0.0).sqrt())
    };
    let main: Vec<_> = (0..w * h)
        .map(|i| luma(views[pass][cell(i)], cell(i)))
        .collect();
    let backdrop: Vec<_> = (0..w * h).map(|i| luma(alternatives[i], cell(i))).collect();
    // Exposure differences in two smooth sky samples can be blended.
    // Keep the full penalty where the cut may cross textured detail.
    let main_high = max_filter(&main, w, h, 2);
    let backdrop_high = max_filter(&backdrop, w, h, 2);
    let negate = |image: &[f32]| image.iter().map(|&v| -v).collect::<Vec<_>>();
    let main_low = max_filter(&negate(&main), w, h, 2);
    let backdrop_low = max_filter(&negate(&backdrop), w, h, 2);
    let smooth_sky = |i: usize| {
        main[i] > 0.46
            && backdrop[i] > 0.46
            && main_high[i] + main_low[i] < 0.09
            && backdrop_high[i] + backdrop_low[i] < 0.09
    };
    // Search only around visibly incompatible handoffs at the coverage
    // boundary. Extending the search along every source edge can move a
    // benign seam onto differently exposed ground or into the subject.
    // A nearby thick silhouette indicates that the clipped detail may be
    // part of a substantial limb. Only seed the additional setback where
    // several sampling windows separate it from that foreground.
    let foreground = foreground_cores(w, h, &main, &backdrop, &owned);
    let guarded = super::coherent::dilate(
        &foreground,
        w,
        h,
        4 * super::coherent::SAMPLE_RADIUS as usize,
    );
    let mut distance = vec![u16::MAX; w * h];
    let mut clipped_rim = vec![u16::MAX; w * h];
    for (i, d) in distance.iter_mut().enumerate() {
        let alt = alternatives[i];
        if !owned[i] || alt == NO_DONOR {
            continue;
        }
        let p = cell(i);
        let cropped_silhouette = !guarded[i]
            && main_high[i] - main[i] >= 0.14
            && backdrop[i] >= 0.46
            && backdrop[i] - main[i] >= 0.12;
        let disagreement = (smoothed[views[pass][p] as usize][p] - smoothed[alt as usize][p]).abs();
        if !cropped_silhouette && disagreement < MIN_EDGE_DISAGREEMENT {
            continue;
        }
        let uncovered = |j| views[pass][cell(j)] == NO_DONOR && alternatives[j] != NO_DONOR;
        let (x, y) = (i % w, i / w);
        if (x > 0 && uncovered(i - 1))
            || (x + 1 < w && uncovered(i + 1))
            || (y > 0 && uncovered(i - w))
            || (y + 1 < h && uncovered(i + w))
        {
            *d = 3;
            if cropped_silhouette {
                clipped_rim[i] = 0;
            }
        }
    }
    chamfer_distance(&mut distance, w, h);
    chamfer_distance(&mut clipped_rim, w, h);
    let can_move = |i: usize| owned[i] && alternatives[i] != NO_DONOR && distance[i] <= radius;
    if !(0..w * h).any(can_move) {
        return;
    }

    let boundary_cost: Vec<_> = alternatives
        .iter()
        .enumerate()
        .map(|(i, &alt)| {
            let p = cell(i);
            let main = views[pass][p];
            let disagreement = if main != NO_DONOR && alt != NO_DONOR {
                let (a, b) = (main as usize, alt as usize);
                let low_frequency = (smoothed[a][p] - smoothed[b][p]).abs();
                let detail =
                    (maps.lumas[a][p].max(0.0).sqrt() - maps.lumas[b][p].max(0.0).sqrt()).abs();
                if smooth_sky(i) {
                    (0.15 * low_frequency + 0.1 * detail).min(1.0)
                } else {
                    (0.7 * low_frequency + 0.3 * detail).min(1.0)
                }
            } else {
                0.27
            };
            ((3.0 + 600.0 * disagreement * disagreement) * QUANTIZATION).round() as i64
        })
        .collect();

    // The drift term scales with area, whereas seam cost scales with the
    // length of the cut. Reduce the per-cell drift on finer grids.
    let drift = 8.0 * (136.0 / short_side).min(2.0);
    let covered = |i| owned[i] || alternatives[i] != NO_DONOR;
    let weight = |a, b| {
        if covered(a) && covered(b) {
            boundary_cost[a] + boundary_cost[b]
        } else {
            0
        }
    };
    let fixed_terminal = |i: usize| {
        if owned[i] {
            FIXED
        } else if alternatives[i] != NO_DONOR {
            -FIXED
        } else {
            0
        }
    };
    let anchored = anchored_silhouettes(w, h, short_side, &main, &backdrop, &owned);
    let retain = |i| owned[i] && anchored[i];
    let mut switched = cut(w, h, weight, |i| {
        if can_move(i) && !retain(i) {
            let fraction = f32::from(distance[i]) / f32::from(radius);
            // Keep the graph cut from following a row of visibly cropped
            // silhouette simply because that is the shortest boundary.
            let setback = f32::from(clipped_rim[i]) / f32::from(radius / 2);
            let prefer_backdrop = if backdrop[i] >= 0.46 {
                5.0 * (1.0 - setback).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (QUANTIZATION * drift * (fraction.powf(1.4) - prefer_backdrop)).round() as i64
        } else {
            fixed_terminal(i)
        }
    });
    if (0..w * h).any(|i| owned[i] && switched[i]) {
        let fragments = Fragments {
            w,
            h,
            short_side,
            owned: &owned,
            switched: &switched,
            alternatives: &alternatives,
            main: &main,
            backdrop: &backdrop,
        }
        .find();
        if fragments.iter().any(|&label| label != NO_DONOR) {
            let mut halo: Vec<_> = fragments
                .iter()
                .map(|&label| if label == NO_DONOR { u16::MAX } else { 0 })
                .collect();
            chamfer_distance(&mut halo, w, h);
            let halo_radius = (short_side * 0.065).round().max(2.0) as u16 * 3;
            switched = cut(w, h, weight, |i| {
                if retain(i) {
                    FIXED
                } else if switched[i] || fragments[i] != NO_DONOR {
                    -FIXED
                } else if owned[i] && alternatives[i] != NO_DONOR && halo[i] <= halo_radius {
                    let fraction = f32::from(halo[i]) / f32::from(halo_radius);
                    (QUANTIZATION * drift * fraction.powi(2)).round() as i64
                } else {
                    fixed_terminal(i)
                }
            });
        }
    }
    for (i, switch) in switched.into_iter().enumerate() {
        if switch && owned[i] && alternatives[i] != NO_DONOR {
            donors[cell(i)] = alternatives[i];
        }
    }
}

/// Interior of a broad dark foreground against an unobstructed background.
fn foreground_cores(
    width: usize,
    height: usize,
    main: &[f32],
    backdrop: &[f32],
    owned: &[bool],
) -> Vec<bool> {
    let non_foreground: Vec<_> = (0..main.len())
        .map(|i| !(owned[i] && main[i] < 0.46 && backdrop[i] - main[i] >= 0.13))
        .collect();
    super::coherent::dilate(&non_foreground, width, height, 2)
        .into_iter()
        .map(|outside| !outside)
        .collect()
}

/// Retain thin foreground close to the edge of a competing pass when the
/// foreground continues into coverage that only the current pass can see.
/// In particular, replacing the overlapping part of a branch with sky would
/// leave the part beyond the edge floating. Use local contrast and a brighter
/// backdrop to distinguish the silhouette from dark clouds or ground.
fn anchored_silhouettes(
    width: usize,
    height: usize,
    short_side: f32,
    main: &[f32],
    backdrop: &[f32],
    owned: &[bool],
) -> Vec<bool> {
    let window = (short_side * 0.019).round().max(3.0) as usize;
    let envelope = max_filter(main, width, height, window);
    let silhouette: Vec<_> = (0..main.len())
        .map(|i| {
            owned[i]
                && envelope[i] > 0.42
                && envelope[i] - main[i] > 0.14
                && (!backdrop[i].is_finite() || backdrop[i] - main[i] > 0.05)
        })
        .collect();
    let neighbors = |i: usize| {
        let (x, y) = (i % width, i / width);
        (y.saturating_sub(1)..=(y + 1).min(height - 1)).flat_map(move |row| {
            (x.saturating_sub(1)..=(x + 1).min(width - 1)).map(move |col| row * width + col)
        })
    };
    let mut pending = VecDeque::new();
    let mut distance = vec![u16::MAX; main.len()];
    for (i, &present) in silhouette.iter().enumerate() {
        if present
            && !backdrop[i].is_finite()
            && neighbors(i)
                .filter(|&j| silhouette[j] && !backdrop[j].is_finite())
                .count()
                >= 4
        {
            distance[i] = 0;
            pending.push_back(i);
        }
    }
    let limit = (short_side * 0.054).round().max(2.0) as u16;
    while let Some(i) = pending.pop_front() {
        let next = distance[i] + 1;
        if next > limit {
            continue;
        }
        for j in neighbors(i) {
            if silhouette[j] && distance[j] == u16::MAX {
                distance[j] = next;
                pending.push_back(j);
            }
        }
    }
    let reached: Vec<_> = distance.iter().map(|&d| d <= limit).collect();
    super::coherent::dilate(&reached, width, height, 2)
}

fn cut(
    w: usize,
    h: usize,
    weight: impl Fn(usize, usize) -> i64,
    terminal: impl Fn(usize) -> i64,
) -> Vec<bool> {
    let mut graph = GridGraph::new(w as u32, h as u32);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            graph.set_terminal(x as u32, y as u32, terminal(i));
            if x + 1 < w {
                graph.set_edge_h(x as u32, y as u32, weight(i, i + 1));
            }
            if y + 1 < h {
                graph.set_edge_v(x as u32, y as u32, weight(i, i + w));
            }
        }
    }
    graph.min_cut()
}

struct Fragments<'a> {
    w: usize,
    h: usize,
    short_side: f32,
    owned: &'a [bool],
    switched: &'a [bool],
    alternatives: &'a [u16],
    main: &'a [f32],
    backdrop: &'a [f32],
}

impl Fragments<'_> {
    fn find(&self) -> Vec<u16> {
        let Self { w, h, .. } = *self;
        let window = (self.short_side * 0.015).round().max(2.0) as usize;
        let envelope = max_filter(self.main, w, h, window);
        // A local shadow alone does not establish a fragment. Require a
        // bright replacement at the same position, or shaded ground and
        // clouds can connect unrelated branches in the foreground mask.
        let dark: Vec<_> = self
            .main
            .iter()
            .zip(envelope)
            .zip(self.backdrop)
            .map(|((&v, high), &backdrop)| {
                high - v >= 0.105 && backdrop >= 0.37 && backdrop - v >= 0.06
            })
            .collect();
        let removed: Vec<_> = (0..w * h)
            .map(|i| self.owned[i] && self.switched[i] && dark[i])
            .collect();
        let near_removed = super::coherent::dilate(&removed, w, h, window);
        let mut pending: Vec<_> = (0..w * h)
            .map(|i| self.owned[i] && !self.switched[i] && dark[i])
            .collect();
        let max_extent = (self.short_side * 0.19).round() as usize;
        let min_pixels = (w as f32 * h as f32 * 0.000045).round().max(4.0) as usize;
        let mut replacements = vec![NO_DONOR; w * h];
        let mut queue = VecDeque::new();
        let mut component = Vec::new();
        for start in 0..pending.len() {
            if !pending[start] {
                continue;
            }
            pending[start] = false;
            queue.push_back(start);
            component.clear();
            let (mut left, mut right, mut top, mut bottom) = (w, 0, h, 0);
            let mut meets_cut = false;
            while let Some(i) = queue.pop_front() {
                component.push(i);
                let (x, y) = (i % w, i / w);
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
                bottom = bottom.max(y);
                meets_cut |= near_removed[i];
                for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        let q = yy * w + xx;
                        if pending[q] {
                            pending[q] = false;
                            queue.push_back(q);
                        }
                    }
                }
            }
            if !meets_cut
                || component.len() < min_pixels
                || (right - left).max(bottom - top) > max_extent
            {
                continue;
            }
            let donor = self.alternatives[start];
            // Keep branches that extend into single-pass coverage or attach
            // to the main canopy. Only remove fragments with one continuous,
            // sufficiently brighter backdrop. The margin can end at the
            // backdrop's coverage edge.
            let rim = |i: usize| {
                let (x, y) = (i % w, i / w);
                (y.saturating_sub(1)..=(y + 1).min(h - 1)).flat_map(move |yy| {
                    (x.saturating_sub(1)..=(x + 1).min(w - 1)).map(move |xx| yy * w + xx)
                })
            };
            if donor == NO_DONOR || !component.iter().all(|&q| self.alternatives[q] == donor) {
                continue;
            }
            let difference = component
                .iter()
                .map(|&i| self.backdrop[i] - self.main[i])
                .sum::<f32>()
                / component.len() as f32;
            if difference < 0.12 {
                continue;
            }
            for q in component.iter().copied().flat_map(rim) {
                if self.owned[q] && self.alternatives[q] == donor {
                    replacements[q] = donor;
                }
            }
        }
        replacements
    }
}

fn max_filter(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let horizontal: Vec<_> = (0..src.len())
        .map(|i| {
            let x = i % w;
            let row = i - x;
            src[row + x.saturating_sub(radius)..row + (x + radius + 1).min(w)]
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max)
        })
        .collect();
    (0..src.len())
        .map(|i| {
            let (x, y) = (i % w, i / w);
            (y.saturating_sub(radius)..(y + radius + 1).min(h))
                .map(|yy| horizontal[yy * w + x])
                .fold(f32::NEG_INFINITY, f32::max)
        })
        .collect()
}

// Two raster passes give a 3-4 chamfer distance (orthogonal and diagonal
// steps respectively), in thirds of a sample at the handoff grid scale.
fn chamfer_distance(distance: &mut [u16], width: usize, height: usize) {
    for y in 0..height {
        for x in 0..width {
            let p = y * width + x;
            let mut value = distance[p];
            if x > 0 {
                value = value.min(distance[p - 1].saturating_add(3));
            }
            if y > 0 {
                value = value.min(distance[p - width].saturating_add(3));
                if x > 0 {
                    value = value.min(distance[p - width - 1].saturating_add(4));
                }
                if x + 1 < width {
                    value = value.min(distance[p - width + 1].saturating_add(4));
                }
            }
            distance[p] = value;
        }
    }
    for y in (0..height).rev() {
        for x in (0..width).rev() {
            let p = y * width + x;
            let mut value = distance[p];
            if x + 1 < width {
                value = value.min(distance[p + 1].saturating_add(3));
            }
            if y + 1 < height {
                value = value.min(distance[p + width].saturating_add(3));
                if x > 0 {
                    value = value.min(distance[p + width - 1].saturating_add(4));
                }
                if x + 1 < width {
                    value = value.min(distance[p + width + 1].saturating_add(4));
                }
            }
            distance[p] = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_silhouette_that_crosses_the_backdrops_coverage_edge() {
        let (w, h) = (120, 100);
        let mut main = vec![0.81; w * h];
        let mut backdrop = vec![0.75; w * h];
        let owned = vec![true; w * h];
        let at = |x, y| y * w + x;
        for y in 0..h {
            for x in 72..w {
                backdrop[at(x, y)] = f32::NAN;
            }
        }
        // The primary pass is the only view past the right-hand edge.
        for y in 32..35 {
            main[at(66, y)..at(79, y)].fill(0.17);
        }
        // A second twig entirely inside the overlap can be replaced whole.
        for y in 54..57 {
            main[at(61, y)..at(70, y)].fill(0.17);
        }
        // A broad shadow by itself provides no silhouette anchor.
        for y in 72..90 {
            main[at(58, y)..at(82, y)].fill(0.6);
        }
        let kept = anchored_silhouettes(w, h, h as f32, &main, &backdrop, &owned);
        assert!(kept[at(68, 33)]);
        assert!(kept[at(72, 33)]);
        assert!(!kept[at(64, 55)]);
        assert!(!kept[at(71, 80)]);
        assert!(!kept[at(15, 32)]);
    }

    #[test]
    fn detached_fragment_requires_a_complete_backdrop_and_does_not_claim_the_core() {
        let (w, h) = (96, 80);
        let mut main = vec![0.75; w * h];
        let backdrop = vec![0.75; w * h];
        let owned = vec![true; w * h];
        let mut switched = vec![false; w * h];
        let mut alternatives = vec![1; w * h];
        let cell = |x, y| y * w + x;
        for y in 24..48 {
            for x in 15..36 {
                main[cell(x, y)] = 0.15;
            }
        }
        for y in 29..36 {
            for x in [22, 51, 72] {
                for dx in 0..3 {
                    main[cell(x + dx, y)] = 0.15;
                    switched[cell(x + dx, y)] = y <= 31;
                }
            }
        }
        alternatives[cell(54, 35)] = NO_DONOR; // outside the complete fragment
        alternatives[cell(74, 35)] = NO_DONOR; // inside the partially covered fragment
        let repaired = Fragments {
            w,
            h,
            short_side: h as f32,
            owned: &owned,
            switched: &switched,
            alternatives: &alternatives,
            main: &main,
            backdrop: &backdrop,
        }
        .find();
        assert_eq!(repaired[cell(52, 34)], 1);
        assert_eq!(repaired[cell(54, 35)], NO_DONOR);
        assert_eq!(repaired[cell(73, 34)], NO_DONOR);
        assert_eq!(repaired[cell(22, 34)], NO_DONOR);
    }

    #[test]
    fn seeks_agreement_in_overlap_and_keeps_the_interior_foreground() {
        let (w, h) = (64, 48);
        let len = w * h;
        let mut views = vec![vec![0; len], vec![1; len]];
        let mut smoothed = vec![vec![0.8f32; len]; 2];
        let mut vis = vec![vec![100; len]; 2];
        let mut region = Vec::new();
        let mut donors = vec![NO_DONOR; len];
        for p in 0..len {
            let x = p % w;
            if x < 16 {
                views[0][p] = NO_DONOR;
                vis[0][p] = 0;
            } else {
                region.push(p);
                donors[p] = 0;
            }
            if x >= 44 {
                views[1][p] = NO_DONOR;
                vis[1][p] = 0;
            }
            // The original handoff would cut over the dark protrusion at the
            // source edge. Both passes agree in the gap before the core.
            if (16..21).contains(&x) || (34..40).contains(&x) {
                smoothed[0][p] = 0.12;
            }
        }
        let maps = DeghostGatherMaps {
            out_w: w as u32,
            out_h: h as u32,
            gw: w as u32,
            gh: h as u32,
            lumas: smoothed
                .iter()
                .map(|v| v.iter().map(|x| x * x).collect())
                .collect(),
            vis,
            rgb: Vec::new(),
        };
        refine(&maps, &smoothed, &views, 0, &region, &mut donors);
        let middle = &donors[24 * w..25 * w];
        assert_eq!(middle[14], NO_DONOR);
        assert_eq!(middle[18], 1);
        assert_eq!(middle[36], 0);
        assert_eq!(middle[47], 0);

        // Ending the disagreement region inside two fully overlapping
        // sources does not create an artificial coverage boundary.
        views[0].fill(0);
        for &p in &region {
            donors[p] = 0;
        }
        refine(&maps, &smoothed, &views, 0, &region, &mut donors);
        assert!(region.iter().all(|&p| donors[p] == 0));
    }

    #[test]
    fn moves_a_cut_off_a_thin_crop_edge_even_if_smoothed_sky_almost_agrees() {
        let (w, h) = (64, 80);
        let len = w * h;
        let mut views = vec![vec![0; len], vec![1; len]];
        let smoothed = vec![vec![0.58f32; len], vec![0.72f32; len]];
        let mut lumas: Vec<Vec<_>> = smoothed
            .iter()
            .map(|v| v.iter().map(|x| x * x).collect())
            .collect();
        let mut vis = vec![vec![100; len]; 2];
        let mut region = Vec::new();
        let mut donors = vec![NO_DONOR; len];
        for (p, donor) in donors.iter_mut().enumerate() {
            let (x, y) = (p % w, p / w);
            if x < 16 {
                views[0][p] = NO_DONOR;
                vis[0][p] = 0;
            } else {
                region.push(p);
                *donor = 0;
            }
            if x >= 44 {
                views[1][p] = NO_DONOR;
                vis[1][p] = 0;
            }
            if (x == 16 && (13..35).contains(&y))
                || ((16..27).contains(&x) && (59..74).contains(&y))
            {
                lumas[0][p] = 0.15f32.powi(2);
            }
        }
        let maps = DeghostGatherMaps {
            out_w: w as u32,
            out_h: h as u32,
            gw: w as u32,
            gh: h as u32,
            lumas,
            vis,
            rgb: Vec::new(),
        };
        refine(&maps, &smoothed, &views, 0, &region, &mut donors);
        assert_eq!(donors[24 * w + 16], 1);
        assert_eq!(donors[59 * w + 16], 0);
        assert_eq!(donors[66 * w + 21], 0);
        assert_eq!(donors[24 * w + 47], 0);
        assert_eq!(donors[14], NO_DONOR);
    }
}
