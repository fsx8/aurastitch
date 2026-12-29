//! Automatic motion handling for seam finding.
//!
//! Per-pixel consensus can select a different exposure for the head, body and
//! shadow of one moving subject. Estimate connected disagreement at a coarse
//! scale and choose one covering exposure for the entire region instead.

use super::{
    box_blur_1ch, CapturePassBias, DeghostBias, DeghostGatherMaps, DeghostMode, DeghostParams,
};
use std::collections::VecDeque;

const MIN_VIEWS: usize = 3;
const LUMA_SPREAD: f32 = 0.13;
/// Disagreement in color alone that marks motion. A subject can match the
/// brightness of the ground behind it (a brown dog on dark sand) and still
/// differ clearly in hue.
const CHROMA_SPREAD: f32 = 0.15;
/// Keeps the noise of nearly black samples out of the chroma ratio.
const MIN_CHROMA_LEVEL: f32 = 0.15;
/// Growth of a region's motion evidence from which color may change its
/// outcome. A few extra cells reveal no new subject; they only move the region
/// border, which reshuffles the sources of a crowd that luma already found.
const MIN_COLOR_GAIN: f32 = 1.25;
const REGION_MARGIN: usize = 8;
pub(super) const SAMPLE_RADIUS: u32 = 3;
const MIN_SEED_PIXELS: usize = 6;

pub fn coherent_bias(
    maps: &DeghostGatherMaps,
    params: &DeghostParams,
    capture_passes: Option<&[u16]>,
    recover_uncovered: bool,
) -> Option<DeghostBias> {
    let w = maps.gw as usize;
    let h = maps.gh as usize;
    let n = maps.lumas.len();
    let len = w * h;
    if n < MIN_VIEWS || len == 0 {
        return None;
    }

    // Average the perceptual luma over a small neighborhood before comparing
    // exposures. Fine texture and sub-grid alignment error otherwise connect
    // unrelated regions across an entire textured scene.
    let smooth = |samples: &mut dyn Iterator<Item = f32>, vis: &[u8]| {
        let mut signal: Vec<f32> = samples.map(|v| v.max(0.0).sqrt()).collect();
        let mut coverage: Vec<f32> = vis.iter().map(|&v| f32::from(v != 0)).collect();
        box_blur_1ch(&mut signal, maps.gw, maps.gh, SAMPLE_RADIUS);
        box_blur_1ch(&mut coverage, maps.gw, maps.gh, SAMPLE_RADIUS);
        for (v, weight) in signal.iter_mut().zip(coverage) {
            *v = if weight >= 0.93 {
                *v / weight
            } else {
                f32::NAN
            };
        }
        signal
    };
    let smoothed: Vec<Vec<f32>> = maps
        .lumas
        .iter()
        .zip(&maps.vis)
        .map(|(lumas, vis)| smooth(&mut lumas.iter().copied(), vis))
        .collect();
    let recolored = chroma_disagreement(maps, smooth);
    let mut seeds = vec![false; len];
    let mut dev = vec![vec![0.0; len]; n];
    let mut sorted = Vec::with_capacity(n);
    for (p, seed) in seeds.iter_mut().enumerate() {
        sorted.clear();
        sorted.extend(smoothed.iter().map(|v| v[p]).filter(|v| v.is_finite()));
        if sorted.len() < MIN_VIEWS {
            continue;
        }
        sorted.sort_unstable_by(f32::total_cmp);
        let low = sorted[0];
        let high = sorted[sorted.len() - 1];
        *seed = high - low >= LUMA_SPREAD;
        if !*seed && !recolored.get(p).is_some_and(|&v| v) {
            continue;
        }
        let median = sorted[sorted.len() / 2];
        for (i, image_dev) in dev.iter_mut().enumerate() {
            if maps.vis[i][p] != 0 {
                image_dev[p] = (maps.lumas[i][p].max(0.0).sqrt() - median).abs();
            }
        }
    }

    let mut owners = region_owners(maps, &seeds, recover_uncovered);
    // Color evidence joins the parts of a subject that luma misses, but it
    // also widens the regions, and a wider one may fall apart where no source
    // spans it. Take its outcome only where color adds substantial evidence and
    // every subject that luma alone kept in one source still comes from one.
    if recolored.iter().any(|&v| v) {
        let combined: Vec<bool> = seeds.iter().zip(&recolored).map(|(a, b)| a | b).collect();
        let wider = region_owners(maps, &combined, recover_uncovered);
        for_each_region(&combined, w, h, REGION_MARGIN, |region, evidence| {
            let luma_evidence = region.iter().filter(|&&q| seeds[q]).count();
            if (evidence as f32) < luma_evidence as f32 * MIN_COLOR_GAIN {
                return;
            }
            let mut kept = std::collections::BTreeMap::new();
            let intact = region
                .iter()
                .filter(|&&q| seeds[q] && owners.group[q] != 0)
                .all(|&q| {
                    let label = wider.label[q];
                    label != u16::MAX && *kept.entry(owners.group[q]).or_insert(label) == label
                });
            if intact {
                for &q in region {
                    owners.label[q] = wider.label[q];
                }
            }
        });
    }
    let preferred_label = owners.label;
    let ghost: Vec<f32> = preferred_label
        .iter()
        .map(|&label| f32::from(label != u16::MAX))
        .collect();

    let capture_pass = capture_passes
        .filter(|passes| passes.len() == n && n < u16::MAX as usize)
        .and_then(|passes| {
            let preferred_donor = pass_donors(maps, &smoothed, passes);
            preferred_donor
                .iter()
                .any(|&label| label != u16::MAX)
                .then(|| CapturePassBias {
                    image_passes: passes.to_vec(),
                    preferred_donor,
                })
        });

    (capture_pass.is_some() || ghost.iter().any(|&v| v > 0.0)).then(|| DeghostBias {
        out_w: maps.out_w,
        out_h: maps.out_h,
        w: maps.gw,
        h: maps.gh,
        ghost,
        preferred_label,
        dev,
        params: DeghostParams {
            mode: DeghostMode::Hard,
            bias_weight: 32.0,
            ..params.clone()
        },
        capture_pass,
    })
}

