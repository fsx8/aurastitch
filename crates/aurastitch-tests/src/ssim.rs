use image::DynamicImage;

/// Safety net: a single 16px tile cratering far below the mean indicates a
/// localized defect (shifted seam, bad patch) even when the mean passes.
const MIN_TILE_SSIM_GAP: f64 = 0.10;
/// Largest difference of one color channel in one pixel; today's output stays
/// within 21.
const MAX_ABS_RGB_DIFF: u8 = 60;
/// A pixel with a channel this many codes off counts as clearly different.
const LARGE_RGB_DIFF: u8 = 16;
/// Largest share of the covered pixels that are clearly different.
const MAX_LARGE_DIFF: f64 = 0.001;
/// Largest shift of a channel's mean in one tile, in 8-bit codes; today's
/// output stays within 3.3.
const MAX_TILE_COLOR_SHIFT: f64 = 4.5;
/// Largest shift of a channel's mean over the whole image, in 8-bit codes;
/// today's output stays within 0.3.
const MAX_IMAGE_COLOR_SHIFT: f64 = 1.0;
/// Alpha may differ by this many codes before a pixel counts as changed.
const ALPHA_TOLERANCE: u8 = 4;
/// Largest share of the covered pixels with a changed alpha; none changes in
/// today's output.
const MAX_ALPHA_MISMATCH: f64 = 0.001;
/// So many changed pixels are fine in any image: some baselines cover only a
/// few hundred.
const MIN_CHANGED_PIXELS: u64 = 8;

/// The baseline gate of the dataset suites. Returns the mean SSIM of the luma
/// tiles, which the caller holds against its own floor, and fails by itself on
/// what that mean cannot show: a defect in one tile, a color error that keeps
/// the luma, and a change of the covered area (alpha).
pub fn ssim(a: &DynamicImage, b: &DynamicImage) -> anyhow::Result<f64> {
    let (mean, min) = ssim_tiled_stats(a, b)?;
    let color = color_and_alpha_diff(a, b)?;
    tracing::info!(
        "compared with the baseline: mean ssim {mean:.5}, min tile {min:.5}, max rgb diff {}, \
         {} pixels clearly different, max color shift {:.2} in a tile and {:.2} overall, alpha changed in {} pixels",
        color.max_abs_rgb,
        color.large_diffs,
        color.max_tile_shift,
        color.image_shift,
        color.alpha_changed
    );
    if mean > 0.0 && min < mean - MIN_TILE_SSIM_GAP {
        anyhow::bail!(
            "localized defect: min tile SSIM {min:.4} is {gap:.4} below mean {mean:.4} (allowed gap {MIN_TILE_SSIM_GAP})",
            gap = mean - min,
        );
    }
    if color.alpha_changed > MIN_CHANGED_PIXELS
        && color.alpha_changed as f64 > color.covered as f64 * MAX_ALPHA_MISMATCH
    {
        anyhow::bail!(
            "coverage regression: alpha changed in {} pixels, {} are covered",
            color.alpha_changed,
            color.covered
        );
    }
    if color.max_tile_shift > MAX_TILE_COLOR_SHIFT {
        anyhow::bail!(
            "color regression: a channel's mean moved by {:.2} codes in one tile (allowed {MAX_TILE_COLOR_SHIFT})",
            color.max_tile_shift
        );
    }
    if color.image_shift > MAX_IMAGE_COLOR_SHIFT {
        anyhow::bail!(
            "color regression: a channel's mean moved by {:.2} codes (allowed {MAX_IMAGE_COLOR_SHIFT})",
            color.image_shift
        );
    }
    if color.max_abs_rgb > MAX_ABS_RGB_DIFF {
        anyhow::bail!(
            "channel regression: max abs RGB diff {} exceeds {MAX_ABS_RGB_DIFF}",
            color.max_abs_rgb
        );
    }
    if color.large_diffs > MIN_CHANGED_PIXELS
        && color.large_diffs as f64 > color.covered as f64 * MAX_LARGE_DIFF
    {
        anyhow::bail!(
            "scattered defects: {} of {} pixels are more than {LARGE_RGB_DIFF} codes off",
            color.large_diffs,
            color.covered
        );
    }
    Ok(mean)
}

const TILE: u32 = 16;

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

struct ColorAndAlphaDiff {
    /// Largest difference of one color channel in one pixel.
    max_abs_rgb: u8,
    /// Pixels with a channel more than [`LARGE_RGB_DIFF`] codes off.
    large_diffs: u64,
    /// Largest shift of a channel's mean in one tile. Noise and edges that
    /// move by a fraction of a pixel cancel out in it; a wrong white balance,
    /// gain or channel order does not.
    max_tile_shift: f64,
    /// The same over the whole image, for errors too small for one tile.
    image_shift: f64,
    /// Pixels whose alpha differs by more than [`ALPHA_TOLERANCE`].
    alpha_changed: u64,
    /// Pixels that are not transparent in at least one image.
    covered: u64,
}

