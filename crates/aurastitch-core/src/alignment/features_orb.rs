//! Pure-Rust ORB feature detector + descriptor (real implementation).
//!
//! This is the detector that aligns real photographs. It follows the classic
//! ORB recipe:
//!
//! 1. FAST-9-16 keypoint candidates (with the 4-point early rejection),
//! 2. Harris response scoring + 3x3 non-maximum suppression,
//! 3. intensity-centroid orientation (moments over a circular patch),
//! 4. steered BRIEF-256 descriptors: a deterministic sampling pattern rotated
//!    by the keypoint orientation before intensity comparison.
//!
//! Everything is deterministic: the BRIEF pattern is derived from
//! [`FeatureConfig.seed`] via the same SplitMix64 stream the mock detectors
//! use, and keypoint ordering is fixed by the caller's response sort.
//!
//! Parallelism: when `FeatureConfig.threads != 1`, the per-level stages
//! (FAST scan, Harris scoring, orientation + BRIEF) run on the rayon global
//! pool. Every stage computes each output element independently and collects
//! in input order (rayon preserves order for indexed parallel iterators), so
//! results are bit-identical to the sequential path regardless of thread
//! count; only wall-clock changes. Non-maximum suppression buckets candidates
//! into 3x3 spatial cells and compares exactly the pairs a full scan would
//! (same decisions, same order), which turns an O(N²) sweep into O(N·k).

use super::features::{
    keep_spatially_even, ControlPointExclusionInput, Descriptor, FeatureConfig, Keypoint,
    KeypointDescriptor, KeypointSelection,
};

/// BRIEF patch half-size; ORB's canonical patch is 31x31 (radius 15).
const BRIEF_PATCH_RADIUS: i32 = 15;
/// Extra border margin so rotated sampling never leaves the image.
const SAMPLING_MARGIN: u32 = 34;
/// FAST-9 operates on a 16-pixel circle of radius 3.
const FAST_MARGIN: u32 = 3;

/// Seed salt for the BRIEF sampling pattern.
const BRIEF_PATTERN_SEED: u64 = 0x00B5;

/// One BRIEF comparison: two offsets around the keypoint center.
#[derive(Debug, Clone, Copy)]
struct BriefPair {
    x1: i8,
    y1: i8,
    x2: i8,
    y2: i8,
}

/// Pre-computed BRIEF-256 sampling pattern (256 comparison pairs).
struct BriefPattern {
    pairs: Vec<BriefPair>,
}

impl BriefPattern {
    /// Deterministic pattern derived from `seed`. Coordinates are drawn from a
    /// clamped Gaussian-ish distribution around the patch center, mirroring
    /// the spirit of ORB's learned pattern without requiring training data.
    fn new(seed: u64) -> Self {
        let mut rng = super::features::DeterministicRng::new(seed);
        let mut pairs = Vec::with_capacity(256);
        while pairs.len() < 256 {
            let (ax, ay) = (gaussian_offset(&mut rng), gaussian_offset(&mut rng));
            let (bx, by) = (gaussian_offset(&mut rng), gaussian_offset(&mut rng));
            if (ax, ay) == (bx, by) {
                continue;
            }
            pairs.push(BriefPair {
                x1: ax,
                y1: ay,
                x2: bx,
                y2: by,
            });
        }
        Self { pairs }
    }
}

/// Gaussian sample clamped to the patch radius, like ORB's pattern generator.
fn gaussian_offset(rng: &mut super::features::DeterministicRng) -> i8 {
    // Box-Muller from two uniform samples in (0, 1].
    let u1 = (rng.next_f32() as f64).max(1e-9);
    let u2 = rng.next_f32() as f64;
    let mag = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
    // sigma ~ patch/4 keeps most samples inside the patch.
    let v = (mag * (BRIEF_PATCH_RADIUS as f64 / 4.0)).round() as i32;
    v.clamp(-(BRIEF_PATCH_RADIUS - 1), BRIEF_PATCH_RADIUS - 1) as i8
}

/// 16-circle offsets for FAST (radius 3), clockwise from (0, -3).
const FAST_CIRCLE: [(i32, i32); 16] = [
    (0, -3),
    (1, -3),
    (2, -2),
    (3, -1),
    (3, 0),
    (3, 1),
    (2, 2),
    (1, 3),
    (0, 3),
    (-1, 3),
    (-2, 2),
    (-3, 1),
    (-3, 0),
    (-3, -1),
    (-2, -2),
    (-1, -3),
];