/// Cells that at least [`MIN_VIEWS`] sources see and whose smoothed hue
/// differs between two of them. Brightness cancels out, so exposure and
/// vignetting residuals do not count as motion.
fn chroma_disagreement(
    maps: &DeghostGatherMaps,
    smooth: impl Fn(&mut dyn Iterator<Item = f32>, &[u8]) -> Vec<f32> + Sync,
) -> Vec<bool> {
    use rayon::prelude::*;
    let len = maps.gw as usize * maps.gh as usize;
    let hues: Vec<Vec<[f32; 2]>> = maps
        .rgb
        .par_iter()
        .zip(&maps.vis)
        .map(|(rgb, vis)| {
            // Without a hue a view does not take part, as if it saw nothing.
            let vis: Vec<u8> = rgb
                .iter()
                .zip(vis)
                .map(|(rgb, &vis)| if rgb[0].is_nan() { 0 } else { vis })
                .collect();
            let [r, g, b] = [0, 1, 2].map(|c| smooth(&mut rgb.iter().map(|v| v[c]), &vis));
            (0..len)
                .map(|p| {
                    let level = (r[p] + g[p] + b[p]).max(MIN_CHROMA_LEVEL);
                    [(r[p] - b[p]) / level, (2.0 * g[p] - r[p] - b[p]) / level]
                })
                .collect()
        })
        .collect();
    if hues.is_empty() {
        return Vec::new();
    }
    (0..len)
        .into_par_iter()
        .map(|p| {
            let mut views = 0;
            let mut low = [f32::INFINITY; 2];
            let mut high = [f32::NEG_INFINITY; 2];
            for hue in hues.iter().map(|h| h[p]).filter(|h| h[0].is_finite()) {
                views += 1;
                for c in 0..2 {
                    low[c] = low[c].min(hue[c]);
                    high[c] = high[c].max(hue[c]);
                }
            }
            views >= MIN_VIEWS && (high[0] - low[0]).hypot(high[1] - low[1]) >= CHROMA_SPREAD
        })
        .collect()
}

/// One source per moving subject.
struct RegionOwners {
    /// The source to use, or `u16::MAX`.
    label: Vec<u16>,
    /// Which subject a cell was decided with; 0 for none.
    group: Vec<u32>,
}

