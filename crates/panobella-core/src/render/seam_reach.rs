//! Where each source image can influence a seam-blended panorama.
//!
//! With a seam map an image's blend weight is zero outside the area it owns
//! and the narrow transition around it. A multiband blend also reads the
//! image within the reach of its pyramid filters from that area, and nowhere
//! else: every farther sample is multiplied by an exact zero. On sets with
//! many overlapping images most covered samples are of that kind, so the warp
//! asks this map before it samples (2026-12-25).

use crate::seam::SeamMap;

/// Images that can influence each square cell of the canvas.
pub(crate) struct SeamReach {
    cols: usize,
    rows: usize,
    /// Bit set of image indices per cell, `words` words each.
    words: usize,
    images: Vec<u64>,
}

impl SeamReach {
    /// A multiple of the warp grid's cell, so a warp cell lies in one of ours.
    const CELL: usize = 32;

    /// Map for `n` images that reach `distance` pixels (in x and in y) past
    /// their labels.
    pub(crate) fn new(seam: &SeamMap, n: usize, distance: u32) -> Self {
        use rayon::prelude::*;
        let SeamMap::LabelMap {
            width,
            height,
            labels,
        } = seam;
        let (w, h) = (*width as usize, *height as usize);
        let (cols, rows) = (w.div_ceil(Self::CELL), h.div_ceil(Self::CELL));
        let words = n.div_ceil(64).max(1);
        let mut owned = vec![0u64; cols * rows * words];
        if owned.is_empty() {
            return Self {
                cols,
                rows,
                words,
                images: owned,
            };
        }
        owned
            .par_chunks_mut(cols * words)
            .zip(labels.par_chunks(w * Self::CELL))
            .for_each(|(cells, labels)| {
                for row in labels.chunks_exact(w) {
                    for (cell, run) in cells.chunks_exact_mut(words).zip(row.chunks(Self::CELL)) {
                        for &label in run {
                            if usize::from(label) < n {
                                cell[usize::from(label) / 64] |= 1 << (label % 64);
                            }
                        }
                    }
                }
            });
        // Cells `d` apart have pixels as close as `(d - 1) * CELL + 1`.
        let reach = (distance as usize).div_ceil(Self::CELL);
        let mut across = vec![0u64; owned.len()];
        for (from, to) in owned
            .chunks_exact(cols * words)
            .zip(across.chunks_exact_mut(cols * words))
        {
            for (x, to) in to.chunks_exact_mut(words).enumerate() {
                for near in from
                    .chunks_exact(words)
                    .take(x + reach + 1)
                    .skip(x.saturating_sub(reach))
                {
                    to.iter_mut().zip(near).for_each(|(to, near)| *to |= near);
                }
            }
        }
        let mut images = vec![0u64; owned.len()];
        for (y, to) in images.chunks_exact_mut(cols * words).enumerate() {
            for near in across
                .chunks_exact(cols * words)
                .take(y + reach + 1)
                .skip(y.saturating_sub(reach))
            {
                to.iter_mut().zip(near).for_each(|(to, near)| *to |= near);
            }
        }
        Self {
            cols,
            rows,
            words,
            images,
        }
    }

    /// Whether image `i` can influence canvas pixel `(x, y)`.
    #[inline]
    pub(crate) fn needs(&self, i: usize, x: u32, y: u32) -> bool {
        self.cell_needs(i, x as usize / Self::CELL, y as usize / Self::CELL)
    }

    #[inline]
    fn cell_needs(&self, i: usize, cx: usize, cy: usize) -> bool {
        self.images[(cy * self.cols + cx) * self.words + i / 64] >> (i % 64) & 1 != 0
    }

    /// Whether image `i` can influence any pixel of the rectangle.
    pub(crate) fn needs_in(&self, i: usize, (x0, y0, w, h): (u32, u32, u32, u32)) -> bool {
        let cells = |start: u32, len: u32, count: usize| {
            start as usize / Self::CELL..((start + len) as usize).div_ceil(Self::CELL).min(count)
        };
        cells(y0, h, self.rows)
            .any(|cy| cells(x0, w, self.cols).any(|cx| self.cell_needs(i, cx, cy)))
    }

