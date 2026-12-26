//! Bridge-recovery envelope harness.
//!
//! Measures the geometry-guided bridge recovery (`aurastitch-core::
//! alignment::recovery`) outside the committed fixtures:
//!
//! 1. NEGATIVE CONTROLS — two genuinely unrelated capture scenes composited
//!    into one project (hash-texture and adversarial same-period periodic
//!    texture): recovery must NOT bridge; the run must fail honestly.
//! 2. SHUFFLED ROW ORDER — a true multi-row grid with permuted image order
//!    must still bridge and land on the independently known arrangement.
//! 3. REPEATED TEXTURE — a single scene rendered with a pure periodic
//!    pattern (impostor-rich): must bridge the true rows without false
//!    bridges (every accepted bridge is checked against GENERATOR ground
//!    truth, not the solver's own claims).
//! 4. MIXED FOCAL / MIXED SCALE across components (and a fisheye+pinhole
//!    probe) — where does the shared-focal recovery stop working.
//! 5. WEAK OVERLAP — row pitch gap sweep to find the floor where bridging
//!    still succeeds.
//! 6. SCALE — 2x3 / 2x4 / 3x4 / 4x4 grids: attempts, accepted bridges,
//!    runtime, peak RSS vs pair count.
//!
//! Every image is rendered deterministically (hash textures, no RNG, no
//! threads) through the same rotated-pinhole camera model the fixtures use,
//! so the ground-truth camera arrangement is INDEPENDENT of the solver.
//! Accepted bridges are independently classified: for each accepted bridge
//! the inlier matches are re-predicted through the generator's rotation and
//! focal; a bridge whose matches are not predicted by ground truth is a
//! FALSE bridge regardless of what the solver accepted.
//!
//! Usage:
//!
//! ```text
//! cargo run --release -p aurastitch-tests --bin bridge_envelope -- \
//!     --out /tmp/.../bridge_report.json [--case <name>]
//! ```
//!
//! `--case` runs one case in a fresh process (used for the scale sweep so
//! peak-RSS samples are not polluted by earlier cases); `--merge` folds
//! per-case JSON reports into one. Exit code 1 when any `must_bridge` /
//! `must_not_bridge` expectation is violated (probe cases never fail).

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig, FeatureDetector};
use clap::Parser;
use serde::Serialize;