/// Connect nearby parts of the same moving object before selecting a source.
/// The margin also keeps feathering away from the disagreement.
fn region_owners(
    maps: &DeghostGatherMaps,
    seeds: &[bool],
    recover_uncovered: bool,
) -> RegionOwners {
    let (w, h) = (maps.gw as usize, maps.gh as usize);
    let len = seeds.len();
    let mut owners = RegionOwners {
        label: vec![u16::MAX; len],
        group: vec![0; len],
    };
    // Abstain when no source spans the region. Penalizing the other sources
    // in that case can push a seam straight through the subject.
    let donor = |region: &[usize]| {
        (0..maps.vis.len())
            .filter(|&i| region.iter().all(|&q| maps.vis[i][q] != 0))
            .max_by_key(|&i| {
                let visibility: usize = region.iter().map(|&q| usize::from(maps.vis[i][q])).sum();
                (visibility, std::cmp::Reverse(i))
            })
            .and_then(|i| u16::try_from(i).ok())
    };
    let mut groups = 0;
    let mut assign = |cells: &mut dyn Iterator<Item = usize>, label: u16| {
        groups += 1;
        for q in cells {
            owners.label[q] = label;
            owners.group[q] = groups;
        }
    };
    let mut rejected = recover_uncovered.then(|| vec![false; len]);
    for_each_region(seeds, w, h, REGION_MARGIN, |region, _seed_count| {
        if let Some(label) = donor(region) {
            assign(&mut region.iter().copied(), label);
        } else if let Some(rejected) = &mut rejected {
            for &q in region {
                rejected[q] = seeds[q];
            }
        }
    });
    if let Some(rejected) = rejected {
        // A wide border can connect unrelated foreground into a component
        // that no single source spans. Split only the rejected evidence at
        // a smaller margin and choose each group's donor there; then give
        // the group back its full margin wherever that donor sees it: the
        // narrow margin alone can cut through the fringe of a moving
        // subject. The full margin stays inside the rejected component, so
        // earlier assignments are untouched. A group's own narrow region
        // takes precedence over an earlier group's margin.
        let mut group = vec![false; len];
        let mut core = vec![false; len];
        for_each_region(&rejected, w, h, REGION_MARGIN / 2, |region, _seed_count| {
            let Some(label) = donor(region) else {
                return;
            };
            for &q in region {
                group[q] = rejected[q];
            }
            let full = dilate(&group, w, h, REGION_MARGIN);
            for &q in region {
                group[q] = false;
                core[q] = true;
            }
            let visible = &maps.vis[usize::from(label)];
            assign(
                &mut full
                    .iter()
                    .enumerate()
                    .filter(|&(q, &inside)| inside && visible[q] != 0 && !core[q])
                    .map(|(q, _)| q),
                label,
            );
            assign(&mut region.iter().copied(), label);
        });
    }
    owners
}

fn pass_donors(maps: &DeghostGatherMaps, smoothed: &[Vec<f32>], passes: &[u16]) -> Vec<u16> {
    let w = maps.gw as usize;
    let h = maps.gh as usize;
    let len = w * h;
    let count = passes
        .iter()
        .copied()
        .max()
        .map_or(0, |label| label as usize + 1);
    let mut donors = vec![u16::MAX; len];
    if count < 2 || count > passes.len() {
        return donors;
    }

    // Compare one interior sample per pass. A densely sampled sweep should
    // contribute coverage, without outvoting the other sweeps at each pixel.
    let mut views = vec![vec![u16::MAX; len]; count];
    for (i, &pass) in passes.iter().enumerate() {
        for (p, best) in views[pass as usize].iter_mut().enumerate() {
            if maps.vis[i][p] != 0
                && smoothed[i][p].is_finite()
                && (*best == u16::MAX || maps.vis[i][p] > maps.vis[*best as usize][p])
            {
                *best = i as u16;
            }
        }
    }
    let mut lows = vec![f32::INFINITY; len];
    let mut highs = vec![f32::NEG_INFINITY; len];
    for view in &views {
        for (p, &i) in view.iter().enumerate().filter(|&(_, &i)| i != u16::MAX) {
            let sample = smoothed[i as usize][p];
            lows[p] = lows[p].min(sample);
            highs[p] = highs[p].max(sample);
        }
    }
    let seeds: Vec<_> = lows
        .iter()
        .zip(&highs)
        .map(|(lo, hi)| hi - lo >= LUMA_SPREAD)
        .collect();
    for_each_region(&seeds, w, h, REGION_MARGIN, |region, seed_count| {
        let winner = views
            .iter()
            .enumerate()
            .map(|(index, view)| {
                let mut coverage = 0;
                let mut score = 0.0;
                for &q in region {
                    let i = view[q];
                    if !seeds[q] || i == u16::MAX {
                        continue;
                    }
                    coverage += 1;
                    // Favor the pass that sees the disagreement and its dark
                    // foreground inside a frame, over a pass that mostly sees sky.
                    let foreground = (highs[q] - smoothed[i as usize][q]).min(0.5);
                    let inset = f32::from(maps.vis[i as usize][q]) / 255.0;
                    score += 1.0 + foreground * (0.5 + 1.5 * inset);
                }
                (index, coverage, score)
            })
            .filter(|&(_, coverage, _)| coverage * 2 >= seed_count)
            .max_by(|a, b| a.2.total_cmp(&b.2).then_with(|| b.0.cmp(&a.0)));
        if let Some((pass, _, _)) = winner {
            for &q in region {
                donors[q] = views[pass][q];
            }
            super::handoff::refine(maps, smoothed, &views, pass, region, &mut donors);
            retain_foreground_at_source_edge(maps, region, passes, pass, &mut donors);
        }
    });
    donors
}

