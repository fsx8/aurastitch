//! Deterministic photometric sampling grid shared by the overlap, exposure,
//! and vignetting samplers.
//!
//! The caller says how many points it can afford. The frame is divided into
//! that many roughly square cells and the pixel at each cell's center is
//! sampled, so the points cover the frame evenly at any image size and none
//! sits on the border, where lens falloff and resampling are at their worst.
//! Points are carried as sphere directions; pixels outside a fisheye's
//! inscribed circle carry no direction and are skipped.
//!
//! All point positions come from integer arithmetic, with no RNG anywhere, so
//! two runs over the same inputs produce identical samples.

/// Cell-centered grid of at most `budget` sample points over a `w×h` image.
#[derive(Debug, Clone, PartialEq)]
pub struct GridSpec {
    w: u32,
    h: u32,
    cols: u32,
    rows: u32,
}

impl GridSpec {
    pub fn new(w: u32, h: u32, budget: usize) -> GridSpec {
        let (w, h) = (w.max(1), h.max(1));
        let budget = budget.max(1) as f64;
        // Square cells of `cell` px a side fill the frame with `budget`
        // points; a cell is never smaller than a pixel.
        let cell = ((w as f64) * (h as f64) / budget).sqrt().max(1.0);
        let cells = |extent: u32| ((extent as f64 / cell) as u32).clamp(1, extent);
        GridSpec {
            w,
            h,
            cols: cells(w),
            rows: cells(h),
        }
    }

    pub fn len(&self) -> usize {
        (self.cols as usize) * (self.rows as usize)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Iterate the grid points in row-major order.
    pub fn iter(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        // Pixel holding the center of cell `i` of `n` along `extent` pixels.
        let center = |i: u32, n: u32, extent: u32| {
            ((2 * i as u64 + 1) * extent as u64 / (2 * n as u64)) as f64
        };
        (0..self.rows).flat_map(move |row| {
            let y = center(row, self.rows, self.h);
            (0..self.cols).map(move |col| (center(col, self.cols, self.w), y))
        })
    }
}

/// Deterministic sphere-direction correspondence samples between two camera
/// views: the grid points of image A (at most `budget`), each carried to a
/// world direction through A's bearing and reprojected into B. Points with an invalid A bearing (fisheye outside the inscribed
/// circle) or that land outside B are skipped; the survivors are capped to
/// `cap` by deterministic stride thinning.
///
/// Returns the thinned in-B samples as `(x_a, y_a, x_b, y_b)` pixel
/// coordinates plus `total_valid_a` — the number of grid points of A that
/// carried a valid bearing (the overlap fraction's denominator). Consumers
/// apply their own mask/value filters afterwards.
///
/// `plane_axis` must match the render path's viewpoint plane axis ("x"/"y"/"z").
pub fn pair_correspondence_samples(
    cam_a: &crate::types::CameraPose,
    cam_b: &crate::types::CameraPose,
    (aw, ah): (u32, u32),
    (bw, bh): (u32, u32),
    budget: usize,
    cap: usize,
    plane_axis: &str,
) -> PairSamples {
    let rot_wa = crate::render::camera_rotation_matrix(cam_a);
    let rot_wb = crate::render::camera_rotation_matrix(cam_b);
    let grid = GridSpec::new(aw, ah, budget);

    // Position-aware ray origin: the world ray for a grid pixel of A starts at
    // A's camera POSITION, not at the world origin. For translation-free
    // cameras the origin is the zero vector and the projection delegates to the
    // exact historical direction projection (bit-identical zero-translation
    // contract).
    let origin_a = cam_a
        .translation
        .map(|t| nalgebra::Vector3::new(t[0], t[1], t[2]))
        .unwrap_or_else(nalgebra::Vector3::zeros);

    let mut total_valid_a = 0u64;
    let mut samples: Vec<(f64, f64, f64, f64)> = Vec::new();
    for (x, y) in grid.iter() {
        let Ok(bear_a) = crate::render::bearing_from_pixel(cam_a, aw, ah, x, y) else {
            // Fisheye lenses cover an inscribed circle: grid points outside
            // it carry no bearing and are skipped before any cap is spent.
            continue;
        };
        total_valid_a += 1;
        let wdir = (rot_wa * bear_a).normalize();
        let Some((xb, yb)) = crate::render::project_world_ray_to_pixel(
            &rot_wb, cam_b, bw, bh, origin_a, wdir, plane_axis,
        ) else {
            continue;
        };
        samples.push((x, y, xb, yb));
    }

    // Deterministic stride thinning down to the cap (never RNG).
    let cap = cap.max(1);
    if samples.len() > cap {
        let stride = samples.len().div_ceil(cap);
        samples = samples.into_iter().step_by(stride).collect();
    }

    PairSamples {
        total_valid_a,
        samples,
    }
}

/// Half-width, in steps, of the window averaged by [`sample_area`].
const AREA_HALF: i32 = 2;

/// Mean linear color over a small window around `(x, y)` of a `w`×`h` image,
/// plus the per-channel peak for saturation tests. `sample` reads one point.
///
/// A point sample on textured content turns a few pixels of registration
/// error, noise or a difference in sharpness into large brightness
/// differences. Averaging over a window several times that error leaves the
/// photometric difference, which is also what the eye sees at a seam.
pub(crate) fn sample_area(
    (w, h): (u32, u32),
    x: f64,
    y: f64,
    sample: impl Fn(f64, f64) -> [f64; 3],
) -> ([f64; 3], [f64; 3]) {
    // About 16 px on a 4000 px frame; vanishing on thumbnails, where a fixed
    // window would span a visible part of a lens falloff.
    let step = f64::from(w.min(h)) / 1000.0;
    let (max_x, max_y) = (f64::from(w) - 1.0, f64::from(h) - 1.0);
    let mut sum = [0.0f64; 3];
    let mut peak = [0.0f64; 3];
    let mut n = 0.0;
    for j in -AREA_HALF..=AREA_HALF {
        for i in -AREA_HALF..=AREA_HALF {
            let (sx, sy) = (x + f64::from(i) * step, y + f64::from(j) * step);
            // Off-frame taps would read as black and fake a falloff.
            if !(0.0..=max_x).contains(&sx) || !(0.0..=max_y).contains(&sy) {
                continue;
            }
            let c = sample(sx, sy);
            for ch in 0..3 {
                sum[ch] += c[ch];
                peak[ch] = peak[ch].max(c[ch]);
            }
            n += 1.0;
        }
    }
    if n == 0.0 {
        let c = sample(x, y);
        return (c, c);
    }
    (sum.map(|v| v / n), peak)
}

/// Result of [`pair_correspondence_samples`].
#[derive(Debug, Clone)]
pub struct PairSamples {
    /// Grid points of A that carried a valid bearing (denominator for
    /// visibility fractions).
    pub total_valid_a: u64,
    /// In-B samples, capped, as `(x_a, y_a, x_b, y_b)`.
    pub samples: Vec<(f64, f64, f64, f64)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAIR_GRID_OVERSAMPLE_FOR_TESTS: usize = 16;

