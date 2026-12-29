use crate::{
    blend::pyramid::{
        build_gaussian_pyramid_scalar, for_row_bands, gaussian_downsample_rgb_base,
        ExpansionScratch, RgbExpansion, RgbLevel, ScalarLevel, BAND_ROWS, PARALLEL_MIN_SAMPLES,
    },
    blend::{box_blur_weights, softened_weights, BlendTileContext, Blender, TileRGBA},
    Error,
};

#[derive(Debug, Clone)]
pub struct MultiBandBlender {
    pub levels: u32,
    pub feather: u16,
}

impl Default for MultiBandBlender {
    fn default() -> Self {
        Self {
            levels: 6,
            feather: 0,
        }
    }
}

impl Blender for MultiBandBlender {
    fn blend_tile(&self, ctx: &BlendTileContext) -> Result<TileRGBA, Error> {
        self.blend_with_coarse_feather(ctx, 0)
    }
}

/// Use a wider exposure transition while retaining seam weights in the
/// high-frequency bands that carry subject outlines and fine structure.
pub(crate) struct CoarseFeatherBlender {
    pub levels: u32,
    pub radius: u16,
}

impl Blender for CoarseFeatherBlender {
    fn blend_tile(&self, ctx: &BlendTileContext) -> Result<TileRGBA, Error> {
        MultiBandBlender {
            levels: self.levels,
            feather: 0,
        }
        .blend_with_coarse_feather(ctx, self.radius)
    }
}

/// Weighted sum of one pyramid band over the images of a tile.
struct LevelAcc {
    w: u32,
    h: u32,
    rgb: Vec<f32>,
    weight: Vec<f32>,
}

impl LevelAcc {
    fn new(w: u32, h: u32) -> Self {
        let px = w as usize * h as usize;
        Self {
            w,
            h,
            rgb: vec![0.0; px * 3],
            weight: vec![0.0; px],
        }
    }

    /// Add one image's band: `fine` minus the expansion of the next `coarse`
    /// level (the coarsest level itself without one), times its weights.
    fn add_band(
        &mut self,
        fine: &[f32],
        coarse: Option<&RgbLevel>,
        weights: &[f32],
        score: Option<&[f32]>,
    ) {
        use rayon::prelude::*;
        let w = self.w as usize;
        let up = coarse.map(|coarse| RgbExpansion::new(coarse, self.w, self.h));
        let band = |(band, (rgb, sums)): (usize, (&mut [f32], &mut [f32]))| {
            let mut scratch = ExpansionScratch::default();
            let mut expanded = vec![0.0f32; if up.is_some() { w * 3 } else { 0 }];
            let mut scored = Vec::new();
            for (r, (rgb, sums)) in rgb
                .chunks_exact_mut(w * 3)
                .zip(sums.chunks_exact_mut(w))
                .enumerate()
            {
                let y = band * BAND_ROWS + r;
                let row = y * w..(y + 1) * w;
                let mut weights = &weights[row.clone()];
                if let Some(score) = score {
                    scored.clear();
                    scored.extend(
                        weights
                            .iter()
                            .zip(&score[row.clone()])
                            .map(|(w, s)| w.max(0.0) * s.max(0.0)),
                    );
                    weights = &scored;
                }
                let Some(first) = weights.iter().position(|&v| v > 0.0) else {
                    continue;
                };
                let last = weights.iter().rposition(|&v| v > 0.0).unwrap_or(first);
                let (x0, x1) = (first & !1, last + 1);
                let fine = &fine[(row.start + x0) * 3..(row.start + x1) * 3];
                let weights = &weights[x0..x1];
                let pixels = rgb[x0 * 3..x1 * 3]
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(&mut sums[x0..x1])
                    .zip(fine.as_chunks::<3>().0)
                    .zip(weights);
                if let Some(up) = &up {
                    up.row(y, x0, x1, &mut scratch, &mut expanded);
                    for ((((rgb, sum), fine), weight), up) in
                        pixels.zip(expanded.as_chunks::<3>().0)
                    {
                        let weight = weight.max(0.0);
                        *sum += weight;
                        for c in 0..3 {
                            rgb[c] += (fine[c] - up[c]) * weight;
                        }
                    }
                } else {
                    for (((rgb, sum), fine), weight) in pixels {
                        let weight = weight.max(0.0);
                        *sum += weight;
                        for c in 0..3 {
                            rgb[c] += fine[c] * weight;
                        }
                    }
                }
            }
        };
        if self.rgb.len() < PARALLEL_MIN_SAMPLES {
            let rows = BAND_ROWS * w;
            self.rgb
                .chunks_mut(rows * 3)
                .zip(self.weight.chunks_mut(rows))
                .enumerate()
                .for_each(band);
        } else {
            let rows = BAND_ROWS * w;
            self.rgb
                .par_chunks_mut(rows * 3)
                .zip(self.weight.par_chunks_mut(rows))
                .enumerate()
                .for_each(band);
        }
    }

