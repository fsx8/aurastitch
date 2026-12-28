//! Deterministic synthetic photo fixtures for real-detector gates:
//! textured scenes rendered through the engine's own camera model, so the
//! pure-Rust ORB finds real correspondences and the full real-photo pipeline
//! (detect → match → BA → render → canonical baselines) runs over them.
//!
//! Two risk-map families:
//! - **parallax**: foreground discs on a nearer plane; the camera translates
//!   between shots. Rotation-only BA cannot absorb true parallax — the gate
//!   pins the achievable residual band and catches gross failures (bad
//!   matches, frozen-focal-class divergence).
//! - **rolling shutter**: a per-row yaw sweep during readout (the RS model's
//!   exact assumption) acts as an unmodeled perturbation at pipeline level;
//!   the gate catches solve collapse.
//!
//! Determinism: every pixel is a pure function of (fixture params, world
//! cell) — hash-based texture, no RNG, no time, no threads.

use std::path::{Path, PathBuf};

use aurastitch_core::lens::{bearing_from_pixel_fisheye, FisheyeCircleParams, LensParams};

/// One synthetic capture: position/rotation + scene description.
pub struct SyntheticSceneSpec {
    pub width: u32,
    pub height: u32,
    /// Focal in px (sets the horizontal FOV together with width). Unused when
    /// `fisheye` is set (the equidistant focal derives from the image circle).
    pub focal_px: f64,
    /// Foreground depth (parallax only; `f64::INFINITY` = none).
    pub foreground_depth: f64,
    /// Foreground disc centers in world XY at z=0 plane facing camera.
    pub foreground_discs: Vec<(f64, f64, f64)>, // x, y, radius
    /// Per-image (yaw_deg, pitch_deg, lateral_offset).
    pub shots: Vec<(f64, f64, f64)>,
    /// Rolling-shutter total yaw across the frame height (radians).
    pub rs_yaw_rad: f64,
    /// Texture frequency multiplier (1.0 = the historical pinhole scale).
    /// Fisheye specs use a smaller value so the equidistant mapping's
    /// shorter pixel focal still lands structure periods at ~30 image px
    /// (sub-pixel periods alias into flat, non-matchable descriptors).
    pub texture_scale: f64,
    /// When set, pixels are generated through the equidistant-fisheye input
    /// lens model (`r_px = f_eq·θ`, image-circle crop) instead of the pinhole
    /// mapping — the same `LensModelKind::FisheyeEquidistant` convention the
    /// solver and render warp dispatch on.
    pub fisheye: Option<FisheyeCircleParams>,
    /// Per-shot foreground-disc override (moving-subject fixtures). When set,
    /// shot i renders `per_shot_foreground[i]` instead of `foreground_discs`,
    /// so an object can MOVE between captures while the camera stays put.
    pub per_shot_foreground: Option<Vec<Vec<(f64, f64, f64)>>>,
}

/// World position + which surface (depth) a camera ray hits.
fn cast_ray(
    dir_world: [f64; 3],
    origin: [f64; 3],
    background_depth: f64,
    foreground: &[(f64, f64, f64)],
    foreground_depth: f64,
) -> Option<[f64; 3]> {
    // Foreground discs first (they sit on a plane parallel to the background,
    // at foreground_depth along the world z axis).
    if foreground_depth.is_finite() && dir_world[2] > 1e-9 {
        let t = (foreground_depth - origin[2]) / dir_world[2];
        if t > 0.0 {
            let x = origin[0] + dir_world[0] * t;
            let y = origin[1] + dir_world[1] * t;
            for (cx, cy, r) in foreground {
                let dx = x - cx;
                let dy = y - cy;
                if dx * dx + dy * dy <= r * r {
                    return Some([x, y, foreground_depth]);
                }
            }
        }
    }
    // Background plane at background_depth.
    if dir_world[2] > 1e-9 {
        let t = (background_depth - origin[2]) / dir_world[2];
        if t > 0.0 {
            return Some([
                origin[0] + dir_world[0] * t,
                origin[1] + dir_world[1] * t,
                background_depth,
            ]);
        }
    }
    None
}

/// Deterministic hash in [0, 1) for an integer lattice point.
fn hash2(ix: i64, iy: i64, salt: u64) -> f64 {
    let mut h = (ix as u64).wrapping_mul(0x9E3779B97F4A7C15)
        ^ (iy as u64).wrapping_mul(0xC2B2AE3D27D4EB4F)
        ^ salt.wrapping_mul(0x165667B19E3779F9);
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51afd7ed558ccd);
    h ^= h >> 33;
    ((h >> 11) as f64) / ((1u64 << 53) as f64)
}

/// Smooth value noise: bilinear interpolation of the lattice hash.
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

/// Deterministic multi-scale texture in [0, 1]: a spatially warped corner
/// grid, coarse blocks and value noise. FREQUENCIES ARE WORLD-UNITS: at the
/// fixture's depth/focal a structure period lands at ~30-60 IMAGE pixels, so
/// a BRIEF patch spans one-to-two periods and descriptors stay distinctive
/// (sub-pixel-period textures alias into flat, non-matchable descriptors —
/// the failure that motivated this comment).
fn texture(x: f64, y: f64) -> f64 {
    let warp_a = value_noise(x, y, 420.0, 5) - 0.5;
    let warp_b = value_noise(x, y, 520.0, 6) - 0.5;
    let grid = ((x + 220.0 * warp_a) * 0.031).sin() * ((y + 220.0 * warp_b) * 0.027).sin();
    let coarse = hash2((x / 240.0).floor() as i64, (y / 240.0).floor() as i64, 1);
    let medium = value_noise(x, y, 80.0, 2);
    let v = 0.45 + 0.3 * grid + 0.12 * coarse + 0.13 * medium;
    v.clamp(0.0, 1.0)
}

/// Image-space per-pixel grain (sensor-noise analogue): guarantees local
/// gradients regardless of world-texture scale.
fn grain(px: u32, py: u32) -> f64 {
    (hash2(px as i64, py as i64, 9) - 0.5) * 0.08
}

