use super::line_level::line_normal;
use crate::types::CameraPose;
use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use nalgebra::{Matrix3, Vector3};

const MAX_DIMENSION: u32 = 640;
const STEP: usize = 3;
const SLOPE_STEPS: i32 = 44;
const SLOPE_SPACING: f64 = 0.005;

#[derive(Clone)]
struct Horizon {
    up: Vector3<f64>,
    support: usize,
}

/// Recover a shared horizon from long, continuous sky-to-water edges.
/// Require agreement in world space across views, since a skyline or cloud
/// edge can look straight in a single photograph.
pub(super) fn estimate(images: &[DynamicImage], cameras: &[CameraPose]) -> Option<Vector3<f64>> {
    // The views are independent; search them in parallel, in input order.
    use rayon::prelude::*;
    let views: Vec<ViewHorizons> = images
        .par_iter()
        .zip(cameras)
        .filter_map(|(image, camera)| view_horizons(image, camera, images.len() >= 3))
        .collect();
    let mut daylight = Vec::new();
    let mut daylight_wide = Vec::new();
    let mut dusk = Vec::new();
    for view in views {
        daylight.push(view.daylight);
        daylight_wide.push(view.daylight_wide);
        dusk.extend(view.dusk);
    }
    agreement(&daylight, 2, 1.5)
        .or_else(|| agreement(&dusk, 3, 1.0))
        .or_else(|| agreement(&daylight_wide, 2, 1.5))
}

/// The horizon candidates of one view; `dusk` only when asked for.
struct ViewHorizons {
    daylight: Vec<Horizon>,
    daylight_wide: Vec<Horizon>,
    dusk: Option<Vec<Horizon>>,
}

fn view_horizons(image: &DynamicImage, camera: &CameraPose, dusk: bool) -> Option<ViewHorizons> {
    let original = image.dimensions();
    if original.0 < 96 || original.1 < 96 {
        return None;
    }
    let preview = super::fast_resize::resize(
        image,
        MAX_DIMENSION,
        MAX_DIMENSION,
        super::fast_resize::Filter::Triangle,
    );
    if preview.width() < 96 || preview.height() < 96 {
        return None;
    }
    let rgb = preview.to_rgb8();
    let scaled = preview.dimensions();
    let extended = sky_water_edges(&rgb);
    // Preserve the centrally tilted search when it has enough support.
    // The wider search also sees the horizon in photos aimed farther up
    // or down, without letting those extra lines change a confident fit.
    let h = scaled.1 as usize;
    let central_range = (h / 6).max(26)..(h * 5 / 8).min(h - 9);
    let central = extended
        .iter()
        .map(|rows| {
            rows.iter()
                .copied()
                .filter(|y| central_range.contains(y))
                .collect()
        })
        .collect::<Vec<_>>();
    let daylight = horizons(&central, original, scaled, camera, 14);
    let daylight_wide = if central == extended {
        daylight.clone()
    } else {
        horizons(&extended, original, scaled, camera, 14)
    };
    let dusk = dusk.then(|| {
        // RAW input is scene-linear. Evaluate the dusk contrast thresholds
        // in the same perceptual space as the display-referred inputs.
        let perceptual;
        let rgb = if let DynamicImage::ImageRgb32F(ref pixels) = preview {
            perceptual = RgbImage::from_fn(pixels.width(), pixels.height(), |x, y| {
                Rgb(pixels[(x, y)]
                    .0
                    .map(crate::color::transfer::linear_f32_to_srgb_u8))
            });
            &perceptual
        } else {
            &rgb
        };
        horizons(&dusk_edges(rgb), original, scaled, camera, 26)
    });
    Some(ViewHorizons {
        daylight,
        daylight_wide,
        dusk,
    })
}