    /// The band's weighted mean, zero where no image has weight.
    fn weighted_mean(mut self) -> RgbLevel {
        use rayon::prelude::*;
        const CHUNK: usize = 4096;
        self.rgb
            .par_chunks_mut(CHUNK * 3)
            .zip(self.weight.par_chunks(CHUNK))
            .for_each(|(rgb, weight)| {
                for (rgb, &sum) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(weight) {
                    if sum > 1e-12 {
                        *rgb = rgb.map(|v| v / sum);
                    } else {
                        *rgb = [0.0; 3];
                    }
                }
            });
        RgbLevel {
            w: self.w,
            h: self.h,
            data: self.rgb,
        }
    }
}

impl MultiBandBlender {
    fn blend_with_coarse_feather(
        &self,
        ctx: &BlendTileContext,
        coarse_radius: u16,
    ) -> Result<TileRGBA, Error> {
        let w = ctx.tile_w;
        let h = ctx.tile_h;
        let n = ctx.image_tiles_rgb.len().min(ctx.weight_tiles.len());
        if w == 0 || h == 0 || n == 0 {
            return Ok(TileRGBA {
                w,
                h,
                rgba: vec![0.0; (w as usize) * (h as usize) * 4],
                image_index: None,
            });
        }
        let score_tiles = ctx.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);
        let base_weights = softened_weights(
            &ctx.weight_tiles[..n],
            ctx.validity_tiles,
            w,
            h,
            self.feather,
        );
        let weight_at = |i: usize, p: usize| -> f32 {
            if base_weights.is_empty() {
                ctx.weight_tiles[i][p]
            } else {
                base_weights[i][p]
            }
        };

        // An image whose weights are <= 0 over the whole work tile adds
        // nothing at any level (Gaussian/box blurs of non-positive weights
        // stay non-positive, and the accumulation skips `wv <= 0`), so its
        // pyramids are not built (2026-12-08 render-speed work; most source
        // images miss most tiles of a large panorama). Output is identical.
        //
        // The images stream into per-level accumulators in index order, one
        // image's pyramid alive at a time. A level's Laplacian is formed row by
        // row while it is accumulated, and only where the image has weight.
        let px_count = (w as usize) * (h as usize);
        let build = |i: usize| -> (Vec<RgbLevel>, Vec<ScalarLevel>, Option<Vec<ScalarLevel>>) {
            let base_w = ScalarLevel {
                w,
                h,
                data: (0..px_count).map(|p| weight_at(i, p)).collect(),
            };
            let coarse_rgb =
                gaussian_downsample_rgb_base(&ctx.image_tiles_rgb[i], w, h, self.levels);
            let mut g_w = build_gaussian_pyramid_scalar(base_w, self.levels);
            if coarse_radius > 0 && g_w.len() > 1 {
                let radius = usize::from(coarse_radius);
                let mut softened = box_blur_weights(&g_w[0].data, w as usize, h as usize, radius);
                if let Some(valid) = ctx.validity_tiles.and_then(|tiles| tiles.get(i)) {
                    for (weight, &covered) in softened.iter_mut().zip(valid) {
                        if covered == 0 {
                            *weight = 0.0;
                        }
                    }
                }
                let wide = build_gaussian_pyramid_scalar(
                    ScalarLevel {
                        w,
                        h,
                        data: softened,
                    },
                    self.levels,
                );
                // Increase the protected detail scale with the feather
                // radius so resizing the output keeps the same subjects.
                let first_coarse = (radius / 8).max(2).ilog2() as usize;
                let first_coarse = first_coarse.clamp(1, g_w.len() - 1);
                g_w.splice(first_coarse.., wide.into_iter().skip(first_coarse));
            }
            let s_pyr = score_tiles.map(|s| {
                let base_s = ScalarLevel {
                    w,
                    h,
                    data: s[i].clone(),
                };
                build_gaussian_pyramid_scalar(base_s, self.levels)
            });
            (coarse_rgb, g_w, s_pyr)
        };