/// Render one shot to an RGB8 buffer.
pub fn render_shot(spec: &SyntheticSceneSpec, shot_index: usize) -> image::RgbImage {
    let (yaw_deg, pitch_deg, lateral) = spec.shots[shot_index];
    let foreground: &[(f64, f64, f64)] = spec
        .per_shot_foreground
        .as_ref()
        .and_then(|per| per.get(shot_index).map(Vec::as_slice))
        .unwrap_or(&spec.foreground_discs);
    let (yaw, pitch) = (yaw_deg.to_radians(), pitch_deg.to_radians());
    // NOTE: f64::sin_cos returns (sin, cos).
    let (sp, cp) = pitch.sin_cos();
    let origin = [lateral, 0.0, 0.0];
    let background_depth = 4000.0;

    let (w, h) = (spec.width, spec.height);
    // Fisheye mode: the per-pixel camera-local bearing comes from the
    // equidistant model (`bearing_from_pixel_fisheye`, standard CV y-down);
    // the renderer's local frame is y-up, so the camera y is negated at this
    // boundary (the ADR-0011 convention). Pixels outside the image circle
    // carry no valid bearing and render as the dark no-hit shade.
    let fisheye_lens = spec
        .fisheye
        .as_ref()
        .map(|f| LensParams::from_fisheye_circle(w, h, *f));
    let mut img = image::RgbImage::new(w, h);
    for py in 0..h {
        // Rolling shutter: row-dependent extra yaw (readout top→bottom), so
        // the rotation rows are computed per row.
        let row_yaw = if spec.rs_yaw_rad != 0.0 {
            let frac = py as f64 / (h.max(2) - 1) as f64 - 0.5;
            yaw + spec.rs_yaw_rad * frac
        } else {
            yaw
        };
        let (sy, cy) = row_yaw.sin_cos();
        // Camera rotation R: world = R * cam_local (yaw about Y, pitch about X).
        let r00 = cy;
        let r01 = 0.0;
        let r02 = sy;
        let r10 = sp * sy;
        let r11 = cp;
        let r12 = -sp * cy;
        let r20 = -cp * sy;
        let r21 = sp;
        let r22 = cp * cy;
        for px in 0..w {
            // Camera-local bearing through the pixel center.
            let local = if let Some(p) = fisheye_lens.as_ref() {
                let Some(b) = bearing_from_pixel_fisheye(p, px as f64 + 0.5, py as f64 + 0.5)
                else {
                    // Outside the image circle.
                    img.put_pixel(px, py, image::Rgb([13, 13, 13]));
                    continue;
                };
                [b.x, -b.y, b.z]
            } else {
                let xc = (px as f64 + 0.5 - w as f64 / 2.0) / spec.focal_px;
                let yc = (h as f64 / 2.0 - (py as f64 + 0.5)) / spec.focal_px;
                [xc, yc, 1.0]
            };
            let shade = if local[2] > 1e-9 {
                let world = [
                    r00 * local[0] + r01 * local[1] + r02 * local[2],
                    r10 * local[0] + r11 * local[1] + r12 * local[2],
                    r20 * local[0] + r21 * local[1] + r22 * local[2],
                ];
                let dir = [world[0] / world[2], world[1] / world[2], 1.0];
                match cast_ray(
                    dir,
                    origin,
                    background_depth,
                    foreground,
                    spec.foreground_depth,
                ) {
                    Some([x, y, z]) => {
                        let base = texture(x * spec.texture_scale, y * spec.texture_scale);
                        // Depth cue so foreground/background separate visually.
                        let cue = if z < background_depth - 1.0 {
                            0.15
                        } else {
                            0.0
                        };
                        (base + cue).clamp(0.0, 1.0)
                    }
                    None => 0.05,
                }
            } else {
                0.05
            };
            let v = ((shade + grain(px, py)) * 255.0).round().clamp(0.0, 255.0) as u8;
            img.put_pixel(px, py, image::Rgb([v, v, v]));
        }
    }
    img
}

/// The parallax risk-map spec: 3 shots, lateral offsets ±25 at depth 4000
/// (~0.6% baseline), foreground discs at 60% of the background depth. The
/// baseline is sized so the unmodeled parallax lands at a few px (the gate
/// catches collapse, not the rotation-only model's inherent limit).
pub fn parallax_spec() -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: 640,
        height: 480,
        focal_px: 780.0,
        foreground_depth: 2400.0,
        foreground_discs: vec![
            (-350.0, -150.0, 260.0),
            (380.0, 120.0, 300.0),
            (0.0, 260.0, 180.0),
        ],
        shots: vec![(-14.0, 0.0, -25.0), (0.0, 0.0, 0.0), (14.0, 0.0, 25.0)],
        rs_yaw_rad: 0.0,
        texture_scale: 1.0,
        fisheye: None,
        per_shot_foreground: None,
    }
}

/// The rolling-shutter risk-map spec: same geometry, ~0.9° total yaw sweep
/// per frame (phone-pan magnitude), no foreground.
pub fn rolling_shutter_spec() -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: 640,
        height: 480,
        focal_px: 780.0,
        foreground_depth: f64::INFINITY,
        foreground_discs: Vec::new(),
        shots: vec![(-14.0, 0.0, 0.0), (0.0, 0.0, 0.0), (14.0, 0.0, 0.0)],
        rs_yaw_rad: 0.016,
        texture_scale: 1.0,
        fisheye: None,
        per_shot_foreground: None,
    }
}

/// The circular-fisheye risk-map spec: the same wall scene rendered through
/// the equidistant-fisheye INPUT lens model (180° circular, image circle
/// inscribed in the 640x480 frame), 3 yaw shots. The texture is coarsened
/// (`texture_scale` 0.25) so structure periods stay ~30 image px at the
/// equidistant focal (`f_eq = (h/2)/(fov/2)` ≈ 153 px at this size).
pub fn fisheye_spec() -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: 640,
        height: 480,
        focal_px: 780.0, // unused in the fisheye path
        foreground_depth: f64::INFINITY,
        foreground_discs: Vec::new(),
        shots: vec![(-14.0, 0.0, 0.0), (0.0, 0.0, 0.0), (14.0, 0.0, 0.0)],
        rs_yaw_rad: 0.0,
        texture_scale: 0.25,
        fisheye: Some(FisheyeCircleParams {
            format: aurastitch_core::lens::FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        }),
        per_shot_foreground: None,
    }
}

/// The multi-row risk-map spec: a 3x2 yaw/pitch grid — yaw
/// -15/0/+15 deg, pitch -12/+12 deg — through the pinhole model. Rotations
/// span TWO axes, so the Kabsch + focal-sweep solve must recover pitch, not
/// just yaw, and the render must tile a canvas no single row covers.
pub fn multirow_spec() -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: 640,
        height: 480,
        focal_px: 780.0,
        foreground_depth: f64::INFINITY,
        foreground_discs: Vec::new(),
        shots: vec![
            (-15.0, -12.0, 0.0),
            (0.0, -12.0, 0.0),
            (15.0, -12.0, 0.0),
            (-15.0, 12.0, 0.0),
            (0.0, 12.0, 0.0),
            (15.0, 12.0, 0.0),
        ],
        rs_yaw_rad: 0.0,
        texture_scale: 1.0,
        fisheye: None,
        per_shot_foreground: None,
    }
}

/// Second multi-row variant: a 2x4 grid — yaw 0/12/24/36
/// deg, pitch -10/+10 deg. The row pitch gap is 20 deg (row overlap ~43% of
/// the frame height) vs the primary fixture's 24 deg (~32%), and rows are
/// twice as long, so the bridge-recovery path faces a different topology
/// (8 images, 4 cross-row candidate pairs per image) and overlap fraction.
pub fn multirow_2x4_spec() -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: 640,
        height: 480,
        focal_px: 780.0,
        foreground_depth: f64::INFINITY,
        foreground_discs: Vec::new(),
        shots: vec![
            (0.0, -10.0, 0.0),
            (12.0, -10.0, 0.0),
            (24.0, -10.0, 0.0),
            (36.0, -10.0, 0.0),
            (0.0, 10.0, 0.0),
            (12.0, 10.0, 0.0),
            (24.0, 10.0, 0.0),
            (36.0, 10.0, 0.0),
        ],
        rs_yaw_rad: 0.0,
        texture_scale: 1.0,
        fisheye: None,
        per_shot_foreground: None,
    }
}

