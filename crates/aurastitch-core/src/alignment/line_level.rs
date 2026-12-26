//! Conservative, deterministic world-up estimation from image edges.
//! This is deliberately a candidate estimator: callers must honor metadata,
//! explicit leveling constraints and workflows that hold poses fixed.
use crate::types::CameraPose;
use image::{DynamicImage, GenericImageView};
use nalgebra::{Matrix3, Vector3};

#[derive(Clone, Debug)]
struct Line {
    image: usize,
    normal: Vector3<f64>,
}

/// Estimate world-up from independently observed, approximately straight edges.
/// Returns `None` when support, image coverage, or split-sample agreement is weak.
pub fn estimate_world_up(images: &[DynamicImage], cameras: &[CameraPose]) -> Option<Vector3<f64>> {
    if images.len() != cameras.len() || images.len() < 2 {
        return None;
    }
    if let Some(up) = super::sea_horizon::estimate(images, cameras) {
        return Some(up);
    }
    if images.len() < 4 {
        return None;
    }
    // The views are independent; trace them in parallel, in input order.
    use rayon::prelude::*;
    let lines: Vec<Line> = images
        .par_iter()
        .zip(cameras)
        .enumerate()
        .flat_map_iter(|(i, (image, camera))| view_lines(i, image, camera))
        .collect();
    consensus(&lines, images.len())
}

/// Long near-vertical edges of view `i`, at most 80.
fn view_lines(i: usize, image: &DynamicImage, camera: &CameraPose) -> Vec<Line> {
    let mut lines = Vec::new();
    let (width, height) = image.dimensions();
    let scale = (768.0 / width.max(height) as f64).min(1.0);
    let w = ((width as f64 * scale).round() as u32).max(1);
    let h = ((height as f64 * scale).round() as u32).max(1);
    if w < 40 || h < 40 {
        return lines;
    }
    let gray = super::fast_resize::resize_exact(image, w, h, super::fast_resize::Filter::Triangle)
        .to_luma8();
    let mut used = vec![false; (w * h) as usize];
    let r = Matrix3::from_row_slice(&camera.rotation.concat());
    for y in 2..h - 2 {
        for x in 2..w - 2 {
            let idx = (y * w + x) as usize;
            if used[idx] {
                continue;
            }
            let edge = |x: u32, y: u32| -> i16 {
                gray.get_pixel(x + 1, y)[0] as i16 - gray.get_pixel(x - 1, y)[0] as i16
            };
            let strength = edge(x, y);
            if strength.abs() < 28
                || strength.abs() < edge(x - 1, y).abs()
                || strength.abs() < edge(x + 1, y).abs()
            {
                continue;
            }
            let mut points = vec![(x, y)];
            let mut last_x = x as i32;
            let mut gaps = 0;
            for yy in y + 1..h - 2 {
                let mut best = None;
                for xx in (last_x - 2).max(2)..=(last_x + 2).min(w as i32 - 3) {
                    let v = edge(xx as u32, yy);
                    if v.signum() == strength.signum()
                        && v.abs() >= 20
                        && best.is_none_or(|(_, b): (i32, i16)| v.abs() > b.abs())
                    {
                        best = Some((xx, v));
                    }
                }
                if let Some((xx, _)) = best {
                    last_x = xx;
                    points.push((xx as u32, yy));
                    gaps = 0;
                } else {
                    gaps += 1;
                    if gaps > 2 {
                        break;
                    }
                }
            }
            if points.len() < 30 {
                continue;
            }
            let (end_x, end_y) = *points.last().unwrap();
            let dy = end_y - y;
            if dy < 35 || (end_x as i32 - x as i32).unsigned_abs() * 3 > dy * 2 {
                continue;
            }
            let dx = end_x as f64 - x as f64;
            let error = points
                .iter()
                .map(|&(px, py)| (px as f64 - x as f64 - dx * (py - y) as f64 / dy as f64).abs())
                .sum::<f64>()
                / points.len() as f64;
            if error > 1.5 {
                continue;
            }
            for &(px, py) in &points {
                for xx in px.saturating_sub(1)..=(px + 1).min(w - 1) {
                    used[(py * w + xx) as usize] = true;
                }
            }
            if let Some(normal) = line_normal(
                camera,
                &r,
                (width, height),
                (w, h),
                (x.into(), y.into()),
                (end_x.into(), end_y.into()),
            ) {
                lines.push(Line { image: i, normal });
            }
            if lines.len() >= 80 {
                break;
            }
        }
        if lines.len() >= 80 {
            break;
        }
    }
    lines
}