    #[test]
    fn grid_spreads_the_budget_evenly_over_the_frame() {
        for (w, h, budget) in [
            (4000, 3000, 32_000),
            (3000, 4000, 8_000),
            (10_000, 1_000, 1_024),
            (200, 150, 500),
        ] {
            let grid = GridSpec::new(w, h, budget);
            let points: Vec<_> = grid.iter().collect();
            assert_eq!(points.len(), grid.len());
            assert!(
                points.len() <= budget && points.len() * 10 >= budget * 8,
                "{w}x{h}: {} points for a budget of {budget}",
                points.len()
            );
            // The points balance around the frame's center and keep half a
            // cell of distance to every border.
            let mean =
                |f: fn(&(f64, f64)) -> f64| points.iter().map(f).sum::<f64>() / points.len() as f64;
            assert!((mean(|p| p.0) - (w - 1) as f64 / 2.0).abs() <= 1.0);
            assert!((mean(|p| p.1) - (h - 1) as f64 / 2.0).abs() <= 1.0);
            let half_cell = ((w as f64 * h as f64 / budget as f64).sqrt() / 2.0).floor();
            for (x, y) in &points {
                assert!(*x >= half_cell && *x <= w as f64 - half_cell);
                assert!(*y >= half_cell && *y <= h as f64 - half_cell);
            }
            // Deterministic: a second instance produces the same points.
            assert!(GridSpec::new(w, h, budget).iter().eq(points));
        }
    }

    #[test]
    fn grid_never_repeats_a_pixel_on_small_images() {
        // More budget than pixels: every pixel exactly once.
        let all: Vec<_> = GridSpec::new(8, 5, 1_000).iter().collect();
        let expected: Vec<_> = (0..5)
            .flat_map(|y| (0..8).map(move |x| (x as f64, y as f64)))
            .collect();
        assert_eq!(all, expected);
        assert_eq!(
            GridSpec::new(1, 1, 100).iter().collect::<Vec<_>>(),
            [(0.0, 0.0)]
        );
        assert_eq!(GridSpec::new(0, 0, 100).len(), 1);
        // A strip thinner than a cell still gets one row.
        assert_eq!(GridSpec::new(1_000, 2, 10).rows, 1);
    }