        let mut accs: Vec<LevelAcc> = Vec::new();
        let mut levels = usize::MAX;
        let mut any_active = false;
        for (i, tile_rgb) in ctx.image_tiles_rgb.iter().enumerate().take(n) {
            if (0..px_count).all(|p| weight_at(i, p) <= 0.0) {
                continue;
            }
            any_active = true;
            let (coarse, ww, sp) = build(i);
            levels = levels.min(coarse.len() + 1).min(ww.len());
            if accs.is_empty() {
                accs = ww
                    .iter()
                    .map(|level| LevelAcc::new(level.w, level.h))
                    .collect();
            }
            for (l, (acc, ww)) in accs.iter_mut().zip(&ww).enumerate().take(coarse.len() + 1) {
                debug_assert_eq!((ww.w, ww.h), (acc.w, acc.h));
                let fine = match l {
                    0 => tile_rgb,
                    _ => &coarse[l - 1].data,
                };
                let score = sp
                    .as_ref()
                    .map(|sp| sp[l.min(sp.len() - 1)].data.as_slice());
                acc.add_band(fine, coarse.get(l), &ww.data, score);
            }
        }

        if !any_active {
            // Every image skipped: the full build would blend all-zero
            // levels and reconstruct zeros with alpha 1.
            let mut rgba = vec![0.0f32; px_count * 4];
            for px in rgba.as_chunks_mut::<4>().0 {
                px[3] = 1.0;
            }
            let image_index = score_tiles.map(|_| vec![u16::MAX; px_count]);
            return Ok(TileRGBA {
                w,
                h,
                rgba,
                image_index,
            });
        }
        if levels == 0 {
            return Ok(TileRGBA {
                w,
                h,
                rgba: vec![0.0; (w as usize) * (h as usize) * 4],
                image_index: None,
            });
        }
        // Level-0 score of image `i` (a Gaussian pyramid's level 0 is its
        // base); images skipped above have no positive weight anywhere.
        let s_level0 =
            |i: usize, p: usize| -> f64 { score_tiles.map_or(1.0, |s| s[i][p].max(0.0) as f64) };

        accs.truncate(levels);
        let mut bands = accs.into_iter().map(LevelAcc::weighted_mean).rev();
        let mut recon = bands.next().expect("at least one level");
        for mut band in bands {
            let row_len = band.w as usize * 3;
            let up = RgbExpansion::new(&recon, band.w, band.h);
            for_row_bands(&mut band.data, row_len, band.h as usize, |rows, y0, y1| {
                let mut scratch = ExpansionScratch::default();
                let mut line = vec![0.0f32; row_len];
                for (y, row) in (y0..y1).zip(rows.chunks_exact_mut(row_len)) {
                    up.row(y, 0, row_len / 3, &mut scratch, &mut line);
                    for (d, u) in row.iter_mut().zip(&line) {
                        *d += *u;
                    }
                }
            });
            recon = band;
        }

        let mut rgba = vec![0.0f32; (w as usize) * (h as usize) * 4];
        for p in 0..(w as usize) * (h as usize) {
            let si = p * 3;
            let di = p * 4;
            rgba[di] = recon.data[si];
            rgba[di + 1] = recon.data[si + 1];
            rgba[di + 2] = recon.data[si + 2];
            rgba[di + 3] = 1.0;
        }

        let image_index = score_tiles.map(|_| {
            let px = (w as usize) * (h as usize);
            let mut idx = vec![u16::MAX; px];
            for (p, slot) in idx.iter_mut().enumerate() {
                let mut best = 0.0f64;
                for i in 0..n {
                    let wv = (weight_at(i, p).max(0.0) as f64) * s_level0(i, p);
                    if wv > 0.0 && (*slot == u16::MAX || wv > best) {
                        best = wv;
                        *slot = i as u16;
                    }
                }
            }
            idx
        });

