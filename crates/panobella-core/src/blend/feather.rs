use crate::{
    blend::{effective_weight, softened_weights, BlendTileContext, Blender, TileRGBA},
    Error,
};

#[derive(Debug, Default)]
pub struct FeatherBlender {
    pub radius: u16,
}

impl Blender for FeatherBlender {
    fn blend_tile(&self, ctx: &BlendTileContext) -> Result<TileRGBA, Error> {
        let w = ctx.tile_w;
        let h = ctx.tile_h;
        let n = ctx.image_tiles_rgb.len().min(ctx.weight_tiles.len());
        let mut out = vec![0.0f32; (w as usize) * (h as usize) * 4];
        let mut image_index = ctx
            .score_tiles
            .map(|_| vec![u16::MAX; (w as usize) * (h as usize)]);
        if w == 0 || h == 0 || n == 0 {
            return Ok(TileRGBA {
                w,
                h,
                rgba: out,
                image_index,
            });
        }
        let softened = softened_weights(
            &ctx.weight_tiles[..n],
            ctx.validity_tiles,
            w,
            h,
            self.radius,
        );

        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = y * (w as usize) + x;
                let mut sum_w = 0.0f64;
                let mut sum = [0.0f64; 3];
                let mut best_w = 0.0f64;
                let mut best_i = u16::MAX;
                for i in 0..n {
                    let raw = if softened.is_empty() {
                        ctx.weight_tiles[i][p]
                    } else {
                        softened[i][p]
                    };
                    let ww = effective_weight(raw, ctx.score_tiles, i, p) as f64;
                    if ww <= 0.0 {
                        continue;
                    }
                    let base = p * 3;
                    let rgb = &ctx.image_tiles_rgb[i][base..base + 3];
                    sum[0] += (rgb[0] as f64) * ww;
                    sum[1] += (rgb[1] as f64) * ww;
                    sum[2] += (rgb[2] as f64) * ww;
                    sum_w += ww;
                    if ww > best_w {
                        best_w = ww;
                        best_i = i as u16;
                    }
                }
                let o = p * 4;
                if sum_w > 1e-12 {
                    out[o] = (sum[0] / sum_w) as f32;
                    out[o + 1] = (sum[1] / sum_w) as f32;
                    out[o + 2] = (sum[2] / sum_w) as f32;
                    out[o + 3] = 1.0;
                    if let Some(idx) = image_index.as_mut() {
                        idx[p] = best_i;
                    }
                } else {
                    out[o + 3] = 1.0;
                }
            }
        }

        Ok(TileRGBA {
            w,
            h,
            rgba: out,
            image_index,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radius_zero_keeps_hard_split() {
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
        let out = FeatherBlender::default().blend_tile(&ctx).unwrap();
        assert_eq!(out.rgba[0], 1.0);
        assert_eq!(out.rgba[1], 1.0);
        assert_eq!(out.rgba[8], 0.0);
        assert_eq!(out.rgba[9], 0.0);
        assert!(out.image_index.is_none());
    }

    #[test]
    fn radius_softens_split() {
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
        let out = (FeatherBlender { radius: 1 }).blend_tile(&ctx).unwrap();
        let v = |x: usize| out.rgba[x * 4];
        assert!((v(0) - 1.0).abs() < 1e-6);
        assert!((v(1) - 2.0 / 3.0).abs() < 1e-6, "v1={}", v(1));
        assert!((v(2) - 1.0 / 3.0).abs() < 1e-6, "v2={}", v(2));
        assert!(v(3).abs() < 1e-6);
        assert!(out.image_index.is_none());
    }

    /// Coverage convention (blend::mod docs): feather softening must not
    /// spread weight onto pixels holding no sample. Image 0 is sampled only
    /// on the left half (its plate is 0 beyond); with radius 3 the softened
    /// weight would reach x=6 — the validity clip keeps the right half a
    /// pure image-1 composite instead of blending black in.
    #[test]
    fn softening_never_spreads_weight_past_validity() {
        const W2: u32 = 8;
        const H2: u32 = 1;
        let px = (W2 * H2) as usize;
        let mut img0 = vec![0.0f32; px * 3];
        let mut validity0 = vec![0u8; px];
        for (x, v) in validity0.iter_mut().enumerate().take(4) {
            img0[x * 3] = 1.0;
            *v = 1;
        }
        let img1 = vec![1.0f32; px * 3]; // image 1 covers everything, content 1.0
        let validity1 = vec![1u8; px];
        let mut weight0 = vec![0.0f32; px];
        for v in weight0.iter_mut().take(4) {
            *v = 1.0;
        }
        let mut weight1 = vec![0.0f32; px];
        for v in weight1.iter_mut().skip(4) {
            *v = 1.0;
        }
        let image_tiles_rgb = [img0, img1];
        let weight_tiles = [weight0, weight1];
        let validity = [validity0, validity1];
        let ctx = BlendTileContext {
            tile_w: W2,
            tile_h: H2,
            image_tiles_rgb: &image_tiles_rgb,
            weight_tiles: &weight_tiles,
            score_tiles: None,
            validity_tiles: Some(&validity),
        };
        let out = (FeatherBlender { radius: 3 }).blend_tile(&ctx).unwrap();
        for (x, px_out) in out.rgba.as_chunks::<4>().0.iter().enumerate().skip(4) {
            assert!(
                (px_out[0] - 1.0).abs() < 1e-6,
                "x={x}: {}, expected pure image-1 content (no black bleed)",
                px_out[0]
            );
        }
        // The sampled side keeps the softened crossfade (identical to the
        // legacy unclipped semantics, which see the same valid weights).
        let legacy_ctx = BlendTileContext {
            tile_w: W2,
            tile_h: H2,
            image_tiles_rgb: &image_tiles_rgb,
            weight_tiles: &weight_tiles,
            score_tiles: None,
            validity_tiles: None,
        };
        let legacy = (FeatherBlender { radius: 3 })
            .blend_tile(&legacy_ctx)
            .unwrap();
        for (a, b) in out
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(legacy.rgba.as_chunks::<4>().0)
            .take(4)
            .skip(1)
        {
            assert!((a[0] - b[0]).abs() < 1e-6);
        }
    }

    #[test]
    fn scores_shift_weights_and_record_index() {
        let image_tiles_rgb = [vec![1.0f32; 12], vec![0.5f32; 12]];
        let weight_tiles = [vec![1.0f32; 4], vec![1.0f32; 4]];
        let scores = [vec![1.0f32; 4], vec![0.0f32; 4]];
        let ctx = BlendTileContext {
            tile_w: 4,
            tile_h: 1,
            image_tiles_rgb: &image_tiles_rgb,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&scores),
            validity_tiles: None,
        };
        let out = FeatherBlender::default().blend_tile(&ctx).unwrap();
        assert!((out.rgba[0] - 1.0).abs() < 1e-6);
        let idx = out.image_index.expect("index present with scores");
        assert_eq!(idx, vec![0, 0, 0, 0]);
    }
}
