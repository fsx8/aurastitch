use image::DynamicImage;

/// Per-window SSIM statistics over the luma channel.
///
/// This is the baseline gate for the dataset suite. A single global window
/// over the whole image hides localized defects (a shifted seam or a bad patch
/// barely moves global statistics), so the image is divided into tiles and the
/// MINIMUM per-tile SSIM is reported alongside the mean. A max-abs-diff check
/// on RGB catches hue-only regressions that luma cannot see.
/// Safety net: a single 16px tile cratering far below the mean indicates a
/// localized defect (shifted seam, bad patch) even when the mean passes.
const MIN_TILE_SSIM_GAP: f64 = 0.10;
/// Safety net over the RGB channels: only a catastrophic hue/channel error
/// (e.g. swapped channels) reaches this; generous enough to never flake on
/// cross-platform float noise, which the mean-SSIM gate absorbs.
const MAX_ABS_RGB_DIFF: u8 = 200;

pub fn ssim(a: &DynamicImage, b: &DynamicImage) -> anyhow::Result<f64> {
    let (mean, min) = ssim_tiled_stats(a, b)?;
    if mean > 0.0 && min < mean - MIN_TILE_SSIM_GAP {
        anyhow::bail!(
            "localized defect: min tile SSIM {min:.4} is {gap:.4} below mean {mean:.4} (allowed gap {MIN_TILE_SSIM_GAP})",
            gap = mean - min,
        );
    }
    let max_diff = max_abs_diff_rgb(a, b)?;
    if max_diff > MAX_ABS_RGB_DIFF {
        anyhow::bail!("channel regression: max abs RGB diff {max_diff} exceeds {MAX_ABS_RGB_DIFF}");
    }
    Ok(mean)
}

/// Returns `(mean_tile_ssim, min_tile_ssim)` on the luma channel.
pub fn ssim_tiled_stats(a: &DynamicImage, b: &DynamicImage) -> anyhow::Result<(f64, f64)> {
    let a = a.to_luma8();
    let b = b.to_luma8();

    if a.dimensions() != b.dimensions() {
        anyhow::bail!(
            "dimension mismatch: {:?} vs {:?}",
            a.dimensions(),
            b.dimensions()
        );
    }

    let (w, h) = a.dimensions();
    if w == 0 || h == 0 {
        anyhow::bail!("empty image");
    }

    const TILE: u32 = 16;
    let mut scores: Vec<f64> = Vec::new();
    let mut rejected_by_size = 0usize;
    let mut ty = 0;
    while ty < h {
        let mut tx = 0;
        while tx < w {
            let tile_w = TILE.min(w - tx);
            let tile_h = TILE.min(h - ty);
            if tile_w < 2 || tile_h < 2 {
                rejected_by_size += 1;
                tx += TILE;
                continue;
            }
            let n = (tile_w * tile_h) as usize;
            let mut sum_a = 0.0;
            let mut sum_b = 0.0;
            for y in 0..tile_h {
                for x in 0..tile_w {
                    sum_a += a.get_pixel(tx + x, ty + y).0[0] as f64;
                    sum_b += b.get_pixel(tx + x, ty + y).0[0] as f64;
                }
            }
            let mean_a = sum_a / n as f64;
            let mean_b = sum_b / n as f64;

            let mut var_a = 0.0;
            let mut var_b = 0.0;
            let mut cov = 0.0;
            for y in 0..tile_h {
                for x in 0..tile_w {
                    let da = a.get_pixel(tx + x, ty + y).0[0] as f64 - mean_a;
                    let db = b.get_pixel(tx + x, ty + y).0[0] as f64 - mean_b;
                    var_a += da * da;
                    var_b += db * db;
                    cov += da * db;
                }
            }
            var_a /= n as f64;
            var_b /= n as f64;
            cov /= n as f64;

            let l = 255.0;
            let c1 = (0.01 * l) * (0.01 * l);
            let c2 = (0.03 * l) * (0.03 * l);
            let num = (2.0 * mean_a * mean_b + c1) * (2.0 * cov + c2);
            let den = (mean_a * mean_a + mean_b * mean_b + c1) * (var_a + var_b + c2);
            scores.push(num / den);
            tx += TILE;
        }
        ty += TILE;
    }

    if scores.is_empty() {
        anyhow::bail!("image too small for tiled SSIM ({w}x{h})");
    }
    let _ = rejected_by_size;
    let mean = scores.iter().sum::<f64>() / scores.len() as f64;
    let min = scores.iter().cloned().fold(f64::INFINITY, f64::min);
    Ok((mean, min))
}

