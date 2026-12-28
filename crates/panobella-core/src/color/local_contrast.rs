//! Local tone mapping for the automatic RAW display views.

use super::view::{compress_raw_display_shadows, display_luma, replace_display_luma};
use super::ViewTransform;
use crate::blend::{box_blur_weights, bright_handoff::local_extrema};
use crate::panorama::EditorState;
use crate::Projection;

/// Scale the window by angular pixel density, independently of the crop.
pub(crate) fn radius(view: ViewTransform, editor: &EditorState) -> u32 {
    let (degrees, limit) = match view {
        ViewTransform::RawSdrDetail { .. } => (1.5_f64, 96.0),
        ViewTransform::RawSdrHighlightRolloff => (7.0_f64, 320.0),
        _ => return 0,
    };
    let width = f64::from(editor.output_width);
    let density = match editor.projection {
        Projection::Rectilinear => {
            let hfov = editor.rectilinear_hfov_deg_or_default().to_radians();
            width / (2.0 * (hfov * 0.5).tan())
        }
        _ => width / std::f64::consts::TAU,
    };
    (density * degrees.to_radians()).round().clamp(1.0, limit) as u32
}

pub(crate) fn support(view: ViewTransform, radius: u32) -> u32 {
    match view {
        ViewTransform::RawSdrHighlightRolloff if radius != 0 => {
            radius + backlight_guide_radius(radius)
        }
        ViewTransform::RawSdrDetail {
            preserve_highlights: true,
            ..
        } if radius != 0 => (headroom_radius(radius) + (radius / 3).max(1)).max(3 * radius),
        _ => 3 * radius,
    }
}

fn backlight_guide_radius(radius: u32) -> u32 {
    (radius / 15).max(1)
}