fn agreement(
    by_view: &[Vec<Horizon>],
    required: usize,
    tolerance_deg: f64,
) -> Option<Vector3<f64>> {
    let distinct_views = by_view.iter().filter(|view| !view.is_empty()).count();
    if distinct_views < required {
        return None;
    }
    let target = tolerance_deg.to_radians().cos();
    let mut best = None;
    for candidate in by_view.iter().flatten() {
        let mut combined = Vector3::zeros();
        let mut views = 0;
        let mut support = 0;
        for view in by_view {
            if let Some(agreeing) = view
                .iter()
                .filter(|line| line.up.dot(&candidate.up) >= target)
                .max_by_key(|line| line.support)
            {
                views += 1;
                support += agreeing.support;
                combined += agreeing.up * agreeing.support as f64;
            }
        }
        if views >= required && views * 2 > distinct_views {
            let rank = (views, support);
            if best.as_ref().is_none_or(|(score, _)| rank > *score) {
                best = Some((rank, combined.normalize()));
            }
        }
    }
    best.map(|(_, up)| up)
}

fn sky_water_edges(image: &RgbImage) -> Vec<Vec<usize>> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let luma: Vec<_> = image
        .pixels()
        .map(|p| (54 * i32::from(p[0]) + 183 * i32::from(p[1]) + 19 * i32::from(p[2])) / 256)
        .collect();
    (0..w)
        .step_by(STEP)
        .map(|x| {
            let l = |y| luma[y * w + x];
            let blue = |y| {
                let p = image.get_pixel(x as u32, y as u32);
                i32::from(p[2]) - i32::from(p[0])
            };
            let gradient = |y: usize| l(y - 2) - l(y + 2);
            (26..(h * 3 / 4).min(h - 9))
                .filter(|&y| {
                    let upper = l(y - 4);
                    let strength = gradient(y);
                    strength >= 15
                        && strength >= gradient(y - 1)
                        && strength >= gradient(y + 1)
                        && upper - l(y + 4) >= 25
                        && blue(y + 4) >= 18
                        && blue(y + 4) - blue(y - 4) >= 30
                        && (l(y - 6) - l(y - 2)).abs() <= 14
                        && (l(y + 8) - l(y + 6)).abs() <= 23
                        && [14, 20, 26]
                            .into_iter()
                            .all(|offset| (-14..=23).contains(&(l(y - offset) - upper)))
                })
                .collect()
        })
        .collect()
}

/// At dusk, the warm sky can pass into nearly neutral water with only a
/// small drop in luminance. The blue channel must remain visible below the
/// edge. This rejects dark silhouettes with a similar drop in red.
fn dusk_edges(image: &RgbImage) -> Vec<Vec<usize>> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let luma = |p: [u8; 3]| {
        let [r, g, b] = p.map(i32::from);
        (54 * r + 183 * g + 19 * b) / 256
    };
    (0..w)
        .step_by(STEP)
        .map(|x| {
            let pixel = |y: usize| image[(x as u32, y as u32)].0;
            let warm = |p: [u8; 3]| i32::from(p[0]) - i32::from(p[2]);
            let mut strengths = vec![0; h];
            for (y, strength) in strengths
                .iter_mut()
                .enumerate()
                .take(h * 5 / 8)
                .skip((h / 32).max(20))
            {
                let upper = pixel(y - 5);
                let lower = pixel(y + 5);
                let drop = luma(upper) - luma(lower);
                let red_change = warm(upper) - warm(lower);
                let blue_drop = i32::from(upper[2]) - i32::from(lower[2]);
                if warm(upper) >= 22
                    && warm(lower) <= 30
                    && red_change >= 10
                    && (5..=31).contains(&drop)
                    && (-9..=12).contains(&blue_drop)
                    && (-5..=22).contains(&(luma(pixel(y - 14)) - luma(upper)))
                    && (luma(pixel(y + 7)) - luma(pixel(y + 11))).abs() <= 14
                {
                    // Prefer the center of a broad transition when the
                    // wider samples give the same contrast at several rows.
                    let near_upper = pixel(y - 1);
                    let near_lower = pixel(y + 1);
                    let local =
                        warm(near_upper) - warm(near_lower) + luma(near_upper) - luma(near_lower);
                    *strength = 1024 * (drop + red_change) + local;
                }
            }
            strengths
                .windows(9)
                .enumerate()
                .filter_map(|(start, run)| {
                    (run[4] != 0 && run.iter().all(|&value| value <= run[4])).then_some(start + 4)
                })
                .collect()
        })
        .collect()
}