pub(super) fn line_normal(
    camera: &CameraPose,
    rotation: &Matrix3<f64>,
    original: (u32, u32),
    scaled: (u32, u32),
    start: (f64, f64),
    end: (f64, f64),
) -> Option<Vector3<f64>> {
    let ray = |(x, y): (f64, f64)| {
        crate::render::bearing_from_pixel(
            camera,
            original.0,
            original.1,
            (x + 0.5) * f64::from(original.0) / f64::from(scaled.0) - 0.5,
            (y + 0.5) * f64::from(original.1) / f64::from(scaled.1) - 0.5,
        )
        .ok()
    };
    (rotation * ray(start)?)
        .cross(&(rotation * ray(end)?))
        .try_normalize(1e-8)
}

/// Apply an estimated up direction as one shared world rotation.
pub fn apply_world_up(cameras: &mut [CameraPose], up: Vector3<f64>) -> bool {
    let Some(rotation) = super::metadata_placement::rotation_leveling_up_to_world_up(up) else {
        return false;
    };
    super::metadata_placement::apply_world_rotation(cameras, &rotation);
    true
}

fn consensus(lines: &[Line], image_count: usize) -> Option<Vector3<f64>> {
    const THRESHOLD: f64 = 0.0348994967; // sin(2 degrees)
    if lines.len() < 24 {
        return None;
    }
    let solve = |parity: Option<usize>| -> Option<Vector3<f64>> {
        let subset: Vec<_> = lines
            .iter()
            .filter(|l| parity.is_none_or(|p| l.image % 2 == p))
            .collect();
        if subset.len() < 12 {
            return None;
        }
        let mut best: Option<(usize, Vector3<f64>)> = None;
        // Bound hypothesis generation while retaining deterministic coverage.
        let stride = subset.len().div_ceil(120);
        for i in (0..subset.len()).step_by(stride) {
            for j in (i + 1..subset.len()).step_by(stride) {
                if subset[i].image == subset[j].image {
                    continue;
                }
                let Some(mut up) = subset[i]
                    .normal
                    .cross(&subset[j].normal)
                    .try_normalize(0.15)
                else {
                    continue;
                };
                if up.y < 0.0 {
                    up = -up;
                }
                if up.y < 0.75 {
                    continue;
                }
                let score = subset
                    .iter()
                    .filter(|l| l.normal.dot(&up).abs() < THRESHOLD)
                    .count();
                if best.as_ref().is_none_or(|(n, _)| score > *n) {
                    best = Some((score, up));
                }
            }
        }
        let (score, up) = best?;
        if score < 12 || score * 100 < subset.len() * 35 {
            return None;
        }
        let mut cov = Matrix3::zeros();
        let mut supported = vec![0usize; image_count];
        for l in &subset {
            if l.normal.dot(&up).abs() < THRESHOLD {
                cov += l.normal * l.normal.transpose();
                supported[l.image] += 1;
            }
        }
        if supported.iter().filter(|&&n| n >= 2).count() < if parity.is_some() { 2 } else { 4 } {
            return None;
        }
        let eig = cov.symmetric_eigen();
        let mut order = [0, 1, 2];
        order.sort_by(|&a, &b| eig.eigenvalues[a].total_cmp(&eig.eigenvalues[b]));
        if eig.eigenvalues[order[1]] < score as f64 * 0.04 {
            return None;
        }
        let mut refined = eig.eigenvectors.column(order[0]).into_owned();
        if refined.y < 0.0 {
            refined = -refined;
        }
        Some(refined)
    };
    let full = solve(None)?;
    let even = solve(Some(0))?;
    let odd = solve(Some(1))?;
    if even.dot(&odd) < 3f64.to_radians().cos() || full.y < 0.75 {
        return None;
    }
    Some(full)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consensus_recovers_up_and_rejects_one_camera() {
        let up = Vector3::new(0.1, 0.96, 0.26).normalize();
        let mut lines = Vec::new();
        for image in 0..6 {
            for j in 0..8 {
                let a = (image as f64 * 0.6 + j as f64 * 0.03).sin();
                let n = Vector3::new(a, 0.0, (image as f64 * 0.6 + j as f64 * 0.03).cos())
                    .cross(&up)
                    .normalize();
                lines.push(Line { image, normal: n });
            }
        }
        let got = consensus(&lines, 6).unwrap();
        assert!(got.dot(&up) > 0.999);
        for l in &mut lines {
            l.image = 0;
        }
        assert!(consensus(&lines, 6).is_none());
    }
    #[test]
    fn repeated_single_edge_and_conflicting_subsets_are_rejected() {
        let repeated: Vec<_> = (0..6)
            .flat_map(|image| {
                (0..8).map(move |_| Line {
                    image,
                    normal: Vector3::new(1.0, 0.0, 0.0),
                })
            })
            .collect();
        assert!(consensus(&repeated, 6).is_none());
        let mut conflicting = Vec::new();
        for image in 0..8 {
            let up = if image % 2 == 0 {
                Vector3::new(0.0, 1.0, 0.0)
            } else {
                Vector3::new(0.0, 0.94, 0.34).normalize()
            };
            for j in 0..8 {
                let a = image as f64 * 0.6 + j as f64 * 0.03;
                let n = Vector3::new(a.sin(), 0.0, a.cos()).cross(&up).normalize();
                conflicting.push(Line { image, normal: n });
            }
        }
        assert!(consensus(&conflicting, 8).is_none());
    }
    #[test]
    fn correction_is_a_shared_world_rotation() {
        let make = |rotation| CameraPose {
            rotation,
            focal_length_px: 500.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let mut cameras = vec![
            make([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
            make([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
        ];
        let up = Vector3::new(0.03, 0.96, 0.27).normalize();
        assert!(apply_world_up(&mut cameras, up));
        assert_eq!(cameras[0].rotation, cameras[1].rotation);
        let r = Matrix3::from_row_slice(&cameras[0].rotation.concat());
        assert!((r * up - Vector3::y()).norm() < 1e-9);
    }
    /// End-to-end detector control: four pinhole views of vertical edges.
    /// The known shared tilt defines gravity independently of the detector;
    /// camera yaw diversity makes the vertical vanishing direction observable.
    #[test]
    fn image_edges_recover_known_gravity_and_uniform_images_abstain() {
        use image::{ImageBuffer, Luma};
        use nalgebra::Rotation3;

        let (width, height, focal) = (768u32, 512u32, 550.0);
        let tilt = Rotation3::from_euler_angles(7f64.to_radians(), 0.0, 5f64.to_radians());
        let expected_up = tilt * Vector3::y();
        let mut cameras = Vec::new();
        let mut images = Vec::new();
        for yaw in [-40.0f64, -15.0, 15.0, 40.0] {
            let rotation = tilt * Rotation3::from_euler_angles(0.0, yaw.to_radians(), 0.0);
            let m = rotation.matrix();
            cameras.push(CameraPose {
                rotation: [
                    [m[(0, 0)], m[(0, 1)], m[(0, 2)]],
                    [m[(1, 0)], m[(1, 1)], m[(1, 2)]],
                    [m[(2, 0)], m[(2, 1)], m[(2, 2)]],
                ],
                focal_length_px: focal,
                lens: None,
                ca: None,
                translation: None,
            });
            // Parallel world-vertical edges project as vertical segments in
            // each untilted camera; rotate all world poses by `tilt` above.
            let mut image = ImageBuffer::from_pixel(width, height, Luma([20u8]));
            for angle in [-0.35f64, -0.2, -0.05, 0.1, 0.25, 0.4] {
                let x = ((width as f64 - 1.0) * 0.5 + focal * angle.tan()).round() as u32;
                for y in 80..432 {
                    for dx in 0..5 {
                        image.put_pixel(x + dx, y, Luma([230]));
                    }
                }
            }
            images.push(DynamicImage::ImageLuma8(image));
        }
        let estimated =
            estimate_world_up(&images, &cameras).expect("vertical edges must provide a candidate");
        let error_deg = estimated
            .dot(&expected_up)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        assert!(
            error_deg < 1.0,
            "known gravity error: {error_deg:.3} degrees"
        );

        let uniform =
            DynamicImage::ImageLuma8(ImageBuffer::from_pixel(width, height, Luma([128u8])));
        assert!(estimate_world_up(&vec![uniform; cameras.len()], &cameras).is_none());
    }

    #[test]
    fn empty_images_are_rejected() {
        assert!(estimate_world_up(&[], &[]).is_none());
    }
}