/// Detect ORB keypoints + steered BRIEF-256 descriptors on one pyramid level.
///
/// Returns keypoints in the level's pixel coordinates; the caller maps them
/// back to original-image pixels (see the mock detectors for the convention).
#[allow(clippy::too_many_arguments)]
pub(crate) fn detect_orb_real(
    config: &FeatureConfig,
    gray: &image::GrayImage,
    pyramid_level: u32,
    level_scale: f32,
    global_scale: f32,
    exclusion: Option<ControlPointExclusionInput<'_>>,
    selection: KeypointSelection,
) -> Vec<KeypointDescriptor> {
    // threads == 1 keeps the sequential path (explicit opt-out); 0 = auto and
    // n > 1 both use the rayon global pool. Results are identical either way.
    let parallel = config.threads != 1;
    let pattern = BriefPattern::new(config.seed.wrapping_add(BRIEF_PATTERN_SEED));
    let fast_threshold = fast_threshold_for(config);
    let w = gray.width();
    let h = gray.height();

    if w < FAST_MARGIN * 2 + 2 || h < FAST_MARGIN * 2 + 2 {
        return Vec::new();
    }

    // Shrink the BRIEF sampling margin for tiny images so small fixtures and
    // thumbnails still produce keypoints (the BRIEF/orientation sampling
    // clamps out-of-patch reads to the image bounds).
    let margin = (SAMPLING_MARGIN).min((w.min(h) - 2) / 2);

    let candidates = fast9_detect_with_backoff(gray, w, h, fast_threshold, parallel);
    let scored = harris_score_all(gray, &candidates, parallel);
    let mut selected = non_max_suppress(&scored);

    // Cap per-level keypoint count so huge images stay bounded; detect() sorts
    // by response globally afterwards. target_keypoints == 0 means unlimited
    // (documented in FeatureConfig), so no per-level cap is applied then.
    let cap = (config.target_keypoints as usize * 4).max(4000);
    if config.target_keypoints > 0 && selected.len() > cap {
        match selection {
            KeypointSelection::Strongest => {
                selected.sort_by(|a, b| {
                    b.2.partial_cmp(&a.2)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.1.cmp(&b.1))
                        .then_with(|| a.0.cmp(&b.0))
                });
                selected.truncate(cap);
            }
            KeypointSelection::SpatiallyEven => {
                keep_spatially_even(&mut selected, cap, (w, h), |&(x, y, response)| {
                    (x as f32, y as f32, response)
                });
            }
        }
    }

    selected.retain(|&(px, py, _)| {
        if px < margin || py < margin || px >= w - margin || py >= h - margin {
            return false;
        }
        let ox = (px as f32 * level_scale) / global_scale.max(1e-9);
        let oy = (py as f32 * level_scale) / global_scale.max(1e-9);
        !exclusion.is_some_and(|excl| excl.is_excluded(ox, oy))
    });
    // The caller keeps the `target_keypoints` strongest of all levels, in the
    // order (response, x, y): describe only those this level can contribute.
    let target = config.target_keypoints as usize;
    if selection == KeypointSelection::Strongest && target > 0 && selected.len() > target {
        selected.select_nth_unstable_by(target - 1, |a, b| {
            b.2.partial_cmp(&a.2)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.1.cmp(&b.1))
        });
        selected.truncate(target);
    }

    let describe = |&(px, py, score): &(u32, u32, f32)| -> KeypointDescriptor {
        let angle = intensity_centroid_orientation(gray, px, py);
        let desc = steered_brief(gray, px, py, angle, &pattern);
        let gs = global_scale.max(1e-9);
        KeypointDescriptor {
            keypoint: Keypoint {
                id: 0, // reassigned by the caller after the global sort
                x: (px as f32 * level_scale) / gs,
                y: (py as f32 * level_scale) / gs,
                scale: level_scale / gs,
                orientation: Some(angle),
                pyramid_level,
                response: score,
            },
            descriptor: Descriptor::Binary(desc),
        }
    };
    let out: Vec<KeypointDescriptor> = if parallel {
        use rayon::prelude::*;
        selected.par_iter().map(describe).collect()
    } else {
        selected.iter().map(describe).collect()
    };
    out
}

/// FAST intensity threshold derived from the configured min response. The
/// default `min_response` (5.0) maps to the ORB-standard threshold of 20.
fn fast_threshold_for(config: &FeatureConfig) -> i32 {
    (config.min_response.max(1.0) * 4.0).clamp(10.0, 80.0) as i32
}

/// FAST with a deterministic threshold backoff for low-contrast inputs: if the
/// configured threshold yields too few candidates, halve it (floor 2) until
/// enough texture is found. Keeps low-contrast photos and synthetic fixtures
/// usable without silently changing behavior on well-textured images.
fn fast9_detect_with_backoff(
    gray: &image::GrayImage,
    w: u32,
    h: u32,
    threshold: i32,
    parallel: bool,
) -> Vec<(u32, u32)> {
    let mut t = threshold;
    loop {
        let cands = fast9_detect(gray, w, h, t, parallel);
        if cands.len() >= 100 || t <= 2 {
            return cands;
        }
        t = (t / 2).max(2);
    }
}