        Ok(TileRGBA {
            w,
            h,
            rgba,
            image_index,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_mean_without_scores_matches_previous_behavior() {
        let image_tiles_rgb = [vec![1.0f32; 12], vec![0.0f32; 12]];
        let weight_tiles = [vec![0.75f32; 4], vec![0.25f32; 4]];
        let ctx = BlendTileContext {
            tile_w: 4,
            tile_h: 1,
            image_tiles_rgb: &image_tiles_rgb,
            weight_tiles: &weight_tiles,
            score_tiles: None,
            validity_tiles: None,
        };
        let out = MultiBandBlender {
            levels: 2,
            feather: 0,
        }
        .blend_tile(&ctx)
        .unwrap();
        assert!((out.rgba[0] - 0.75).abs() < 1e-6);
        assert!(out.image_index.is_none());
    }

    #[test]
    fn feather_softens_hard_weights() {
        let image_tiles_rgb = [vec![1.0f32; 12], vec![0.0f32; 12]];
        let weight_tiles = [vec![1.0, 1.0, 0.0, 0.0], vec![0.0, 0.0, 1.0, 1.0]];
        let ctx = BlendTileContext {
            tile_w: 4,
            tile_h: 1,
            image_tiles_rgb: &image_tiles_rgb,
            weight_tiles: &weight_tiles,
            score_tiles: None,
            validity_tiles: None,
        };
        let hard = MultiBandBlender {
            levels: 1,
            feather: 0,
        }
        .blend_tile(&ctx)
        .unwrap();
        let soft = MultiBandBlender {
            levels: 1,
            feather: 1,
        }
        .blend_tile(&ctx)
        .unwrap();
        assert!((hard.rgba[4] - 1.0).abs() < 1e-6);
        assert!(hard.rgba[8].abs() < 1e-6);
        assert!(
            (soft.rgba[4] - 2.0 / 3.0).abs() < 1e-6,
            "px1={}",
            soft.rgba[4]
        );
        assert!(
            (soft.rgba[8] - 1.0 / 3.0).abs() < 1e-6,
            "px2={}",
            soft.rgba[8]
        );
    }

    #[test]
    fn coarse_feather_widens_a_tone_transition_and_keeps_a_thin_outline() {
        const WIDTH: usize = 192;
        const HEIGHT: usize = 64;
        const SEAM: usize = WIDTH / 2;
        let background = [
            vec![0.035; WIDTH * HEIGHT * 3],
            vec![0.075; WIDTH * HEIGHT * 3],
        ];
        let mut with_line = background.clone();
        let mut weights = [vec![0.0; WIDTH * HEIGHT], vec![0.0; WIDTH * HEIGHT]];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let p = y * WIDTH + x;
                weights[usize::from(x >= SEAM)][p] = 1.0;
                if x == SEAM - 2 {
                    with_line[0][3 * p..3 * p + 3].fill(0.005);
                }
            }
        }
        let render = |images: &[Vec<f32>], blend: &dyn Blender| {
            blend
                .blend_tile(&BlendTileContext {
                    tile_w: WIDTH as u32,
                    tile_h: HEIGHT as u32,
                    image_tiles_rgb: images,
                    weight_tiles: &weights,
                    score_tiles: None,
                    validity_tiles: None,
                })
                .unwrap()
        };
        let hard = MultiBandBlender {
            levels: 4,
            feather: 0,
        };
        let full = MultiBandBlender {
            levels: 4,
            feather: 32,
        };
        let coarse = CoarseFeatherBlender {
            levels: 4,
            radius: 32,
        };
        let read = |tile: &TileRGBA, x| tile.rgba[4 * (HEIGHT / 2 * WIDTH + x)];
        let across = |tile: &TileRGBA| read(tile, SEAM + 10) - read(tile, SEAM - 10);
        let base = render(&background, &hard);
        let soft = render(&background, &coarse);
        assert!(across(&soft) < 0.65 * across(&base));
        let strength = |blend: &dyn Blender| {
            let clean = render(&background, blend);
            let detailed = render(&with_line, blend);
            read(&clean, SEAM - 2) - read(&detailed, SEAM - 2)
        };
        assert!(strength(&coarse) > 0.88 * strength(&hard));
        assert!(strength(&coarse) > 1.3 * strength(&full));
    }

