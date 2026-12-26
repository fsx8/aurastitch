use std::collections::BTreeMap;

pub const SMALL_REGION_THRESHOLD: u32 = 100;
pub const MORPHOLOGICAL_KERNEL_SIZE: u32 = 5;

/// 4-neighbours in the fixed order left, right, up, down (no allocation).
fn neighbors4(w: u32, h: u32, x: u32, y: u32) -> impl Iterator<Item = (u32, u32)> {
    [
        (x > 0, x.wrapping_sub(1), y),
        (x + 1 < w, x + 1, y),
        (y > 0, x, y.wrapping_sub(1)),
        (y + 1 < h, x, y + 1),
    ]
    .into_iter()
    .filter(|&(ok, _, _)| ok)
    .map(|(_, nx, ny)| (nx, ny))
}

/// Cleanup pass 1: dissolve connected regions smaller than `threshold` into
/// their most frequent boundary label.
///
/// `pins` (seam-editing E1; `None` = unconstrained) freezes constrained
/// pixels: they are never rewritten, so a user's small painted stroke cannot
/// be "cleaned away". A pinned pixel still participates in its label's region
/// flood fill and in boundary counting (routing *to* a pin stays possible);
/// only writes at pinned sites are suppressed. With `None` (or an all-zero
/// field) the behavior is byte-identical to the pre-constraint pass.
pub fn reassign_small_regions(
    labels: &mut [u16],
    w: u32,
    h: u32,
    threshold: u32,
    pins: Option<&[u16]>,
) {
    if w == 0 || h == 0 {
        return;
    }
    let frozen = |i: usize| -> bool { pins.is_some_and(|p| p[i] != 0) };
    let mut visited = vec![false; labels.len()];
    let idx = |x: u32, y: u32| -> usize { (y as usize) * (w as usize) + (x as usize) };

    // 2026-12-08 seam-speed work: the flood-fill buffers are reused across
    // seeds, and a region's pixel list is kept only while it is still below
    // `threshold` (a larger region is never rewritten, so its list was
    // unused). Fill order, counts and writes are unchanged — byte-identical.
    let mut stack: Vec<(u32, u32)> = Vec::new();
    let mut region: Vec<(u32, u32)> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i0 = idx(x, y);
            if visited[i0] {
                continue;
            }
            visited[i0] = true;
            let lab = labels[i0];
            if lab == u16::MAX {
                continue;
            }

            stack.clear();
            stack.push((x, y));
            region.clear();
            let mut region_len: u64 = 0;
            while let Some((cx, cy)) = stack.pop() {
                if region_len < u64::from(threshold) {
                    region.push((cx, cy));
                }
                region_len += 1;
                for (nx, ny) in neighbors4(w, h, cx, cy) {
                    let ii = idx(nx, ny);
                    if visited[ii] {
                        continue;
                    }
                    if labels[ii] == lab {
                        visited[ii] = true;
                        stack.push((nx, ny));
                    }
                }
            }

            if region_len >= u64::from(threshold) {
                continue;
            }

            // Count labels on the region boundary.
            let mut counts: BTreeMap<u16, u32> = BTreeMap::new();
            for (cx, cy) in &region {
                for (nx, ny) in neighbors4(w, h, *cx, *cy) {
                    let nlab = labels[idx(nx, ny)];
                    if nlab != lab && nlab != u16::MAX {
                        *counts.entry(nlab).or_default() += 1;
                    }
                }
            }
            let best = counts
                .into_iter()
                .max_by(|(la, ca), (lb, cb)| ca.cmp(cb).then_with(|| lb.cmp(la)))
                .map(|(l, _)| l);
            if let Some(new_label) = best {
                for &(cx, cy) in &region {
                    let i = idx(cx, cy);
                    if frozen(i) {
                        continue;
                    }
                    labels[i] = new_label;
                }
            }
        }
    }
}