/// FAST-9-16 with 4-point early rejection. Returns raw candidate positions.
/// Rows are independent; when `parallel` the scan fans out over rows and
/// collects in row order, which is identical to the sequential scan.
fn fast9_detect(
    gray: &image::GrayImage,
    w: u32,
    h: u32,
    threshold: i32,
    parallel: bool,
) -> Vec<(u32, u32)> {
    let min_x = FAST_MARGIN;
    let min_y = FAST_MARGIN;
    let max_x = w - FAST_MARGIN;
    let max_y = h - FAST_MARGIN;
    if max_x <= min_x || max_y <= min_y {
        return Vec::new();
    }
    let row = gray.as_raw();
    let stride = w as usize;
    let threshold = threshold as i16;
    let fast_row = |y: u32| -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        // The row's 16 circle neighbours as slices aligned with the centers.
        let n = (max_x - min_x) as usize;
        let start = y as usize * stride + min_x as usize;
        let centers = &row[start..start + n];
        let circle = FAST_CIRCLE.map(|(dx, dy)| {
            let at = (start as i32 + dy * stride as i32 + dx) as usize;
            &row[at..at + n]
        });
        // A contiguous FAST-9 arc contains at least TWO of these
        // four samples. Requiring three is only valid for FAST-12.
        let mut candidate = vec![false; n];
        let cross = [circle[1], circle[5], circle[9], circle[13]];
        for (((((flag, &c), &a), &b), &d), &e) in candidate
            .iter_mut()
            .zip(centers)
            .zip(cross[0])
            .zip(cross[1])
            .zip(cross[2])
            .zip(cross[3])
        {
            let (hi, lo) = (i16::from(c) + threshold, i16::from(c) - threshold);
            let v = [a, b, d, e].map(i16::from);
            let bright = v.iter().map(|&v| i16::from(v > hi)).sum::<i16>();
            let dark = v.iter().map(|&v| i16::from(v < lo)).sum::<i16>();
            *flag = (bright >= 2) | (dark >= 2);
        }
        for (x, _) in candidate.iter().enumerate().filter(|(_, &flag)| flag) {
            let center = i16::from(centers[x]);
            let (mut bright, mut dark) = (0u32, 0u32);
            for (i, line) in circle.iter().enumerate() {
                let v = i16::from(line[x]);
                bright |= u32::from(v > center + threshold) << i;
                dark |= u32::from(v < center - threshold) << i;
            }
            if has_nine_arc(bright) || has_nine_arc(dark) {
                out.push((min_x + x as u32, y));
            }
        }
        out
    };

    if parallel {
        use rayon::prelude::*;
        (min_y..max_y)
            .into_par_iter()
            .flat_map_iter(&fast_row)
            .collect()
    } else {
        let mut out = Vec::new();
        for y in min_y..max_y {
            out.extend(fast_row(y));
        }
        out
    }
}

/// Full FAST-9 check: does the circular 16-bit mask hold a run of >= 9 ones?
fn has_nine_arc(mask: u32) -> bool {
    // Bit i of `run` survives when bits i..i+9 of the unrolled circle are set.
    let circle = mask | mask << 16;
    let two = circle & circle >> 1;
    let four = two & two >> 2;
    let eight = four & four >> 4;
    eight & circle >> 8 != 0
}

/// Harris response (k = 0.04, 7x7 window over 3x3 Sobel gradients) for each
/// candidate. Candidates at image borders (Sobel needs 1px) are dropped.
/// Each candidate scores independently, so the parallel path yields the same
/// vector in the same order.
fn harris_score_all(
    gray: &image::GrayImage,
    candidates: &[(u32, u32)],
    parallel: bool,
) -> Vec<(u32, u32, f32)> {
    let w = gray.width() as i32;
    let h = gray.height() as i32;
    let px = gray.as_raw();
    let stride = w as usize;
    let at = |x: i32, y: i32| -> f32 { px[y as usize * stride + x as usize] as f32 };
    let sobel_x = |x: i32, y: i32| -> f32 {
        -at(x - 1, y - 1) + at(x + 1, y - 1) - 2.0 * at(x - 1, y) + 2.0 * at(x + 1, y)
            - at(x - 1, y + 1)
            + at(x + 1, y + 1)
    };
    let sobel_y = |x: i32, y: i32| -> f32 {
        -at(x - 1, y - 1) - 2.0 * at(x, y - 1) - at(x + 1, y - 1)
            + at(x - 1, y + 1)
            + 2.0 * at(x, y + 1)
            + at(x + 1, y + 1)
    };

    let score = |&(x, y): &(u32, u32)| -> Option<(u32, u32, f32)> {
        let (cx, cy) = (x as i32, y as i32);
        if cx < 1 || cy < 1 || cx >= w - 1 || cy >= h - 1 {
            return None;
        }
        let mut sxx = 0.0f32;
        let mut syy = 0.0f32;
        let mut sxy = 0.0f32;
        if cx >= 4 && cy >= 4 && cx + 4 < w && cy + 4 < h {
            // The whole window is inside: the gradients and their products
            // are exact integers, summed as f32 in the order of the general
            // loop below.
            let mut sums = [0.0f32; 4];
            for sy in y as usize - 3..=y as usize + 3 {
                let line = |yy: usize| -> &[u8; 9] {
                    let at = yy * stride + x as usize - 4;
                    px[at..at + 9].try_into().expect("nine samples")
                };
                let (above, here, below) = (line(sy - 1), line(sy), line(sy + 1));
                let terms: [[f32; 4]; 7] = std::array::from_fn(|k| {
                    let [a, b, c] = [above, here, below].map(|l| [l[k], l[k + 1], l[k + 2]]);
                    let [a, b, c] = [a, b, c].map(|l| l.map(i32::from));
                    let ix = a[2] - a[0] + 2 * (b[2] - b[0]) + c[2] - c[0];
                    let iy = c[0] + 2 * c[1] + c[2] - a[0] - 2 * a[1] - a[2];
                    [ix * ix, iy * iy, ix * iy, 0].map(|v| v as f32)
                });
                for term in terms {
                    for (sum, v) in sums.iter_mut().zip(term) {
                        *sum += v;
                    }
                }
            }
            return Some((x, y, harris_response(sums[0], sums[1], sums[2])));
        }
        for dy in -3..=3 {
            for dx in -3..=3 {
                let (sx, sy) = (cx + dx, cy + dy);
                if sx < 1 || sy < 1 || sx >= w - 1 || sy >= h - 1 {
                    continue;
                }
                let ix = sobel_x(sx, sy);
                let iy = sobel_y(sx, sy);
                sxx += ix * ix;
                syy += iy * iy;
                sxy += ix * iy;
            }
        }
        Some((x, y, harris_response(sxx, syy, sxy)))
    };

    if parallel {
        use rayon::prelude::*;
        candidates.par_iter().filter_map(&score).collect()
    } else {
        candidates.iter().filter_map(&score).collect()
    }
}