/// Color is compared where both images are opaque enough to show one.
fn color_and_alpha_diff(a: &DynamicImage, b: &DynamicImage) -> anyhow::Result<ColorAndAlphaDiff> {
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
    let mut max_abs_rgb = 0u8;
    let mut large_diffs = 0u64;
    let mut max_tile_shift = 0f64;
    let mut alpha_changed = 0u64;
    let mut covered = 0u64;
    let mut total = [0i64; 3];
    let mut total_n = 0u64;
    for ty in (0..h).step_by(TILE as usize) {
        for tx in (0..w).step_by(TILE as usize) {
            let mut sum = [0i64; 3];
            let mut n = 0u32;
            for y in ty..(ty + TILE).min(h) {
                for x in tx..(tx + TILE).min(w) {
                    let pa = a.get_pixel(x, y);
                    let pb = b.get_pixel(x, y);
                    if pa[3].abs_diff(pb[3]) > ALPHA_TOLERANCE {
                        alpha_changed += 1;
                    }
                    covered += u64::from(pa[3].max(pb[3]) > 0);
                    if pa[3] == 0 || pb[3] == 0 {
                        continue;
                    }
                    n += 1;
                    let mut largest = 0;
                    for c in 0..3 {
                        sum[c] += i64::from(pa[c]) - i64::from(pb[c]);
                        largest = largest.max(pa[c].abs_diff(pb[c]));
                    }
                    max_abs_rgb = max_abs_rgb.max(largest);
                    large_diffs += u64::from(largest > LARGE_RGB_DIFF);
                }
            }
            for c in 0..3 {
                total[c] += sum[c];
                max_tile_shift =
                    max_tile_shift.max(sum[c].unsigned_abs() as f64 / f64::from(n.max(1)));
            }
            total_n += u64::from(n);
        }
    }
    Ok(ColorAndAlphaDiff {
        max_abs_rgb,
        large_diffs,
        max_tile_shift,
        image_shift: total
            .iter()
            .map(|s| s.unsigned_abs() as f64 / total_n.max(1) as f64)
            .fold(0.0, f64::max),
        alpha_changed,
        covered,
    })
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

    /// A textured picture with an uncovered margin on the left.
    fn picture() -> image::RgbaImage {
        image::RgbaImage::from_fn(128, 128, |x, y| {
            if x < 32 {
                return image::Rgba([0, 0, 0, 0]);
            }
            let v = 60 + ((x * 7 + y * 13) % 120) as u8;
            image::Rgba([v, v + 20, v / 2, 255])
        })
    }

    fn error_after(change: impl Fn(u32, u32, &mut image::Rgba<u8>)) -> String {
        let baseline = picture();
        let mut other = baseline.clone();
        for (x, y, p) in other.enumerate_pixels_mut() {
            change(x, y, p);
        }
        ssim(&other.into(), &baseline.into())
            .expect_err("must not pass")
            .to_string()
    }

    #[test]
    fn small_differences_pass() {
        let baseline = picture();
        let mut other = baseline.clone();
        for (x, y, p) in other.enumerate_pixels_mut() {
            p[1] += ((x + y) % 3) as u8 * u8::from(p[3] == 255);
        }
        assert!(ssim(&other.into(), &baseline.into()).unwrap() > 0.99);
    }

    /// None of these changes the luma of a visible pixel by more than one
    /// code, so the SSIM alone stays above 0.99.
    #[test]
    fn changes_the_luma_does_not_show_are_caught() {
        // The panorama turns transparent, or its margin opaque black.
        let e = error_after(|_, _, p| p[3] = 0);
        assert!(e.contains("coverage regression"), "{e}");
        let e = error_after(|_, _, p| p[3] = 255);
        assert!(e.contains("coverage regression"), "{e}");
        // One transparent hole.
        let e = error_after(|x, y, p| {
            if (64..80).contains(&x) && (64..80).contains(&y) {
                p[3] = 0;
            }
        });
        assert!(e.contains("coverage regression"), "{e}");
        // A cast that trades red for green (0.2126 * 17 = 0.7152 * 5).
        let e = error_after(|_, _, p| {
            if p[3] == 255 {
                p[0] += 17;
                p[1] -= 5;
            }
        });
        assert!(e.contains("color regression"), "{e}");
        // The same, too weak to show in one tile.
        let e = error_after(|_, _, p| {
            if p[3] == 255 {
                p[0] += 3;
                p[1] -= 1;
            }
        });
        assert!(e.contains("color regression"), "{e}");
    }

    #[test]
    fn a_single_wrong_pixel_is_caught() {
        let e = error_after(|x, y, p| {
            if (x, y) == (70, 70) {
                p[2] = 255;
            }
        });
        assert!(e.contains("channel regression"), "{e}");
    }

    /// Isolated pixels, too few per tile to move its SSIM or its mean.
    #[test]
    fn scattered_spikes_are_caught() {
        let e = error_after(|x, y, p| {
            if x % 16 == 5 && y % 16 == 5 && p[3] == 255 {
                p[2] += 40;
            }
        });
        assert!(e.contains("scattered defects"), "{e}");
    }

    #[test]
    fn diff_image_requires_matching_dimensions() {
        let a = image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1));
        let b = image::DynamicImage::ImageRgba8(image::RgbaImage::new(2, 1));
        assert!(diff_image(&a, &b).is_err());
    }
}