/// The blurred luma requires nearly complete coverage. At a source edge
/// that rejects a few rows of real samples, which can cut thin silhouettes
/// before their source runs out. Recover the visible part of the silhouette
/// where it connects directly to the selected pass. Leave graph-cut handoffs
/// and coverage decisions made farther inside the overlap alone.
fn retain_foreground_at_source_edge(
    maps: &DeghostGatherMaps,
    region: &[usize],
    passes: &[u16],
    pass: usize,
    donors: &mut [u16],
) {
    let (w, h) = (maps.gw as usize, maps.gh as usize);
    let mut frontier = Vec::new();
    for _ in 0..SAMPLE_RADIUS {
        for &p in region {
            if donors[p] != u16::MAX {
                continue;
            }
            let backdrop = passes
                .iter()
                .enumerate()
                .filter(|&(i, &label)| label as usize != pass && maps.vis[i][p] != 0)
                .max_by_key(|&(i, _)| maps.vis[i][p])
                .map_or(0.0, |(i, _)| maps.lumas[i][p]);
            if backdrop < 0.35 {
                continue;
            }
            let (x, y) = (p % w, p / w);
            let connected = (y.saturating_sub(1)..=(y + 1).min(h - 1))
                .flat_map(|row| {
                    (x.saturating_sub(1)..=(x + 1).min(w - 1)).map(move |col| row * w + col)
                })
                .filter_map(|q| {
                    let i = donors[q] as usize;
                    if passes.get(i).copied()? as usize != pass || maps.vis[i][p] == 0 {
                        return None;
                    }
                    let luma = maps.lumas[i][p];
                    (luma < 0.22 && maps.lumas[i][q] < 0.25 && backdrop - luma > 0.20).then_some(i)
                })
                .max_by_key(|&i| maps.vis[i][p]);
            if let Some(i) = connected {
                frontier.push((p, i as u16));
            }
        }
        if frontier.is_empty() {
            break;
        }
        for (p, label) in frontier.drain(..) {
            donors[p] = label;
        }
    }
}

fn for_each_region(
    seeds: &[bool],
    w: usize,
    h: usize,
    margin: usize,
    mut visit: impl FnMut(&[usize], usize),
) {
    let mut pending = dilate(seeds, w, h, margin);
    let mut queue = VecDeque::new();
    let mut region = Vec::new();
    for p in 0..pending.len() {
        if !pending[p] {
            continue;
        }
        pending[p] = false;
        queue.push_back(p);
        region.clear();
        let mut seed_count = 0;
        while let Some(q) = queue.pop_front() {
            region.push(q);
            seed_count += usize::from(seeds[q]);
            for next in adjacent(q, w, h) {
                if pending[next] {
                    pending[next] = false;
                    queue.push_back(next);
                }
            }
        }
        if seed_count >= MIN_SEED_PIXELS {
            visit(&region, seed_count);
        }
    }
}