/// Cleanup pass 2: majority filter over a `(2r+1)^2` box.
///
/// `pins` (seam-editing E1; `None` = unconstrained) freezes constrained
/// pixels: the filter never writes them (their own site is excluded from
/// rewriting), while they still contribute their label to the neighborhood
/// counts of other sites. With `None` (or an all-zero field) the behavior is
/// byte-identical to the pre-constraint pass.
pub fn majority_filter(labels: &mut [u16], w: u32, h: u32, kernel: u32, pins: Option<&[u16]>) {
    if w == 0 || h == 0 {
        return;
    }
    let frozen = |i: usize| -> bool { pins.is_some_and(|p| p[i] != 0) };
    let k = kernel.max(1);
    let r = (k / 2) as i32;
    let idx = |x: u32, y: u32| -> usize { (y as usize) * (w as usize) + (x as usize) };

    // 2026-12-08 seam-speed work: rows are independent (they read the
    // input labels and write only their own output row), so they run on the
    // rayon pool; the per-site count uses a small linear-scan list instead
    // of a BTreeMap. Same winner rule: highest count, ties to the smallest
    // label — byte-identical.
    use rayon::prelude::*;
    let src: &[u16] = labels;
    let mut out = labels.to_vec();
    // 2026-12-10: the clamped window holds exactly the labels of the
    // clipped window, so where all its real labels are one label the
    // winner is that label, and a window without real labels leaves the
    // pixel unchanged. Separable min/max of the real labels settle those
    // pixels (most of the canvas, away from seams); only mixed windows count.
    let wu = w as usize;
    out.par_chunks_mut(wu).enumerate().for_each(|(y, out_row)| {
        let (y0, y1) = (
            y.saturating_sub(r as usize),
            (y + r as usize).min(h as usize - 1),
        );
        let mut vmin = vec![u16::MAX; wu];
        let mut vmax = vec![0u16; wu];
        for yy in y0..=y1 {
            for (x, &l) in src[yy * wu..(yy + 1) * wu].iter().enumerate() {
                if l != u16::MAX {
                    vmin[x] = vmin[x].min(l);
                    vmax[x] = vmax[x].max(l);
                }
            }
        }
        let y = y as i32;
        let mut counts: Vec<(u16, u32)> = Vec::new();
        for x in 0..w as i32 {
            let i = idx(x as u32, y as u32);
            if frozen(i) {
                continue;
            }
            let (x0, x1) = ((x - r).max(0) as usize, ((x + r) as usize).min(wu - 1));
            let (mut mn, mut mx) = (u16::MAX, 0u16);
            for xx in x0..=x1 {
                mn = mn.min(vmin[xx]);
                mx = mx.max(vmax[xx]);
            }
            if mn == u16::MAX {
                // No real label in the window: unchanged.
                continue;
            }
            if mn == mx {
                out_row[x as usize] = mn;
                continue;
            }
            counts.clear();
            for dy in -r..=r {
                let yy = (y + dy).clamp(0, (h as i32) - 1) as u32;
                for dx in -r..=r {
                    let xx = (x + dx).clamp(0, (w as i32) - 1) as u32;
                    let l = src[idx(xx, yy)];
                    if l == u16::MAX {
                        continue;
                    }
                    match counts.iter_mut().find(|(cl, _)| *cl == l) {
                        Some((_, c)) => *c += 1,
                        None => counts.push((l, 1)),
                    }
                }
            }
            let mut best: Option<(u16, u32)> = None;
            for &(l, c) in &counts {
                if best.is_none_or(|(bl, bc)| c > bc || (c == bc && l < bl)) {
                    best = Some((l, c));
                }
            }
            if let Some((l, _)) = best {
                out_row[x as usize] = l;
            }
        }
    });
    labels.copy_from_slice(&out);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pre-2026-12-08 implementation, verbatim (BTreeMap counts,
    /// sequential rows): the rewrite must match it exactly.
    fn reference_majority_filter(
        labels: &mut [u16],
        w: u32,
        h: u32,
        kernel: u32,
        pins: Option<&[u16]>,
    ) {
        let frozen = |i: usize| -> bool { pins.is_some_and(|p| p[i] != 0) };
        let k = kernel.max(1);
        let r = (k / 2) as i32;
        let idx = |x: u32, y: u32| -> usize { (y as usize) * (w as usize) + (x as usize) };
        let mut out = labels.to_vec();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let i = idx(x as u32, y as u32);
                if frozen(i) {
                    continue;
                }
                let mut counts: BTreeMap<u16, u32> = BTreeMap::new();
                for dy in -r..=r {
                    for dx in -r..=r {
                        let xx = (x + dx).clamp(0, (w as i32) - 1) as u32;
                        let yy = (y + dy).clamp(0, (h as i32) - 1) as u32;
                        let l = labels[idx(xx, yy)];
                        if l != u16::MAX {
                            *counts.entry(l).or_default() += 1;
                        }
                    }
                }
                if counts.is_empty() {
                    continue;
                }
                let best = counts
                    .into_iter()
                    .max_by(|(la, ca), (lb, cb)| ca.cmp(cb).then_with(|| lb.cmp(la)))
                    .map(|(l, _)| l)
                    .unwrap();
                out[i] = best;
            }
        }
        labels.copy_from_slice(&out);
    }

    #[test]
    fn majority_filter_matches_the_reference_implementation() {
        let mut state = 0x5EED_u64;
        let mut next = |m: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % m
        };
        for &(w, h) in &[(1u32, 1u32), (7, 5), (31, 17), (64, 9)] {
            for kernel in [1u32, 3, 5, 6] {
                for labels_n in [2u64, 4, 9] {
                    let labels: Vec<u16> = (0..w * h)
                        .map(|_| match next(labels_n + 1) {
                            v if v == labels_n => u16::MAX,
                            v => v as u16,
                        })
                        .collect();
                    let pins: Vec<u16> = (0..w * h).map(|_| u16::from(next(7) == 0)).collect();
                    for pin_field in [None, Some(pins.as_slice())] {
                        let mut got = labels.clone();
                        let mut want = labels.clone();
                        majority_filter(&mut got, w, h, kernel, pin_field);
                        reference_majority_filter(&mut want, w, h, kernel, pin_field);
                        assert_eq!(got, want, "{w}x{h} kernel {kernel} labels {labels_n}");
                    }
                }
            }
        }
    }

    /// The pre-2026-12-08 small-region pass, verbatim (allocating
    /// neighbour lists, a fresh pixel list per region): the rewrite must
    /// match it exactly.
    fn reference_reassign_small_regions(
        labels: &mut [u16],
        w: u32,
        h: u32,
        threshold: u32,
        pins: Option<&[u16]>,
    ) {
        fn nb(w: u32, h: u32, x: u32, y: u32) -> Vec<(u32, u32)> {
            let mut n = Vec::with_capacity(4);
            if x > 0 {
                n.push((x - 1, y));
            }
            if x + 1 < w {
                n.push((x + 1, y));
            }
            if y > 0 {
                n.push((x, y - 1));
            }
            if y + 1 < h {
                n.push((x, y + 1));
            }
            n
        }
        let frozen = |i: usize| -> bool { pins.is_some_and(|p| p[i] != 0) };
        let mut visited = vec![false; labels.len()];
        let idx = |x: u32, y: u32| -> usize { (y as usize) * (w as usize) + (x as usize) };
        for y in 0..h {
            for x in 0..w {
                let i0 = idx(x, y);
                if visited[i0] {
                    continue;
                }
                visited[i0] = true;
                let lab = labels[i0];
                if lab == u16::MAX {
                    continue;
                }
                let mut stack = vec![(x, y)];
                let mut region = Vec::new();
                while let Some((cx, cy)) = stack.pop() {
                    region.push((cx, cy));
                    for (nx, ny) in nb(w, h, cx, cy) {
                        let ii = idx(nx, ny);
                        if visited[ii] {
                            continue;
                        }
                        if labels[ii] == lab {
                            visited[ii] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
                if (region.len() as u32) >= threshold {
                    continue;
                }
                let mut counts: BTreeMap<u16, u32> = BTreeMap::new();
                for (cx, cy) in &region {
                    for (nx, ny) in nb(w, h, *cx, *cy) {
                        let nlab = labels[idx(nx, ny)];
                        if nlab != lab && nlab != u16::MAX {
                            *counts.entry(nlab).or_default() += 1;
                        }
                    }
                }
                let best = counts
                    .into_iter()
                    .max_by(|(la, ca), (lb, cb)| ca.cmp(cb).then_with(|| lb.cmp(la)))
                    .map(|(l, _)| l);
                if let Some(new_label) = best {
                    for (cx, cy) in region {
                        let i = idx(cx, cy);
                        if !frozen(i) {
                            labels[i] = new_label;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn small_region_reassignment_matches_the_reference_implementation() {
        let mut state = 0xA11CE_u64;
        let mut next = |m: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % m
        };
        for &(w, h) in &[(1u32, 1u32), (2, 9), (13, 11), (40, 23), (64, 64)] {
            for threshold in [0u32, 1, 2, 5, 17, 100] {
                for labels_n in [2u64, 3, 6] {
                    // Blocky labels so regions of many sizes occur.
                    let block = 1 + next(4) as u32;
                    let block_labels: Vec<u16> = (0..(w / block + 1) * (h / block + 1))
                        .map(|_| match next(labels_n + 1) {
                            v if v == labels_n => u16::MAX,
                            v => v as u16,
                        })
                        .collect();
                    let labels: Vec<u16> = (0..w * h)
                        .map(|i| {
                            let (x, y) = (i % w, i / w);
                            if next(9) == 0 {
                                next(labels_n) as u16
                            } else {
                                block_labels[((y / block) * (w / block + 1) + x / block) as usize]
                            }
                        })
                        .collect();
                    let pins: Vec<u16> = (0..w * h).map(|_| u16::from(next(11) == 0)).collect();
                    for pin_field in [None, Some(pins.as_slice())] {
                        let mut got = labels.clone();
                        let mut want = labels.clone();
                        reassign_small_regions(&mut got, w, h, threshold, pin_field);
                        reference_reassign_small_regions(&mut want, w, h, threshold, pin_field);
                        assert_eq!(got, want, "{w}x{h} threshold {threshold} labels {labels_n}");
                    }
                }
            }
        }
    }

    #[test]
    fn small_region_reassignment_removes_tiny_islands() {
        // 5x5: label 1 everywhere, with a 1-pixel island of label 2.
        let w = 5;
        let h = 5;
        let mut labels = vec![1u16; w * h];
        labels[2 * w + 2] = 2;
        reassign_small_regions(&mut labels, w as u32, h as u32, 2, None);
        assert!(labels.iter().all(|&l| l == 1));
    }

    #[test]
    fn majority_filter_smooths_single_pixel_noise() {
        let w = 7;
        let h = 7;
        let mut labels = vec![1u16; w * h];
        labels[3 * w + 3] = 2;
        majority_filter(&mut labels, w as u32, h as u32, 5, None);
        assert_eq!(labels[3 * w + 3], 1);
    }

    #[test]
    fn pinned_small_region_survives_cleanup() {
        // Seam-editing E1 gate: a user's small (sub-threshold) constrained
        // stroke must not be cleaned away by either cleanup pass.
        let w = 5;
        let h = 5;
        let mut labels = vec![1u16; w * h];
        labels[2 * w + 2] = 2;
        let mut pins = vec![0u16; w * h];
        pins[2 * w + 2] = 3; // pinned to image index 2
        reassign_small_regions(&mut labels, w as u32, h as u32, 2, Some(&pins));
        assert_eq!(labels[2 * w + 2], 2, "pinned island must survive reassign");

        let mut labels2 = vec![1u16; w * h];
        labels2[2 * w + 2] = 2;
        majority_filter(&mut labels2, w as u32, h as u32, 5, Some(&pins));
        assert_eq!(labels2[2 * w + 2], 2, "pinned pixel must survive majority");
    }

    #[test]
    fn cleanup_with_all_zero_pins_is_identical_to_none() {
        let w = 9;
        let h = 7;
        let rng_free = vec![0u16; w * h];
        // Deterministic pseudo-random labels via a fixed LCG (same pattern as
        // refine_mincut fixtures).
        let mut s = 0xC0FF_EE01_u64;
        let mut make = || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 33) % 3
        };
        let labels: Vec<u16> = (0..w * h).map(|_| make() as u16).collect();

        let mut a = labels.clone();
        reassign_small_regions(&mut a, w as u32, h as u32, 4, None);
        majority_filter(&mut a, w as u32, h as u32, 3, None);
        let mut b = labels.clone();
        reassign_small_regions(&mut b, w as u32, h as u32, 4, Some(&rng_free));
        majority_filter(&mut b, w as u32, h as u32, 3, Some(&rng_free));
        assert_eq!(a, b, "all-zero pins must be byte-identical to None");
    }
}