fn harris_response(sxx: f32, syy: f32, sxy: f32) -> f32 {
    let trace = sxx + syy;
    let det = sxx * syy - sxy * sxy;
    (det - 0.04 * trace * trace).max(0.0)
}

/// 3x3 non-maximum suppression on the Harris score; ties break toward the
/// lower (y, x) so the surviving keypoint is deterministic.
///
/// Candidates are bucketed into 3x3 spatial cells: any candidate within
/// Chebyshev distance 1 of another lies in the same or an adjacent cell, so
/// each candidate compares against exactly the neighbors a full pairwise scan
/// would — same decisions, same output order, without the O(N²) sweep.
fn non_max_suppress(candidates: &[(u32, u32, f32)]) -> Vec<(u32, u32, f32)> {
    if candidates.is_empty() {
        return Vec::new();
    }
    const CELL: u32 = 3;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for &(x, y, _) in candidates {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    let cells_w = ((max_x - min_x) / CELL + 1) as usize;
    let cells_h = ((max_y - min_y) / CELL + 1) as usize;
    let cell_of = |x: u32, y: u32| -> (usize, usize) {
        (((x - min_x) / CELL) as usize, ((y - min_y) / CELL) as usize)
    };
    let mut grid = vec![Vec::<usize>::new(); cells_w * cells_h];
    for (i, &(x, y, _)) in candidates.iter().enumerate() {
        let (cx, cy) = cell_of(x, y);
        grid[cy * cells_w + cx].push(i);
    }

    let mut kept = Vec::new();
    for (i, &(x, y, score)) in candidates.iter().enumerate() {
        let (cx, cy) = cell_of(x, y);
        let mut is_max = true;
        'neighbors: for gy in cy.saturating_sub(1)..=(cy + 1).min(cells_h - 1) {
            for gx in cx.saturating_sub(1)..=(cx + 1).min(cells_w - 1) {
                for &j in &grid[gy * cells_w + gx] {
                    if j == i {
                        continue;
                    }
                    let (ox, oy, oscore) = candidates[j];
                    let dx = (ox as i64 - x as i64).abs();
                    let dy = (oy as i64 - y as i64).abs();
                    if dx <= 1
                        && dy <= 1
                        && (oscore > score || (oscore == score && (oy < y || (oy == y && ox < x))))
                    {
                        is_max = false;
                        break 'neighbors;
                    }
                }
            }
        }
        if is_max {
            kept.push((x, y, score));
        }
    }
    kept
}

/// Intensity-centroid orientation (moments over a circular patch of the BRIEF
/// patch radius); returns atan2(m01, m10).
fn intensity_centroid_orientation(gray: &image::GrayImage, cx: u32, cy: u32) -> f32 {
    // The moments are integers well inside the i32 range.
    let mut m10 = 0i32;
    let mut m01 = 0i32;
    let r = BRIEF_PATCH_RADIUS;
    let w = gray.width() as i32;
    let h = gray.height() as i32;
    let (cx, cy) = (cx as i32, cy as i32);
    for dy in -r..=r {
        let half = (r * r - dy * dy).isqrt();
        // Clamp to the image so tiny images (< patch size) still work.
        let line = &gray.as_raw()[((cy + dy).clamp(0, h - 1) * w) as usize..][..w as usize];
        let mut sum = 0i32;
        let mut moment = 0i32;
        if cx >= half && cx + half < w {
            let values = &line[(cx - half) as usize..=(cx + half) as usize];
            for (dx, &v) in (-half..).zip(values) {
                sum += i32::from(v);
                moment += i32::from(v) * dx;
            }
        } else {
            for dx in -half..=half {
                let v = i32::from(line[(cx + dx).clamp(0, w - 1) as usize]);
                sum += v;
                moment += v * dx;
            }
        }
        m10 += moment;
        m01 += sum * dy;
    }
    (m01 as f32).atan2(m10 as f32)
}