    /// Mean number of images per canvas pixel that can influence it.
    pub(crate) fn mean_images(&self) -> f64 {
        let set: u64 = self.images.iter().map(|w| u64::from(w.count_ones())).sum();
        set as f64 / (self.cols * self.rows).max(1) as f64
    }
}

/// How far the multiband blend with `levels` levels reads an image past its
/// positive weights: the weights spread by the decimation filters down to the
/// coarsest expanded level (`2^(levels-1)` px), the expansion there reads two
/// coarse samples more (`2^levels`), and those gather as much again.
pub(crate) fn multiband_reach(levels: u32) -> u32 {
    5 << levels.clamp(1, 16).saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blend::{multiband::MultiBandBlender, BlendTileContext, Blender};

    #[test]
    fn covers_every_pixel_within_the_distance_and_stays_tight() {
        let (w, h) = (300u32, 210u32);
        let mut labels = vec![70u16; (w * h) as usize];
        for y in 90..100 {
            for x in 120..131 {
                labels[(y * w + x) as usize] = 3;
            }
        }
        labels[0] = u16::MAX;
        let map = SeamReach::new(
            &SeamMap::LabelMap {
                width: w,
                height: h,
                labels,
            },
            71,
            40,
        );
        for y in 0..h {
            for x in 0..w {
                let gap = |v: u32, lo: u32, hi: u32| lo.saturating_sub(v).max(v.saturating_sub(hi));
                let distance = gap(x, 120, 130).max(gap(y, 90, 99));
                if distance <= 40 {
                    assert!(map.needs(3, x, y), "({x}, {y})");
                }
                if distance > 40 + 2 * SeamReach::CELL as u32 {
                    assert!(!map.needs(3, x, y), "({x}, {y})");
                }
                assert!(map.needs(70, x, y));
                assert!(!map.needs(5, x, y));
            }
        }
        assert!(map.needs_in(3, (0, 0, 81, 51)));
        assert!(!map.needs_in(3, (0, 0, 32, 32)));
        assert!(map.mean_images() > 1.0 && map.mean_images() < 2.0);
    }

    /// Samples past [`multiband_reach`] do not change a single bit.
    #[test]
    fn the_blend_never_reads_past_its_reach() {
        let (w, h) = (700usize, 40usize);
        for levels in 1..=6u32 {
            let reach = multiband_reach(levels) as usize;
            let plate = |phase: usize| -> Vec<f32> {
                (0..w * h * 3)
                    .map(|k| ((k * 7919 + phase * 104_729) % 1009) as f32 / 1009.0)
                    .collect()
            };
            let seam = 300;
            let weights = [0usize, 1].map(|i| -> Vec<f32> {
                (0..w * h)
                    .map(|p| f32::from(u8::from((p % w >= seam) == (i == 1))))
                    .collect()
            });
            let full = [plate(1), plate(2)];
            let mut cut = full.clone();
            for p in 0..w * h {
                let x = p % w;
                if x > seam - 1 + reach {
                    cut[0][3 * p..3 * p + 3].fill(0.0);
                }
                if x + reach < seam {
                    cut[1][3 * p..3 * p + 3].fill(0.0);
                }
            }
            assert!(levels > 5 || cut != full);
            let render = |tiles: &[Vec<f32>]| {
                MultiBandBlender { levels, feather: 0 }
                    .blend_tile(&BlendTileContext {
                        tile_w: w as u32,
                        tile_h: h as u32,
                        image_tiles_rgb: tiles,
                        weight_tiles: &weights,
                        score_tiles: None,
                        validity_tiles: None,
                    })
                    .unwrap()
                    .rgba
            };
            assert!(render(&full) == render(&cut), "{levels} levels");
        }
    }
}