fn horizons(
    edges: &[Vec<usize>],
    original: (u32, u32),
    scaled: (u32, u32),
    camera: &CameraPose,
    minimum_percent: usize,
) -> Vec<Horizon> {
    let minimum = (edges.len() * minimum_percent).div_ceil(100);
    let center = f64::from(scaled.0) * 0.5;
    let offset = scaled.0 as usize / 3;
    let mut votes = vec![0usize; scaled.1 as usize + 2 * offset];
    let mut hypotheses = Vec::new();
    for step in -SLOPE_STEPS..=SLOPE_STEPS {
        votes.fill(0);
        let slope = f64::from(step) * SLOPE_SPACING;
        for (col, rows) in edges.iter().enumerate() {
            let dx = (col * STEP) as f64 - center;
            for &y in rows {
                let bin = (y as f64 - slope * dx + offset as f64).round() as usize;
                votes[bin] += 1;
            }
        }
        for (bin, count) in votes
            .windows(3)
            .map(|window| window.iter().sum::<usize>())
            .enumerate()
        {
            if count >= minimum {
                hypotheses.push((count, slope, (bin + 1) as f64 - offset as f64));
            }
        }
    }
    hypotheses.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
    let rotation = Matrix3::from_row_slice(&camera.rotation.concat());
    let mut result: Vec<Horizon> = Vec::new();
    for &(_, slope, intercept) in hypotheses.iter().take(256) {
        let mut run = Vec::new();
        let mut strongest = Vec::new();
        for (col, rows) in edges.iter().enumerate() {
            let x = (col * STEP) as f64;
            let y = intercept + slope * (x - center);
            let Some(row) = rows
                .iter()
                .copied()
                .min_by(|a, b| (*a as f64 - y).abs().total_cmp(&(*b as f64 - y).abs()))
                .filter(|r| (*r as f64 - y).abs() <= 1.5)
            else {
                continue;
            };
            if run.last().is_some_and(|(previous, _)| x - previous > 12.0) {
                if run.len() > strongest.len() {
                    std::mem::swap(&mut run, &mut strongest);
                }
                run.clear();
            }
            run.push((x, row as f64));
        }
        if run.len() > strongest.len() {
            strongest = run;
        }
        if strongest.len() < minimum {
            continue;
        }
        let first = strongest[0].0;
        let last = strongest[strongest.len() - 1].0;
        if (strongest.len() * STEP) as f64 / (last - first + STEP as f64) < 0.77 {
            continue;
        }
        let n = strongest.len() as f64;
        let mean_x = strongest.iter().map(|&(x, _)| x).sum::<f64>() / n;
        let mean_y = strongest.iter().map(|&(_, y)| y).sum::<f64>() / n;
        let denominator = strongest
            .iter()
            .map(|&(x, _)| (x - mean_x).powi(2))
            .sum::<f64>();
        let slope = strongest
            .iter()
            .map(|&(x, y)| (x - mean_x) * (y - mean_y))
            .sum::<f64>()
            / denominator;
        let at = |x| (x, mean_y + slope * (x - mean_x));
        let Some(mut up) = line_normal(camera, &rotation, original, scaled, at(first), at(last))
        else {
            continue;
        };
        if up.y < 0.0 {
            up = -up;
        }
        if up.y < 35_f64.to_radians().cos()
            || result
                .iter()
                .any(|line| line.up.dot(&up) > 0.5_f64.to_radians().cos())
        {
            continue;
        }
        result.push(Horizon {
            up,
            support: strongest.len(),
        });
        if result.len() >= 5 {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;
    use nalgebra::Rotation3;

    #[test]
    fn sea_horizon_recovers_gravity_in_a_two_view_panorama() {
        let (w, h) = (640, 480);
        let focal = 490.0;
        let tilt = Rotation3::from_euler_angles(9_f64.to_radians(), 0.0, -6_f64.to_radians());
        let up = tilt * Vector3::y();
        let mut images = Vec::new();
        let mut cameras = Vec::new();
        for yaw in [-0.3, 0.3] {
            let rotation = tilt * Rotation3::from_euler_angles(0.0, yaw, 0.0);
            let r = rotation.matrix();
            cameras.push(CameraPose {
                rotation: std::array::from_fn(|row| std::array::from_fn(|col| r[(row, col)])),
                focal_length_px: focal,
                lens: None,
                ca: None,
                translation: None,
            });
            let image = RgbImage::from_fn(w, h, |_, y| {
                if y < h / 2 {
                    Rgb([179, 196, 211])
                } else {
                    Rgb([69, 105, 149])
                }
            });
            images.push(DynamicImage::ImageRgb8(image));
        }
        let got = estimate(&images, &cameras).unwrap();
        assert!(got.dot(&up) > 0.2_f64.to_radians().cos(), "{up:?} {got:?}");

        // The first frame aims higher, putting the same horizon below the
        // central search window. The second still sees it near the middle.
        let pitch = 0.18_f64;
        let r = Matrix3::from_row_slice(&cameras[0].rotation.concat())
            * Rotation3::from_euler_angles(-pitch, 0.0, 0.0).matrix();
        cameras[0].rotation = std::array::from_fn(|row| std::array::from_fn(|col| r[(row, col)]));
        let horizon_y = f64::from(h - 1) * 0.5 + pitch.tan() * focal;
        images[0] = DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |_, y| {
            if f64::from(y) < horizon_y {
                Rgb([179, 196, 211])
            } else {
                Rgb([69, 105, 149])
            }
        }));
        let got = estimate(&images, &cameras).unwrap();
        assert!(got.dot(&up) > 0.2_f64.to_radians().cos(), "{up:?} {got:?}");

        images[1] = DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, Rgb([179, 196, 211])));
        assert!(estimate(&images, &cameras).is_none());
    }

    #[test]
    fn warm_raw_horizon_near_the_top_requires_three_views_and_visible_water() {
        use crate::color::transfer::srgb_u8_to_linear_f32;

        let (w, h) = (640, 480);
        let focal = 1280.0;
        let tilt = Rotation3::from_euler_angles(3_f64.to_radians(), 0.0, -4_f64.to_radians());
        let cameras: Vec<_> = [-0.12, 0.0, 0.12]
            .into_iter()
            .map(|yaw| {
                let rotation = tilt * Rotation3::from_euler_angles(0.0, yaw, 0.0);
                let r = rotation.matrix();
                CameraPose {
                    rotation: std::array::from_fn(|row| std::array::from_fn(|col| r[(row, col)])),
                    focal_length_px: focal,
                    lens: None,
                    ca: None,
                    translation: None,
                }
            })
            .collect();
        let pitch = ((f64::from(h) - 1.0) * 0.5 - 55.0).atan2(focal);
        let expected = tilt * Vector3::new(0.0, pitch.cos(), -pitch.sin());
        let make_image = |cam: &CameraPose, below| {
            let r = Matrix3::from_row_slice(&cam.rotation.concat());
            let normal = r.transpose() * expected;
            DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(w, h, |x, y| {
                let dx = f64::from(x) - (f64::from(w) - 1.0) * 0.5;
                let cutoff =
                    (f64::from(h) - 1.0) * 0.5 + (normal.x * dx + normal.z * focal) / normal.y;
                let rgb: [u8; 3] = if f64::from(y) < cutoff || !(40..600).contains(&x) {
                    [204, 175, 146]
                } else {
                    below
                };
                Rgb(rgb.map(srgb_u8_to_linear_f32))
            }))
        };
        let images: Vec<_> = cameras
            .iter()
            .map(|cam| make_image(cam, [165, 156, 146]))
            .collect();
        let got = estimate(&images, &cameras).unwrap();
        assert!(
            got.dot(&expected) > 0.25_f64.to_radians().cos(),
            "expected {expected:?}, got {got:?}"
        );
        assert!(estimate(&images[..2], &cameras[..2]).is_none());

        let silhouette: Vec<_> = cameras
            .iter()
            .map(|cam| make_image(cam, [65, 68, 69]))
            .collect();
        assert!(estimate(&silhouette, &cameras).is_none());
    }
}