/// Steered BRIEF-256: rotate each pattern pair by the keypoint orientation,
/// then compare patch intensities.
fn steered_brief(
    gray: &image::GrayImage,
    cx: u32,
    cy: u32,
    angle: f32,
    pattern: &BriefPattern,
) -> Vec<u8> {
    let (sin, cos) = angle.sin_cos();
    let w = gray.width() as i32;
    let h = gray.height() as i32;
    let cx = cx as i32;
    let cy = cy as i32;
    let px = gray.as_raw();
    // No rotated offset reaches past the patch corner, so away from the
    // border the samples need no clamp.
    let reach = BRIEF_PATCH_RADIUS * 3 / 2;
    let inside = cx >= reach && cy >= reach && cx + reach < w && cy + reach < h;
    let mut desc = vec![0u8; 32];
    for (byte, pairs) in desc.iter_mut().zip(pattern.pairs.as_chunks::<8>().0) {
        for (bit, pair) in pairs.iter().enumerate() {
            let (ax, ay) = (pair.x1 as f32, pair.y1 as f32);
            let (bx, by) = (pair.x2 as f32, pair.y2 as f32);
            // Steer: rotate the pattern offsets by the keypoint orientation so
            // the sampled patch is aligned across views.
            let x1 = cx + (ax * cos - ay * sin).round() as i32;
            let y1 = cy + (ax * sin + ay * cos).round() as i32;
            let x2 = cx + (bx * cos - by * sin).round() as i32;
            let y2 = cy + (bx * sin + by * cos).round() as i32;
            let at = |x: i32, y: i32| {
                if inside {
                    px[(y * w + x) as usize]
                } else {
                    px[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize]
                }
            };
            *byte |= u8::from(at(x1, y1) < at(x2, y2)) << bit;
        }
    }
    desc
}

#[cfg(test)]
mod tests {

    #[test]
    fn fast9_detects_every_nine_pixel_arc_orientation() {
        for start in 0..16 {
            let mut gray = image::GrayImage::from_pixel(32, 32, image::Luma([100]));
            for i in 0..9 {
                let (dx, dy) = super::FAST_CIRCLE[(start + i) % 16];
                gray.put_pixel((16 + dx) as u32, (16 + dy) as u32, image::Luma([200]));
            }
            assert!(
                super::fast9_detect(&gray, 32, 32, 20, false).contains(&(16, 16)),
                "missed arc {start}"
            );
        }
    }
    use super::*;
    use image::{GrayImage, Luma};

    fn feature_config() -> FeatureConfig {
        FeatureConfig::default()
    }