fn adjacent(p: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let x = p % w;
    let y = p / w;
    [
        (x > 0).then(|| p - 1),
        (x + 1 < w).then(|| p + 1),
        (y > 0).then(|| p - w),
        (y + 1 < h).then(|| p + w),
    ]
    .into_iter()
    .flatten()
}

pub(super) fn dilate(src: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    let horizontal: Vec<bool> = (0..src.len())
        .map(|p| {
            let x = p % w;
            let start = p - x;
            src[start + x.saturating_sub(radius)..start + (x + radius + 1).min(w)]
                .iter()
                .any(|&v| v)
        })
        .collect();
    (0..src.len())
        .map(|p| {
            let x = p % w;
            let y = p / w;
            (y.saturating_sub(radius)..(y + radius + 1).min(h)).any(|y| horizontal[y * w + x])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_recovery_keeps_only_the_connected_covered_silhouette() {
        let (w, h) = (14, 7);
        let at = |x, y| y * w + x;
        let mut maps = DeghostGatherMaps {
            out_w: w as u32,
            out_h: h as u32,
            gw: w as u32,
            gh: h as u32,
            lumas: vec![vec![0.56; w * h]; 2],
            vis: vec![vec![120; w * h]; 2],
            rgb: Vec::new(),
        };
        let mut donors = vec![u16::MAX; w * h];
        for x in 3..=8 {
            maps.lumas[0][at(x, 3)] = 0.10;
        }
        maps.lumas[0][at(7, 1)] = 0.12;
        maps.vis[0][at(8, 3)] = 0;
        donors[at(4, 3)] = 0;
        donors[at(3, 3)] = 1;
        retain_foreground_at_source_edge(
            &maps,
            &(0..w * h).collect::<Vec<_>>(),
            &[0, 1],
            0,
            &mut donors,
        );
        for x in 4..=7 {
            assert_eq!(donors[at(x, 3)], 0);
        }
        assert_eq!(donors[at(3, 3)], 1);
        assert_eq!(donors[at(8, 3)], u16::MAX);
        assert_eq!(donors[at(7, 1)], u16::MAX);
        assert_eq!(donors[at(5, 2)], u16::MAX);
    }

    #[test]
    fn chooses_one_source_for_a_moving_objects_two_locations() {
        let (w, h) = (70, 50);
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.5; (w * h) as usize]; 3],
            vis: vec![vec![100; (w * h) as usize]; 3],
            rgb: Vec::new(),
        };
        for y in 15..24 {
            for x in 14..23 {
                maps.lumas[0][(y * w + x) as usize] = 0.08;
                maps.lumas[1][(y * w + x + 15) as usize] = 0.08;
            }
        }
        maps.vis[2].fill(0);
        assert!(coherent_bias(&maps, &DeghostParams::default(), None, false).is_none());
        maps.vis[2].fill(50);
        let bias = coherent_bias(&maps, &DeghostParams::default(), None, false).unwrap();
        assert_eq!(bias.preferred_label_at(18, 20), 0);
        assert_eq!(bias.preferred_label_at(33, 20), 0);
        assert_eq!(bias.preferred_label_at(69, 49), u16::MAX);
        maps.vis[0][(20 * w + 33) as usize] = 0;
        let bias = coherent_bias(&maps, &DeghostParams::default(), None, false).unwrap();
        assert_eq!(bias.preferred_label_at(18, 20), 1);
        assert_eq!(bias.preferred_label_at(33, 20), 1);
    }

    #[test]
    fn retries_disjoint_motion_when_the_wide_margin_has_no_donor() {
        let (w, h) = (90u32, 45u32);
        let len = (w * h) as usize;
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.6; len]; 6],
            vis: vec![vec![0; len]; 6],
            rgb: Vec::new(),
        };
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                for (i, vis) in maps.vis.iter_mut().enumerate() {
                    if (i < 3 && x <= 36) || (i >= 3 && x >= 34) {
                        vis[p] = 100;
                    }
                }
                if (16..27).contains(&y) {
                    if (19..28).contains(&x) {
                        maps.lumas[0][p] = 0.06;
                    }
                    if (42..51).contains(&x) {
                        maps.lumas[3][p] = 0.06;
                    }
                }
            }
        }
        let params = DeghostParams::default();
        assert!(coherent_bias(&maps, &params, None, false).is_none());
        let bias = coherent_bias(&maps, &params, None, true).unwrap();
        assert_eq!(bias.preferred_label_at(23, 21), 0);
        assert_eq!(bias.preferred_label_at(46, 21), 3);
        // Each object keeps the full margin where its donor is visible,
        // not only the narrow margin used to split the component: the
        // fringe of a moving subject stays with the subject's donor.
        assert_eq!(bias.preferred_label_at(12, 21), 0);
        assert_eq!(bias.preferred_label_at(38, 21), 3);
        // Overlapping margins: the group found later covers the earlier
        // group's margin, never its core.
        assert_eq!(bias.preferred_label_at(35, 21), 3);
        assert_eq!(bias.ghost_prob_at(70, 21), 0.0);
    }

    #[test]
    fn keeps_connected_foreground_from_two_sources_in_one_capture_pass() {
        let (w, h) = (80, 70);
        let len = (w * h) as usize;
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.6; len]; 4],
            vis: vec![vec![100; len]; 4],
            rgb: Vec::new(),
        };
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                if x >= 49 {
                    maps.vis[0][p] = 0;
                }
                if x < 32 {
                    maps.vis[1][p] = 0;
                }
                if (25..56).contains(&x) && (23..35).contains(&y) {
                    maps.lumas[0][p] = 0.04;
                    maps.lumas[1][p] = 0.04;
                }
            }
        }
        let params = DeghostParams {
            enabled: true,
            ..Default::default()
        };
        // Three-image consensus treats the majority background as the donor.
        let single = coherent_bias(&maps, &params, None, false).unwrap();
        assert_ne!(single.preferred_label_at(30, 29), 0);
        let passes = [0, 0, 1, 1];
        let bias = coherent_bias(&maps, &params, Some(&passes), false).unwrap();
        assert_eq!(bias.dev, single.dev);
        assert_eq!(bias.ghost, single.ghost);
        assert_eq!(bias.preferred_label, single.preferred_label);
        assert_eq!(bias.preferred_label_at(30, 29), 0);
        assert_eq!(bias.preferred_label_at(52, 29), 1);
        for i in [0, 1] {
            assert_eq!(bias.bias_cost(i, 40, 29), 0.0);
        }
        for i in [2, 3] {
            assert_eq!(
                bias.bias_cost(i, 40, 29),
                super::super::CAPTURE_PASS_PENALTY
            );
            assert_eq!(bias.bias_cost(i, 12, 65), 0.0);
        }
        maps.vis[0][(29 * w + 30) as usize] = 0;
        let bias = coherent_bias(&maps, &params, Some(&passes), false).unwrap();
        assert_ne!(bias.preferred_label_at(30, 29), 0);
    }

    /// The retry must only revisit regions the wide margin left without a
    /// donor. Where every region already has one, enabling it changes nothing.
    #[test]
    fn retry_leaves_regions_with_a_donor_untouched() {
        let (w, h) = (70, 50);
        let len = (w * h) as usize;
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.5; len]; 3],
            vis: vec![vec![100; len]; 3],
            rgb: Vec::new(),
        };
        // Two locations of one moving object, six pixels apart: the wide
        // margin joins them, and the third source spans the whole region.
        for y in 15..24 {
            for x in 14..23 {
                maps.lumas[0][(y * w + x) as usize] = 0.08;
                maps.lumas[1][(y * w + x + 15) as usize] = 0.08;
            }
        }
        let params = DeghostParams::default();
        let plain = coherent_bias(&maps, &params, None, false).unwrap();
        let retried = coherent_bias(&maps, &params, None, true).unwrap();
        assert!(plain.ghost.iter().any(|&g| g > 0.0));
        assert_eq!(plain.ghost, retried.ghost);
        assert_eq!(plain.preferred_label, retried.preferred_label);
        assert_eq!(plain.dev, retried.dev);
        assert!(plain.capture_pass.is_none() && retried.capture_pass.is_none());
    }

    /// A region that no source spans at either margin stays unowned. Ownership
    /// is never invented to fill it.
    #[test]
    fn region_without_a_donor_at_either_margin_stays_unowned() {
        let (w, h) = (90u32, 45u32);
        let len = (w * h) as usize;
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.6; len]; 6],
            vis: vec![vec![0; len]; 6],
            rgb: Vec::new(),
        };
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                for (i, vis) in maps.vis.iter_mut().enumerate() {
                    if (i < 3 && x <= 36) || (i >= 3 && x >= 34) {
                        vis[p] = 100;
                    }
                }
                // Unlike `retries_disjoint_motion_when_the_wide_margin_has_no_donor`,
                // the two locations stay joined at the narrow margin too.
                if (16..27).contains(&y) {
                    if (19..28).contains(&x) {
                        maps.lumas[0][p] = 0.06;
                    }
                    if (34..43).contains(&x) {
                        maps.lumas[3][p] = 0.06;
                    }
                }
            }
        }
        let params = DeghostParams::default();
        assert!(coherent_bias(&maps, &params, None, false).is_none());
        assert!(coherent_bias(&maps, &params, None, true).is_none());
    }

    /// Capture passes exist for the project, but nothing moved: no pass is
    /// preferred anywhere, so no source is penalized.
    #[test]
    fn passes_without_motion_prefer_no_donor() {
        let (w, h) = (80, 70);
        let len = (w * h) as usize;
        let maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.6; len]; 4],
            vis: vec![vec![100; len]; 4],
            rgb: Vec::new(),
        };
        let params = DeghostParams {
            enabled: true,
            ..Default::default()
        };
        assert!(coherent_bias(&maps, &params, Some(&[0, 0, 1, 1]), true).is_none());
        assert!(coherent_bias(&maps, &params, Some(&[0, 0, 1, 1]), false).is_none());
    }

    /// A pass preference is confined to the measured motion and its margin.
    #[test]
    fn pass_preference_stays_inside_the_measured_motion() {
        let (w, h) = (80, 70);
        let len = (w * h) as usize;
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.6; len]; 4],
            vis: vec![vec![100; len]; 4],
            rgb: Vec::new(),
        };
        // Motion in the middle of the frame, well away from every corner.
        for y in 28..42 {
            for x in 30..50 {
                maps.lumas[0][(y * w + x) as usize] = 0.04;
                maps.lumas[1][(y * w + x) as usize] = 0.04;
            }
        }
        let params = DeghostParams {
            enabled: true,
            ..Default::default()
        };
        let bias = coherent_bias(&maps, &params, Some(&[0, 0, 1, 1]), true).unwrap();
        let pass = bias
            .capture_pass
            .as_ref()
            .expect("the motion selects a pass");
        assert!(pass.preferred_donor[bias.idx(40, 35)] != u16::MAX);
        for (x, y) in [
            (2, 2),
            (40, 2),
            (77, 2),
            (2, 35),
            (77, 35),
            (2, 67),
            (40, 67),
            (77, 67),
        ] {
            assert_eq!(pass.preferred_donor[bias.idx(x, y)], u16::MAX, "({x}, {y})");
            assert_eq!(bias.bias_cost(2, x, y), 0.0, "({x}, {y})");
            assert_eq!(bias.bias_cost(3, x, y), 0.0, "({x}, {y})");
            assert_eq!(bias.ghost_prob_at(x, y), 0.0, "({x}, {y})");
        }
    }

    /// Gray ground and a brown subject of the same luminance.
    const GROUND: [f32; 3] = [0.2, 0.2, 0.2];
    const SUBJECT: [f32; 3] = [0.5, 0.129, 0.02];

    #[test]
    fn a_subject_as_bright_as_its_ground_is_found_by_color() {
        let (w, h) = (80, 70);
        let len = (w * h) as usize;
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.2; len]; 4],
            vis: vec![vec![100; len]; 4],
            rgb: vec![vec![GROUND; len]; 4],
        };
        for y in 25..45 {
            for x in 30..50 {
                maps.rgb[1][(y * w + x) as usize] = SUBJECT;
            }
        }
        let params = DeghostParams::default();
        let bias = coherent_bias(&maps, &params, None, true).unwrap();
        let owner = bias.preferred_label[bias.idx(40, 35)];
        assert_ne!(owner, u16::MAX);
        for (x, y) in [(28, 23), (51, 23), (28, 46), (51, 46)] {
            assert_eq!(bias.preferred_label[bias.idx(x, y)], owner, "({x}, {y})");
        }
        assert_eq!(bias.preferred_label[bias.idx(3, 3)], u16::MAX);

        // Exposure alone is not a color difference.
        maps.rgb[1] = vec![GROUND.map(|v| v * 0.7); len];
        assert!(coherent_bias(&maps, &params, None, true).is_none());
        maps.rgb.clear();
        assert!(coherent_bias(&maps, &params, None, true).is_none());
    }

    /// One frame blows the sky, two resolve its blue: white is no hue.
    #[test]
    fn blown_sky_beside_resolved_sky_is_not_motion() {
        let image = |rgb: [u8; 3]| {
            image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(400, 300, image::Rgb(rgb)))
        };
        let images = [
            image([255, 255, 255]),
            image([137, 208, 250]),
            image([137, 208, 250]),
        ];
        let camera = crate::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 300.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let gains = [0.6, 1.0, 1.0].map(|g| crate::photometric::exposure::ImageGain {
            gain_rgb: [g; 3],
            enabled: true,
            group_id: None,
        });
        let editor = crate::panorama::EditorState {
            output_width: 1600,
            output_height: 800,
            // The middle of what the frames cover.
            crop_rect: Some(crate::panorama::CropRect {
                x: 680,
                y: 320,
                width: 240,
                height: 160,
            }),
            ..Default::default()
        };
        let bias = super::super::compute_coherent_deghost_bias(
            &images,
            &vec![camera; 3],
            &editor,
            &Default::default(),
            &gains,
            None,
            &DeghostParams {
                enabled: true,
                ghost_res: 0.5,
                ..Default::default()
            },
            "z",
            crate::color::InputDecodePolicy::AssumeSRGB,
            None,
        )
        .unwrap();
        assert!(bias.is_none());
    }

    /// Color evidence next to a subject joins both into a region that no
    /// source spans. The subject must keep the source luma found for it.
    #[test]
    fn wider_color_evidence_does_not_break_up_a_subject() {
        let (w, h) = (90, 70);
        let len = (w * h) as usize;
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.2; len]; 6],
            vis: vec![vec![100; len]; 6],
            rgb: vec![vec![GROUND; len]; 6],
        };
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                for i in 0..3 {
                    maps.vis[i][p] = if x < 50 { 100 } else { 0 };
                    maps.vis[i + 3][p] = if x >= 28 { 100 } else { 0 };
                }
                if (28..42).contains(&y) && (14..26).contains(&x) {
                    maps.lumas[0][p] = 0.01;
                }
                if (28..42).contains(&y) && (32..75).contains(&x) {
                    maps.rgb[3][p] = SUBJECT;
                }
            }
        }
        let params = DeghostParams::default();
        let with_color = coherent_bias(&maps, &params, None, true).unwrap();
        maps.rgb.clear();
        let luma_only = coherent_bias(&maps, &params, None, true).unwrap();
        assert_ne!(luma_only.preferred_label[luma_only.idx(20, 35)], u16::MAX);
        assert_eq!(with_color.preferred_label, luma_only.preferred_label);
    }

    /// A little color next to a subject moves the region border out of the
    /// view of the source luma chose. That alone must not change the source.
    #[test]
    fn marginal_color_evidence_leaves_the_luma_outcome_alone() {
        let (w, h) = (90, 70);
        let len = (w * h) as usize;
        let mut maps = DeghostGatherMaps {
            out_w: w,
            out_h: h,
            gw: w,
            gh: h,
            lumas: vec![vec![0.2; len]; 6],
            vis: vec![vec![100; len]; 6],
            rgb: vec![vec![GROUND; len]; 6],
        };
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                for i in 0..3 {
                    maps.vis[i][p] = if x < 50 { 100 } else { 0 };
                    maps.vis[i + 3][p] = if x >= 28 { 100 } else { 0 };
                }
                if (15..50).contains(&y) && (34..43).contains(&x) {
                    maps.lumas[0][p] = 0.01;
                }
                if (30..36).contains(&y) && (45..48).contains(&x) {
                    maps.rgb[3][p] = SUBJECT;
                }
            }
        }
        let params = DeghostParams::default();
        let with_color = coherent_bias(&maps, &params, None, true).unwrap();
        maps.rgb.clear();
        let luma_only = coherent_bias(&maps, &params, None, true).unwrap();
        assert_ne!(luma_only.preferred_label[luma_only.idx(38, 35)], u16::MAX);
        assert_eq!(with_color.preferred_label, luma_only.preferred_label);
    }
}