fn smoothstep(value: f32, low: f32, high: f32) -> f32 {
    let x = ((value - low) / (high - low)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn headroom_radius(radius: u32) -> u32 {
    (5 * radius).min(320)
}

/// Blurred coverage weights. Over a window without a gap the mean is exactly
/// one, which most windows of a panorama are.
fn blurred_coverage(weights: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if weights.iter().all(|&weight| weight == 1.0) {
        return weights.to_vec();
    }
    box_blur_weights(weights, w, h, radius)
}

/// Build coverage-weighted surrounds for highlights and silhouettes. Peak
/// evidence comes from a small average, so a single hot pixel cannot prevent
/// normal midtone rendering over a whole neighborhood.
fn headroom_guides(
    scene: &[f32],
    coverage: &[u8],
    weights: &[f32],
    w: usize,
    h: usize,
    radius: u32,
) -> (Vec<f32>, Vec<f32>) {
    let window = headroom_radius(radius) as usize;
    let scene_mean: Vec<_> = scene.iter().map(|&value| value.min(1.4)).collect();
    let average = |field: &[f32], totals: &[f32], r: usize| {
        let mut means = box_blur_weights(field, w, h, r);
        for (mean, &total) in means.iter_mut().zip(totals) {
            *mean = if total >= 0.25 { *mean / total } else { 0.0 };
        }
        means
    };
    let totals = |r: usize| blurred_coverage(weights, w, h, r);
    let small_radius = (radius / 3).max(1) as usize;
    let small = average(&scene_mean, &totals(small_radius), small_radius);
    let peaks = local_extrema(&small, coverage, w, h, window);
    let bright: Vec<_> = scene
        .iter()
        .map(|&luma| smoothstep(luma, 0.4, 0.8))
        .collect();
    let window_totals = totals(window);
    let fractions = average(&bright, &window_totals, window);
    let surroundings = average(&scene_mean, &window_totals, window);
    let backlight = scene
        .iter()
        .zip(peaks)
        .zip(fractions.iter().zip(surroundings))
        .map(|((&luma, (_, peak)), (&fraction, background))| {
            smoothstep(peak, 0.5, 0.9)
                * smoothstep(fraction, 0.045, 0.3)
                * (1.0 - smoothstep(luma / background.max(0.09), 0.30, 0.77))
        })
        .collect();
    let wide = (2 * radius) as usize;
    (average(&scene_mean, &totals(wide), wide), backlight)
}

fn preserve_scene_headroom(rgb: [f32; 3], scene: f32, surround: f32, backlight: f32) -> [f32; 3] {
    let luma = display_luma(rgb);
    if luma <= 1e-6 {
        return rgb;
    }
    // Raise moderately lit midtones where the surrounding scene supports
    // them. A bright background near a dark subject suppresses the lift.
    let t = (luma / 0.72).clamp(0.0, 1.0);
    let midtone = (16.0 * 0.125)
        * (t * (1.0 - t)).powi(2)
        * (1.0 - smoothstep(surround, 0.21, 0.65))
        * (1.0 - backlight);
    let silhouette = 0.92 * backlight * (luma - scene).max(0.0);
    let excess = (scene - 0.72).max(0.0);
    let shoulder = 0.72 + 0.28 * (excess / (0.28 + excess));
    let highlight = smoothstep(scene, 0.72, 1.25) * (luma - shoulder).max(0.0);
    let target = (luma + midtone - silhouette - highlight).clamp(0.0, 1.0);
    if target == luma {
        rgb
    } else {
        replace_display_luma(rgb, luma, target)
    }
}

fn backlight_mix(
    scene: &[f32],
    weights: &[f32],
    w: usize,
    h: usize,
    radius: usize,
) -> Option<Vec<f32>> {
    if !scene.iter().any(|&value| value > 0.23) {
        return None;
    }
    let bright: Vec<_> = scene
        .iter()
        .zip(weights)
        .map(|(&value, &weight)| weight * smoothstep(value, 0.23, 0.43))
        .collect();
    let area = blurred_coverage(weights, w, h, radius);
    let light = box_blur_weights(&bright, w, h, radius);
    let mut background = box_blur_weights(scene, w, h, radius);
    for (i, guide) in background.iter_mut().enumerate() {
        let coverage = area[i];
        // Bright surroundings need broad support. A light at the edge of
        // a dark building or an uncovered pixel is weak evidence of backlight.
        if coverage < 0.25 || weights[i] == 0.0 {
            *guide = 0.0;
            continue;
        }
        let mean = *guide / coverage;
        let fraction = light[i] / coverage;
        let contrast = scene[i] / mean.max(0.05);
        *guide = 0.85
            * smoothstep(mean, 0.26, 0.59)
            * smoothstep(fraction, 0.37, 0.66)
            * (1.0 - smoothstep(contrast, 0.24, 0.66));
    }
    Some(background)
}

fn preserve_rolloff_silhouettes(
    rgba: &mut [f32],
    coverage: &[u8],
    w: usize,
    h: usize,
    radius: u32,
) -> ViewTransform {
    let view = ViewTransform::RawSdrHighlightRolloff;
    let scene: Vec<_> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(coverage)
        .map(|(p, &covered)| {
            if covered != 0 {
                display_luma([p[0], p[1], p[2]]).clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();
    if !scene.iter().any(|&y| y > 0.25) {
        return view;
    }

    let weights: Vec<_> = coverage.iter().map(|&c| f32::from(c != 0)).collect();
    let small = backlight_guide_radius(radius) as usize;
    let local_coverage = blurred_coverage(&weights, w, h, small);
    let mut guide = box_blur_weights(&scene, w, h, small);
    for (mean, covered) in guide.iter_mut().zip(local_coverage) {
        *mean = if covered >= 0.25 {
            *mean / covered
        } else {
            0.0
        };
    }
    let radius = radius as usize;
    let peaks = local_extrema(&guide, coverage, w, h, radius);
    let bright: Vec<_> = scene.iter().map(|&y| smoothstep(y, 0.14, 0.25)).collect();
    let bright_area = box_blur_weights(&bright, w, h, radius);
    let area = blurred_coverage(&weights, w, h, radius);
    for (i, p) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let rgb = view.apply_linear_rgb([p[0], p[1], p[2]]);
        // A narrow bright patch around a silhouette is enough to establish
        // backlighting, provided the neighborhood contains more than a
        // stray highlight. Keep the toe of a directly exposed shadow.
        let amount = if coverage[i] != 0 && area[i] >= 0.25 {
            smoothstep(peaks[i].1, 0.25, 0.45)
                * smoothstep(bright_area[i] / area[i], 0.025, 0.12)
                * (1.0 - smoothstep(scene[i], 0.032, 0.13))
        } else {
            0.0
        };
        let luma = display_luma(rgb);
        let lift = (luma - 0.62 * scene[i]).max(0.0);
        let rgb = if amount > 0.0 && lift > 0.0 {
            replace_display_luma(rgb, luma, luma - amount * lift)
        } else {
            rgb
        };
        p[..3].copy_from_slice(&rgb);
    }
    ViewTransform::None
}

pub(crate) fn apply(
    rgba: &mut [f32],
    coverage: &[u8],
    w: u32,
    h: u32,
    radius: u32,
    view: ViewTransform,
) -> ViewTransform {
    if radius == 0 {
        return view;
    }
    if view == ViewTransform::RawSdrHighlightRolloff {
        return preserve_rolloff_silhouettes(rgba, coverage, w as usize, h as usize, radius);
    }
    let ViewTransform::RawSdrDetail {
        gain_q8,
        global_mix_q8,
        shadow_display_q8,
        compress_shadows,
        preserve_highlights,
    } = view
    else {
        return view;
    };

    // Work in luminance odds so expanding small local differences keeps
    // black and white fixed. Sample the fully composed view once, excluding
    // transparent margins from both passes of the guided filter.
    let detail_view = ViewTransform::RawSdrDetail {
        gain_q8,
        global_mix_q8,
        shadow_display_q8,
        compress_shadows: false,
        preserve_highlights: false,
    };
    // 2026-12-09 render-speed work: the per-pixel passes run on row
    // chunks in parallel (every pixel is computed independently, so the
    // values are the same; pass B units are few and uneven on P/E cores).
    use rayon::prelude::*;
    const CHUNK: usize = 4096;
    let scene_luma_of =
        |p: &[f32; 4], &covered: &u8| (covered != 0).then(|| display_luma([p[0], p[1], p[2]]));
    let pixels = rgba.as_chunks::<4>().0;
    let scene: Vec<f32> = pixels
        .par_iter()
        .zip(coverage)
        .map(|(p, covered)| scene_luma_of(p, covered).map_or(0.0, |l| l.clamp(0.0, 1.0)))
        .collect();
    let full_scene: Option<Vec<f32>> = preserve_highlights.then(|| {
        pixels
            .par_iter()
            .zip(coverage)
            .map(|(p, covered)| scene_luma_of(p, covered).map_or(0.0, |l| l.max(0.0)))
            .collect()
    });
    let mut odds_log = vec![0.0f32; coverage.len()];
    rgba.as_chunks_mut::<4>()
        .0
        .par_chunks_mut(CHUNK)
        .zip(coverage.par_chunks(CHUNK))
        .zip(odds_log.par_chunks_mut(CHUNK))
        .for_each(|((pixels, coverage), odds_log)| {
            for ((p, &covered), odds) in pixels.iter_mut().zip(coverage).zip(odds_log) {
                if covered == 0 {
                    continue;
                }
                let rgb = detail_view.apply_linear_rgb([p[0], p[1], p[2]]);
                p[..3].copy_from_slice(&rgb);
                let luma = display_luma(rgb).clamp(1.0e-5, 1.0 - 1.0e-5);
                *odds = (luma / (1.0 - luma)).ln();
            }
        });
    let blur = |field| box_blur_weights(field, w as usize, h as usize, radius as usize);
    let weights: Vec<_> = coverage.iter().map(|&c| f32::from(c != 0)).collect();
    let covered_area = blurred_coverage(&weights, w as usize, h as usize, radius as usize);
    let mean = |field| {
        let mut neighborhood = blur(field);
        for (value, total) in neighborhood.iter_mut().zip(&covered_area) {
            *value /= total.max(1.0e-6);
        }
        neighborhood
    };
    let means = mean(&odds_log);
    let backlight = backlight_mix(
        &scene,
        &weights,
        w as usize,
        h as usize,
        (3 * radius) as usize,
    );
    let headroom = full_scene
        .as_ref()
        .map(|luma| headroom_guides(luma, coverage, &weights, w as usize, h as usize, radius));
    let squared: Vec<_> = odds_log.iter().map(|&v| v * v).collect();
    let mut intercept = mean(&squared);
    let mut residual_weight = vec![0.0; weights.len()];
    const REGULARIZATION: f32 = 0.55 * 0.55;
    for (i, intercept) in intercept.iter_mut().enumerate() {
        let variance = (*intercept - means[i] * means[i]).max(0.0);
        // In a high-variance neighborhood the base follows a strong edge.
        // Its residual is then small, which avoids halos around that edge.
        let coefficient = weights[i] * REGULARIZATION / (variance + REGULARIZATION);
        residual_weight[i] = coefficient;
        *intercept = coefficient * means[i];
    }
    let residual_weight = mean(&residual_weight);
    let intercept = mean(&intercept);
    let strength = 0.90 - 0.65 * (f32::from(global_mix_q8.min(256)) / 256.0);
    let pixel = |i: usize, p: &mut [f32; 4], covered: u8| {
        if covered == 0 {
            // The encoder still needs the pointwise view for an uncovered
            // RGB pixel on outputs that have no alpha channel.
            let rgb = view.apply_linear_rgb([p[0], p[1], p[2]]);
            p[..3].copy_from_slice(&rgb);
            return;
        }
        let mut rgb = [p[0], p[1], p[2]];
        let luma = display_luma(rgb);
        if luma > 1.0e-5 && luma < 1.0 - 1.0e-5 {
            let residual = odds_log[i] * residual_weight[i] - intercept[i];
            // Small differences in a nearly flat neighborhood are typically
            // noise. The soft threshold also keeps smooth sky joins quiet.
            let detail = residual.signum() * (residual.abs() - 0.035).clamp(0.0, 0.75);
            if detail.abs() > 0.0 {
                let log_odds = odds_log[i] + strength * detail;
                let target = 1.0 / (1.0 + (-log_odds).exp());
                rgb = replace_display_luma(rgb, luma, target);
            }
        }
        if compress_shadows {
            rgb = compress_raw_display_shadows(rgb);
        }
        if let Some(mix) = &backlight {
            let luma = display_luma(rgb);
            let lift = (luma - scene[i]).max(0.0);
            let strength = mix[i] * smoothstep(luma, 0.041, 0.10).sqrt();
            if strength > 0.0 && lift > 0.0 {
                rgb = replace_display_luma(rgb, luma, luma - strength * lift);
            }
        }
        if let (Some(luma), Some((surround, backlight))) = (&full_scene, &headroom) {
            rgb = preserve_scene_headroom(rgb, luma[i], surround[i], backlight[i]);
        }
        p[..3].copy_from_slice(&rgb);
    };
    rgba.as_chunks_mut::<4>()
        .0
        .par_chunks_mut(CHUNK)
        .zip(coverage.par_chunks(CHUNK))
        .enumerate()
        .for_each(|(chunk, (pixels, coverage))| {
            for (j, (p, &covered)) in pixels.iter_mut().zip(coverage).enumerate() {
                pixel(chunk * CHUNK + j, p, covered);
            }
        });
    ViewTransform::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurred_coverage_of_a_full_window_is_exactly_one() {
        for (w, h, radius) in [(7, 5, 1), (40, 31, 6), (120, 90, 45), (64, 64, 96)] {
            let ones = vec![1.0f32; w * h];
            assert_eq!(box_blur_weights(&ones, w, h, radius), ones);
            assert_eq!(blurred_coverage(&ones, w, h, radius), ones);
        }
    }

    #[test]
    fn headroom_keeps_highlight_separation_and_bounds_the_backlit_shadow() {
        let base = [0.19; 3];
        let midtone = preserve_scene_headroom(base, 0.095, 0.18, 0.0);
        let backlit = preserve_scene_headroom(base, 0.095, 0.75, 1.0);
        assert!(midtone[0] > 0.23);
        assert!((0.095..0.11).contains(&backlit[0]));
        let near_white = preserve_scene_headroom([1.0; 3], 1.25, 1.1, 0.0)[0];
        let brighter = preserve_scene_headroom([1.0; 3], 2.0, 1.1, 0.0)[0];
        assert!(0.72 < near_white && near_white < brighter && brighter < 1.0);
        assert_eq!(preserve_scene_headroom([0.0; 3], 0.0, 0.0, 0.0), [0.0; 3]);
    }

    #[test]
    fn raw_rolloff_preserves_silhouettes_near_a_broad_bright_background() {
        let view = ViewTransform::RawSdrHighlightRolloff;
        let (w, h) = (96, 32);
        let coverage: Vec<_> = (0..w * h).map(|i| u8::from(i % w > 2)).collect();
        let mut rgba: Vec<_> = coverage
            .iter()
            .enumerate()
            .flat_map(|(i, &covered)| {
                let y = match i % w {
                    0..=2 => 1.0,             // Uncovered RGB cannot provide evidence of backlighting.
                    25 if i / w == 16 => 0.9, // An isolated highlight cannot qualify.
                    70..=85 => 0.65,
                    _ => 0.025,
                };
                [y, y, y, f32::from(covered)]
            })
            .collect();
        let unchanged_shadow = view.apply_linear_rgb([0.025; 3])[0];
        let unchanged_sky = view.apply_linear_rgb([0.65; 3])[0];
        assert_eq!(
            apply(&mut rgba, &coverage, w as u32, h as u32, 18, view),
            ViewTransform::None
        );
        let sample = |x| rgba[4 * (16 * w + x)];
        assert!(sample(61) < unchanged_shadow * 0.65);
        assert_eq!(sample(6), unchanged_shadow);
        assert_eq!(sample(21), unchanged_shadow);
        assert_eq!(sample(78), unchanged_sky);
        for (p, &covered) in rgba.as_chunks::<4>().0.iter().zip(&coverage) {
            assert_eq!(p[3], f32::from(covered));
        }
    }

    #[test]
    fn limits_shadow_lift_for_a_backlit_subject() {
        let view = ViewTransform::raw_sdr_with_capture_contrast(0.035, 0.10);
        let (w, h) = (64, 64);
        let render = |background: f32| {
            let coverage = vec![1; w * h];
            let mut rgba = Vec::new();
            for p in 0..w * h {
                let luma = if (29..=35).contains(&(p % w)) {
                    0.095
                } else {
                    background
                };
                rgba.extend_from_slice(&[luma, luma, luma, 1.0]);
            }
            apply(&mut rgba, &coverage, w as u32, h as u32, 5, view);
            rgba
        };
        let ordinary = render(0.16);
        let backlit = render(0.68);
        let subject = 4 * (32 * w + 32);
        assert!(backlit[subject] < ordinary[subject] - 0.02);
        assert!(backlit[subject] >= 0.095);
        assert_eq!(
            backlit[4 * (32 * w + 6)],
            view.apply_linear_rgb([0.68; 3])[0]
        );
        assert!(backlit
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 1.0));
    }

    #[test]
    fn enhances_covered_detail_without_pulling_in_transparent_margins() {
        let view = ViewTransform::raw_sdr_with_capture_contrast(0.035, 0.10);
        let width = 24;
        let height = 16;
        let pixels = (width * height) as usize;
        let coverage: Vec<_> = (0..pixels)
            .map(|i| u8::from(i % width as usize > 4))
            .collect();
        let source = |uncovered| {
            coverage
                .iter()
                .enumerate()
                .flat_map(|(i, &valid)| {
                    let y = if valid == 0 {
                        uncovered
                    } else if i % width as usize == 14 {
                        0.075
                    } else {
                        0.12
                    };
                    [y, y, y, f32::from(valid)]
                })
                .collect::<Vec<f32>>()
        };
        let mut dark = source(0.0);
        let mut bright = source(1.0);
        assert_eq!(
            apply(&mut dark, &coverage, width, height, 4, view),
            ViewTransform::None
        );
        apply(&mut bright, &coverage, width, height, 4, view);
        for (i, &covered) in coverage.iter().enumerate() {
            assert_eq!(dark[i * 4 + 3], f32::from(covered));
            if covered == 1 {
                assert_eq!(dark[i * 4..i * 4 + 4], bright[i * 4..i * 4 + 4]);
            }
        }
        let row = (height / 2 * width * 4) as usize;
        assert!(dark[row + 14 * 4] < view.apply_linear_rgb([0.075; 3])[0]);
        assert_eq!(dark[row + 6 * 4], view.apply_linear_rgb([0.12; 3])[0]);
    }
}