/// The moving-subject risk-map spec: the SAME camera twice (both
/// shots at yaw 0, no translation) with ONE foreground disc that moves
/// between captures. Deghosting's cleanest case: every pixel difference is
/// the moved object, not parallax.
pub fn moving_subject_spec() -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: 320,
        height: 160,
        focal_px: 390.0,
        foreground_depth: 2400.0,
        foreground_discs: Vec::new(),
        shots: vec![(0.0, 0.0, 0.0), (0.0, 0.0, 0.0)],
        rs_yaw_rad: 0.0,
        texture_scale: 1.0,
        fisheye: None,
        per_shot_foreground: Some(vec![
            // Disc west of center in shot 0; moved east and slightly up in
            // shot 1. 320 world units lateral = ~7.7deg = ~52 image px.
            vec![(-260.0, 0.0, 150.0)],
            vec![(60.0, 40.0, 150.0)],
        ]),
    }
}

/// One hemisphere of a synthetic one-shot-360 source: a 180-degree
/// circular fisheye eye at 256x256. `yaw` 0 = front lens, 180 = back lens.
/// `texture_scale` 0.14 keeps structure periods ~30 image px at this eye's
/// equidistant focal (`f_eq = 128/(fov/2)` ≈ 81.5 px).
fn oneshot360_eye_spec(yaw_deg: f64) -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: 256,
        height: 256,
        focal_px: 780.0, // unused in the fisheye path
        foreground_depth: f64::INFINITY,
        foreground_discs: Vec::new(),
        shots: vec![(yaw_deg, 0.0, 0.0)],
        rs_yaw_rad: 0.0,
        texture_scale: 0.14,
        fisheye: Some(FisheyeCircleParams {
            format: aurastitch_core::lens::FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        }),
        per_shot_foreground: None,
    }
}

/// Same hemisphere at an arbitrary eye resolution: the committed fixture
/// renders 256px eyes, but real one-shot rigs feed 2K+ eyes through the
/// pipeline, and resolution-sensitive stages (the auto mask's soft edge) only
/// misbehave at that scale. The dual-fisheye dataset's pipeline-scale gate
/// renders this size to pin the pipeline path at rig resolution.
pub(crate) fn oneshot360_eye_spec_sized(yaw_deg: f64, size: u32) -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: size,
        height: size,
        ..oneshot360_eye_spec(yaw_deg)
    }
}

/// Render one shot with a photometric exposure scale applied (HDR-bracket
/// fixture). Exposure acts in LINEAR light — `v_out = encode(decode(v) · ev)`
/// through core's own sRGB transfer — matching `hdr::merge_to_radiance`'s
/// model (radiance = decode(v) / ev), so the merged radiance recovers the
/// EV=1.0 bracket up to 8-bit requantization. Deterministic clamp.
pub fn render_shot_with_exposure(
    spec: &SyntheticSceneSpec,
    shot_index: usize,
    exposure: f32,
) -> image::RgbImage {
    use aurastitch_core::color::transfer::{linear_f32_to_srgb_u8, srgb_u8_to_linear_f32};
    let base = render_shot(spec, shot_index);
    let mut out = image::RgbImage::new(base.width(), base.height());
    for (dst, src) in out.pixels_mut().zip(base.pixels()) {
        let scaled = |c: u8| linear_f32_to_srgb_u8(srgb_u8_to_linear_f32(c) * exposure);
        *dst = image::Rgb([scaled(src[0]), scaled(src[1]), scaled(src[2])]);
    }
    out
}

/// Pinhole spec for the out-of-core spill dataset inputs: 2 yaw-only shots
/// (±10deg, hfov ~44.6deg at 384x192 => f 470) of the plain wall scene.
pub fn out_of_core_inputs_spec() -> SyntheticSceneSpec {
    SyntheticSceneSpec {
        width: 384,
        height: 192,
        focal_px: 470.0,
        foreground_depth: f64::INFINITY,
        foreground_discs: Vec::new(),
        shots: vec![(-10.0, 0.0, 0.0), (10.0, 0.0, 0.0)],
        rs_yaw_rad: 0.0,
        texture_scale: 1.0,
        fisheye: None,
        per_shot_foreground: None,
    }
}

fn write_dataset_readme(
    dir: &std::path::Path,
    name: &str,
    kind: &str,
    body: &str,
) -> anyhow::Result<()> {
    std::fs::write(
        dir.join("README.md"),
        format!(
            "# {name}\n\n{body}\n\nGenerated by `cargo run -p aurastitch-tests -- \
--generate-synthetic-photo {kind}` — do not edit the images by hand;\n\
regenerate instead. Deterministic (hash texture, no RNG).\n"
        ),
    )?;
    Ok(())
}

/// Write a synthetic-photo dataset directory: `01.png..` + quality_lab.json +
/// a regeneration README. Returns the dataset dir.
pub fn write_synthetic_photo_dataset(
    datasets_dir: &Path,
    name: &str,
    spec: &SyntheticSceneSpec,
    tags: &[&str],
) -> anyhow::Result<std::path::PathBuf> {
    let dir = datasets_dir.join(name);
    std::fs::create_dir_all(&dir)?;
    for (i, _) in spec.shots.iter().enumerate() {
        let img = render_shot(spec, i);
        img.save(dir.join(format!("{:02}.png", i + 1)))?;
    }
    let case = serde_json::json!({
        "version": 1,
        "tags": tags,
        "min_opaque_fraction": 0.8,
        "max_mean_reprojection_px": 3,
        "min_ssim": 0.995,
        "diagnostic_variants": [],
    });
    std::fs::write(
        dir.join("quality_lab.json"),
        serde_json::to_vec_pretty(&case)?,
    )?;
    let readme = format!(
        "# {name}\n\nSynthetic real-detector gate: generated by\n\
`cargo run -p aurastitch-tests -- --generate-synthetic-photo {kind}` — do not\n\
edit the PNGs by hand; regenerate instead. Deterministic (hash texture, no\n\
RNG). Rendered through the engine's camera model so the pure-Rust ORB\n\
matches real correspondences.\n",
        kind = name.strip_prefix("synthetic-photo-").unwrap_or(name)
    );
    std::fs::write(dir.join("README.md"), readme)?;
    Ok(dir)
}

