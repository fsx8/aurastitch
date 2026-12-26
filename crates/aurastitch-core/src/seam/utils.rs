// Re-export bearing_from_pixel from the canonical render module.
pub use crate::render::bearing_from_pixel;

use crate::seam::SeamMap;
use image::{DynamicImage, GenericImage, GenericImageView, Rgba};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeamOverlayMode {
    Lines,
    Regions,
}

pub fn draw_seam_overlay(img: &mut DynamicImage, seam: &SeamMap, mode: SeamOverlayMode) {
    let (w, h) = img.dimensions();
    let (sw, sh) = seam.dimensions();
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
        return;
    }

    // Colors for regions (cyclic).
    let colors = [
        Rgba([255, 0, 0, 128]),
        Rgba([0, 255, 0, 128]),
        Rgba([0, 0, 255, 128]),
        Rgba([255, 255, 0, 128]),
        Rgba([255, 0, 255, 128]),
        Rgba([0, 255, 255, 128]),
    ];

    match mode {
        SeamOverlayMode::Regions => {
            for y in 0..h {
                for x in 0..w {
                    // u64 intermediates: (x * sw) overflows u32 for very large
                    // overlay dimensions (e.g. a 70k-px canvas against a
                    // 70k-px seam map), matching draw_constraint_overlay.
                    let sx = ((x as u64 * sw as u64) / w as u64) as u32;
                    let sy = ((y as u64 * sh as u64) / h as u64) as u32;
                    let label = seam.label_at(sx, sy);
                    if label != u16::MAX {
                        let c = colors[(label as usize) % colors.len()];
                        let mut px = img.get_pixel(x, y);
                        // Alpha blend
                        let alpha = c.0[3] as f32 / 255.0;
                        for i in 0..3 {
                            px.0[i] =
                                ((1.0 - alpha) * px.0[i] as f32 + alpha * c.0[i] as f32) as u8;
                        }
                        img.put_pixel(x, y, px);
                    }
                }
            }
        }
        SeamOverlayMode::Lines => {
            for y in 0..h {
                for x in 0..w {
                    let sx = ((x as u64 * sw as u64) / w as u64) as u32;
                    let sy = ((y as u64 * sh as u64) / h as u64) as u32;
                    let label = seam.label_at(sx, sy);
                    if label == u16::MAX {
                        continue;
                    }

                    // Check neighbors for different label.
                    let mut is_boundary = false;
                    for (dx, dy) in [(0, 1), (1, 0)] {
                        let nx = x + dx;
                        let ny = y + dy;
                        if nx < w && ny < h {
                            let nsx = ((nx as u64 * sw as u64) / w as u64) as u32;
                            let nsy = ((ny as u64 * sh as u64) / h as u64) as u32;
                            let nlabel = seam.label_at(nsx, nsy);
                            if nlabel != u16::MAX && nlabel != label {
                                is_boundary = true;
                                break;
                            }
                        }
                    }

                    if is_boundary {
                        img.put_pixel(x, y, Rgba([255, 255, 255, 255]));
                    }
                }
            }
        }
    }
}

/// Constraint-pin tint palette (seam-editing E2). Deliberately distinct from
/// [`SeamOverlayMode::Regions`] tints (pure RGBYMC) and from the mask
/// red/green polarity colors so ownership strokes never read as a mask or as
/// a seam region. Cyclic over label indexes (index = pin value - 1).
pub fn constraint_pin_color(index: usize) -> Rgba<u8> {
    const COLORS: [Rgba<u8>; 8] = [
        Rgba([0, 190, 255, 128]),  // cyan
        Rgba([255, 140, 0, 128]),  // orange
        Rgba([168, 0, 255, 128]),  // violet
        Rgba([0, 220, 130, 128]),  // teal-green
        Rgba([255, 64, 160, 128]), // pink
        Rgba([80, 110, 255, 128]), // blue
        Rgba([230, 200, 0, 128]),  // gold
        Rgba([160, 255, 40, 128]), // chartreuse
    ];
    COLORS[index % COLORS.len()]
}