    /// Textured test scene: sinusoidal blobs, high-frequency ripples, and
    /// sharp rectangles on a mid-gray background.
    fn scene(width: u32, height: u32, seed: u64) -> GrayImage {
        let mut rng = super::super::features::DeterministicRng::new(seed);
        let mut img = GrayImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let fx = x as f32;
                let fy = y as f32;
                let mut v = 128.0;
                v += 60.0 * (fx / 23.0).sin() * (fy / 17.0).cos();
                v += 40.0 * ((fx - 90.0).hypot(fy - 70.0) / 12.0).sin();
                v += 35.0 * ((fx - 180.0).hypot(fy - 150.0) / 9.0).sin();
                v += 45.0 * (fx / 3.5).sin() * (fy / 3.5).cos();
                v += (rng.next_f32() - 0.5) * 8.0;
                img.put_pixel(x, y, Luma([v.clamp(0.0, 255.0) as u8]));
            }
        }
        // Sharp rectangles give strong corners for FAST.
        for i in 0..8u32 {
            let rx = (rng.next_f32() * (width as f32 - 60.0)) as u32;
            let ry = (rng.next_f32() * (height as f32 - 60.0)) as u32;
            let rw = 10 + (rng.next_f32() * 30.0) as u32;
            let rh = 10 + (rng.next_f32() * 30.0) as u32;
            let bright = i % 2 == 0;
            for y in ry..(ry + rh).min(height) {
                for x in rx..(rx + rw).min(width) {
                    img.put_pixel(x, y, Luma([if bright { 235 } else { 20 }]));
                }
            }
        }
        img
    }

    #[test]
    fn detector_stages_equal_their_plain_versions() {
        let small = GrayImage::from_fn(23, 19, |x, y| Luma([(x * 37 + y * 91) as u8]));
        for gray in [scene(200, 150, 3), scene(97, 131, 9), small] {
            let (w, h) = gray.dimensions();
            for threshold in [2, 10, 20, 80] {
                let found = fast9_detect(&gray, w, h, threshold, true);
                assert_eq!(
                    found,
                    reference::fast9_detect_reference(&gray, w, h, threshold, false)
                );
            }
            // Every pixel, so the borders are covered too.
            let all: Vec<(u32, u32)> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).collect();
            assert_eq!(
                harris_score_all(&gray, &all, true),
                reference::harris_score_all_reference(&gray, &all, false)
            );
            let pattern = BriefPattern::new(1);
            for &(x, y) in all.iter().step_by(7) {
                let angle = intensity_centroid_orientation(&gray, x, y);
                assert_eq!(
                    angle,
                    reference::intensity_centroid_orientation_reference(&gray, x, y)
                );
                assert_eq!(
                    steered_brief(&gray, x, y, angle, &pattern),
                    reference::steered_brief_reference(&gray, x, y, angle, &pattern)
                );
            }
        }
    }

    #[test]
    fn a_keypoint_target_keeps_the_strongest_of_the_unlimited_set() {
        let gray = scene(320, 240, 21);
        let sorted = |target_keypoints: u32| {
            let mut found = detect(
                &gray,
                &FeatureConfig {
                    target_keypoints,
                    ..feature_config()
                },
            );
            found.sort_by(|a, b| {
                let key = |k: &KeypointDescriptor| (k.keypoint.x, k.keypoint.y);
                (b.keypoint.response.total_cmp(&a.keypoint.response))
                    .then_with(|| key(a).partial_cmp(&key(b)).unwrap())
            });
            found
        };
        let all = sorted(0);
        assert!(all.len() > 60);
        for target in [1, 25, 60] {
            let some = sorted(target);
            assert_eq!(some.len(), target as usize);
            for (a, b) in some.iter().zip(&all) {
                assert_eq!((a.keypoint, &a.descriptor), (b.keypoint, &b.descriptor));
            }
        }
    }

    fn detect(gray: &GrayImage, config: &FeatureConfig) -> Vec<KeypointDescriptor> {
        detect_orb_real(
            config,
            gray,
            0,
            1.0,
            1.0,
            None,
            KeypointSelection::Strongest,
        )
    }

    #[test]
    fn detects_keypoints_on_textured_scene() {
        let config = feature_config();
        let gray = scene(320, 240, 7);
        let kps = detect(&gray, &config);
        assert!(
            kps.len() >= 30,
            "expected >=30 keypoints on textured scene, got {}",
            kps.len()
        );
        // Determinism: identical inputs -> identical output.
        let kps2 = detect(&gray, &config);
        assert_eq!(kps.len(), kps2.len());
        for (a, b) in kps.iter().zip(kps2.iter()) {
            assert_eq!(a.keypoint.x, b.keypoint.x);
            assert_eq!(a.descriptor, b.descriptor);
        }
    }

    #[test]
    fn translated_scene_matches_to_ground_truth() {
        let config = feature_config();
        let gray_a = scene(320, 240, 11);
        // Translate right+down by 10 px (content shifts into the frame).
        let (dx, dy) = (10i32, 10i32);
        let mut gray_b = GrayImage::new(320, 240);
        for y in 0..240u32 {
            for x in 0..320u32 {
                let sx = x as i32 - dx;
                let sy = y as i32 - dy;
                if sx >= 0 && sy >= 0 && sx < 320 && sy < 240 {
                    *gray_b.get_pixel_mut(x, y) = *gray_a.get_pixel(sx as u32, sy as u32);
                }
            }
        }
        let kps_a = detect(&gray_a, &config);
        let kps_b = detect(&gray_b, &config);
        assert!(!kps_a.is_empty() && !kps_b.is_empty());

        // Nearest-descriptor matching with a Lowe-style ratio test.
        let mut correct = 0usize;
        let mut total = 0usize;
        for a in &kps_a {
            let Descriptor::Binary(da) = &a.descriptor else {
                continue;
            };
            let mut dists: Vec<u32> = kps_b
                .iter()
                .map(|b| {
                    b.descriptor
                        .hamming_distance(&Descriptor::Binary(da.clone()))
                })
                .collect();
            dists.sort_unstable();
            if dists.len() < 2 {
                continue;
            }
            if dists[0] as f32 >= 0.8 * dists[1] as f32 {
                continue;
            }
            total += 1;
            let best = kps_b
                .iter()
                .find(|b| {
                    b.descriptor
                        .hamming_distance(&Descriptor::Binary(da.clone()))
                        == dists[0]
                })
                .unwrap();
            let ex = best.keypoint.x - a.keypoint.x;
            let ey = best.keypoint.y - a.keypoint.y;
            if (ex - dx as f32).abs() <= 2.0 && (ey - dy as f32).abs() <= 2.0 {
                correct += 1;
            }
        }
        assert!(
            total >= 20 && correct * 5 >= total * 4,
            "weak translation matching: total={total} correct={correct}"
        );
    }

    #[test]
    fn exclusion_rect_drops_keypoints() {
        let config = feature_config();
        let gray = scene(320, 240, 13);
        let kps_all = detect(&gray, &config);
        // Exclude the entire image; nothing should survive.
        let excl = ControlPointExclusionInput {
            mask_red: None,
            mask_red_threshold: 255,
            rects: &[super::super::features::ExclusionRect {
                x: 0,
                y: 0,
                w: 320,
                h: 240,
            }],
        };
        let kps_none = detect_orb_real(
            &config,
            &gray,
            0,
            1.0,
            1.0,
            Some(excl),
            KeypointSelection::Strongest,
        );
        assert!(!kps_all.is_empty());
        assert!(kps_none.is_empty());
    }

    /// The parallel path must be bit-identical to the sequential one: same
    /// keypoint count, order, coordinates, responses, and descriptors.
    #[test]
    fn parallel_detection_matches_sequential_bit_for_bit() {
        let mut config = feature_config();
        config.pyramid_levels = 1;
        config.target_keypoints = 0; // keep everything, exercise the full set

        let gray = scene(512, 384, 21);

        config.threads = 1;
        let seq = detect(&gray, &config);
        config.threads = 0;
        let par = detect(&gray, &config);

        assert_eq!(seq.len(), par.len());
        for (a, b) in seq.iter().zip(par.iter()) {
            assert_eq!(a.keypoint.x, b.keypoint.x);
            assert_eq!(a.keypoint.y, b.keypoint.y);
            assert_eq!(a.keypoint.response.to_bits(), b.keypoint.response.to_bits());
            assert_eq!(
                a.keypoint.orientation.map(f32::to_bits),
                b.keypoint.orientation.map(f32::to_bits)
            );
            assert_eq!(a.descriptor, b.descriptor);
        }
        // With exclusions active too.
        let excl = ControlPointExclusionInput {
            mask_red: None,
            mask_red_threshold: 255,
            rects: &[super::super::features::ExclusionRect {
                x: 0,
                y: 0,
                w: 64,
                h: 64,
            }],
        };
        config.threads = 1;
        let seq_excl = detect_orb_real(
            &config,
            &gray,
            0,
            1.0,
            1.0,
            Some(excl),
            KeypointSelection::Strongest,
        );
        config.threads = 0;
        let par_excl = detect_orb_real(
            &config,
            &gray,
            0,
            1.0,
            1.0,
            Some(excl),
            KeypointSelection::Strongest,
        );
        assert_eq!(seq_excl.len(), par_excl.len());
        for (a, b) in seq_excl.iter().zip(par_excl.iter()) {
            assert_eq!(a.keypoint.x, b.keypoint.x);
            assert_eq!(a.descriptor, b.descriptor);
        }
    }
}