/// HDR-bracket dataset (`final-quality-hdr-brackets`): four captures
/// of the SAME scene at exposure values [0.25, 0.5, 1.0, 2.0] (longer
/// exposure = brighter capture), plus a `final_quality.json` that drives the
/// merge-to-HDR workflow with the same exposure values and a recovery gate.
pub fn write_hdr_bracket_dataset(datasets_dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let mut spec = moving_subject_spec();
    // No moved object, single centered shot: brackets are exposure-shifted
    // copies of one capture.
    spec.per_shot_foreground = None;
    spec.foreground_depth = f64::INFINITY;
    spec.shots = vec![(0.0, 0.0, 0.0)];
    let exposures: [f32; 4] = [0.25, 0.5, 1.0, 2.0];
    let dir = datasets_dir.join(name);
    std::fs::create_dir_all(&dir)?;
    for (i, ev) in exposures.iter().enumerate() {
        let img = render_shot_with_exposure(&spec, 0, *ev);
        img.save(dir.join(format!("{:02}.png", i + 1)))?;
    }
    let cfg = serde_json::json!({
        "final_width": 64,
        "final_height": 32,
        "projection": "spherical",
        "cameras": [{
            "rotation": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "focal_length_px": 30.0
        }],
        "exposure_comp": "off",
        "exposure_mode": "scalar",
        "seam": "off",
        "blend": "feather",
        "tile_size": 32,
        "hdr_workflow": "merge",
        "exposure_values": exposures,
        "tm_exposure": 0.0,
        "tm_gamma": 2.2,
        "hdr_expect": {
            "reference_bracket": 2,
            "max_mean_rel_err": 0.10,
            "check_fusion": true
        }
    });
    std::fs::write(
        dir.join("final_quality.json"),
        serde_json::to_vec_pretty(&cfg)?,
    )?;
    write_dataset_readme(
        &dir,
        name,
        "hdr-brackets",
        "HDR-bracket gate: four EV-shifted captures (0.25/0.5/1.0/2.0) merged\n\
to radiance and tonemapped. Gates: bracket count/EV ordering, radiance\n\
recovery vs the EV=1.0 reference over unsaturated reference pixels (mean\n\
relative error <= 10%), an exposure fusion that keeps the scene and exposes\n\
more of it well than any single bracket, and SSIM >= 0.995\n\
against the committed baseline.",
    )?;
    Ok(dir)
}

/// Moving-subject dataset (`final-quality-moving-subject`): two
/// captures from the SAME camera with one foreground disc moved between
/// them, plus a `final_quality.json` that runs the deghost/smart-mask
/// machinery over the pair.
pub fn write_moving_subject_dataset(datasets_dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let spec = moving_subject_spec();
    let dir = datasets_dir.join(name);
    std::fs::create_dir_all(&dir)?;
    for i in 0..spec.shots.len() {
        let img = render_shot(&spec, i);
        img.save(dir.join(format!("{:02}.png", i + 1)))?;
    }
    let cfg = serde_json::json!({
        "final_width": 128,
        "final_height": 64,
        "projection": "spherical",
        "cameras": [
            {
                "rotation": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                "focal_length_px": 30.0
            },
            {
                "rotation": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                "focal_length_px": 30.0
            }
        ],
        "masks": {},
        "mask_behavior": "seam_only",
        "exposure_comp": "off",
        "exposure_mode": "scalar",
        "seam": "on",
        "blend": "feather",
        "tile_size": 32,
        "smart_mask_eval": {
            "deghost": {
                "enabled": true,
                "ghost_res": 0.5,
                "smooth_radius": 0,
                "min_views": 2,
                "threshold": 0.05,
                "bias_weight": 1.0,
                "mode": "Soft",
                "dev_max": 0.35,
                "texture_grad_min": 0.0
            },
            "suggest_ghost_threshold": 0.0,
            "suggest_dev_ratio": 0.1,
            "require_improvement": true,
            "require_nonempty": true
        }
    });
    std::fs::write(
        dir.join("final_quality.json"),
        serde_json::to_vec_pretty(&cfg)?,
    )?;
    write_dataset_readme(
        &dir,
        name,
        "moving-subject",
        "Moving-subject gate: identical cameras, one disc moved between\n\
captures. The honest automated gate is machinery sanity, not a 'correct'\n\
seam: the deghost pass must flag the moved disc and the suggested exclude\n\
masks must REDUCE the ghost metric (require_improvement + require_nonempty),\n\
plus SSIM >= 0.995 vs the committed baseline. Moved objects are THE hard\n\
case — visual correctness still needs the manual review artifacts under\n\
target/aurastitch-tests/render/<name>.render.png.",
    )?;
    Ok(dir)
}