    #[test]
    fn score_channel_records_winning_index() {
        let image_tiles_rgb = [vec![0.5f32; 12], vec![0.5f32; 12]];
        let weight_tiles = [vec![1.0f32; 4], vec![1.0f32; 4]];
        let scores = [vec![0.25f32; 4], vec![1.0f32; 4]];
        let ctx = BlendTileContext {
            tile_w: 4,
            tile_h: 1,
            image_tiles_rgb: &image_tiles_rgb,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&scores),
            validity_tiles: None,
        };
        let out = MultiBandBlender {
            levels: 2,
            feather: 0,
        }
        .blend_tile(&ctx)
        .unwrap();
        let idx = out.image_index.expect("index present with scores");
        assert_eq!(idx, vec![1, 1, 1, 1]);
        assert!((out.rgba[0] - 0.5).abs() < 1e-6);
    }

    // ---- coverage-convention regressions (blend::mod docs) ----

    const FLAT_TOL: f32 = 1.0 / 1024.0;

    /// Two identical constant 0.5 sources must blend to exactly 0.5: blending
    /// zero-filled plates rendered min 0.49092296 / max 0.83579874. With
    /// full-coverage samples (what the render now stores) the Laplacian bands
    /// of a constant field vanish and the per-level normalized blend
    /// reconstructs the constant exactly — for crossfade AND hard-cut weights.
    #[test]
    fn flat_field_two_constant_sources_is_exact() {
        let (w, h) = (256u32, 64u32);
        let px = (w * h) as usize;
        for crossfade in [false, true] {
            let rgb = vec![vec![0.5f32; px * 3]; 2];
            let mut weights = vec![vec![0.0f32; px]; 2];
            let validity = vec![vec![1u8; px]; 2];
            for y in 0..h {
                for x in 0..w {
                    let p = (y * w + x) as usize;
                    let raw = if crossfade {
                        // 8px linear crossfade centered on the seam, weights
                        // complementary (sum 1 everywhere).
                        ((x as f32 - 124.0) / 8.0).clamp(0.0, 1.0)
                    } else if x < w / 2 {
                        1.0
                    } else {
                        0.0
                    };
                    weights[0][p] = raw;
                    weights[1][p] = 1.0 - raw;
                }
            }
            let ctx = BlendTileContext {
                tile_w: w,
                tile_h: h,
                image_tiles_rgb: &rgb,
                weight_tiles: &weights,
                score_tiles: None,
                validity_tiles: Some(&validity),
            };
            let blend = MultiBandBlender {
                levels: 6,
                feather: 0,
            }
            .blend_tile(&ctx)
            .unwrap();
            let vals: Vec<_> = blend.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
            let min = vals.iter().copied().fold(f32::INFINITY, f32::min);
            let max = vals.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            assert!(
                (min - 0.5).abs() <= FLAT_TOL && (max - 0.5).abs() <= FLAT_TOL,
                "crossfade={crossfade}: min={min}, max={max}, expected 0.5 ± {FLAT_TOL}"
            );
        }
    }

    /// Same flat field with feather softening active: softening spreads the
    /// weight field, and with the validity mask the spread stays on sampled
    /// pixels, so the constant is preserved (and the two complementary
    /// softened weight fields still sum to 1).
    #[test]
    fn flat_field_with_feather_softening_is_exact() {
        let (w, h) = (256u32, 64u32);
        let px = (w * h) as usize;
        let rgb = vec![vec![0.5f32; px * 3]; 2];
        let mut weights = vec![vec![0.0f32; px]; 2];
        let validity = vec![vec![1u8; px]; 2];
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                let raw = ((x as f32 - 124.0) / 8.0).clamp(0.0, 1.0);
                weights[0][p] = raw;
                weights[1][p] = 1.0 - raw;
            }
        }
        let ctx = BlendTileContext {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &rgb,
            weight_tiles: &weights,
            score_tiles: None,
            validity_tiles: Some(&validity),
        };
        let blend = MultiBandBlender {
            levels: 6,
            feather: 8,
        }
        .blend_tile(&ctx)
        .unwrap();
        let vals: Vec<_> = blend.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
        let min = vals.iter().copied().fold(f32::INFINITY, f32::min);
        let max = vals.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (min - 0.5).abs() <= FLAT_TOL && (max - 0.5).abs() <= FLAT_TOL,
            "feather=8: min={min}, max={max}, expected 0.5 ± {FLAT_TOL}"
        );
    }

    /// Partial coverage (the real renderer geometry): each image is sampled
    /// only over its own strip, plates are 0 outside it, weights are
    /// complementary in the overlap and zero where an image is not sampled.
    /// The blend must (a) reconstruct 0.5 in the deep interior, (b) not pull
    /// black from the unsampled plate regions beyond a small bounded
    /// residual (the coarse Gaussian tail — see the module docs), and
    /// (c) keep genuinely uncovered pixels at 0 (holes).
    #[test]
    fn flat_field_partial_coverage_stays_flat_and_keeps_holes() {
        let (w, h) = (256u32, 64u32);
        let px = (w * h) as usize;
        // Image 0 sampled on [0,160), image 1 on [96,256). Overlap [96,160).
        let (cov0, cov1) = (160usize, 96usize);
        let mut rgb = vec![vec![0.0f32; px * 3]; 2];
        let mut weights = vec![vec![0.0f32; px]; 2];
        let mut validity = vec![vec![0u8; px]; 2];
        for y in 0..h as usize {
            for xu in 0..w as usize {
                let p = y * w as usize + xu;
                if xu < cov0 {
                    rgb[0][p * 3..p * 3 + 3].fill(0.5);
                    validity[0][p] = 1;
                }
                if xu >= cov1 {
                    rgb[1][p * 3..p * 3 + 3].fill(0.5);
                    validity[1][p] = 1;
                }
                // Crossfade across the overlap interior [104, 152] (away
                // from both coverage edges), complementary weights: image 0
                // owns up to the fade, image 1 from it. [96, 104) is image
                // 1's sampled-but-unowned strip (weight 0, validity 1).
                let raw = ((xu as f32 - 104.0) / 48.0).clamp(0.0, 1.0);
                weights[0][p] = if xu < cov0 { 1.0 - raw } else { 0.0 };
                weights[1][p] = if xu >= cov1 { raw } else { 0.0 };
            }
        }
        let ctx = BlendTileContext {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &rgb,
            weight_tiles: &weights,
            score_tiles: None,
            validity_tiles: Some(&validity),
        };
        let blend = MultiBandBlender {
            levels: 6,
            feather: 0,
        }
        .blend_tile(&ctx)
        .unwrap();
        let at = |x: usize, y: usize| blend.rgba[(y * w as usize + x) * 4];
        // Deep interior, far from every coverage edge (the coarse Gaussian
        // tail of the unsampled plate regions cannot reach): 0.5 within
        // 1e-3. Canary against the zero-fill halo mechanism, which produced
        // 0.491..0.836 — two orders of magnitude above this bar. Measured
        // under the align-corners pyr_up mapping: <= 5e-4; under the
        // stride-2-consistent mapping (pyramid.rs, 2026-11-05 P4 deep dive)
        // the tail lands slightly differently: max 6.4e-4 at x=40 (the
        // documented covered-span band below is unchanged and stays the
        // binding gate).
        for &x in &[0usize, 8, 20, 40, 250] {
            let v = at(x, 32);
            assert!(
                (v - 0.5).abs() <= 1e-3,
                "deep interior x={x}: {v}, expected 0.5 ± 1e-3"
            );
        }
        // Every covered pixel stays within a bounded band around 0.5. The
        // documented residual (see the module docs): each image's coarse
        // DC/bands carry its unsampled-region step, and the per-level weight
        // spread lets a little of it into covered pixels within ~2^(levels+1)
        // px of a true coverage edge. Measured profile of this fixture:
        // [0.4887 .. 0.5387] (worst at the crossfade middle, x=128). The
        // pre-fix zero-fill convention produced 0.491..0.836 on the
        // full-coverage geometry — an order of magnitude worse and spread
        // across the whole seam, not just coverage edges. The complete fix
        // for the residual is push-pull plate extrapolation (follow-up).
        for xu in 0..w as usize {
            let v = at(xu, 32);
            assert!(
                (0.485..=0.545).contains(&v),
                "covered x={xu}: {v}, expected within [0.485, 0.545]"
            );
        }
        // Holes are a RENDER-level property (the blenders' reconstruction
        // always fills from coarse context; the render's coverage map and
        // encode alpha mask genuinely uncovered pixels) — covered by
        // `multiband_flat_field_render_preserves_holes_and_stays_constant`
        // in `final_render_quality`.
    }

    /// Tile-boundary consistency (the per-tile halo convention): the same
    /// canvas pixel blended through two different work-tile offsets must
    /// produce the same value, provided the pixel sits farther from each
    /// window's border than the pyramid support (~2^(levels+1) px — the same
    /// bound the render's `halo_for_levels` uses). Probed at several level
    /// counts.
    #[test]
    fn tile_offset_consistency() {
        let (cw, ch) = (512u32, 64u32);
        let cpx = (cw * ch) as usize;
        // Deterministic canvas content + complementary crossfade weights.
        let mut canvas_rgb = Vec::new();
        let mut canvas_w = Vec::new();
        for i in 0..2 {
            let mut r = Vec::with_capacity(cpx * 3);
            let mut wt = Vec::with_capacity(cpx);
            for y in 0..ch {
                for x in 0..cw {
                    let p = y * cw + x;
                    let v = ((p * 37 + i * 91) % 251) as f32 / 251.0 * 0.6 + 0.2;
                    r.extend_from_slice(&[v, v * 0.8, 1.0 - v]);
                    let raw = ((x as f32 - 208.0) / 48.0).clamp(0.0, 1.0);
                    wt.push(if i == 0 { 1.0 - raw } else { raw });
                }
            }
            canvas_rgb.push(r);
            canvas_w.push(wt);
        }
        let crop = |rgb: &[Vec<f32>],
                    wt: &[Vec<f32>],
                    x0: usize,
                    ww: usize|
         -> (Vec<Vec<f32>>, Vec<Vec<f32>>) {
            let mut out_rgb = Vec::new();
            let mut out_w = Vec::new();
            for i in 0..2 {
                let mut r = Vec::with_capacity(ww * ch as usize * 3);
                let mut wv = Vec::with_capacity(ww * ch as usize);
                for y in 0..ch as usize {
                    for x in x0..x0 + ww {
                        let p = y * cw as usize + x;
                        r.extend_from_slice(&rgb[i][p * 3..p * 3 + 3]);
                        wv.push(wt[i][p]);
                    }
                }
                out_rgb.push(r);
                out_w.push(wv);
            }
            (out_rgb, out_w)
        };

        for levels in [2u32, 3, 4] {
            let (rgb_a, w_a) = crop(&canvas_rgb, &canvas_w, 128, 256);
            let (rgb_b, w_b) = crop(&canvas_rgb, &canvas_w, 96, 256);
            let validity_tile = vec![vec![1u8; 256 * ch as usize]; 2];
            let ctx_a = BlendTileContext {
                tile_w: 256,
                tile_h: ch,
                image_tiles_rgb: &rgb_a,
                weight_tiles: &w_a,
                score_tiles: None,
                validity_tiles: Some(&validity_tile),
            };
            let ctx_b = BlendTileContext {
                tile_w: 256,
                tile_h: ch,
                image_tiles_rgb: &rgb_b,
                weight_tiles: &w_b,
                score_tiles: None,
                validity_tiles: Some(&validity_tile),
            };
            let blend = |ctx: &BlendTileContext| {
                MultiBandBlender { levels, feather: 0 }
                    .blend_tile(ctx)
                    .unwrap()
            };
            let (a, b) = (blend(&ctx_a), blend(&ctx_b));
            // Compare canvas pixels whose pyramid support (~2^(levels+1) px)
            // stays inside both windows.
            let margin = (1u32 << (levels + 1)) as usize;
            // Windows: A = canvas [128, 384), B = canvas [96, 352).
            let lo = 128 + margin;
            let hi = 352 - margin;
            let mut max_diff = 0.0f32;
            for y in 4..ch as usize - 4 {
                for x in lo..hi {
                    let pa = (y * 256 + (x - 128)) * 4;
                    let pb = (y * 256 + (x - 96)) * 4;
                    for c in 0..3 {
                        max_diff = max_diff.max((a.rgba[pa + c] - b.rgba[pb + c]).abs());
                    }
                }
            }
            // Measured residual at the render's halo distance: ~1.1e-4
            // (f32 accumulation + the coarsest level's clamped-border kernel
            // reaching exactly the halo support); the pre-fix failure mode
            // produced 0.03+ tile-position-dependent swings.
            assert!(
                max_diff < 5e-4,
                "levels={levels}: tile-offset consistency max_diff={max_diff}"
            );
        }
    }

    #[test]
    fn level_one_blender_still_works() {
        let image_tiles_rgb = [vec![0.25f32; 12]];
        let weight_tiles = [vec![1.0f32; 4]];
        let ctx = BlendTileContext {
            tile_w: 4,
            tile_h: 1,
            image_tiles_rgb: &image_tiles_rgb,
            weight_tiles: &weight_tiles,
            score_tiles: None,
            validity_tiles: None,
        };
        let out = MultiBandBlender {
            levels: 1,
            feather: 0,
        }
        .blend_tile(&ctx)
        .unwrap();
        assert!((out.rgba[0] - 0.25).abs() < 1e-6);
    }
}