/// Maximum absolute per-channel difference on RGB. Catches hue-only
/// regressions (e.g. swapped channels) that luma SSIM cannot see.
pub fn max_abs_diff_rgb(a: &DynamicImage, b: &DynamicImage) -> anyhow::Result<u8> {
    let a = a.to_rgba8();
    let b = b.to_rgba8();
    if a.dimensions() != b.dimensions() {
        anyhow::bail!(
            "dimension mismatch: {:?} vs {:?}",
            a.dimensions(),
            b.dimensions()
        );
    }
    let (w, h) = a.dimensions();
    let mut max: u8 = 0;
    for y in 0..h {
        for x in 0..w {
            let pa = a.get_pixel(x, y);
            let pb = b.get_pixel(x, y);
            for c in 0..3 {
                let d = (pa[c] as i16 - pb[c] as i16).unsigned_abs();
                if d > max as u16 {
                    max = d.min(u8::MAX as u16) as u8;
                }
            }
        }
    }
    Ok(max)
}

pub fn diff_image(a: &DynamicImage, b: &DynamicImage) -> anyhow::Result<DynamicImage> {
    let a = a.to_rgba8();
    let b = b.to_rgba8();
    if a.dimensions() != b.dimensions() {
        anyhow::bail!(
            "dimension mismatch: {:?} vs {:?}",
            a.dimensions(),
            b.dimensions()
        );
    }

    let (w, h) = a.dimensions();
    let mut out = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let pa = a.get_pixel(x, y);
            let pb = b.get_pixel(x, y);
            let dr = (pa[0] as i16 - pb[0] as i16).unsigned_abs() as u8;
            let dg = (pa[1] as i16 - pb[1] as i16).unsigned_abs() as u8;
            let db = (pa[2] as i16 - pb[2] as i16).unsigned_abs() as u8;
            out.put_pixel(x, y, image::Rgba([dr, dg, db, 255]));
        }
    }
    Ok(DynamicImage::ImageRgba8(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssim_is_one_for_identical_images() {
        let img = image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(64, 64, |x, y| {
            image::Luma([((x * 7 + y * 13) % 256) as u8])
        }));
        let score = ssim(&img, &img).unwrap();
        assert!((score - 1.0).abs() < 1e-12, "score={score}");
    }

    #[test]
    fn ssim_decreases_for_different_images() {
        let a =
            image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(8, 8, image::Luma([0])));
        let b =
            image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(8, 8, image::Luma([255])));
        // Use the raw metric: `ssim()` also gates on localized-defect and
        // channel-diff safety nets which these deliberately opposite images
        // are expected to trip.
        let (mean, _min) = ssim_tiled_stats(&a, &b).unwrap();
        assert!(mean < 0.2, "mean={mean}");
    }

    #[test]
    fn tiled_ssim_detects_localized_defect_that_global_mean_hides() {
        // Identical images except one 16x16 tile is inverted: a single-window
        // SSIM over a 128x128 canvas barely notices; the min-tile statistic
        // must crash to ~0.
        let base = image::GrayImage::from_fn(128, 128, |x, y| {
            image::Luma([((x * 3 + y * 5) % 256) as u8])
        });
        let mut corrupted = base.clone();
        for y in 32..48 {
            for x in 32..48 {
                let p = base.get_pixel(x, y).0[0];
                corrupted.put_pixel(x, y, image::Luma([255 - p]));
            }
        }
        let a = image::DynamicImage::ImageLuma8(base);
        let b = image::DynamicImage::ImageLuma8(corrupted);
        let (mean, min) = ssim_tiled_stats(&a, &b).unwrap();
        assert!(mean > 0.9, "mean={mean}");
        assert!(min < 0.1, "min={min}");
    }

    #[test]
    fn max_abs_diff_catches_channel_swap() {
        let a = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([255, 0, 0, 255]),
        ));
        // Red -> green swap: RGB diff is maximal and unambiguous.
        let b = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([0, 255, 0, 255]),
        ));
        assert_eq!(max_abs_diff_rgb(&a, &b).unwrap(), 255);
        assert_eq!(max_abs_diff_rgb(&a, &a).unwrap(), 0);
    }

    #[test]
    fn diff_image_requires_matching_dimensions() {
        let a = image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1));
        let b = image::DynamicImage::ImageRgba8(image::RgbaImage::new(2, 1));
        assert!(diff_image(&a, &b).is_err());
    }
}