/// One-shot-360 (dual-fisheye) dataset (`dual-fisheye-oneshot`): a
/// side-by-side stacked source (front eye left, back eye right, 256x256
/// each) with the EXPECTED extracted eyes committed alongside, so the split
/// gate is self-contained and byte-exact.
pub fn write_dual_fisheye_dataset(datasets_dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let front = render_shot(&oneshot360_eye_spec(0.0), 0);
    let back = render_shot(&oneshot360_eye_spec(180.0), 0);
    let dir = datasets_dir.join(name);
    std::fs::create_dir_all(&dir)?;

    // Stacked side-by-side source: front | back.
    let mut source = image::RgbImage::new(front.width() * 2, front.height());
    for (x, y, p) in front.enumerate_pixels() {
        source.put_pixel(x, y, *p);
    }
    let ew = front.width();
    for (x, y, p) in back.enumerate_pixels() {
        source.put_pixel(ew + x, y, *p);
    }
    source.save(dir.join("source.png"))?;
    // "expected_*" names are skipped by the dataset input filter (like
    // "mask*"), so only the stacked source registers as an input.
    front.save(dir.join("expected_front.png"))?;
    back.save(dir.join("expected_back.png"))?;

    let cfg = serde_json::json!({
        "version": 2,
        "source": "source.png",
        "oneshot": {
            "camera_model": "aurastitch-synthetic-oneshot360",
            "use_dual_fisheye": true,
            "params": {
                "front_yaw_offset_deg": 0.0,
                "back_yaw_offset_deg": 180.0,
                "front_crop": [0.0, 0.0, 0.5, 1.0],
                "back_crop": [0.5, 0.0, 0.5, 1.0],
                "auto_mask": true,
                "mask_radius_ratio": 0.48,
                "flip_back_horizontally": true,
                "rotate_180": false,
                "output_size": null
            }
        },
        "expect": {
            "front_expected": "expected_front.png",
            "back_expected": "expected_back.png",
            "expected_overlap_min_deg": 1.0,
            "mask_center_max_value": 0,
            "mask_corner_min_value": 255
        },
        "solve": {
            "detector": "orb_rust",
            "prior_separation_deg": 180.0,
            "solved_from": "rig_prior",
            "max_ring_control_points": 0
        },
        "render": {
            "canvas_width": 1024,
            "canvas_height": 512,
            "min_coverage_fraction": 0.78,
            "min_cardinal_window_fraction": 0.9,
            "cardinal_window_lon_half_width_deg": 15.0,
            "cardinal_lat_min_deg": 20.0,
            "cardinal_lat_max_deg": 60.0,
            "placement_samples_per_axis": 24,
            "placement_max_mean_abs_diff": 8.0,
            "placement_max_miss_fraction": 0.01
        }
    });
    std::fs::write(
        dir.join("dual_fisheye.json"),
        serde_json::to_vec_pretty(&cfg)?,
    )?;
    write_dataset_readme(
        &dir,
        name,
        "dual-fisheye",
        "Dual-fisheye (one-shot 360) gate: the stacked side-by-side source is\n\
split through `DualFisheyeProcessor` + `Oneshot360Config` (serde path).\n\
Gates, in order:\n\
1. Split: the extracted front eye equals `front_expected.png` byte-exact;\n\
   the extracted back eye equals the HORIZONTAL FLIP of `back_expected.png`\n\
   (flip_back_horizontally convention); auto masks are circular with the\n\
   EXCLUDE polarity (center 0 = included, corner 255 = excluded);\n\
   expected overlap > 0 (the metadata heuristic, not a physical claim).\n\
2. Solve: `solve_oneshot_rig` on the split eyes reproduces the known rig\n\
   geometry exactly (front yaw 0, back yaw 180, circular equidistant\n\
   fisheye lens on every pose) and honestly reports ZERO ring control\n\
   points — for an exact-180°-fov rig the plausible shared band degenerates\n\
   to the boundary ring, so the rig prior carries the solve (this pins the\n\
   historical overlap-ring matching gap as SOLVED-BY-PRIOR, not faked with\n\
   matches the geometry cannot support).\n\
3. Full-360 render: the real quality renderer over the solved poses + auto\n\
   masks fills the 2:1 canvas (coverage floor 0.78; the uncovered band is\n\
   the rig's geometric blind band around the seam great circle, where\n\
   neither 180° eye can see), has content in all four cardinal longitude\n\
   windows (the actual full-360 claim), and each eye's content lands where\n\
   the solved geometry says (mean abs placement diff floor).\n\
4. Pipeline-scale render: the SAME rig rebuilt at 2048px eyes (the CLI\n\
   scale) through the pipeline's default quality stage set (seam on/simple,\n\
   multiband, feather 0, exposure gains) must hold the same coverage band —\n\
   resolution-sensitive stage inputs (the auto mask's soft edge) must not\n\
   lose content the fixture-scale path keeps.\n\
\n\
The `expected_overlap_degrees` metadata value (23.4) is the split\n\
heuristic ((1-mask_radius_ratio)*45), NOT physical overlap: two exact\n\
180°-fov fisheyes opposite each other share only the seam great circle.",
    )?;
    Ok(dir)
}

/// Out-of-core spill dataset (`out-of-core-spill`): two modest
/// synthetic inputs plus an `out_of_core.json` that renders a 1536x768
/// canvas (8x the input area, far beyond one tile) through the disk-backed
/// `MemmapTiledOutput`.
pub fn write_out_of_core_dataset(datasets_dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let spec = out_of_core_inputs_spec();
    let dir = datasets_dir.join(name);
    std::fs::create_dir_all(&dir)?;
    for i in 0..spec.shots.len() {
        let img = render_shot(&spec, i);
        img.save(dir.join(format!("{:02}.png", i + 1)))?;
    }
    let c = 10f64.to_radians();
    let (s, co) = c.sin_cos();
    // Yaw-only rotation about Y: [[cos,0,sin],[0,1,0],[-sin,0,cos]], with
    // `sign` selecting +/-10deg. Matches render_shot's world = R * local
    // convention at pitch 0.
    let rot = |sign: f64| {
        serde_json::json!([
            [co, 0.0, (s * sign)],
            [0.0, 1.0, 0.0],
            [(-s * sign), 0.0, co]
        ])
    };
    let cfg = serde_json::json!({
        "version": 1,
        "final_width": 1536,
        "final_height": 768,
        "tile": 64,
        "projection": "spherical",
        "cameras": [
            { "rotation": rot(1.0), "focal_length_px": 470.0 },
            { "rotation": rot(-1.0), "focal_length_px": 470.0 }
        ],
        "exposure_comp": "off",
        "seam": "off",
        "blend": "feather",
        "tile_size": 64,
        "min_chunks": 288,
        "work_pixel_budget": 1024,
        "min_budgeted_chunks": 1152
    });
    std::fs::write(
        dir.join("out_of_core.json"),
        serde_json::to_vec_pretty(&cfg)?,
    )?;
    write_dataset_readme(
        &dir,
        name,
        "out-of-core",
        "Huge/out-of-core gate: the 1536x768 canvas is rendered TWICE — once\n\
into the in-memory tiled output (control) and once into the disk-backed\n\
`MemmapTiledOutput` — and the readbacks must be byte-identical, proving\n\
tiles survive the spill path untouched. The chunk schedule must produce >=\n\
288 chunks and, under the documented work-pixel budget knob (1024 work px\n\
per band vs the 64x64 tile = 4096), >= 1152 budgeted chunks. SCALING KNOB:\n\
raise `final_width`/`final_height` in out_of_core.json to push the envelope\n\
(keep tile 64); the committed size is bounded so the suite stays in\n\
minutes. CPU-only; `--features gpu` is irrelevant here (gpu: false).",
    )?;
    Ok(dir)
}