    fn yaw_cam(
        lens: Option<crate::lens::LensParams>,
        yaw: f64,
        focal: f64,
    ) -> crate::types::CameraPose {
        let (s, c) = yaw.sin_cos();
        crate::types::CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: focal,
            lens,
            ca: None,
            translation: None,
        }
    }

    /// Pinhole pair with a large overlap: the grid fills the
    /// cap, two calls are bit-identical, and the count is in the
    /// same order as the legacy `samples_per_edge` RNG sampler produced.
    #[test]
    fn pinhole_pair_is_deterministic_and_reaches_cap() {
        let (w, h) = (1000u32, 750u32);
        let a = yaw_cam(None, 0.0, 250.0);
        let b = yaw_cam(None, 0.05, 250.0);
        let cap = 500usize;
        let budget = cap * PAIR_GRID_OVERSAMPLE_FOR_TESTS;
        let p1 = pair_correspondence_samples(&a, &b, (w, h), (w, h), budget, cap, "z");
        let p2 = pair_correspondence_samples(&a, &b, (w, h), (w, h), budget, cap, "z");
        assert_eq!(p1.samples, p2.samples, "sampler must be deterministic");
        // Stride thinning lands within (cap/2, cap] for any accepted count.
        assert!(
            p1.samples.len() > cap / 2 && p1.samples.len() <= cap,
            "large pinhole overlap should fill the cap: {}",
            p1.samples.len()
        );
        // Every sample is inside both frames.
        for (x, y, xb, yb) in &p1.samples {
            assert!(*x >= 0.0 && *x <= (w - 1) as f64);
            assert!(*y >= 0.0 && *y <= (h - 1) as f64);
            assert!(*xb >= 0.0 && *xb <= (w - 1) as f64);
            assert!(*yb >= 0.0 && *yb <= (h - 1) as f64);
        }
    }

    /// Circular-fisheye pair: out-of-circle grid points carry no bearing and
    /// are skipped BEFORE any cap is spent, so the cap still fills while the
    /// valid-A denominator stays at the inscribed-circle area (~pi/4 of the
    /// rectangle grid), not the full rectangle.
    #[test]
    fn fisheye_skips_out_of_circle_before_capping() {
        let (w, h) = (800u32, 600u32);
        let lens = crate::lens::LensParams::from_fisheye_circle(
            w,
            h,
            crate::lens::FisheyeCircleParams::default(),
        );
        let a = yaw_cam(Some(lens), 0.0, 0.0);
        let b = yaw_cam(Some(lens), 0.05, 0.0);
        let cap = 500usize;
        let budget = cap * PAIR_GRID_OVERSAMPLE_FOR_TESTS;
        let p = pair_correspondence_samples(&a, &b, (w, h), (w, h), budget, cap, "z");

        // Inscribed circle: radius h/2 around the principal point.
        let (cx, cy) = (((w - 1) as f64) * 0.5, ((h - 1) as f64) * 0.5);
        let r2 = ((h as f64) * 0.5 + 1.0).powi(2);
        for (x, y, _, _) in &p.samples {
            let dx = x - cx;
            let dy = y - cy;
            assert!(
                dx * dx + dy * dy <= r2,
                "accepted sample ({x},{y}) outside the fisheye circle"
            );
        }

        // The cap fills despite ~pi/4 of the grid being discarded.
        assert!(
            p.samples.len() > cap / 2 && p.samples.len() <= cap,
            "cap not respected: {}",
            p.samples.len()
        );
        // Valid-A denominator tracks the circle, not the rectangle.
        let raw = crate::photometric::sampling::GridSpec::new(w, h, budget).len();
        let frac = p.total_valid_a as f64 / raw as f64;
        assert!(
            (0.5..0.9).contains(&frac),
            "valid fraction {frac} not near the inscribed-circle area"
        );
    }