/// Composite hard seam-constraint pins over a preview image (seam-editing E2).
///
/// `pins` is a row-major pin field over `pw x ph` (`0` = free, `v >= 1` =
/// pinned to image `v - 1`); it is sampled proportionally onto the image the
/// same way `draw_seam_overlay` samples its label map, so any preview
/// downscale keeps the overlay aligned. Deterministic: pure function of the
/// inputs, no dithering or randomization.
pub fn draw_constraint_overlay(img: &mut DynamicImage, pins: &[u16], pw: u32, ph: u32) {
    let (w, h) = img.dimensions();
    if pw == 0 || ph == 0 || w == 0 || h == 0 || pins.len() != pw as usize * ph as usize {
        return;
    }
    for y in 0..h {
        let py = ((y as u64) * (ph as u64) / (h as u64)) as u32;
        let py = py.min(ph - 1);
        for x in 0..w {
            let px = ((x as u64) * (pw as u64) / (w as u64)) as u32;
            let px = px.min(pw - 1);
            let v = pins[(py as usize) * (pw as usize) + (px as usize)];
            if v == 0 {
                continue;
            }
            let c = constraint_pin_color(v as usize - 1);
            let mut p = img.get_pixel(x, y);
            let alpha = c.0[3] as f32 / 255.0;
            for i in 0..3 {
                p.0[i] = ((1.0 - alpha) * p.0[i] as f32 + alpha * c.0[i] as f32) as u8;
            }
            img.put_pixel(x, y, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constraint_overlay_tints_pinned_pixels_and_leaves_free_pixels_alone() {
        let mut img =
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 2, Rgba([10, 20, 30, 255])));
        // 4x2 pin field: pixel (1, 0) pinned to image 0, (2, 1) pinned to
        // image 1, everything else free.
        let pins = vec![0, 1, 0, 0, 0, 0, 2, 0];
        draw_constraint_overlay(&mut img, &pins, 4, 2);

        let get = |x: u32, y: u32| img.get_pixel(x, y);
        // Free pixels byte-identical.
        assert_eq!(get(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(get(3, 1).0, [10, 20, 30, 255]);
        // Pinned pixels moved toward the palette color with alpha 128/255.
        let want0 = constraint_pin_color(0);
        let p = get(1, 0);
        for i in 0..3 {
            let expect = ((1.0 - 128.0 / 255.0) * [10.0, 20.0, 30.0][i]
                + (128.0 / 255.0) * want0.0[i] as f32) as u8;
            assert_eq!(p.0[i], expect, "channel {i}");
        }
        let want1 = constraint_pin_color(1);
        let p = get(2, 1);
        for i in 0..3 {
            let expect = ((1.0 - 128.0 / 255.0) * [10.0, 20.0, 30.0][i]
                + (128.0 / 255.0) * want1.0[i] as f32) as u8;
            assert_eq!(p.0[i], expect, "channel {i}");
        }
    }

    #[test]
    fn constraint_overlay_samples_proportionally_and_is_deterministic() {
        // 2x1 pin field over a 4x1 image: both image columns in the left half
        // sample pin column 0; the right half samples column 1.
        let mut a =
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 1, Rgba([0, 0, 0, 255])));
        draw_constraint_overlay(&mut a, &[1, 2], 2, 1);
        let tinted = |color: Rgba<u8>| -> [u8; 4] {
            let alpha = 128.0 / 255.0;
            [
                (alpha * color.0[0] as f32) as u8,
                (alpha * color.0[1] as f32) as u8,
                (alpha * color.0[2] as f32) as u8,
                255,
            ]
        };
        assert_eq!(a.get_pixel(0, 0).0, tinted(constraint_pin_color(0)));
        assert_eq!(a.get_pixel(1, 0).0, a.get_pixel(0, 0).0);
        assert_eq!(a.get_pixel(2, 0).0, tinted(constraint_pin_color(1)));
        assert_eq!(a.get_pixel(3, 0).0, a.get_pixel(2, 0).0);

        // Deterministic: two independent applications over identical inputs
        // produce identical bytes (the overlay is a pure function of the
        // input image + pin field — note re-blending over an already tinted
        // image compounds by design, like every alpha overlay).
        let mut b =
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 1, Rgba([0, 0, 0, 255])));
        draw_constraint_overlay(&mut b, &[1, 2], 2, 1);
        assert_eq!(a.as_bytes(), b.as_bytes());
        // Proportional sampling: the 4-wide image half-samples the 2-wide
        // field, so columns 0-1 share pin column 0's tint and 2-3 pin 1's.
        assert_eq!(&a.as_bytes()[0..4], &a.as_bytes()[4..8]);
        assert_eq!(&a.as_bytes()[8..12], &a.as_bytes()[12..16]);
        assert_ne!(&a.as_bytes()[0..4], &a.as_bytes()[8..12]);
    }

    #[test]
    fn constraint_overlay_is_inert_on_degenerate_inputs() {
        let mut img =
            DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, Rgba([7, 8, 9, 255])));
        let before = img.as_bytes().to_vec();
        // Length mismatch and zero dims are no-ops (never panic, never tint).
        draw_constraint_overlay(&mut img, &[1, 0], 3, 1);
        draw_constraint_overlay(&mut img, &[], 0, 0);
        assert_eq!(img.as_bytes(), before);
    }

    /// `draw_seam_overlay` region tinting must keep its proportional sampling
    /// semantics (the coordinate scaling now runs in u64 so very large
    /// overlay dimensions cannot overflow u32 mid-multiply).
    #[test]
    fn seam_region_overlay_scales_proportionally() {
        let base = [10u8, 20, 30, 255];
        let seam = SeamMap::LabelMap {
            width: 4,
            height: 1,
            labels: vec![0, 0, 1, 1],
        };
        // 2x upscale: output columns 0-3 sample label columns 0-1 (label 0),
        // columns 4-7 sample 2-3 (label 1).
        let mut img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(8, 1, Rgba(base)));
        draw_seam_overlay(&mut img, &seam, SeamOverlayMode::Regions);
        let px = |x: u32| {
            let mut p = [0u8; 4];
            p.copy_from_slice(&img.as_bytes()[x as usize * 4..x as usize * 4 + 4]);
            p
        };
        let alpha = 128.0f32 / 255.0;
        let blend = |c: [u8; 3]| -> [u8; 3] {
            (0..3)
                .map(|i| ((1.0 - alpha) * base[i] as f32 + alpha * c[i] as f32) as u8)
                .collect::<Vec<_>>()
                .try_into()
                .unwrap()
        };
        let left = blend([255, 0, 0]); // palette color for label 0
        let right = blend([0, 255, 0]); // palette color for label 1
        for x in 0..4 {
            let p = px(x);
            for i in 0..3 {
                assert_eq!(
                    p[i], left[i],
                    "column {x} channel {i} must use label 0 tint"
                );
            }
            assert_eq!(p[3], 255);
        }
        for x in 4..8 {
            let p = px(x);
            for i in 0..3 {
                assert_eq!(
                    p[i], right[i],
                    "column {x} channel {i} must use label 1 tint"
                );
            }
            assert_eq!(p[3], 255);
        }
    }
}