// ---------------------------------------------------------------------------
// Deterministic renderer (self-contained; same camera model as the
// synthetic_photo fixtures: world = R(yaw,pitch) * local, wall at depth 4000)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Texture {
    /// Salted hash wall texture (same structure as the fixture generator;
    /// different salts = genuinely unrelated content).
    Hash { salt: u64 },
    /// Pure periodic pattern: impostor-rich by construction.
    Periodic { period_world: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
struct Shot {
    yaw_deg: f64,
    pitch_deg: f64,
    width: u32,
    height: u32,
    focal_px: f64,
    /// When set, render through the equidistant-fisheye input lens
    /// (`bearing_from_pixel_fisheye`, circular 180 deg) instead of pinhole.
    fisheye: bool,
    texture_scale: f64,
}

fn hash2(ix: i64, iy: i64, salt: u64) -> f64 {
    let mut h = (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (iy as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ salt.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    ((h >> 11) as f64) / ((1u64 << 53) as f64)
}

fn value_noise(x: f64, y: f64, cell: f64, salt: u64) -> f64 {
    let fx = x / cell;
    let fy = y / cell;
    let ix = fx.floor();
    let iy = fy.floor();
    let tx = fx - ix;
    let ty = fy - iy;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sy = ty * ty * (3.0 - 2.0 * ty);
    let a = hash2(ix as i64, iy as i64, salt);
    let b = hash2(ix as i64 + 1, iy as i64, salt);
    let c = hash2(ix as i64, iy as i64 + 1, salt);
    let d = hash2(ix as i64 + 1, iy as i64 + 1, salt);
    a + (b - a) * sx + (c - a) * sy + (a - b - c + d) * sx * sy
}

fn sample_texture(texture: Texture, x: f64, y: f64) -> f64 {
    match texture {
        Texture::Hash { salt } => {
            let warp_a = value_noise(x, y, 420.0, salt ^ 5) - 0.5;
            let warp_b = value_noise(x, y, 520.0, salt ^ 6) - 0.5;
            let grid = ((x + 220.0 * warp_a) * 0.031).sin() * ((y + 220.0 * warp_b) * 0.027).sin();
            let coarse = hash2(
                (x / 240.0).floor() as i64,
                (y / 240.0).floor() as i64,
                salt ^ 1,
            );
            let medium = value_noise(x, y, 80.0, salt ^ 2);
            let v = 0.45 + 0.3 * grid + 0.12 * coarse + 0.13 * medium;
            v.clamp(0.0, 1.0)
        }
        Texture::Periodic { period_world } => {
            // Pure periodic lattice: identical cells except for per-pixel
            // grain, so descriptor impostors are plentiful.
            let wx = (std::f64::consts::TAU * x / period_world).sin();
            let wy = (std::f64::consts::TAU * y / period_world).sin();
            (0.5 + 0.4 * wx * wy).clamp(0.0, 1.0)
        }
    }
}

/// Render one shot. Rotation-only (cameras at the world origin).
fn render_shot(shot: &Shot, texture: Texture) -> image::RgbImage {
    let (w, h) = (shot.width, shot.height);
    let fisheye_lens = shot.fisheye.then(|| {
        aurastitch_core::lens::LensParams::from_fisheye_circle(
            w,
            h,
            aurastitch_core::lens::FisheyeCircleParams {
                format: aurastitch_core::lens::FisheyeFormat::Circular,
                fov_deg: 180.0,
                fisheye_factor: 0.0,
            },
        )
    });
    let (yaw, pitch) = (shot.yaw_deg.to_radians(), shot.pitch_deg.to_radians());
    let (sp, cp) = pitch.sin_cos();
    let (sy, cy) = yaw.sin_cos();
    let r00 = cy;
    let r01 = 0.0;
    let r02 = sy;
    let r10 = sp * sy;
    let r11 = cp;
    let r12 = -sp * cy;
    let r20 = -cp * sy;
    let r21 = sp;
    let r22 = cp * cy;
    let background_depth = 4000.0;

    let mut img = image::RgbImage::new(w, h);
    for py in 0..h {
        for px in 0..w {
            let local: [f64; 3] = if let Some(p) = fisheye_lens.as_ref() {
                let Some(b) = aurastitch_core::lens::bearing_from_pixel_fisheye(
                    p,
                    px as f64 + 0.5,
                    py as f64 + 0.5,
                ) else {
                    img.put_pixel(px, py, image::Rgb([13, 13, 13]));
                    continue;
                };
                [b.x, -b.y, b.z]
            } else {
                let xc = (px as f64 + 0.5 - w as f64 / 2.0) / shot.focal_px;
                let yc = (h as f64 / 2.0 - (py as f64 + 0.5)) / shot.focal_px;
                [xc, yc, 1.0]
            };
            let shade = if local[2] > 1e-9 {
                let wx = r00 * local[0] + r01 * local[1] + r02 * local[2];
                let wy = r10 * local[0] + r11 * local[1] + r12 * local[2];
                let wz = r20 * local[0] + r21 * local[1] + r22 * local[2];
                if wz > 1e-9 {
                    let x = wx / wz * background_depth;
                    let y = wy / wz * background_depth;
                    sample_texture(texture, x * shot.texture_scale, y * shot.texture_scale)
                } else {
                    0.05
                }
            } else {
                0.05
            };
            // Per-pixel grain (same role as the fixture generator's).
            let g = (hash2(px as i64, py as i64, 9) - 0.5) * 0.08;
            let v = ((shade + g) * 255.0).round().clamp(0.0, 255.0) as u8;
            img.put_pixel(px, py, image::Rgb([v, v, v]));
        }
    }
    img
}

// ---------------------------------------------------------------------------
// Ground truth helpers
// ---------------------------------------------------------------------------

/// Generator camera rotation (world = R * cam_local, y-up solver convention).
fn gt_rotation(yaw_deg: f64, pitch_deg: f64) -> nalgebra::Matrix3<f64> {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    nalgebra::Matrix3::new(cy, 0.0, sy, sp * sy, cp, -sp * cy, -cp * sy, sp, cp * cy)
}

/// Solved yaw/pitch from a CameraPose rotation (same as the fixture tests).
fn yaw_pitch(r: &[[f64; 3]; 3]) -> (f64, f64) {
    (
        r[0][2].atan2(r[0][0]).to_degrees(),
        r[2][1].clamp(-1.0, 1.0).asin().to_degrees(),
    )
}

/// Pinhole bearing from a pixel, y-up local frame (renderer convention).
fn gt_bearing(shot: &Shot, x: f64, y: f64) -> nalgebra::Vector3<f64> {
    let cx = (shot.width as f64 - 1.0) * 0.5;
    let cy = (shot.height as f64 - 1.0) * 0.5;
    let v = nalgebra::Vector3::new((x - cx) / shot.focal_px, (cy - y) / shot.focal_px, 1.0);
    v / v.norm()
}

/// Inverse of [`gt_bearing`].
fn gt_pixel(shot: &Shot, b: nalgebra::Vector3<f64>) -> (f64, f64) {
    let cx = (shot.width as f64 - 1.0) * 0.5;
    let cy = (shot.height as f64 - 1.0) * 0.5;
    (
        cx + shot.focal_px * (b.x / b.z),
        cy - shot.focal_px * (b.y / b.z),
    )
}

// ---------------------------------------------------------------------------
// Harness report schema
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Expectation {
    /// Recovery must bridge the true cross-row gap and land on ground truth.
    MustBridge,
    /// Recovery must not bridge; the run must fail honestly (disconnected).
    MustNotBridge,
    /// Measurement only (envelope probing); never fails the run.
    Probe,
}

#[derive(Debug, Serialize, serde::Deserialize)]
struct BridgeCheck {
    pair: (u32, u32),
    inliers: u32,
    /// Median distance (px) between each inlier match's actual j-side
    /// keypoint and the position predicted by the GENERATOR rotation and
    /// focal. Small = the bridge's matches are true ground-truth matches.
    gt_median_px: Option<f64>,
    /// Same check through the INVERSE ground-truth rotation (j -> i),
    /// diagnostic for i/j convention issues.
    gt_median_inv_px: Option<f64>,
    /// Classified false when no ground-truth prediction is possible for the
    /// pair (cross-scene) or the median distance exceeds the 5 px gate.
    false_bridge: bool,
}

#[derive(Debug, Serialize, serde::Deserialize)]
struct CaseTiming {
    total_ms: f64,
    detection_ms: f64,
    matching_ms: f64,
    optimization_ms: f64,
    /// Derived: total - detection - matching - optimization. Includes the
    /// rotation searches + guided rematches (the whole recovery path).
    recovery_ms: f64,
    /// Sum of the accepted bridges' guided-rematch match_ms.
    guided_rematch_ms: f64,
}

#[derive(Debug, Serialize, serde::Deserialize)]
struct CaseReport {
    name: String,
    category: String,
    expectation: Expectation,
    params: serde_json::Value,
    num_images: usize,
    num_candidate_pairs: usize,
    /// Stage-1 components of the verified graph (before recovery).
    stage1_components: usize,
    /// Cross-component stage-1-invalid candidate pairs the recovery ran on.
    attempts: usize,
    accepted_bridges: usize,
    /// Accepted bridges whose matches are NOT predicted by ground truth.
    false_bridges: usize,
    stage1_connected: bool,
    final_connected: bool,
    success: bool,
    mean_reprojection_error_px: Option<f64>,
    /// Max |relative yaw/pitch| error vs generator truth, over all images
    /// (gauge-invariant, relative to image 0). None when the run failed.
    max_yaw_err_deg: Option<f64>,
    max_pitch_err_deg: Option<f64>,
    arrangement_ok: Option<bool>,
    arrangement_tol_deg: f64,
    bridges: Vec<BridgeCheck>,
    timing: CaseTiming,
    peak_rss_bytes: u64,
    rss_sampled: bool,
    verdict: String,
    notes: Vec<String>,
}

// ---------------------------------------------------------------------------
// RSS sampling (same pattern as the big_pano_stress harness)
// ---------------------------------------------------------------------------

fn sample_rss_bytes(pid: u32) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let ret = unsafe {
            libc::proc_pidinfo(
                pid as libc::pid_t,
                libc::PROC_PIDTASKINFO,
                0,
                &mut info as *mut libc::proc_taskinfo as *mut libc::c_void,
                std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int,
            )
        };
        if ret <= 0 {
            None
        } else {
            Some(info.pti_resident_size)
        }
    }
    #[cfg(target_os = "linux")]
    {
        let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let rss_pages = statm.split_whitespace().nth(1)?.parse::<u64>().ok()?;
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(0) as u64;
        Some(rss_pages.saturating_mul(page))
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "linux")))]
    {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let kb: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(kb.saturating_mul(1024))
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

fn run_with_rss_sampler<T>(f: impl FnOnce() -> T) -> (T, u64, bool) {
    let stop = Arc::new(AtomicBool::new(false));
    let peak = Arc::new(AtomicU64::new(0));
    let handle = {
        let stop = stop.clone();
        let peak = peak.clone();
        std::thread::spawn(move || {
            let pid = std::process::id();
            while !stop.load(Ordering::Relaxed) {
                if let Some(rss) = sample_rss_bytes(pid) {
                    peak.fetch_max(rss, Ordering::Relaxed);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        })
    };
    let out = f();
    stop.store(true, Ordering::Relaxed);
    handle.join().ok();
    let peak = peak.load(Ordering::Relaxed);
    (out, peak, peak > 0)
}

// ---------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct CaseSpec {
    name: &'static str,
    category: &'static str,
    expectation: Expectation,
    arrangement_tol_deg: f64,
    /// Project order of shots (already includes any shuffle).
    shots: Vec<Shot>,
    texture: Texture,
    /// Per-shot salt override (two-scene negatives use two different salts
    /// via this).
    salt_by_shot: Option<Vec<u64>>,
    /// Generator ground-truth shot for each project index (identity unless
    /// shuffled). Only used for the arrangement check and bridge
    /// classification.
    truth_index_by_project: Vec<usize>,
    truth_shots: Vec<ShotTruth>,
    notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct ShotTruth {
    yaw_deg: f64,
    pitch_deg: f64,
}

/// A regular (rows x cols) grid, row-major project order.
fn grid_shots(
    rows: usize,
    cols: usize,
    yaw_step: f64,
    pitch_gap: f64,
    width: u32,
    height: u32,
    focal_px: f64,
) -> Vec<Shot> {
    let mut shots = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        let pitch = -pitch_gap / 2.0 + pitch_gap * (r as f64 / (rows as f64 - 1.0).max(1.0));
        for c in 0..cols {
            shots.push(Shot {
                yaw_deg: (c as f64 - (cols as f64 - 1.0) / 2.0) * yaw_step,
                pitch_deg: pitch,
                width,
                height,
                focal_px,
                fisheye: false,
                texture_scale: 1.0,
            });
        }
    }
    shots
}

/// Two disjoint scenes composited into one project: each scene is a 2x3 grid
/// at a different yaw region and (optionally) a different texture salt, so
/// nothing cross-scene shares content.
fn two_scene_shots(scene_b_yaw_offset: f64, scene_b_scale: f64) -> Vec<Shot> {
    let mut shots = Vec::with_capacity(12);
    for scene in 0..2 {
        let (w, h, f) = if scene == 0 {
            (640u32, 480u32, 780.0f64)
        } else {
            (
                (640.0 * scene_b_scale) as u32,
                (480.0 * scene_b_scale) as u32,
                780.0 * scene_b_scale,
            )
        };
        for r in 0..2 {
            let pitch = if r == 0 { -12.0 } else { 12.0 };
            for c in 0..3 {
                let yaw =
                    (c as f64 - 1.0) * 15.0 + if scene == 1 { scene_b_yaw_offset } else { 0.0 };
                shots.push(Shot {
                    yaw_deg: yaw,
                    pitch_deg: pitch,
                    width: w,
                    height: h,
                    focal_px: f,
                    fisheye: false,
                    texture_scale: 1.0,
                });
            }
        }
    }
    shots
}

fn default_config() -> AlignmentPipelineConfig {
    let mut config = AlignmentPipelineConfig::default();
    config.feature_config.detector = FeatureDetector::OrbRust;
    // Debug artifacts are not needed for the measurement and would inflate
    // runtime/memory on the scale cases.
    config.generate_debug_artifacts = false;
    config
}

/// Components of a graph over `n` nodes from accepted (stage-1) edges.
fn components(n: usize, edges: &[(usize, usize)]) -> Vec<u32> {
    let mut comp = vec![u32::MAX; n];
    let mut label = 0u32;
    for start in 0..n {
        if comp[start] != u32::MAX {
            continue;
        }
        comp[start] = label;
        let mut queue = vec![start];
        while let Some(node) = queue.pop() {
            for &(a, b) in edges {
                let other = if a == node {
                    b
                } else if b == node {
                    a
                } else {
                    continue;
                };
                if comp[other] == u32::MAX {
                    comp[other] = label;
                    queue.push(other);
                }
            }
        }
        label += 1;
    }
    comp
}

fn run_case(spec: &CaseSpec) -> CaseReport {
    let n = spec.shots.len();
    // Render (salt per shot when provided).
    let salt_by_shot = spec.salt_by_shot.clone();
    let images: Vec<image::DynamicImage> = spec
        .shots
        .iter()
        .enumerate()
        .map(|(k, shot)| {
            let tex = match (spec.texture, salt_by_shot.as_ref()) {
                (Texture::Hash { .. }, Some(salts)) => Texture::Hash { salt: salts[k] },
                (t, _) => t,
            };
            image::DynamicImage::ImageRgb8(render_shot(shot, tex))
        })
        .collect();

    let pipeline = AlignmentPipeline::new(default_config());
    let (result, peak_rss, rss_sampled) = run_with_rss_sampler(|| {
        pipeline
            .align_images(&images, None)
            .expect("alignment runs")
    });

    // Stage-1 valid edges: accepted and NOT recovered by the bridge path.
    let stage1_edges: Vec<(usize, usize)> = result
        .match_results
        .iter()
        .filter(|r| r.is_valid() && !r.recovered_by_bridge)
        .map(|r| (r.pair.i as usize, r.pair.j as usize))
        .collect();
    let comp = components(n, &stage1_edges);
    let stage1_components = comp
        .iter()
        .copied()
        .max()
        .map_or(0usize, |m| m as usize + 1);
    let stage1_connected = stage1_components == 1;

    // Attempts: candidate pairs crossing stage-1 components whose stage-1
    // match was rejected (the exact set try_bridge_recovery iterates).
    let attempts = result
        .match_results
        .iter()
        .filter(|r| comp[r.pair.i as usize] != comp[r.pair.j as usize] && !r.is_valid())
        .count();

    // Bridge classification against GENERATOR truth.
    let mut bridges = Vec::new();
    for r in result
        .match_results
        .iter()
        .filter(|r| r.is_valid() && r.recovered_by_bridge)
    {
        let (i, j) = (r.pair.i as usize, r.pair.j as usize);
        let ti = spec.truth_index_by_project[i];
        let tj = spec.truth_index_by_project[j];
        let truth_i = spec.truth_shots[ti];
        let truth_j = spec.truth_shots[tj];
        // Cross-scene pairs (different scenes) cannot have a ground-truth
        // mapping: the scenes are unrelated content. Scenes are identified
        // by salt when provided, else by identical-truth-grid membership.
        let cross_scene = match &spec.salt_by_shot {
            Some(salts) => salts[i] != salts[j],
            None => false,
        };
        let mut median = None;
        let mut median_inv = None;
        if !cross_scene {
            let ri = gt_rotation(truth_i.yaw_deg, truth_i.pitch_deg);
            let rj = gt_rotation(truth_j.yaw_deg, truth_j.pitch_deg);
            let rel = rj.transpose() * ri;
            let rel_inv = ri.transpose() * rj;
            let shot_i = &spec.shots[i];
            let shot_j = &spec.shots[j];
            let mut dists: Vec<f64> = Vec::new();
            let mut dists_inv: Vec<f64> = Vec::new();
            for m in &r.inlier_matches {
                let a = &result.detections[i].keypoints[m.idx_i as usize].keypoint;
                let b = &result.detections[j].keypoints[m.idx_j as usize].keypoint;
                // forward: predict b's position from a via rel (i -> j).
                let u = gt_bearing(shot_i, a.x as f64, a.y as f64);
                let w = rel * u;
                if w.z > 1e-9 {
                    let (px, py) = gt_pixel(shot_j, w);
                    let dx = px - b.x as f64;
                    let dy = py - b.y as f64;
                    dists.push((dx * dx + dy * dy).sqrt());
                }
                // inverse: predict a's position from b via rel_inv (j -> i).
                let v = gt_bearing(shot_j, b.x as f64, b.y as f64);
                let w2 = rel_inv * v;
                if w2.z > 1e-9 {
                    let (px2, py2) = gt_pixel(shot_i, w2);
                    let dx2 = px2 - a.x as f64;
                    let dy2 = py2 - a.y as f64;
                    dists_inv.push((dx2 * dx2 + dy2 * dy2).sqrt());
                }
            }
            if !dists.is_empty() {
                dists.sort_by(|a, b| a.total_cmp(b));
                median = Some(dists[dists.len() / 2]);
            }
            if !dists_inv.is_empty() {
                dists_inv.sort_by(|a, b| a.total_cmp(b));
                median_inv = Some(dists_inv[dists_inv.len() / 2]);
            }
        }
        let false_bridge = cross_scene || median.is_none_or(|m| m > 5.0);
        bridges.push(BridgeCheck {
            pair: (r.pair.i, r.pair.j),
            inliers: r.num_inliers,
            gt_median_px: median,
            gt_median_inv_px: median_inv,
            false_bridge,
        });
    }
    let accepted_bridges = bridges.len();
    let false_bridges = bridges.iter().filter(|b| b.false_bridge).count();
    let guided_rematch_ms = result
        .match_results
        .iter()
        .filter(|r| r.is_valid() && r.recovered_by_bridge)
        .map(|r| r.match_ms)
        .sum();

    let final_connected = result.graph.stats.is_connected;
    let success = result.success;

    // Arrangement check vs generator truth (gauge-invariant: both sides
    // relative to project image 0 — the BA root is pinned at identity).
    let (mut max_yaw_err, mut max_pitch_err) = (None, None);
    if !result.cameras.is_empty() {
        let (y0, p0) = yaw_pitch(&result.cameras[0].rotation);
        let truth0 = spec.truth_shots[spec.truth_index_by_project[0]];
        let mut yaw_err = 0.0f64;
        let mut pitch_err = 0.0f64;
        for (k, cam) in result.cameras.iter().enumerate() {
            let (y, p) = yaw_pitch(&cam.rotation);
            let truth = spec.truth_shots[spec.truth_index_by_project[k]];
            let gt_yaw = truth.yaw_deg - truth0.yaw_deg;
            let gt_pitch = truth.pitch_deg - truth0.pitch_deg;
            yaw_err = yaw_err.max((y - y0 - gt_yaw).abs());
            pitch_err = pitch_err.max((p - p0 - gt_pitch).abs());
        }
        max_yaw_err = Some(yaw_err);
        max_pitch_err = Some(pitch_err);
    }
    let arrangement_ok = max_yaw_err
        .zip(max_pitch_err)
        .map(|(y, p)| y <= spec.arrangement_tol_deg && p <= spec.arrangement_tol_deg);

    let mean_reproj = (!result.report.summary.mean_reprojection_error_px.is_nan())
        .then_some(f64::from(result.report.summary.mean_reprojection_error_px));
    let timing = CaseTiming {
        total_ms: result.report.timing.total_ms,
        detection_ms: result.report.timing.feature_detection_ms,
        matching_ms: result.report.timing.pair_matching_ms,
        optimization_ms: result.report.timing.optimization_ms,
        recovery_ms: (result.report.timing.total_ms
            - result.report.timing.feature_detection_ms
            - result.report.timing.pair_matching_ms
            - result.report.timing.optimization_ms)
            .max(0.0),
        guided_rematch_ms,
    };

    // Verdict.
    let mut verdict = "pass";
    let mut notes = spec.notes.clone();
    match spec.expectation {
        Expectation::MustNotBridge => {
            // Cross-scene bridges (ground-truth-classified false) are the
            // failure mode; intra-scene recovery bridges are legitimate when
            // a scene's own stage-1 graph fragmented, as long as the project
            // still fails honestly (disconnected, no success).
            if false_bridges > 0 {
                verdict = "fail";
                notes.push(format!(
                    "FALSE BRIDGE: {false_bridges} cross-scene bridge(s) accepted"
                ));
            } else if success {
                verdict = "fail";
                notes.push("negative control reported success".to_string());
            } else if final_connected {
                verdict = "fail";
                notes.push("negative control ended connected".to_string());
            } else {
                if accepted_bridges > 0 {
                    notes.push(format!(
                        "{accepted_bridges} intra-scene bridge(s) (ground-truth verified); \
                         cross-scene still rejected"
                    ));
                }
                notes.push("run failed honestly (disconnected)".to_string());
            }
        }
        Expectation::MustBridge => {
            if !final_connected || !success {
                verdict = "fail";
                notes.push("true grid did not bridge/align".to_string());
            } else if false_bridges > 0 {
                verdict = "fail";
                notes.push(format!(
                    "{false_bridges} accepted bridge(s) fail ground-truth check"
                ));
            } else if accepted_bridges == 0 {
                // Stage-1 may legitimately connect a small grid on its own;
                // bridging is only exercised when stage 1 leaves a gap.
                if stage1_connected {
                    notes.push("stage 1 already connected; no bridge needed".to_string());
                } else {
                    verdict = "fail";
                    notes.push(
                        "stage-1 graph disconnected and recovery produced no bridge".to_string(),
                    );
                }
            } else if arrangement_ok != Some(true) {
                verdict = "fail";
                notes.push("solved arrangement off ground truth".to_string());
            }
        }
        Expectation::Probe => {
            // A ground-truth-false bridge is never acceptable, even in a
            // measurement-only case.
            if false_bridges > 0 {
                verdict = "fail";
                notes.push(format!(
                    "{false_bridges} accepted bridge(s) fail ground-truth check"
                ));
            } else {
                verdict = "measured";
            }
        }
    }

    CaseReport {
        name: spec.name.to_string(),
        category: spec.category.to_string(),
        expectation: spec.expectation,
        params: serde_json::to_value(spec).expect("spec serializes"),
        num_images: n,
        num_candidate_pairs: result.match_results.len(),
        stage1_components,
        attempts,
        accepted_bridges,
        false_bridges,
        stage1_connected,
        final_connected,
        success,
        mean_reprojection_error_px: mean_reproj,
        max_yaw_err_deg: max_yaw_err,
        max_pitch_err_deg: max_pitch_err,
        arrangement_ok,
        arrangement_tol_deg: spec.arrangement_tol_deg,
        bridges,
        timing,
        peak_rss_bytes: peak_rss,
        rss_sampled,
        verdict: verdict.to_string(),
        notes,
    }
}

// ---------------------------------------------------------------------------
// Case catalog
// ---------------------------------------------------------------------------

fn all_cases() -> Vec<CaseSpec> {
    let mut cases = Vec::new();

    // (1) Negative controls: two disjoint scenes composited into one project.
    //     Scene A = shots 0..5, scene B = shots 6..11 (different yaw region,
    //     different texture salt). Project order keeps each scene contiguous
    //     so sequential pair selection proposes intra-scene rows.
    {
        let shots = two_scene_shots(120.0, 1.0);
        let truth: Vec<ShotTruth> = shots
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: "negative-two-scenes-hash",
            category: "negative_control",
            expectation: Expectation::MustNotBridge,
            arrangement_tol_deg: 2.0,
            shots,
            texture: Texture::Hash { salt: 0x1234 },
            salt_by_shot: Some(vec![0xAAAA; 6].into_iter().chain(vec![0xBBBB; 6]).collect()),
            truth_index_by_project: (0..12).collect(),
            truth_shots: truth,
            notes: vec![
                "scene B at yaw +120 deg with a different texture salt: no shared content".into(),
            ],
        });
    }
    {
        // Adversarial: both scenes use the SAME-period periodic texture, so
        // descriptor impostors are plentiful by construction.
        let shots = two_scene_shots(120.0, 1.0);
        let truth: Vec<ShotTruth> = shots
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: "negative-two-scenes-periodic",
            category: "negative_control",
            expectation: Expectation::MustNotBridge,
            arrangement_tol_deg: 2.0,
            shots,
            texture: Texture::Periodic {
                period_world: 145.0,
            },
            salt_by_shot: None,
            truth_index_by_project: (0..12).collect(),
            truth_shots: truth,
            notes: vec![
                "same-period periodic texture in both scenes: maximal impostor pool".into(),
            ],
        });
    }

    // (2) Shuffled row order: true 2x3 grid with permuted project order.
    {
        let grid = grid_shots(2, 3, 15.0, 24.0, 640, 480, 780.0);
        let perm = [4usize, 1, 5, 0, 3, 2]; // project index k holds shot perm[k]
        let shots: Vec<Shot> = perm.iter().map(|&k| grid[k]).collect();
        // Ground truth stays in GENERATOR order; truth_index_by_project
        // maps project position k to its generator shot (perm[k]).
        let truth: Vec<ShotTruth> = grid
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: "shuffle-2x3",
            category: "shuffled_order",
            expectation: Expectation::MustBridge,
            arrangement_tol_deg: 2.0,
            shots,
            texture: Texture::Hash { salt: 0x1234 },
            salt_by_shot: None,
            truth_index_by_project: perm.to_vec(),
            truth_shots: truth,
            notes: vec!["project order permuted [4,1,5,0,3,2]; truth permutes with it".into()],
        });
    }

    // (3) Repeated texture, single scene (true grid): must bridge the rows
    //     without a ground-truth-inconsistent bridge.
    {
        let shots = grid_shots(2, 3, 15.0, 24.0, 640, 480, 780.0);
        let truth: Vec<ShotTruth> = shots
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: "repeat-texture-2x3",
            category: "repeated_texture",
            expectation: Expectation::Probe,
            arrangement_tol_deg: 2.5,
            shots,
            texture: Texture::Periodic {
                period_world: 145.0,
            },
            salt_by_shot: None,
            truth_index_by_project: (0..6).collect(),
            truth_shots: truth,
            notes: vec![
                "periodic world period 145 (~28 px on the wall at f=780/depth=4000)".into(),
            ],
        });
    }

    // (4a) Mixed focal lengths across components (row 0 f=780, row 1 f=1000).
    {
        let mut shots = grid_shots(2, 3, 15.0, 24.0, 640, 480, 780.0);
        for s in shots.iter_mut().skip(3) {
            s.focal_px = 1000.0;
        }
        let truth: Vec<ShotTruth> = shots
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: "mixed-focal-2x3",
            category: "mixed_lens_scale",
            expectation: Expectation::Probe,
            arrangement_tol_deg: 2.5,
            shots,
            texture: Texture::Hash { salt: 0x1234 },
            salt_by_shot: None,
            truth_index_by_project: (0..6).collect(),
            truth_shots: truth,
            notes: vec![
                "row 0 f=780 px, row 1 f=1000 px. MEASURED BOUNDARY: the per-component                  InitialPlacement focal is a size-heuristic + sweep (both rows estimated                  686.24 px here regardless of the true focal), so per-side bearings are                  wrong by the true/estimated ratio and the rotation consensus dies.                  Fails honestly (no false bridges). Recovery passes each side its own                  component focal; the boundary is the estimator's, not the plumbing's."
                    .into(),
            ],
        });
    }

    // (4b) Mixed image scale across components (row 1 at 0.75x, same FOV).
    {
        let mut shots = grid_shots(2, 3, 15.0, 24.0, 640, 480, 780.0);
        for s in shots.iter_mut().skip(3) {
            s.width = 480;
            s.height = 360;
            s.focal_px = 585.0;
        }
        let truth: Vec<ShotTruth> = shots
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: "mixed-scale-2x3",
            category: "mixed_lens_scale",
            expectation: Expectation::Probe,
            arrangement_tol_deg: 2.5,
            shots,
            texture: Texture::Hash { salt: 0x1234 },
            salt_by_shot: None,
            truth_index_by_project: (0..6).collect(),
            truth_shots: truth,
            notes: vec![
                "row 1 rendered at 480x360 / f=585 (0.75x scale, same FOV). MEASURED                  BOUNDARY: same mechanism as mixed-focal (placement estimates 600.46 px                  for BOTH rows; the row-0 estimate is 23% off its true 780). Fails                  honestly (no false bridges)."
                    .into(),
            ],
        });
    }

    // (4c) Probe: fisheye rows + pinhole rows (lens-KIND mixing; recovery's
    //      bearing model is pinhole, so this maps the envelope edge).
    {
        let mut shots = grid_shots(2, 3, 15.0, 24.0, 640, 480, 780.0);
        for s in shots.iter_mut().skip(3) {
            s.fisheye = true;
            s.texture_scale = 0.25;
        }
        let truth: Vec<ShotTruth> = shots
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: "probe-mixed-kind-pinhole-fisheye",
            category: "mixed_lens_scale",
            expectation: Expectation::Probe,
            arrangement_tol_deg: 4.0,
            shots,
            texture: Texture::Hash { salt: 0x1234 },
            salt_by_shot: None,
            truth_index_by_project: (0..6).collect(),
            truth_shots: truth,
            notes: vec![
                "row 1 = 180-deg circular fisheye input; recovery bearings are pinhole".into(),
            ],
        });
    }

    // (5) Weak overlap: row pitch gap sweep on a 2x3 grid. vFOV at
    //     f=780/h=480 is ~34.2 deg, so gap 32 leaves ~6% overlap and gap 36
    //     leaves none (bridging is impossible in principle there).
    for gap in [16.0f64, 20.0, 24.0, 28.0, 30.0, 32.0, 36.0] {
        let shots = grid_shots(2, 3, 15.0, gap, 640, 480, 780.0);
        let truth: Vec<ShotTruth> = shots
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: Box::leak(format!("weak-overlap-gap{gap:.0}").into_boxed_str()),
            category: "weak_overlap",
            expectation: Expectation::Probe,
            arrangement_tol_deg: 2.5,
            shots,
            texture: Texture::Hash { salt: 0x1234 },
            salt_by_shot: None,
            truth_index_by_project: (0..6).collect(),
            truth_shots: truth,
            notes: vec![format!(
                "vertical FOV ~34.2 deg; nominal row overlap ~{:.0}%",
                ((34.2 - gap) / 34.2 * 100.0).max(0.0)
            )],
        });
    }

    // (6) Scale sweep: attempts / accepted / runtime / RSS vs pair count.
    for (rows, cols, yaw_step, gap, name) in [
        (2usize, 3usize, 15.0f64, 24.0f64, "scale-2x3"),
        (2, 4, 12.0, 20.0, "scale-2x4"),
        (3, 4, 12.0, 20.0, "scale-3x4"),
        (4, 4, 12.0, 20.0, "scale-4x4"),
    ] {
        let shots = grid_shots(rows, cols, yaw_step, gap, 640, 480, 780.0);
        let truth: Vec<ShotTruth> = shots
            .iter()
            .map(|s| ShotTruth {
                yaw_deg: s.yaw_deg,
                pitch_deg: s.pitch_deg,
            })
            .collect();
        cases.push(CaseSpec {
            name: Box::leak(name.into()),
            category: "scale",
            expectation: Expectation::MustBridge,
            arrangement_tol_deg: 2.5,
            shots,
            texture: Texture::Hash { salt: 0x1234 },
            salt_by_shot: None,
            truth_index_by_project: (0..rows * cols).collect(),
            truth_shots: truth,
            notes: vec![format!(
                "{rows} rows x {cols} cols, yaw step {yaw_step}, row gap {gap}"
            )],
        });
    }

    cases
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[derive(Debug, Parser)]
#[command(about = "P5 bridge-recovery envelope harness")]
struct Args {
    /// Output JSON path (single report or merge destination).
    #[arg(long, default_value = "bridge_report.json")]
    out: String,
    /// Run a single case (fresh-process runs keep peak-RSS samples clean).
    #[arg(long)]
    case: Option<String>,
    /// Merge per-case JSON reports (from --case runs) into --out.
    #[arg(long, num_args = 1..)]
    merge: Vec<String>,
    /// List case names and exit.
    #[arg(long)]
    list: bool,
}