    // Correspondence rays
    // must start at the source camera's POSITION, not the world origin, and
    // must be bit-identical to the historical direction projection for
    // translation-free cameras.
    fn yawed_cam(
        yaw_deg: f64,
        focal: f64,
        translation: Option<[f64; 3]>,
    ) -> crate::types::CameraPose {
        let yaw = yaw_deg.to_radians();
        let (s, c) = yaw.sin_cos();
        crate::types::CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation,
        }
    }

    #[test]
    fn zero_translation_correspondences_match_the_direction_projection_exactly() {
        let cam_a = yawed_cam(-10.0, 120.0, None);
        let cam_b = yawed_cam(10.0, 120.0, None);
        let pair = pair_correspondence_samples(&cam_a, &cam_b, (96, 72), (96, 72), 4096, 4096, "z");
        assert!(!pair.samples.is_empty());

        let rot_wa = crate::render::camera_rotation_matrix(&cam_a);
        let rot_wb = crate::render::camera_rotation_matrix(&cam_b);
        for (x, y, xb, yb) in &pair.samples {
            let bear = crate::render::bearing_from_pixel(&cam_a, 96, 72, *x, *y).unwrap();
            let wdir = (rot_wa * bear).normalize();
            let (ex, ey) =
                crate::render::project_world_dir_to_pixel(&rot_wb, &cam_b, 96, 72, wdir, "z")
                    .unwrap_or((*xb, *yb));
            assert_eq!(
                (xb.to_bits(), yb.to_bits()),
                (ex.to_bits(), ey.to_bits()),
                "zero-translation sample must be bit-identical to the direction projection"
            );
        }

        // Some([0,0,0]) behaves identically to None (delegation on the zero
        // origin).
        let pair_zero = pair_correspondence_samples(
            &yawed_cam(-10.0, 120.0, Some([0.0, 0.0, 0.0])),
            &cam_b,
            (96, 72),
            (96, 72),
            4096,
            4096,
            "z",
        );
        assert_eq!(pair.samples, pair_zero.samples);
    }

    #[test]
    fn translated_source_camera_moves_the_correspondence_rays() {
        // A translated camera observes the plane at axis=+1 from an offset
        // position: each grid pixel's world point shifts by O(|t|), so the
        // B-side projections differ from the world-origin rays, and equal
        // the exact ray-plane-pinhole computation.
        let t = [0.35f64, -0.2, 0.1];
        let cam_a = yawed_cam(-10.0, 120.0, Some(t));
        let cam_b = yawed_cam(10.0, 120.0, None);
        let pair = pair_correspondence_samples(&cam_a, &cam_b, (96, 72), (96, 72), 4096, 4096, "z");
        assert!(!pair.samples.is_empty());

        let rot_wa = crate::render::camera_rotation_matrix(&cam_a);
        let rot_wb = crate::render::camera_rotation_matrix(&cam_b);
        let origin = nalgebra::Vector3::new(t[0], t[1], t[2]);
        let mut differed = 0usize;
        for (x, y, xb, yb) in &pair.samples {
            let bear = crate::render::bearing_from_pixel(&cam_a, 96, 72, *x, *y).unwrap();
            let wdir = (rot_wa * bear).normalize();

            // Old behavior (world-origin ray): must differ for a translated
            // source camera.
            if let Some((old_x, old_y)) =
                crate::render::project_world_dir_to_pixel(&rot_wb, &cam_b, 96, 72, wdir, "z")
            {
                if (old_x, old_y) != (*xb, *yb) {
                    differed += 1;
                }
            }

            // Independent expected value: intersect the plane z=+1, project
            // through B with the pinhole formula.
            let s = (1.0 - origin.z) / wdir.z;
            assert!(s > 0.0);
            let p_world = origin + wdir * s;
            let p_cam = rot_wb.transpose() * p_world;
            assert!(p_cam.z > 0.0);
            let f = cam_b.focal_length_px;
            let cx = ((96 - 1) as f64) * 0.5;
            let cy = ((72 - 1) as f64) * 0.5;
            let ex = cx + f * (p_cam.x / p_cam.z);
            let ey = cy - f * (p_cam.y / p_cam.z);
            assert!(
                (ex - xb).abs() < 1e-9 && (ey - yb).abs() < 1e-9,
                "translated-ray sample ({xb},{yb}) != expected ({ex},{ey})"
            );
        }
        assert!(
            differed >= pair.samples.len() / 4,
            "the ray-origin fix must measurably move translated-camera correspondences              ({differed}/{} differ)",
            pair.samples.len()
        );

        // Zero-translation regression control for the same scene geometry:
        // the sampler output must equal the direction-path projection.
        let pair0 = pair_correspondence_samples(
            &yawed_cam(-10.0, 120.0, None),
            &cam_b,
            (96, 72),
            (96, 72),
            4096,
            4096,
            "z",
        );
        for (x, y, xb, yb) in &pair0.samples {
            let bear =
                crate::render::bearing_from_pixel(&yawed_cam(-10.0, 120.0, None), 96, 72, *x, *y)
                    .unwrap();
            let wdir = (rot_wa * bear).normalize();
            let (ex, ey) =
                crate::render::project_world_dir_to_pixel(&rot_wb, &cam_b, 96, 72, wdir, "z")
                    .unwrap_or((*xb, *yb));
            assert_eq!((xb.to_bits(), yb.to_bits()), (ex.to_bits(), ey.to_bits()));
        }
    }
}