/// Patch-content dataset (`final-quality-patch-content`): a textured
/// two-shot scene where image 0 carries a flat red horizontal band through
/// its center. The patch (region (40,20)-(50,30) of the 100x50 output,
/// source image 0, feather 0, opacity 1) must replace exactly its region:
/// outside byte-identical to a patch-free control, inside dominated by the
/// red marker content.
pub fn write_patch_content_dataset(datasets_dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let spec = out_of_core_inputs_spec(); // 2 yaw shots, 384x192, f 470
    let dir = datasets_dir.join(name);
    std::fs::create_dir_all(&dir)?;
    let mut shot0 = render_shot(&spec, 0);
    // Red marker band: rows 48..112 across ALL columns, so any plausible
    // output->image-0 sample with |pitch| < ~45deg lands on pure (255,0,0)
    // regardless of sign conventions in the inverse projection.
    for y in 48..112 {
        for x in 0..shot0.width() {
            shot0.put_pixel(x, y, image::Rgb([255, 0, 0]));
        }
    }
    shot0.save(dir.join("01.png"))?;
    render_shot(&spec, 1).save(dir.join("02.png"))?;

    let c = 10f64.to_radians();
    let (s, co) = c.sin_cos();
    let rot = |sign: f64| {
        serde_json::json!([
            [co, 0.0, (s * sign)],
            [0.0, 1.0, 0.0],
            [(-s * sign), 0.0, co]
        ])
    };
    let cfg = serde_json::json!({
        "final_width": 100,
        "final_height": 50,
        "projection": "spherical",
        "cameras": [
            { "rotation": rot(1.0), "focal_length_px": 30.0 },
            { "rotation": rot(-1.0), "focal_length_px": 30.0 }
        ],
        "exposure_comp": "off",
        "seam": "off",
        "blend": "feather",
        "tile_size": 32,
        "patches": [
            {
                "id": "p-marker",
                "name": "red-marker-patch",
                "enabled": true,
                "region": { "x": 40, "y": 20, "width": 10, "height": 10 },
                "source": { "type": "image", "image_id": 0, "viewpoint_correction": false },
                "opacity": 1.0,
                "feather": 0.0,
                "priority": 0
            }
        ],
        "patch_expect": {
            "exact_outside": true,
            "marker_rgb": [255, 0, 0],
            "marker_max_mean_channel_dist": 40.0,
            "min_changed_fraction": 0.9
        }
    });
    std::fs::write(
        dir.join("final_quality.json"),
        serde_json::to_vec_pretty(&cfg)?,
    )?;
    write_dataset_readme(
        &dir,
        name,
        "patch-content",
        "Patch-content gate: the patch overlay is applied AFTER blending, so a\n\
patch-free control render must be BYTE-IDENTICAL outside the patch region,\n\
the region must change (>= 90% of its pixels), and the patched pixels must\n\
equal the patch CONTENT: the region's mean color within 40/channel of the\n\
red marker carried by image 0. Feather 0 and opacity 1 keep the region\n\
boundary exact.",
    )?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_shots_are_deterministic_and_textured() {
        let spec = parallax_spec();
        let a = render_shot(&spec, 1);
        let b = render_shot(&spec, 1);
        assert_eq!(a.as_raw(), b.as_raw(), "same shot must render identically");
        let mut hist = [0u32; 8];
        for p in a.pixels() {
            hist[(p.0[0] / 32) as usize] += 1;
        }
        // Textured: multiple tonal bands populated (not flat).
        assert!(hist.iter().filter(|c| **c > 0).count() >= 5);
    }

    #[test]
    fn rolling_shutter_rows_differ_and_center_matches_plain() {
        let mut spec = rolling_shutter_spec();
        let with_rs = render_shot(&spec, 1);
        spec.rs_yaw_rad = 0.0;
        let plain = render_shot(&spec, 1);
        // Center row identical (zero RS offset at the middle), top rows differ.
        let mid = spec.height / 2;
        assert_eq!(
            with_rs.get_pixel(spec.width / 2, mid).0,
            plain.get_pixel(spec.width / 2, mid).0
        );
        assert_ne!(
            with_rs.get_pixel(spec.width / 2, 2).0,
            plain.get_pixel(spec.width / 2, 2).0
        );
    }

    #[test]
    fn multirow_shots_span_two_axes_and_render_deterministically() {
        let spec = multirow_spec();
        assert_eq!(spec.shots.len(), 6);
        assert!(spec.shots.iter().any(|s| s.1 != 0.0), "must include pitch");
        let a = render_shot(&spec, 0);
        let b = render_shot(&spec, 0);
        assert_eq!(a.as_raw(), b.as_raw(), "same shot must render identically");
    }

    #[test]
    fn moving_subject_moves_disc_under_identical_cameras() {
        let spec = moving_subject_spec();
        // Both cameras identical.
        assert_eq!(spec.shots[0], spec.shots[1]);
        assert!(spec.per_shot_foreground.is_some());
        let a = render_shot(&spec, 0);
        let b = render_shot(&spec, 1);
        let total = (a.width() * a.height()) as usize;
        let diff = a.pixels().zip(b.pixels()).filter(|(p, q)| p != q).count();
        assert!(diff > 0, "the moved disc must change pixels");
        assert!(
            diff * 8 < total,
            "only the disc neighborhood may change (diff {diff} of {total})"
        );
    }

    #[test]
    fn bracket_exposure_scales_monotonically_and_deterministically() {
        let mut spec = moving_subject_spec();
        spec.per_shot_foreground = None;
        spec.foreground_depth = f64::INFINITY;
        spec.shots = vec![(0.0, 0.0, 0.0)];
        let evs = [0.25f32, 0.5, 1.0, 2.0];
        let sums: Vec<u64> = evs
            .iter()
            .map(|ev| {
                render_shot_with_exposure(&spec, 0, *ev)
                    .pixels()
                    .map(|p| u64::from(p.0[0]))
                    .sum()
            })
            .collect();
        assert!(
            sums[0] < sums[1] && sums[1] < sums[2] && sums[2] < sums[3],
            "bracket mean brightness must follow EV order: {sums:?}"
        );
        // EV 1.0 is the sRGB roundtrip identity up to 8-bit requantization.
        let identity = render_shot_with_exposure(&spec, 0, 1.0);
        let base = render_shot(&spec, 0);
        let mean_abs_diff: u64 = identity
            .pixels()
            .zip(base.pixels())
            .map(|(p, q)| (i64::from(p.0[0]) - i64::from(q.0[0])).unsigned_abs())
            .sum();
        let mean_abs_diff = mean_abs_diff / u64::from(base.width() * base.height());
        assert!(
            mean_abs_diff <= 1,
            "EV 1.0 must roundtrip to the base render (mean abs diff {mean_abs_diff})"
        );
    }

    #[test]
    fn oneshot360_eyes_render_deterministically_and_differ() {
        let front = render_shot(&oneshot360_eye_spec(0.0), 0);
        let back = render_shot(&oneshot360_eye_spec(180.0), 0);
        assert_eq!(
            front.as_raw(),
            render_shot(&oneshot360_eye_spec(0.0), 0).as_raw()
        );
        assert_ne!(
            front.as_raw(),
            back.as_raw(),
            "opposite hemispheres must differ"
        );
    }
}

/// Fixture health: the generated images must be matchable by the
/// default build's ORB detector — a dataset that cannot match is useless as
/// a gate. Pins descriptor distinctiveness (self-match) and cross-image
/// correspondence for both generated families.
#[cfg(test)]
mod matchability_tests {
    use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig, FeatureDetector};

    fn match_two(
        dir: &std::path::Path,
    ) -> aurastitch_core::alignment::Result<aurastitch_core::alignment::AlignmentResult> {
        let mut config = AlignmentPipelineConfig::default();
        config.feature_config.detector = FeatureDetector::OrbRust;
        let paths = vec![dir.join("01.png"), dir.join("02.png"), dir.join("03.png")];
        AlignmentPipeline::new(config).align_paths(&paths)
    }

    #[test]
    fn parallax_fixture_is_matchable_by_orb() {
        let dir = crate::datasets::datasets_dir().join("synthetic-photo-parallax");
        if !dir.is_dir() {
            panic!("dataset missing — run: cargo run -p aurastitch-tests -- --generate-synthetic-photo parallax");
        }
        let result = match_two(&dir).expect("alignment runs");
        assert!(
            result.success,
            "parallax fixture must align (pairs matched: {})",
            result.report.summary.num_pairs_matched
        );
    }

    #[test]
    fn rolling_shutter_fixture_is_matchable_by_orb() {
        let dir = crate::datasets::datasets_dir().join("synthetic-photo-rolling-shutter");
        if !dir.is_dir() {
            panic!("dataset missing — run: cargo run -p aurastitch-tests -- --generate-synthetic-photo rolling-shutter");
        }
        let result = match_two(&dir).expect("alignment runs");
        assert!(
            result.success,
            "rolling-shutter fixture must align (pairs matched: {})",
            result.report.summary.num_pairs_matched
        );
    }
}