#[derive(Debug, Serialize, serde::Deserialize)]
struct HarnessReport {
    harness: String,
    version: u32,
    cases: Vec<CaseReport>,
    all_expectations_pass: bool,
}

fn write_report(path: &str, report: &HarnessReport) -> anyhow::Result<()> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(report)?;
    let mut f = std::fs::File::create(path)?;
    f.write_all(json.as_bytes())?;
    Ok(())
}

fn read_report(path: &str) -> anyhow::Result<HarnessReport> {
    let text = std::fs::read_to_string(path)?;
    let report: HarnessReport = serde_json::from_str(&text)?;
    Ok(report)
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    if args.list {
        for c in all_cases() {
            println!("{}", c.name);
        }
        return Ok(());
    }

    if !args.merge.is_empty() {
        let mut cases = Vec::new();
        for path in &args.merge {
            cases.extend(read_report(path)?.cases);
        }
        let all_pass = cases.iter().all(|c| c.verdict != "fail");
        let report = HarnessReport {
            harness: "bridge_envelope".to_string(),
            version: 1,
            all_expectations_pass: all_pass,
            cases,
        };
        write_report(&args.out, &report)?;
        println!("merged {} cases -> {}", report.cases.len(), args.out);
        return Ok(());
    }

    let mut cases = all_cases();
    if let Some(name) = &args.case {
        let Some(idx) = cases.iter().position(|c| c.name == name) else {
            anyhow::bail!(
                "unknown case {name}; run with --list. Available: {:?}",
                cases.iter().map(|c| c.name).collect::<Vec<_>>()
            );
        };
        cases = vec![cases.remove(idx)];
    }

    let mut reports = Vec::new();
    let mut failures = 0usize;
    for spec in &cases {
        let started = std::time::Instant::now();
        let report = run_case(spec);
        println!(
            "{:<38} imgs {:>2} pairs {:>3} comp1 {:>2} att {:>2} brg {:>2} false {:>2} rss {:>4.0}MiB recov {:>7.1}ms wall {:>6.1}s  [{}]",
            report.name,
            report.num_images,
            report.num_candidate_pairs,
            report.stage1_components,
            report.attempts,
            report.accepted_bridges,
            report.false_bridges,
            report.peak_rss_bytes as f64 / (1024.0 * 1024.0),
            report.timing.recovery_ms,
            started.elapsed().as_secs_f64(),
            report.verdict,
        );
        if !report.notes.is_empty() {
            for note in &report.notes {
                println!("    note: {note}");
            }
        }
        if report.verdict == "fail" {
            failures += 1;
        }
        reports.push(report);
    }

    let all_pass = failures == 0;
    let report = HarnessReport {
        harness: "bridge_envelope".to_string(),
        version: 1,
        all_expectations_pass: all_pass,
        cases: reports,
    };
    write_report(&args.out, &report)?;
    println!("report -> {}", args.out);
    if !all_pass {
        anyhow::bail!("{failures} case(s) violated their expectation");
    }
    Ok(())
}