/// The plain per-pixel versions of the detector stages, as the definition the
/// fast ones are checked against.
#[cfg(test)]
mod reference {
    use super::*;

    pub(super) fn fast9_detect_reference(
        gray: &image::GrayImage,
        w: u32,
        h: u32,
        threshold: i32,
        parallel: bool,
    ) -> Vec<(u32, u32)> {
        let min_x = FAST_MARGIN;
        let min_y = FAST_MARGIN;
        let max_x = w - FAST_MARGIN;
        let max_y = h - FAST_MARGIN;
        if max_x <= min_x || max_y <= min_y {
            return Vec::new();
        }
        let row = gray.as_raw();
        let stride = w as usize;
        let fast_row = |y: u32| -> Vec<(u32, u32)> {
            let mut out = Vec::new();
            for x in min_x..max_x {
                let center = row[y as usize * stride + x as usize] as i32;
                let hi = center + threshold;
                let lo = center - threshold;
                let circle_at = |i: usize| -> i32 {
                    let (dx, dy) = FAST_CIRCLE[i];
                    row[(y as i32 + dy) as usize * stride + (x as i32 + dx) as usize] as i32
                };
                // A contiguous FAST-9 arc contains at least TWO of these
                // four samples. Requiring three is only valid for FAST-12.
                let mut bright_cross = 0;
                let mut dark_cross = 0;
                for &i in &[1usize, 5, 9, 13] {
                    let v = circle_at(i);
                    if v > hi {
                        bright_cross += 1;
                    } else if v < lo {
                        dark_cross += 1;
                    }
                }
                if bright_cross < 2 && dark_cross < 2 {
                    continue;
                }
                if !fast9_contiguous_reference(&circle_at, hi, lo) {
                    continue;
                }
                out.push((x, y));
            }
            out
        };

        if parallel {
            use rayon::prelude::*;
            (min_y..max_y)
                .into_par_iter()
                .flat_map_iter(&fast_row)
                .collect()
        } else {
            let mut out = Vec::new();
            for y in min_y..max_y {
                out.extend(fast_row(y));
            }
            out
        }
    }