/// Multi-row recovery gate: the two-row fixture's
/// cross-row pairs fail stage-1 descriptor matching (true partners lose the
/// NN race), so the verified graph starts DISCONNECTED and only the
/// geometry-guided bridge recovery (`aurastitch_core::alignment::recovery`)
/// connects the rows. Asserts the full acceptance contract:
/// - the verified graph ends up CONNECTED and the solve converges,
/// - at least one cross-row pair was verified (the recovery bridge exists),
/// - the solved camera arrangement matches the independently known generator
///   truth (yaw steps 15 deg within a row, row pitch separation 24 deg),
///   gauge-invariantly (relative to the BA-root camera).
#[cfg(test)]
mod multirow_recovery_tests {
    use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig, FeatureDetector};

    fn multirow_align(
        dataset: &str,
        num_images: usize,
    ) -> aurastitch_core::alignment::AlignmentResult {
        let dir = crate::datasets::datasets_dir().join(dataset);
        if !dir.is_dir() {
            panic!("dataset missing — run: cargo run -p aurastitch-tests -- --generate-synthetic-photo {kind}", kind = dataset.trim_start_matches("synthetic-photo-"));
        }
        let mut config = AlignmentPipelineConfig::default();
        config.feature_config.detector = FeatureDetector::OrbRust;
        let paths: Vec<_> = (1..=num_images)
            .map(|i| dir.join(format!("{i:02}.png")))
            .collect();
        AlignmentPipeline::new(config)
            .align_paths(&paths)
            .expect("multirow alignment runs")
    }

    /// Solver yaw/pitch from the CameraPose rotation (world = R * cam,
    /// y-up): yaw = atan2(R02, R00), pitch = asin(R21).
    fn yaw_pitch(r: &[[f64; 3]; 3]) -> (f64, f64) {
        (
            r[0][2].atan2(r[0][0]).to_degrees(),
            r[2][1].clamp(-1.0, 1.0).asin().to_degrees(),
        )
    }

    #[test]
    fn multirow_fixture_recovers_cross_rows_and_known_arrangement() {
        let result = multirow_align("synthetic-photo-multirow", 6);
        assert!(
            result.success,
            "multirow fixture must align (pairs matched: {}, reproj {:.3})",
            result.report.summary.num_pairs_matched,
            result.report.summary.mean_reprojection_error_px
        );
        assert!(
            result.graph.stats.is_connected,
            "verified graph must be connected after bridge recovery"
        );
        assert!(
            result.report.summary.mean_reprojection_error_px < 3.0,
            "reprojection must stay bounded, got {:.3} px",
            result.report.summary.mean_reprojection_error_px
        );
        // Cross-row pairs (0-3 and 2-5 straddle the two rows) must be among
        // the accepted edges — without them the rows cannot connect.
        let cross_row_accepted: Vec<(u32, u32, u32)> = result
            .match_results
            .iter()
            .filter(|r| r.is_valid() && r.pair.j >= 3 && r.pair.i < 3)
            .map(|r| (r.pair.i, r.pair.j, r.num_inliers))
            .collect();
        assert!(
            !cross_row_accepted.is_empty(),
            "at least one cross-row pair must be verified, got {cross_row_accepted:?}"
        );
        // Known arrangement (generator truth): gauge-invariant checks
        // relative to camera 0 (the BA root pinned at identity).
        let rel = |i: usize| -> (f64, f64) {
            let (y0, p0) = yaw_pitch(&result.cameras[0].rotation);
            let (y, p) = yaw_pitch(&result.cameras[i].rotation);
            (y - y0, p - p0)
        };
        let gt_rel: [(f64, f64); 6] = [
            (0.0, 0.0),
            (15.0, 0.0),
            (30.0, 0.0),
            (0.0, 24.0),
            (15.0, 24.0),
            (30.0, 24.0),
        ];
        for (i, (gt_yaw, gt_pitch)) in gt_rel.iter().enumerate() {
            let (yaw, pitch) = rel(i);
            assert!(
                (yaw - gt_yaw).abs() < 2.0,
                "cam {i} relative yaw {yaw:.2} must match ground truth {gt_yaw} +/- 2 deg"
            );
            assert!(
                (pitch - gt_pitch).abs() < 2.0,
                "cam {i} relative pitch {pitch:.2} must match ground truth {gt_pitch} +/- 2 deg"
            );
        }
    }

    /// The 2x4 variant: longer rows (4 columns) at a different row overlap
    /// (~43% of frame height vs ~32%). Must also align, connect, and land
    /// on the known arrangement (yaw steps 12 deg, row pitch gap 20 deg).
    #[test]
    fn multirow_2x4_fixture_recovers_cross_rows_and_known_arrangement() {
        let result = multirow_align("synthetic-photo-multirow-2x4", 8);
        assert!(
            result.success,
            "multirow-2x4 fixture must align (pairs matched: {}, reproj {:.3})",
            result.report.summary.num_pairs_matched,
            result.report.summary.mean_reprojection_error_px
        );
        assert!(result.graph.stats.is_connected);
        assert!(result.report.summary.mean_reprojection_error_px < 3.0);
        let cross_row_accepted: Vec<(u32, u32, u32)> = result
            .match_results
            .iter()
            .filter(|r| r.is_valid() && r.pair.j >= 4 && r.pair.i < 4)
            .map(|r| (r.pair.i, r.pair.j, r.num_inliers))
            .collect();
        assert!(
            !cross_row_accepted.is_empty(),
            "at least one cross-row pair must be verified, got {cross_row_accepted:?}"
        );
        let rel = |i: usize| -> (f64, f64) {
            let (y0, p0) = yaw_pitch(&result.cameras[0].rotation);
            let (y, p) = yaw_pitch(&result.cameras[i].rotation);
            (y - y0, p - p0)
        };
        let gt_rel: [(f64, f64); 8] = [
            (0.0, 0.0),
            (12.0, 0.0),
            (24.0, 0.0),
            (36.0, 0.0),
            (0.0, 20.0),
            (12.0, 20.0),
            (24.0, 20.0),
            (36.0, 20.0),
        ];
        for (i, (gt_yaw, gt_pitch)) in gt_rel.iter().enumerate() {
            let (yaw, pitch) = rel(i);
            assert!(
                (yaw - gt_yaw).abs() < 2.0,
                "cam {i} relative yaw {yaw:.2} must match ground truth {gt_yaw} +/- 2 deg"
            );
            assert!(
                (pitch - gt_pitch).abs() < 2.0,
                "cam {i} relative pitch {pitch:.2} must match ground truth {gt_pitch} +/- 2 deg"
            );
        }
    }
}

