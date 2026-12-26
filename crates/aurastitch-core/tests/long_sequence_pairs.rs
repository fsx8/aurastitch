//! Long-sequence pair selection.
//!
//! Renders a deterministic synthetic 360-degree scene into a 24-frame panning
//! strip with ground-truth yaw steps, then runs the real alignment pipeline
//! over it. Asserts the properties that matter for long sequences:
//!
//! 1. pair selection stays BOUNDED (sequential heuristics fire instead of
//!    exhaustive N^2 — 24 images would be 276 pairs exhaustively),
//! 2. the match graph stays connected with a small diameter,
//! 3. the full align (detection -> matching -> BA) converges with low
//!    reprojection error on the long strip,
//! 4. wall-clock is recorded so scaling regressions are visible in output.

use aurastitch_core::alignment::pairs::{MatchGraph, PairSelectionConfig};
use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig};
use image::GrayImage;

/// Deterministic procedural equirectangular texture, 2:1, rich in corners
/// (layered sinusoids + hash noise + bright rectangles).
fn render_equirect(w: u32, h: u32) -> Vec<u8> {
    let mut img = vec![0u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let fx = x as f64;
            let fy = y as f64;
            let mut v = 128.0;
            v += 55.0 * (fx / 19.0).sin() * (fy / 13.0).cos();
            v += 45.0 * ((fx - 300.0).hypot(fy - 250.0) / 21.0).sin();
            v += 40.0 * ((fx * 3.7 + fy * 1.3) / 29.0).sin();
            // Sharp dark/bright rectangles: strong FAST corners.
            let cell = ((fx / 61.0) as i64, (fy / 43.0) as i64);
            let hsh = (cell.0.wrapping_mul(0x9E37_79B9) ^ cell.1.wrapping_mul(0x85EB_CA6B))
                .wrapping_mul(0x2545_F491);
            if hsh % 7 == 0 {
                v = if hsh % 2 == 0 { 235.0 } else { 15.0 };
            }
            // Hash noise for micro-texture.
            let n = (x
                .wrapping_mul(0x9E37_79B9)
                .wrapping_add(y.wrapping_mul(0x85EB_CA6B))
                .wrapping_mul(0x2545_F491)
                >> 1) as f64
                / (u32::MAX >> 1) as f64;
            v += (n - 0.5) * 14.0;
            img[(y * w + x) as usize] = v.clamp(0.0, 255.0) as u8;
        }
    }
    img
}

/// Sample a perspective frame at `yaw_deg` (focal in px) from the equirect.
fn sample_frame(
    equirect: &[u8],
    ew: u32,
    eh: u32,
    yaw_deg: f64,
    focal: f64,
    fw: u32,
    fh: u32,
) -> GrayImage {
    let mut out = GrayImage::new(fw, fh);
    let yaw = yaw_deg.to_radians();
    let (cy, sy) = (yaw.cos(), yaw.sin());
    for y in 0..fh {
        for x in 0..fw {
            // Camera-space bearing (pinhole, +z forward).
            let bx = (x as f64 - (fw as f64 - 1.0) / 2.0) / focal;
            let by = (y as f64 - (fh as f64 - 1.0) / 2.0) / focal;
            // Rotate around world Y.
            let wx = bx * cy + sy;
            let wz = -bx * sy + cy;
            let wy = by;
            let r = (wx * wx + wy * wy + wz * wz).sqrt();
            // Equirectangular lookup: lon in [-pi, pi), lat in [-pi/2, pi/2].
            let lon = wy.atan2(wx);
            let lat = (wz / r).asin();
            let u = ((lon + std::f64::consts::PI) / (2.0 * std::f64::consts::PI) * ew as f64)
                .clamp(0.0, (ew - 1) as f64) as u32;
            let v = ((std::f64::consts::FRAC_PI_2 - lat) / std::f64::consts::PI * eh as f64)
                .clamp(0.0, (eh - 1) as f64) as u32;
            out.put_pixel(x, y, image::Luma([equirect[(v * ew + u) as usize]]));
        }
    }
    out
}