    pub(super) fn fast9_contiguous_reference(
        circle_at: &impl Fn(usize) -> i32,
        hi: i32,
        lo: i32,
    ) -> bool {
        let mut states = [0i8; 16];
        for (i, state) in states.iter_mut().enumerate() {
            let v = circle_at(i);
            *state = if v > hi {
                1
            } else if v < lo {
                -1
            } else {
                0
            };
        }
        for polarity in [1i8, -1i8] {
            // Longest circular run of `polarity` (double traversal wraps around).
            let mut best = 0;
            let mut run = 0;
            for i in 0..32 {
                if states[i % 16] == polarity {
                    run += 1;
                    best = best.max(run);
                } else {
                    run = 0;
                }
            }
            if best >= 9 {
                return true;
            }
        }
        false
    }

    pub(super) fn harris_score_all_reference(
        gray: &image::GrayImage,
        candidates: &[(u32, u32)],
        parallel: bool,
    ) -> Vec<(u32, u32, f32)> {
        let w = gray.width() as i32;
        let h = gray.height() as i32;
        let px = gray.as_raw();
        let stride = w as usize;
        let at = |x: i32, y: i32| -> f32 { px[y as usize * stride + x as usize] as f32 };
        let sobel_x = |x: i32, y: i32| -> f32 {
            -at(x - 1, y - 1) + at(x + 1, y - 1) - 2.0 * at(x - 1, y) + 2.0 * at(x + 1, y)
                - at(x - 1, y + 1)
                + at(x + 1, y + 1)
        };
        let sobel_y = |x: i32, y: i32| -> f32 {
            -at(x - 1, y - 1) - 2.0 * at(x, y - 1) - at(x + 1, y - 1)
                + at(x - 1, y + 1)
                + 2.0 * at(x, y + 1)
                + at(x + 1, y + 1)
        };

        let score = |&(x, y): &(u32, u32)| -> Option<(u32, u32, f32)> {
            let (cx, cy) = (x as i32, y as i32);
            if cx < 1 || cy < 1 || cx >= w - 1 || cy >= h - 1 {
                return None;
            }
            let mut sxx = 0.0f32;
            let mut syy = 0.0f32;
            let mut sxy = 0.0f32;
            for dy in -3..=3 {
                for dx in -3..=3 {
                    let (sx, sy) = (cx + dx, cy + dy);
                    if sx < 1 || sy < 1 || sx >= w - 1 || sy >= h - 1 {
                        continue;
                    }
                    let ix = sobel_x(sx, sy);
                    let iy = sobel_y(sx, sy);
                    sxx += ix * ix;
                    syy += iy * iy;
                    sxy += ix * iy;
                }
            }
            let trace = sxx + syy;
            let det = sxx * syy - sxy * sxy;
            let response = det - 0.04 * trace * trace;
            Some((x, y, response.max(0.0)))
        };

        if parallel {
            use rayon::prelude::*;
            candidates.par_iter().filter_map(&score).collect()
        } else {
            candidates.iter().filter_map(&score).collect()
        }
    }

    pub(super) fn intensity_centroid_orientation_reference(
        gray: &image::GrayImage,
        cx: u32,
        cy: u32,
    ) -> f32 {
        let mut m10 = 0.0f64;
        let mut m01 = 0.0f64;
        let r = BRIEF_PATCH_RADIUS;
        let r2 = r * r;
        let w = gray.width() as i32;
        let h = gray.height() as i32;
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy > r2 {
                    continue;
                }
                // Clamp to the image so tiny images (< patch size) still work.
                let x = (cx as i32 + dx).clamp(0, w - 1);
                let y = (cy as i32 + dy).clamp(0, h - 1);
                let v = gray.get_pixel(x as u32, y as u32).0[0] as f64;
                m10 += v * dx as f64;
                m01 += v * dy as f64;
            }
        }
        (m01 as f32).atan2(m10 as f32)
    }

    pub(super) fn steered_brief_reference(
        gray: &image::GrayImage,
        cx: u32,
        cy: u32,
        angle: f32,
        pattern: &BriefPattern,
    ) -> Vec<u8> {
        let (sin, cos) = angle.sin_cos();
        let w = gray.width() as i32;
        let h = gray.height() as i32;
        let cx = cx as i32;
        let cy = cy as i32;
        let mut desc = vec![0u8; 32];
        for (i, pair) in pattern.pairs.iter().enumerate() {
            let (ax, ay) = (pair.x1 as f32, pair.y1 as f32);
            let (bx, by) = (pair.x2 as f32, pair.y2 as f32);
            // Steer: rotate the pattern offsets by the keypoint orientation so the
            // sampled patch is aligned across views.
            let x1 = cx + (ax * cos - ay * sin).round() as i32;
            let y1 = cy + (ax * sin + ay * cos).round() as i32;
            let x2 = cx + (bx * cos - by * sin).round() as i32;
            let y2 = cy + (bx * sin + by * cos).round() as i32;
            let p1 = gray
                .get_pixel(x1.clamp(0, w - 1) as u32, y1.clamp(0, h - 1) as u32)
                .0[0];
            let p2 = gray
                .get_pixel(x2.clamp(0, w - 1) as u32, y2.clamp(0, h - 1) as u32)
                .0[0];
            if p1 < p2 {
                desc[i / 8] |= 1 << (i % 8);
            }
        }
        desc
    }
}
