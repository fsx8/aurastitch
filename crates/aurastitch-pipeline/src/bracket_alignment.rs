//! Conservative registration of bracket members into the first image's coordinates.
use aurastitch_core::{
    alignment::{
        features::{DetectionResult, FeatureConfig, FeatureDetector, FeatureExtractor},
        matching::{GeometricModel, GeometricTransform, MatchResult, RansacConfig, RobustMatcher},
        pairs::ImagePair,
    },
    hdr::BracketTransform,
};
use image::{DynamicImage, GenericImageView};
use rayon::prelude::*;
pub(crate) const IDENTITY: BracketTransform = BracketTransform::IDENTITY;
pub(crate) fn map(t: BracketTransform, x: f32, y: f32) -> (f32, f32) {
    t.map(x, y)
}
pub(crate) fn inverse(t: BracketTransform, p: &mut [f64; 2]) {
    t.inverse_point(p);
}

fn checked(
    t: BracketTransform,
    result: &MatchResult,
    reference: &DetectionResult,
    member: &DetectionResult,
    projective: bool,
    w: u32,
    h: u32,
) -> Option<(BracketTransform, u32)> {
    if !result.is_valid() || result.num_inliers < 20 || result.inlier_ratio < 0.45 {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    let mut quadrants = [0u32; 4];
    let mut support = 0;
    for m in &result.all_matches {
        let p = &reference.keypoints[m.idx_i as usize].keypoint;
        let q = &member.keypoints[m.idx_j as usize].keypoint;
        let (x, y) = t.map(p.x, p.y);
        if (x - q.x).hypot(y - q.y) >= 3.0 {
            continue;
        }
        support += 1;
        min_x = min_x.min(p.x);
        max_x = max_x.max(p.x);
        min_y = min_y.min(p.y);
        max_y = max_y.max(p.y);
        quadrants[(p.x >= w as f32 * 0.5) as usize + 2 * (p.y >= h as f32 * 0.5) as usize] += 1;
    }
    if support < 20
        || (support as f32) < result.all_matches.len() as f32 * 0.45
        || max_x - min_x < w as f32 * 0.35
        || max_y - min_y < h as f32 * 0.35
        || (projective && quadrants.iter().any(|&n| n < 3))
    {
        return None;
    }
    let mut max_displacement: f32 = 0.;
    for fy in [0., 0.5, 1.] {
        for fx in [0., 0.5, 1.] {
            let (x, y) = ((w - 1) as f32 * fx, (h - 1) as f32 * fy);
            let m = t.0;
            let d = m[6] * x + m[7] * y + m[8];
            if !d.is_finite() || !(0.8..=1.2).contains(&d) {
                return None;
            }
            let (sx, sy) = t.map(x, y);
            let (xx, xy) = t.map(x + 1., y);
            let (yx, yy) = t.map(x, y + 1.);
            let (scale_x, scale_y) = ((xx - sx).hypot(xy - sy), (yx - sx).hypot(yy - sy));
            if !sx.is_finite()
                || !sy.is_finite()
                || !(0.9..=1.1).contains(&scale_x)
                || !(0.9..=1.1).contains(&scale_y)
            {
                return None;
            }
            max_displacement = max_displacement.max((sx - x).hypot(sy - y));
        }
    }
    if max_displacement > w.min(h) as f32 * 0.1 {
        return None;
    }
    Some((if max_displacement < 0.25 { IDENTITY } else { t }, support))
}

pub(crate) fn estimate(images: &[&DynamicImage]) -> (Vec<BracketTransform>, bool) {
    let mut transforms = vec![IDENTITY; images.len()];
    if images.len() < 2 {
        return (transforms, true);
    }
    let (w, h) = images[0].dimensions();
    if w == 0 || h == 0 || images.iter().any(|im| im.dimensions() != (w, h)) {
        return (transforms, true);
    }
    let extractor = FeatureExtractor::new(FeatureConfig {
        detector: FeatureDetector::OrbRust,
        max_dimension: 1600,
        target_keypoints: 2500,
        ..FeatureConfig::default()
    });
    // Limit concurrent detector working sets to three, regardless of the
    // size of the bracket or the Rayon pool. Indexed collection preserves
    // member order; matching and model choice remain sequential.
    let mut detections = Vec::with_capacity(images.len());
    for (batch, chunk) in images.chunks(3).enumerate() {
        let results: Vec<_> = chunk
            .par_iter()
            .enumerate()
            .map(|(offset, image)| {
                let index = batch * 3 + offset;
                let start = std::time::Instant::now();
                let result = extractor.detect(image, index as u32, None);
                (result, start.elapsed().as_secs_f64() * 1000.0)
            })
            .collect();
        detections.extend(results);
    }
    let mut detections = detections.into_iter().enumerate();
    let (_, (reference, elapsed_ms)) = detections.next().expect("nonempty images");
    let reference = match reference {
        Ok(r) => r,
        Err(error) => {
            tracing::warn!(%error, "bracket registration failed; using identity");
            return (transforms, false);
        }
    };
    tracing::debug!(member = 0, elapsed_ms, "HDR bracket features");
    let mut cacheable = true;
    let matcher = |model_type| {
        RobustMatcher::new(RansacConfig {
            model_type,
            min_inliers: 20,
            min_inlier_ratio: 0.45,
            inlier_threshold_px: 3.,
            ..RansacConfig::default()
        })
    };
    for (index, (member, elapsed_ms)) in detections {
        let estimate = (|| {
            let member = match member {
                Ok(member) => member,
                Err(error) => {
                    tracing::warn!(%error, member = index, "bracket feature detection failed");
                    cacheable = false;
                    return None;
                }
            };
            tracing::debug!(member = index, elapsed_ms, "HDR bracket features");
            let match_start = std::time::Instant::now();
            let pair = ImagePair {
                i: 0,
                j: index as u32,
            };
            let (sim, hom) = matcher(GeometricModel::Similarity)
                .match_pair_with_alternate(
                    &matcher(GeometricModel::Homography),
                    &reference,
                    &member,
                    pair,
                )
                .ok()?;
            tracing::debug!(
                member = index,
                elapsed_ms = match_start.elapsed().as_secs_f64() * 1000.0,
                "HDR bracket matching and model fits"
            );
            let similarity =
                if let Some(GeometricTransform::Similarity([tx, ty, scale, rotation])) =
                    sim.transform
                {
                    // Refit the similarity on its inliers rather than use the two-point RANSAC seed.
                    let points: Vec<_> = sim
                        .inlier_matches
                        .iter()
                        .map(|m| {
                            let p = &reference.keypoints[m.idx_i as usize].keypoint;
                            let q = &member.keypoints[m.idx_j as usize].keypoint;
                            (p.x, p.y, q.x, q.y)
                        })
                        .collect();
                    if points.is_empty() {
                        None
                    } else {
                        let n = points.len() as f32;
                        let (x, y, u, v) =
                            points.iter().fold((0., 0., 0., 0.), |(x, y, u, v), p| {
                                (x + p.0 / n, y + p.1 / n, u + p.2 / n, v + p.3 / n)
                            });
                        let (den, an, bn) = points.iter().fold((0., 0., 0.), |(den, an, bn), p| {
                            let (dx, dy, du, dv) = (p.0 - x, p.1 - y, p.2 - u, p.3 - v);
                            (
                                den + dx * dx + dy * dy,
                                an + dx * du + dy * dv,
                                bn + dx * dv - dy * du,
                            )
                        });
                        let (a, b) = if den > 1. {
                            (an / den, bn / den)
                        } else {
                            (scale * rotation.cos(), scale * rotation.sin())
                        };
                        let _ = (tx, ty);
                        let t = BracketTransform([
                            a,
                            -b,
                            u - a * x + b * y,
                            b,
                            a,
                            v - b * x - a * y,
                            0.,
                            0.,
                            1.,
                        ]);
                        checked(t, &sim, &reference, &member, false, w, h)
                    }
                } else {
                    None
                };
            let projective = if let Some(GeometricTransform::Homography(matrix)) = hom.transform {
                let t = BracketTransform(matrix);
                checked(t, &hom, &reference, &member, true, w, h)
            } else {
                None
            };
            // Compare both models on the same homography inliers. Require a
            // substantial support increase and lower median residual to justify
            // the extra projective degrees of freedom.
            let prefer_projective = if let (Some((s, sim_support)), Some((p, hom_support))) =
                (similarity, projective)
            {
                let mut es = Vec::new();
                let mut ep = Vec::new();
                for m in &hom.inlier_matches {
                    let a = &reference.keypoints[m.idx_i as usize].keypoint;
                    let b = &member.keypoints[m.idx_j as usize].keypoint;
                    let (sx, sy) = s.map(a.x, a.y);
                    let (px, py) = p.map(a.x, a.y);
                    es.push((sx - b.x).hypot(sy - b.y));
                    ep.push((px - b.x).hypot(py - b.y));
                }
                es.sort_by(f32::total_cmp);
                ep.sort_by(f32::total_cmp);
                hom_support > sim_support + 15
                    && hom_support as f32 > sim_support as f32 * 1.2
                    && ep[ep.len() / 2] < es[es.len() / 2] * 0.75
            } else {
                similarity.is_none() && projective.is_some()
            };
            if prefer_projective {
                let (transform, support) = projective?;
                Some((transform, "homography", support))
            } else {
                let (transform, support) = similarity?;
                Some((transform, "similarity", support))
            }
        })();
        if let Some((transform, model, inliers)) = estimate {
            tracing::info!(
                member = index,
                model,
                inliers,
                ?transform,
                "registered HDR bracket member"
            );
            transforms[index] = transform;
        } else {
            tracing::warn!(
                member = index,
                "HDR bracket registration uncertain; using identity"
            );
        }
    }
    (transforms, cacheable)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapping_round_trip_and_identity() {
        let t = BracketTransform([1.01, -0.02, 5., 0.02, 1.01, -3., 0.00001, -0.00002, 1.]);
        let (x, y) = map(t, 101., 78.);
        let mut p = [x as f64, y as f64];
        inverse(t, &mut p);
        assert!((p[0] - 101.).abs() < 0.0001 && (p[1] - 78.).abs() < 0.0001);
        let mut p = [1.123456789, 4.987654321];
        inverse(IDENTITY, &mut p);
        assert_eq!(p, [1.123456789, 4.987654321]);
    }
    #[test]
    fn detects_shift_and_preserves_stationary_identity() {
        use image::{ImageBuffer, Rgb};
        let image = ImageBuffer::from_fn(512, 512, |x: u32, y: u32| {
            let mut z = x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663);
            z ^= z >> 13;
            z = z.wrapping_mul(1274126177);
            z ^= z >> 16;
            let v = 40 + (z % 160) as u8;
            Rgb([v, v, v])
        });
        let shifted = ImageBuffer::from_fn(512, 512, |x: u32, y: u32| {
            if x >= 6 && y >= 4 {
                let v = image.get_pixel(x - 6, y - 4)[0];
                Rgb([v / 2, v / 2, v / 2])
            } else {
                Rgb([0, 0, 0])
            }
        });
        let original = DynamicImage::ImageRgb8(image);
        let original_rgb = original.to_rgb8();
        let dim = DynamicImage::ImageRgb8(ImageBuffer::from_fn(512, 512, |x, y| {
            let v = original_rgb.get_pixel(x, y)[0] / 2;
            Rgb([v, v, v])
        }));
        let stationary = estimate(&[&original, &dim]).0;
        assert_eq!(stationary[1], IDENTITY);
        let shifted = DynamicImage::ImageRgb8(shifted);
        let images = [&original, &shifted];
        let run = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| estimate(&images))
        };
        let (found, cacheable) = run(1);
        let (parallel, parallel_cacheable) = run(3);
        assert!(cacheable && parallel_cacheable);
        assert_eq!(found, parallel);
        let (x, y) = found[1].map(256., 256.);
        assert!((x - 262.).abs() < 2. && (y - 260.).abs() < 2., "{found:?}");
    }
}