#[test]
fn long_sequence_pair_selection_stays_bounded_and_connected() {
    // Graph-shape properties: the sequential heuristics must fire for a
    // 24-image strip (exhaustive would be 276 pairs).
    let config = PairSelectionConfig::default();
    let graph = MatchGraph::build(24, &config).unwrap();
    assert!(graph.stats.is_connected);
    assert_eq!(graph.stats.num_connected_components, 1);
    assert!(
        graph.stats.num_pairs <= 100,
        "pair selection did not stay bounded for 24 images: {} pairs",
        graph.stats.num_pairs
    );
    assert!(
        graph.stats.diameter <= 12,
        "graph diameter too large for reliable chaining: {}",
        graph.stats.diameter
    );
}

#[test]
fn long_sequence_strip_aligns_end_to_end() {
    // 24-frame panning strip, 15-degree yaw steps (360 degrees total).
    // Adjacent frames overlap ~38%: sequential window 3 is sufficient, and
    // the circular pair (first, last) is a true overlap here.
    const N: u32 = 24;
    const STEP_DEG: f64 = 15.0;
    const FRAME_W: u32 = 640;
    const FRAME_H: u32 = 400;
    const FOCAL: f64 = 600.0;

    let (ew, eh) = (3072u32, 1536u32);
    let equirect = render_equirect(ew, eh);

    let mut images = Vec::new();
    for i in 0..N {
        let yaw = i as f64 * STEP_DEG;
        images.push(image::DynamicImage::ImageLuma8(sample_frame(
            &equirect, ew, eh, yaw, FOCAL, FRAME_W, FRAME_H,
        )));
    }

    let started = std::time::Instant::now();
    let mut config = AlignmentPipelineConfig::default();
    config.feature_config.detector = aurastitch_core::alignment::FeatureDetector::OrbRust;
    config.generate_debug_artifacts = false;
    let alignment = AlignmentPipeline::new(config)
        .align_images(&images, None)
        .expect("long-strip alignment failed");

    let summary = &alignment.report.summary;
    let elapsed = started.elapsed().as_secs_f64();
    println!(
        "long-sequence align: {} images, {} pairs matched, reprojection {:.3}px, converged={} in {:.1}s",
        N,
        summary.num_pairs_matched,
        summary.mean_reprojection_error_px,
        summary.optimization_converged,
        elapsed
    );
    println!("graph stats: {:?}", alignment.report.summary);

    assert!(alignment.success, "alignment reported failure");
    assert!(
        summary.num_pairs_matched >= N + 4,
        "too few pairs matched ({}); expected the sequential graph plus circular pairs to survive",
        summary.num_pairs_matched
    );
    assert!(
        summary.optimization_converged,
        "bundle adjustment did not converge"
    );
    assert!(
        summary.mean_reprojection_error_px < 5.0,
        "long-strip reprojection too high: {:.3}px",
        summary.mean_reprojection_error_px
    );

    // Cameras must follow the ground-truth yaw ramp (up to global rotation):
    // compare consecutive yaw deltas against the 15-degree ground truth.
    let yaw_of = |r: &[[f64; 3]; 3]| -> f64 { r[2][0].atan2(r[2][2]).to_degrees() };
    let mut deltas = Vec::new();
    for w in alignment.cameras.windows(2) {
        let mut d = yaw_of(&w[1].rotation) - yaw_of(&w[0].rotation);
        while d > 180.0 {
            d -= 360.0;
        }
        while d < -180.0 {
            d += 360.0;
        }
        deltas.push(d);
    }
    // Sign depends on the rotation-matrix convention; the magnitude is what
    // the ground truth pins down.
    deltas.sort_by(|a, b| {
        a.abs()
            .partial_cmp(&b.abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let median_delta = deltas[deltas.len() / 2].abs();
    assert!(
        (median_delta - STEP_DEG).abs() < 2.0,
        "median frame-to-frame yaw {:.2} deg deviates from ground truth {STEP_DEG} deg",
        median_delta
    );
    println!(
        "median yaw step {:.2} deg (ground truth {STEP_DEG}), align wall-clock {:.1}s",
        median_delta, elapsed
    );
}