/// Fisheye input-lens fixture (circular fisheye): the
/// equidistant renders must be matchable by the real detector, and the
/// project-level solve THROUGH the equidistant model (lens groups applied to
/// the observations, Kabsch bearings via the ADR-0011 y-up boundary) must
/// land sub-pixel. Pins the end-to-end wiring: fixture generator (same
/// `bearing_from_pixel_fisheye` convention) -> lens groups
/// (`set_lens_group_model`) -> BA dispatch -> solved cameras that carry the
/// fisheye lens into the render warp.
#[cfg(test)]
mod fisheye_fixture_tests {
    use super::*;
    use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig, FeatureDetector};
    use aurastitch_core::control_points::{ControlPoint, ControlPoints, ControlPointsV1};
    use aurastitch_core::lens::{LensGroup, LensModelKind};

    fn render_fisheye_shots(dir: &Path) -> Vec<std::path::PathBuf> {
        let spec = fisheye_spec();
        let mut paths = Vec::new();
        for i in 0..spec.shots.len() {
            let p = dir.join(format!("fisheye-{i:02}.png"));
            image::DynamicImage::ImageRgb8(render_shot(&spec, i))
                .save_with_format(&p, image::ImageFormat::Png)
                .expect("write fisheye fixture image");
            paths.push(p);
        }
        paths
    }

    fn orb_pipeline() -> AlignmentPipeline {
        let mut config = AlignmentPipelineConfig::default();
        config.feature_config.detector = FeatureDetector::OrbRust;
        config.generate_debug_artifacts = false;
        AlignmentPipeline::new(config)
    }

    fn fisheye_lens_group(w: u32, h: u32) -> LensGroup {
        let mut group = LensGroup {
            id: "lg0".to_string(),
            kind: LensModelKind::PinholeRadtan,
            params: LensParams::from_image_size_default(w, h),
            locks: Default::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };
        aurastitch_project::lens_db::set_lens_group_model(
            &mut group,
            LensModelKind::FisheyeEquidistant,
            FisheyeCircleParams {
                format: aurastitch_core::lens::FisheyeFormat::Circular,
                fov_deg: 180.0,
                fisheye_factor: 0.0,
            },
            Some((w, h)),
        );
        group
    }

    fn build_fisheye_project(
        dir: &Path,
        spec: &SyntheticSceneSpec,
        result: &aurastitch_core::alignment::AlignmentResult,
    ) -> aurastitch_project::AuraProjectV1 {
        let images: Vec<aurastitch_project::ProjectImageV1> = (0..spec.shots.len())
            .map(|i| aurastitch_project::ProjectImageV1 {
                id: i as u32,
                image: aurastitch_project::ImageRef {
                    path: dir.join(format!("fisheye-{i:02}.png")),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: None,
                camera_metadata_override: None,
                lens_group_id: Some("lg0".to_string()),
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
                unplaced: None,
            })
            .collect();
        let mut project = aurastitch_project::fixture_project(images);
        project.lens_groups = vec![fisheye_lens_group(spec.width, spec.height)];
        // Control points from the alignment (run_align parity: pixel-space
        // matches are model-independent; the model matters at the solve).
        let cps: Vec<ControlPoint> = result
            .control_points
            .iter()
            .enumerate()
            .map(|(i, cp)| ControlPoint {
                id: Some(format!("auto_{i}")),
                image_i: cp.image_i,
                image_j: cp.image_j,
                point_i: [cp.x_i as f64, cp.y_i as f64],
                point_j: [cp.x_j as f64, cp.y_j as f64],
                enabled: Some(true),
                weight: Some(1.0),
            })
            .collect();
        assert!(
            cps.len() >= 8,
            "fisheye fixture must produce control points, got {}",
            cps.len()
        );
        project.control_points = Some(ControlPoints::V1(ControlPointsV1 {
            version: 1,
            points: cps,
        }));
        project
    }

    #[test]
    fn fisheye_fixture_is_matchable_by_orb() {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = render_fisheye_shots(tmp.path());
        let images: Vec<image::DynamicImage> =
            paths.iter().map(|p| image::open(p).unwrap()).collect();
        let result = orb_pipeline()
            .align_images(&images, None)
            .expect("alignment runs");
        assert!(
            result.success,
            "fisheye fixture must align (pairs matched: {})",
            result.report.summary.num_pairs_matched
        );
    }

    #[test]
    fn fisheye_fixture_solves_sub_pixel_through_the_equidistant_model() {
        let spec = fisheye_spec();
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = render_fisheye_shots(tmp.path());
        let images: Vec<image::DynamicImage> =
            paths.iter().map(|p| image::open(p).unwrap()).collect();
        let result = orb_pipeline()
            .align_images(&images, None)
            .expect("alignment runs");
        assert!(result.success, "fisheye fixture must align before solving");

        let project = build_fisheye_project(tmp.path(), &spec, &result);
        let proj_path = tmp.path().join("fisheye.aurastitch.json");
        project.save_json(&proj_path).expect("save fisheye project");

        let mut pipeline = aurastitch_pipeline::Pipeline::new(tmp.path().join(".aurastitch-cache"));
        pipeline.set_gpu_enabled(false);
        let artifacts = pipeline
            .compute_alignment_artifacts(
                &proj_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .expect("pipeline BA runs");

        // Sub-pixel: the equidistant solve must reproduce the fixture
        // geometry the generator rendered through the same model.
        assert!(
            artifacts.ba.mean_reprojection_error < 1.0,
            "fisheye solve must be sub-pixel, got {} px",
            artifacts.ba.mean_reprojection_error
        );
        // Every solved camera carries the fisheye lens (the render warp
        // dispatches sampling on the pose lens kind).
        for cam in &artifacts.ba.cameras {
            let lens = cam
                .lens
                .as_ref()
                .unwrap_or_else(|| panic!("solved camera missing lens params"));
            assert_eq!(lens.kind, LensModelKind::FisheyeEquidistant);
            assert_eq!(
                lens.fisheye.format,
                aurastitch_core::lens::FisheyeFormat::Circular
            );
        }
        // The fixture truth is yaws -14/0/+14deg; the solved yaw SPAN must
        // recover ~28deg (gauge-invariant: rotation-only BA keeps a global
        // yaw freedom). Yaw from the y-up rotation matrix, atan2(R02, R00).
        let yaw_deg = |r: &[[f64; 3]; 3]| r[0][2].atan2(r[0][0]).to_degrees();
        let y0 = yaw_deg(&artifacts.ba.cameras[0].rotation);
        let y2 = yaw_deg(&artifacts.ba.cameras[2].rotation);
        let mut span = (y2 - y0).abs();
        if span > 180.0 {
            span = 360.0 - span;
        }
        assert!(
            (span - 28.0).abs() < 1.0,
            "solved yaw span {}deg must approximate the 28deg fixture truth",
            span
        );
    }
}
