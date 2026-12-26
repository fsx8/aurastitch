//! Highlight exposure at bright coverage handoffs between capture passes:
//! the source-wide offset estimate (`highlight_exposure_offsets`) and the
//! per-sample boost the capture-pass blend applies before blending.
//! `local_extrema` is shared with the RAW-detail filter.

use super::box_blur_weights;
use crate::deghost::DeghostGatherMaps;
use crate::seam::cost::luma_linear;

fn smoothstep(value: f32, low: f32, high: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Raise a sample by `exposure_offset` stops, fading in over luma
/// 0.14..0.29 so shadows and dark silhouettes keep their exposure.
pub(crate) fn apply_highlight_offset(rgb: &mut [f32], exposure_offset: f32) {
    let luma = luma_linear([rgb[0], rgb[1], rgb[2]]);
    let boost = (exposure_offset * smoothstep(luma, 0.14, 0.29)).exp2();
    for value in &mut rgb[..3] {
        *value *= boost;
    }
}

#[cfg(test)]
fn merge_extrema(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    (a.0.min(b.0), a.1.max(b.1))
}

#[cfg(test)]
fn scan_extrema(
    prefix: &mut [(f32, f32)],
    suffix: &mut [(f32, f32)],
    radius: usize,
    sample: impl Fn(usize) -> (f32, f32),
    mut write: impl FnMut(usize, (f32, f32)),
) {
    let window = 2 * radius + 1;
    let length = prefix.len();
    let empty = (f32::INFINITY, 0.0);
    for (block, (left, right)) in prefix
        .chunks_mut(window)
        .zip(suffix.chunks_mut(window))
        .enumerate()
    {
        let start = block * window;
        let mut values = empty;
        for (offset, out) in left.iter_mut().enumerate() {
            values = merge_extrema(values, sample(start + offset));
            *out = values;
        }
        values = empty;
        for (offset, out) in right.iter_mut().enumerate().rev() {
            values = merge_extrema(values, sample(start + offset));
            *out = values;
        }
    }
    for pos in 0..length {
        let lo = pos.saturating_sub(radius);
        let hi = (pos + radius).min(length - 1);
        // A full window takes the suffix of one block and the prefix of the
        // next. A window truncated by an image edge may stay in one block.
        let values = if pos < radius {
            prefix[hi]
        } else if pos + radius >= length && lo / window == hi / window {
            suffix[lo]
        } else {
            merge_extrema(suffix[lo], prefix[hi])
        };
        write(pos, values);
    }
}

/// A coverage-aware, separable luminance min/max filter. Missing samples
/// contribute neither dark edges nor bright detail to the neighborhood.
pub(crate) fn local_extrema(
    values: &[f32],
    valid: &[u8],
    w: usize,
    h: usize,
    r: usize,
) -> Vec<(f32, f32)> {
    // Min and max are exact, so any schedule that merges the same window
    // returns the same values as the van Herk scans this replaced
    // (2026-12-09 render-speed work; `ref_local_extrema` pins it). Rows use
    // a doubling sparse table over padded rows, the columns van Herk blocks
    // over whole rows. Both run on separate min and max planes so every
    // inner loop is a contiguous vector min or max. The vertical pass still
    // streams one block of `2r + 1` rows at a time (no full-frame scratch).
    let mut out = Vec::with_capacity(values.len());
    if w == 0 || h == 0 {
        return out;
    }
    let window = 2 * r + 1;
    let block_rows = window.min(h);
    let plane = || vec![EMPTY_LOW; block_rows * w];
    let floor = || vec![EMPTY_HIGH; block_rows * w];
    let (mut rows_lo, mut rows_hi) = (plane(), floor());
    let (mut pfx_lo, mut pfx_hi) = (plane(), floor());
    let (mut suf_lo, mut suf_hi) = (plane(), floor());
    let (mut prev_lo, mut prev_hi) = (plane(), floor());
    let mut scratch = RowExtrema::new(w, r);
    let mut next_y = 0usize;
    let mut start = 0usize;
    while start < h {
        let end = (start + window).min(h);
        let count = end - start;
        for t in 0..count {
            let row = (start + t) * w;
            scratch.run(
                &values[row..row + w],
                &valid[row..row + w],
                &mut rows_lo[t * w..(t + 1) * w],
                &mut rows_hi[t * w..(t + 1) * w],
            );
        }
        pfx_lo[..w].copy_from_slice(&rows_lo[..w]);
        pfx_hi[..w].copy_from_slice(&rows_hi[..w]);
        for t in 1..count {
            let (done, next) = pfx_lo.split_at_mut(t * w);
            min_into(
                &mut next[..w],
                &done[(t - 1) * w..],
                &rows_lo[t * w..(t + 1) * w],
            );
            let (done, next) = pfx_hi.split_at_mut(t * w);
            max_into(
                &mut next[..w],
                &done[(t - 1) * w..],
                &rows_hi[t * w..(t + 1) * w],
            );
        }
        let last = (count - 1) * w;
        suf_lo[last..last + w].copy_from_slice(&rows_lo[last..last + w]);
        suf_hi[last..last + w].copy_from_slice(&rows_hi[last..last + w]);
        for t in (0..count - 1).rev() {
            let (head, done) = suf_lo.split_at_mut((t + 1) * w);
            min_into(&mut head[t * w..], &rows_lo[t * w..(t + 1) * w], &done[..w]);
            let (head, done) = suf_hi.split_at_mut((t + 1) * w);
            max_into(&mut head[t * w..], &rows_hi[t * w..(t + 1) * w], &done[..w]);
        }
        while next_y < h && (next_y + r).min(h - 1) < end {
            let y = next_y;
            let lo = y.saturating_sub(r);
            let hi = (y + r).min(h - 1);
            let at = |row: usize| (row - start) * w..(row - start + 1) * w;
            let (pfx_l, pfx_h) = (&pfx_lo[at(hi)], &pfx_hi[at(hi)]);
            // `lo` lies in this block or the previous one: hi - lo <= 2r.
            let (suf_l, suf_h) = if lo >= start {
                (&suf_lo[at(lo)], &suf_hi[at(lo)])
            } else {
                let range = (lo + window - start) * w..(lo + window - start + 1) * w;
                (&prev_lo[range.clone()], &prev_hi[range])
            };
            // A full window pairs the suffix of one block with the prefix
            // of the next; a window truncated by an edge may stay in one.
            if y < r {
                out.extend(pfx_l.iter().copied().zip(pfx_h.iter().copied()));
            } else if y + r >= h && lo / window == hi / window {
                out.extend(suf_l.iter().copied().zip(suf_h.iter().copied()));
            } else {
                out.extend(
                    suf_l
                        .iter()
                        .zip(suf_h)
                        .zip(pfx_l.iter().zip(pfx_h))
                        .map(|((&a, &b), (&c, &d))| (a.min(c), b.max(d))),
                );
            }
            next_y += 1;
        }
        std::mem::swap(&mut suf_lo, &mut prev_lo);
        std::mem::swap(&mut suf_hi, &mut prev_hi);
        start = end;
    }
    out
}

/// Empty extrema: a missing sample adds neither a low nor a high.
const EMPTY_LOW: f32 = f32::INFINITY;
const EMPTY_HIGH: f32 = 0.0;

fn min_into(dst: &mut [f32], a: &[f32], b: &[f32]) {
    for ((out, &a), &b) in dst.iter_mut().zip(a).zip(b) {
        *out = a.min(b);
    }
}

fn max_into(dst: &mut [f32], a: &[f32], b: &[f32]) {
    for ((out, &a), &b) in dst.iter_mut().zip(a).zip(b) {
        *out = a.max(b);
    }
}

/// Sliding min and max of width `2r + 1` along one row.
struct RowExtrema {
    r: usize,
    lo: [Vec<f32>; 2],
    hi: [Vec<f32>; 2],
}

impl RowExtrema {
    fn new(w: usize, r: usize) -> Self {
        let len = w + 2 * r;
        Self {
            r,
            lo: [vec![EMPTY_LOW; len], vec![EMPTY_LOW; len]],
            hi: [vec![EMPTY_HIGH; len], vec![EMPTY_HIGH; len]],
        }
    }

    /// The row is padded with `r` empty samples per side, so a window
    /// truncated at either end is the same merge as the clamped window.
    /// After each doubling step entry `i` merges `[i, i + span)`; the
    /// output merges two overlapping spans covering exactly the window.
    fn run(&mut self, values: &[f32], valid: &[u8], low: &mut [f32], high: &mut [f32]) {
        let (w, r) = (values.len(), self.r);
        let (len, window) = (w + 2 * r, 2 * r + 1);
        let [lo_a, lo_b] = &mut self.lo;
        let [hi_a, hi_b] = &mut self.hi;
        let (mut lo_a, mut lo_b, mut hi_a, mut hi_b) = (lo_a, lo_b, hi_a, hi_b);
        lo_a[..r].fill(EMPTY_LOW);
        lo_a[r + w..].fill(EMPTY_LOW);
        hi_a[..r].fill(EMPTY_HIGH);
        hi_a[r + w..].fill(EMPTY_HIGH);
        for (((lo, hi), &value), &present) in lo_a[r..r + w]
            .iter_mut()
            .zip(&mut hi_a[r..r + w])
            .zip(values)
            .zip(valid)
        {
            (*lo, *hi) = if present != 0 {
                (value, value)
            } else {
                (EMPTY_LOW, EMPTY_HIGH)
            };
        }
        let mut span = 1;
        while 2 * span <= window {
            let count = len + 1 - 2 * span;
            min_into(
                &mut lo_b[..count],
                &lo_a[..count],
                &lo_a[span..span + count],
            );
            max_into(
                &mut hi_b[..count],
                &hi_a[..count],
                &hi_a[span..span + count],
            );
            std::mem::swap(&mut lo_a, &mut lo_b);
            std::mem::swap(&mut hi_a, &mut hi_b);
            span *= 2;
        }
        let offset = window - span;
        min_into(low, &lo_a[..w], &lo_a[offset..offset + w]);
        max_into(high, &hi_a[..w], &hi_a[offset..offset + w]);
    }
}

/// Estimate a source-wide highlight exposure correction from matching smooth
/// rays near the rim of a brighter plate. The dark plate must also carry
/// exclusive sky. A narrow distribution of ratios rejects displaced detail
/// and changes in scene content.
pub(crate) fn highlight_exposure_offsets(maps: &DeghostGatherMaps) -> Vec<f32> {
    const MIN_SAMPLES: usize = 64;
    let (w, h) = (maps.gw as usize, maps.gh as usize);
    let rim_radius = (w.min(h) / 18).max(3);
    let blur = |samples: &[f32], radius| box_blur_weights(samples, w, h, radius);
    let mut contributors = vec![0usize; w * h];
    for visibility in &maps.vis {
        for (count, &visible) in contributors.iter_mut().zip(visibility) {
            *count += usize::from(visible != 0);
        }
    }

    let mut interiors = Vec::with_capacity(maps.lumas.len());
    let mut rims = Vec::with_capacity(maps.lumas.len());
    let mut exclusive_sky = Vec::with_capacity(maps.lumas.len());
    for (luma, visible) in maps.lumas.iter().zip(&maps.vis) {
        let coverage: Vec<_> = visible.iter().map(|&v| f32::from(v != 0)).collect();
        let near_edge = blur(&coverage, rim_radius);
        let interior = blur(&coverage, rim_radius / 3);
        let extrema = local_extrema(luma, visible, w, h, 2);
        let mut exclusive = 0;
        let mut inside = vec![false; luma.len()];
        let mut rim = Vec::new();
        for (p, (&value, &(low, high))) in luma.iter().zip(&extrema).enumerate() {
            if visible[p] == 0
                || !(0.14..0.96).contains(&value)
                || high - low >= 0.12 * (0.12 + value)
            {
                continue;
            }
            exclusive += usize::from(contributors[p] == 1);
            inside[p] = interior[p] >= 0.9999;
            if near_edge[p] < 0.9999 {
                rim.push(p);
            }
        }
        interiors.push(inside);
        rims.push(rim);
        exclusive_sky.push(exclusive);
    }

    let mut offsets = vec![0.0; maps.lumas.len()];
    let mut ratios = Vec::new();
    for (image, offset) in offsets.iter_mut().enumerate() {
        if exclusive_sky[image] < MIN_SAMPLES {
            continue;
        }
        let mut best_samples = 0;
        for (other, rim) in rims.iter().enumerate() {
            if other == image || rim.len() <= best_samples {
                continue;
            }
            ratios.clear();
            ratios.extend(
                rim.iter()
                    .filter(|&&p| interiors[image][p])
                    .map(|&p| (maps.lumas[other][p] / maps.lumas[image][p]).log2()),
            );
            let len = ratios.len();
            if len < MIN_SAMPLES || len <= best_samples {
                continue;
            }
            ratios.sort_unstable_by(f32::total_cmp);
            let median = ratios[len / 2];
            if median > 0.85 && ratios[len * 9 / 10] - ratios[len / 10] < 0.35 {
                best_samples = len;
                *offset = (median * 0.85).min(1.05);
            }
        }
    }
    if offsets.iter().all(|&ev| ev == 0.0) {
        offsets.clear();
    }
    offsets
}

#[cfg(test)]
mod extrema_diff_tests {
    use super::*;

    // Verbatim pre-rewrite implementation (column-major scratch), kept as
    // the bit-identity reference for the row-major local_extrema.
    fn ref_local_extrema(
        values: &[f32],
        valid: &[u8],
        w: usize,
        h: usize,
        r: usize,
    ) -> Vec<(f32, f32)> {
        let empty = (f32::INFINITY, 0.0);
        let mut prefix = vec![empty; w.max(h)];
        let mut suffix = vec![empty; w.max(h)];
        let mut columns = vec![empty; values.len()];
        for y in 0..h {
            let row = y * w;
            scan_extrema(
                &mut prefix[..w],
                &mut suffix[..w],
                r,
                |x| {
                    let p = row + x;
                    if valid[p] != 0 {
                        (values[p], values[p])
                    } else {
                        empty
                    }
                },
                |x, value| columns[x * h + y] = value,
            );
        }
        let mut out = vec![empty; values.len()];
        for (x, column) in columns.chunks_exact(h).enumerate() {
            scan_extrema(
                &mut prefix[..h],
                &mut suffix[..h],
                r,
                |y| column[y],
                |y, value| out[y * w + x] = value,
            );
        }
        out
    }

    #[test]
    fn row_major_local_extrema_is_bit_identical_to_the_column_major_original() {
        let mut seed = 0x0E7E_3FAA_2026_1205u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 11) & 0xffff_ffff) as f32 / 4_294_967_296.0
        };
        let shapes = [
            (1usize, 1usize),
            (1, 64),
            (64, 1),
            (2, 2),
            (5, 7),
            (64, 33),
            (129, 257),
        ];
        let radii = [0usize, 1, 3, 8, 32, 5000];
        for &(w, h) in &shapes {
            let len = w * h;
            let values: Vec<f32> = (0..len).map(|_| next()).collect();
            // Coverage pattern: mostly valid, with holes (valid=0 pixels
            // contribute the empty sentinel) — including a fully-invalid
            // buffer and a fully-valid one.
            for hole_mode in 0..3u8 {
                let valid: Vec<u8> = match hole_mode {
                    0 => vec![1u8; len],
                    1 => vec![0u8; len],
                    _ => (0..len)
                        .map(|i| u8::from((i.wrapping_mul(2654435761) >> 13) % 5 != 0))
                        .collect(),
                };
                for &r in &radii {
                    let got = local_extrema(&values, &valid, w, h, r);
                    let want = ref_local_extrema(&values, &valid, w, h, r);
                    assert_eq!(got, want, "local_extrema {w}x{h} r={r} holes={hole_mode}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extrema_match_sampled_windows_on_both_sides_of_partial_blocks() {
        let (w, h) = (7usize, 11usize);
        let luminance: Vec<_> = (0..w * h).map(|i| ((i * 17) % 31) as f32 / 32.0).collect();
        let valid: Vec<_> = (0..w * h).map(|i| u8::from(i % 4 == 2)).collect();
        for radius in [0usize, 1, 2, 6, 11] {
            let expected: Vec<_> = (0..w * h)
                .map(|p| {
                    let (x, y) = (p % w, p / w);
                    let mut result = (f32::INFINITY, 0.0f32);
                    for row in y.saturating_sub(radius)..=(y + radius).min(h - 1) {
                        for col in x.saturating_sub(radius)..=(x + radius).min(w - 1) {
                            let index = row * w + col;
                            if valid[index] != 0 {
                                result.0 = result.0.min(luminance[index]);
                                result.1 = result.1.max(luminance[index]);
                            }
                        }
                    }
                    result
                })
                .collect();
            assert_eq!(local_extrema(&luminance, &valid, w, h, radius), expected);
        }
    }

    #[test]
    fn estimates_a_source_exposure_only_from_consistent_overlap() {
        let (w, h) = (128usize, 96usize);
        let len = w * h;
        let mut maps = DeghostGatherMaps {
            out_w: w as u32,
            out_h: h as u32,
            gw: w as u32,
            gh: h as u32,
            lumas: vec![vec![0.0; len]; 2],
            vis: vec![vec![0; len]; 2],
            rgb: Vec::new(),
        };
        for p in 0..len {
            let x = p % w;
            let sample = 0.26 + (p / w) as f32 * 0.0005;
            if x < 98 {
                maps.lumas[0][p] = sample;
                maps.vis[0][p] = 1;
            }
            if x >= 40 {
                maps.lumas[1][p] = 2.25 * sample;
                maps.vis[1][p] = 1;
            }
        }
        let gains = highlight_exposure_offsets(&maps);
        assert!((gains[0] - 0.85 * 2.25f32.log2()).abs() < 0.001);
        assert_eq!(gains[1], 0.0);

        // An equally large second area gives a different ratio. A local
        // fit would brighten only one of the areas and leave a visible join.
        for value in &mut maps.lumas[1][w * h / 2..] {
            *value *= 0.70;
        }
        assert!(highlight_exposure_offsets(&maps).is_empty());
    }
}
