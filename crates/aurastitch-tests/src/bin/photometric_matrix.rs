//! Photometric capture matrix.
//!
//! Builds a synthetic 3-image panorama with KNOWN ground truth (a
//! direction-defined radiance field), simulates capture with controlled
//! radiometric distortions (exposure, white-balance cast, vignetting,
//! scene-linear clipping, bit depth), runs the real pipeline
//! (`stitch_preview`, Noop BA via an injected camera solution), and compares
//! the rendered output against a TRUTH render of the same geometry through
//! the same pipeline. Because both renders share cameras, framing, blend and
//! output encoding, pixel differences isolate the photometric stages.
//!
//! Modes (one process each; the driver spawns workers per cell so per-cell
//! peak RSS can be sampled externally):
//!
//! ```text
//! cargo run -p aurastitch-tests --release --bin photometric_matrix -- \
//!     --out photometric_matrix
//!   (driver: runs every matrix cell, writes matrix.json + per-cell JSON/PNG)
//!
//!   --cell <name>            run one cell (worker; used by the driver)
//!   --emor-scaling           EMoR dense-Jacobian scaling sweep (time + RSS)
//!   --saturation-analysis    scene-linear clip / saturation-threshold quantification
//!   --wb-packet              5500 K product-packet renders
//!   --list                   print cell names
//! ```
//!
//! Every mode writes structured JSON plus
//! representative PNGs into the `--out` directory; nothing else is written.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use aurastitch_core::photometric::exposure::ExposureCompensator as _;
use aurastitch_core::types::{CameraPose, Projection};
use aurastitch_project::AuraProjectV1;
use image::GenericImageView as _;

const IMG_W: u32 = 640;
const IMG_H: u32 = 512;
const FOCAL: f64 = 1505.0; // HFOV = 2*atan(320/1505) ≈ 24.0°
const YAW_STEP_DEG: f64 = 15.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceDepth {
    /// 8-bit sRGB-encoded PNG (the default consumer path).
    U8Srgb,
    /// 16-bit sRGB-encoded PNG.
    U16Srgb,
    /// 16-bit LINEAR PNG (RAW-like file-normalized values; pairs with
    /// `input_assume = "linear"`).
    U16Linear,
    /// 32-bit float linear TIFF (RAW-like post-WB scene-linear decode).
    F32Linear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VigMode {
    Off,
    Estimate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SceneFlavor {
    Standard,
    WithBrightPatch,
}

struct CellConfig {
    name: &'static str,
    group: &'static str,
    depth: SourceDepth,
    /// Per-image linear capture exposure multipliers (image 0 = gauge).
    exposures: [f64; 3],
    /// Kelvin whose `kelvin_to_rgb_gains` reciprocal is baked into the
    /// capture as a global color cast (`None` = neutral capture).
    cast_kelvin: Option<u32>,
    /// Capture vignetting log-polynomial coefficients
    /// (multiplier = exp(b1 r² + b2 r⁴ + b3 r⁶); negative = darkening).
    vignetting_capture: Option<[f64; 3]>,
    vignetting_mode: VigMode,
    user_wb_kelvin: u32,
    per_image_override: Option<(u32, [f32; 3])>,
    response: &'static str,
    input_assume: &'static str,
    /// Per-channel sensor white levels for float sources (post-WB clip points).
    /// `None` = unclipped float.
    sensor_whites: Option<[f64; 3]>,
    /// Optional camera translations + the render/sampler plane axis.
    translated: Option<([f64; 3], &'static str)>,
    scene: SceneFlavor,
}

fn cells() -> Vec<CellConfig> {
    let default_exposures = [1.0, 1.26, 0.79];
    vec![
        // --- Group A: bit depth + scene-linear clipping -------------------
        CellConfig {
            name: "u8_srgb_baseline",
            group: "bitdepth",
            depth: SourceDepth::U8Srgb,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        CellConfig {
            name: "u16_srgb",
            group: "bitdepth",
            depth: SourceDepth::U16Srgb,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        CellConfig {
            name: "f32_linear_raw",
            group: "bitdepth",
            depth: SourceDepth::F32Linear,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "linear",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        CellConfig {
            name: "f32_clip_raw",
            group: "bitdepth",
            depth: SourceDepth::F32Linear,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "linear",
            // RAW scenario: post-WB sensor whites at daylight-K
            // levels (red clips highest). The default 0.999 saturation
            // threshold over-excludes the valid bright band.
            sensor_whites: Some([2.0, 1.0, 1.5]),
            translated: None,
            scene: SceneFlavor::WithBrightPatch,
        },
        CellConfig {
            name: "u8_srgb_clip",
            group: "bitdepth",
            depth: SourceDepth::U8Srgb,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::WithBrightPatch,
        },
        // --- Group B: white balance ---------------------------------------
        CellConfig {
            name: "cast8000_user_wb",
            group: "whitebalance",
            depth: SourceDepth::U8Srgb,
            exposures: default_exposures,
            cast_kelvin: Some(8000),
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 8000,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        CellConfig {
            name: "cast8000_default_wb",
            group: "whitebalance",
            depth: SourceDepth::U8Srgb,
            exposures: default_exposures,
            cast_kelvin: Some(8000),
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        CellConfig {
            name: "override_replaces_solved",
            group: "whitebalance",
            depth: SourceDepth::U8Srgb,
            exposures: [1.0, 1.0, 1.0],
            cast_kelvin: None,
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: Some((1, [1.3, 1.3, 1.3])),
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        // --- Group C: EMoR -------------------------------------------------
        CellConfig {
            name: "emor_u16_recovery",
            group: "emor",
            depth: SourceDepth::U16Linear,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "emor",
            input_assume: "linear",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        CellConfig {
            name: "emor_cast_override",
            group: "emor",
            depth: SourceDepth::U16Linear,
            exposures: default_exposures,
            cast_kelvin: Some(8000),
            vignetting_capture: None,
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 8000,
            per_image_override: Some((0, [2.0, 2.0, 2.0])),
            response: "emor",
            input_assume: "linear",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        // --- Group D: vignetting -------------------------------------------
        CellConfig {
            name: "vignette_estimate_recovery",
            group: "vignetting",
            depth: SourceDepth::U8Srgb,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: Some([-0.8, -0.2, 0.0]),
            vignetting_mode: VigMode::Estimate,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        CellConfig {
            name: "vignette_off_artifact",
            group: "vignetting",
            depth: SourceDepth::U8Srgb,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: Some([-0.8, -0.2, 0.0]),
            vignetting_mode: VigMode::Off,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: None,
            scene: SceneFlavor::Standard,
        },
        // --- Group E: viewpoint / translated cameras -----------------------
        CellConfig {
            name: "viewpoint_translated_y",
            group: "viewpoint",
            depth: SourceDepth::U8Srgb,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: Some([-0.8, -0.2, 0.0]),
            vignetting_mode: VigMode::Estimate,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: Some(([0.0, 0.06, 0.0], "y")),
            scene: SceneFlavor::Standard,
        },
        CellConfig {
            name: "viewpoint_translated_y_large",
            group: "viewpoint",
            depth: SourceDepth::U8Srgb,
            exposures: default_exposures,
            cast_kelvin: None,
            vignetting_capture: Some([-0.8, -0.2, 0.0]),
            vignetting_mode: VigMode::Estimate,
            user_wb_kelvin: 5500,
            per_image_override: None,
            response: "srgb",
            input_assume: "srgb",
            sensor_whites: None,
            translated: Some(([0.0, 0.30, 0.0], "y")),
            scene: SceneFlavor::Standard,
        },
    ]
}

// ---------------------------------------------------------------------------
// Synthetic scene + capture simulation
// ---------------------------------------------------------------------------

/// World radiance as a function of direction. Patches are placed in the
/// sole-coverage bands of the three cameras so per-image effects can be
/// attributed:
/// - flat0 (0.35): yaw -10..-2  (sole image 0)
/// - flat1 (0.30): yaw  13..17  (sole image 1)
/// - gradient (0.55..0.90): yaw 32..42 (sole image 2)
/// - bright (1.8, WithBrightPatch only): yaw 30..34
/// - colored [0.42, 0.18, 0.08]: yaw 6..10 pitch 4..10 (image 0/1 overlap)
/// - base 0.18 elsewhere
///
/// The `flavor` parameter only switches the bright patch; the truth render
/// of a cell always uses the SAME flavor so the comparison is consistent.
fn scene_radiance(dir: &nalgebra::Vector3<f64>, flavor: SceneFlavor) -> [f64; 3] {
    let d = dir.normalize();
    let yaw = d.x.atan2(d.z).to_degrees();
    let pitch = d.y.clamp(-1.0, 1.0).asin().to_degrees();

    let in_rect =
        |y0: f64, y1: f64, p0: f64, p1: f64| yaw >= y0 && yaw <= y1 && pitch >= p0 && pitch <= p1;

    if flavor == SceneFlavor::WithBrightPatch && in_rect(30.0, 34.0, -6.0, 6.0) {
        return [1.8, 1.8, 1.8];
    }
    if in_rect(-10.0, -2.0, -8.0, 8.0) {
        return [0.35, 0.35, 0.35];
    }
    if in_rect(13.0, 17.0, -8.0, 8.0) {
        return [0.30, 0.30, 0.30];
    }
    if in_rect(32.0, 42.0, -8.0, 8.0) {
        let t = (yaw - 32.0) / 10.0;
        let v = 0.55 + 0.35 * t;
        return [v, v, v];
    }
    if in_rect(6.0, 10.0, 4.0, 10.0) {
        return [0.42, 0.18, 0.08];
    }
    [0.18, 0.18, 0.18]
}

fn yaw_camera(yaw_deg: f64, translation: Option<[f64; 3]>) -> CameraPose {
    let (s, c) = yaw_deg.to_radians().sin_cos();
    CameraPose {
        rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
        focal_length_px: FOCAL,
        lens: None,
        ca: None,
        translation,
    }
}

fn cameras_for(cfg: &CellConfig) -> Vec<CameraPose> {
    let translation = cfg.translated.map(|(t, _)| t);
    (0..3)
        .map(|i| yaw_camera(i as f64 * YAW_STEP_DEG, translation))
        .collect()
}

struct CaptureParams {
    exposures: [f64; 3],
    cast_gains: [f64; 3],
    vignetting: Option<[f64; 3]>,
    sensor_whites: Option<[f64; 3]>,
}

fn neutral_capture() -> CaptureParams {
    CaptureParams {
        exposures: [1.0, 1.0, 1.0],
        cast_gains: [1.0, 1.0, 1.0],
        vignetting: None,
        sensor_whites: None,
    }
}

fn cell_capture(cfg: &CellConfig) -> CaptureParams {
    let cast_gains = match cfg.cast_kelvin {
        Some(k) => {
            let g = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(k, 0.0);
            // Cast = 1/g(K) elementwise: setting wb_kelvin = K inverts it
            // exactly (kelvin_to_rgb_gains(K) * (1/g(K)) = identity).
            [1.0 / g[0] as f64, 1.0 / g[1] as f64, 1.0 / g[2] as f64]
        }
        None => [1.0, 1.0, 1.0],
    };
    CaptureParams {
        exposures: cfg.exposures,
        cast_gains,
        vignetting: cfg.vignetting_capture,
        sensor_whites: cfg.sensor_whites,
    }
}

/// Write the three source images for `capture` into `dir` and return the
/// paths. Encode policy per `depth`.
fn write_sources(
    dir: &Path,
    depth: SourceDepth,
    capture: &CaptureParams,
) -> anyhow::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let cams = (0..3)
        .map(|i| yaw_camera(i as f64 * YAW_STEP_DEG, None))
        .collect::<Vec<_>>();
    let mut paths = Vec::new();
    for (i, cam) in cams.iter().enumerate() {
        let mut img = image::RgbImage::new(IMG_W, IMG_H);
        let mut img16 = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::new(IMG_W, IMG_H);
        let mut imgf = image::Rgb32FImage::new(IMG_W, IMG_H);
        for y in 0..IMG_H {
            for x in 0..IMG_W {
                // bearing_from_pixel is camera-LOCAL; the world direction
                // needs the camera rotation applied (same convention as the
                // photometric samplers).
                let bear = aurastitch_core::render::bearing_from_pixel(
                    cam, IMG_W, IMG_H, x as f64, y as f64,
                )
                .map_err(|e| anyhow::anyhow!("bearing: {e}"))?;
                let rot = aurastitch_core::render::camera_rotation_matrix(cam);
                let dir = rot * bear;
                let lin = scene_radiance(&dir, SceneFlavor::Standard);
                let mut out = [0.0f64; 3];
                for c in 0..3 {
                    let mut v = capture.exposures[i] * capture.cast_gains[c] * lin[c];
                    if let Some([b1, b2, b3]) = capture.vignetting {
                        let r = aurastitch_core::photometric::vignetting::radius_norm_for_pixel(
                            cam, IMG_W, IMG_H, x as f64, y as f64,
                        );
                        let r2 = r * r;
                        v *= (b1 * r2 + b2 * r2 * r2 + b3 * r2 * r2 * r2).exp();
                    }
                    if let Some(w) = capture.sensor_whites {
                        v = v.min(w[c]);
                    }
                    out[c] = v;
                }
                let (r, g, b) = (out[0] as f32, out[1] as f32, out[2] as f32);
                match depth {
                    SourceDepth::U8Srgb => {
                        img.put_pixel(
                            x,
                            y,
                            image::Rgb([
                                aurastitch_core::color::transfer::linear_f32_to_srgb_u8(r),
                                aurastitch_core::color::transfer::linear_f32_to_srgb_u8(g),
                                aurastitch_core::color::transfer::linear_f32_to_srgb_u8(b),
                            ]),
                        );
                    }
                    SourceDepth::U16Srgb => {
                        img16.put_pixel(
                            x,
                            y,
                            image::Rgb([
                                aurastitch_core::color::transfer::linear_f32_to_srgb_u16(r),
                                aurastitch_core::color::transfer::linear_f32_to_srgb_u16(g),
                                aurastitch_core::color::transfer::linear_f32_to_srgb_u16(b),
                            ]),
                        );
                    }
                    SourceDepth::U16Linear => {
                        let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
                        img16.put_pixel(x, y, image::Rgb([q(r), q(g), q(b)]));
                    }
                    SourceDepth::F32Linear => {
                        imgf.put_pixel(x, y, image::Rgb([r, g, b]));
                    }
                }
            }
        }
        let (ext, dynimg) = match depth {
            SourceDepth::U8Srgb => ("png", image::DynamicImage::ImageRgb8(img)),
            SourceDepth::U16Srgb | SourceDepth::U16Linear => {
                ("png", image::DynamicImage::ImageRgb16(img16))
            }
            SourceDepth::F32Linear => ("tif", image::DynamicImage::ImageRgb32F(imgf)),
        };
        let path = dir.join(format!("src{i}.{ext}"));
        dynimg.save_with_format(
            &path,
            if ext == "png" {
                image::ImageFormat::Png
            } else {
                image::ImageFormat::Tiff
            },
        )?;
        paths.push(path);
    }
    Ok(paths)
}

// ---------------------------------------------------------------------------
// Project construction
// ---------------------------------------------------------------------------

fn project_image(
    path: &Path,
    id: u32,
    project_dir: &Path,
) -> anyhow::Result<aurastitch_project::ProjectImageV1> {
    // Materialize content hashes FIRST (AGENTS.md ordering): the injected
    // camera solution's inputs hash covers the recorded content hashes.
    let digest = aurastitch_project::compute_image_hash_v2(path)?;
    let meta = std::fs::metadata(path)?;
    let mtime = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    let mut img = aurastitch_project::ImageRef {
        path: path.strip_prefix(project_dir).unwrap_or(path).to_path_buf(),
        content_hash: None,
        hash_algorithm: "sha256-first-1mb".into(),
        hash_mtime: None,
        hash_size: None,
    };
    aurastitch_project::record_image_hash_v2(&mut img, digest, mtime, Some(meta.len()));
    Ok(aurastitch_project::ProjectImageV1 {
        id,
        image: img,
        exif: None,
        source_metadata: None,
        camera_metadata_override: None,
        lens_group_id: None,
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
    })
}

/// Identity control points between adjacent pairs (computed exactly from the
/// capture cameras). Unused while the injected camera solution matches; kept
/// so the project is well-formed if a re-solve is ever forced.
fn identity_control_points(cams: &[CameraPose]) -> aurastitch_core::control_points::ControlPoints {
    let mut points = Vec::new();
    let mut cp_idx = 0usize;
    for k in 1..cams.len() {
        let i = k - 1;
        let rot_k = aurastitch_core::render::camera_rotation_matrix(&cams[k]);
        for sy in [0.3f64, 0.5, 0.7] {
            for sx in [0.3f64, 0.55, 0.8] {
                let x = sx * (IMG_W - 1) as f64;
                let y = sy * (IMG_H - 1) as f64;
                let Ok(dir) =
                    aurastitch_core::render::bearing_from_pixel(&cams[i], IMG_W, IMG_H, x, y)
                else {
                    continue;
                };
                if let Some((px, py)) = aurastitch_core::render::project_world_dir_to_pixel(
                    &rot_k, &cams[k], IMG_W, IMG_H, dir, "z",
                ) {
                    cp_idx += 1;
                    points.push(aurastitch_core::control_points::ControlPoint {
                        id: Some(format!("cp-{i}-{k}-{cp_idx}")),
                        image_i: i as u32,
                        image_j: k as u32,
                        point_i: [x, y],
                        point_j: [px, py],
                        enabled: Some(true),
                        weight: Some(1.0),
                    });
                }
            }
        }
    }
    aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 { version: 1, points },
    )
}

/// Build the full project for a cell (or the truth render when `capture` is
/// the neutral capture) into `project_dir`, with the injected camera
/// solution so the pipeline skips BA.
#[allow(clippy::too_many_arguments)]
fn build_project(
    project_dir: &Path,
    cfg: &CellConfig,
    capture: &CaptureParams,
    cams: &[CameraPose],
    apply_override: bool,
    wb_kelvin: u32,
) -> anyhow::Result<(AuraProjectV1, PathBuf, Vec<PathBuf>)> {
    std::fs::create_dir_all(project_dir)?;
    let srcs = write_sources(&project_dir.join("srcs"), cfg.depth, capture)?;

    let mut project: AuraProjectV1 = serde_json::from_value(serde_json::json!({
        "version": 1,
        "images": [],
    }))?;
    project.images = srcs
        .iter()
        .enumerate()
        .map(|(i, p)| project_image(p, i as u32, project_dir))
        .collect::<anyhow::Result<Vec<_>>>()?;
    project.editor.projection = Projection::Spherical;
    project.photometric.exposure_comp = "on".into();
    project.photometric.deghost = "off".into();
    project.photometric.wb_kelvin = wb_kelvin;
    project.photometric.response = cfg.response.into();
    project.output.input_assume = cfg.input_assume.into();
    if apply_override {
        if let Some((id, gains)) = cfg.per_image_override {
            project.images[id as usize].exposure_gain_rgb = Some(gains);
        }
    }

    // Vignetting estimate needs a lens group spanning all images.
    if cfg.vignetting_mode == VigMode::Estimate {
        project.lens_groups.push(aurastitch_core::lens::LensGroup {
            id: "g0".into(),
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: aurastitch_core::lens::LensParams::from_image_size_default(IMG_W, IMG_H),
            locks: Default::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        });
        project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
            vignetting: "estimate".into(),
            ..Default::default()
        });
    }
    if let Some((_, axis)) = cfg.translated {
        let mut opt = project.optimize.take().unwrap_or_default();
        opt.viewpoint_plane_axis = axis.into();
        project.optimize = Some(opt);
    }

    project.control_points = Some(identity_control_points(cams));

    // Inject the exact camera solution (rotations + optional translations;
    // the render honors them and the inputs hash covers the hashes recorded
    // above).
    project.camera_solution =
        aurastitch_project::build_camera_solution(&project, cams, "p6-matrix-fixture", 0.0);

    let path = project_dir.join("project.json");
    project.save_json(&path)?;
    Ok((project, path, srcs))
}

// ---------------------------------------------------------------------------
// Truth + metrics
// ---------------------------------------------------------------------------

fn decode_png_linear(png: &[u8]) -> anyhow::Result<(u32, u32, Vec<[f64; 3]>)> {
    let img = image::load_from_memory(png)?;
    let (w, h) = (img.width(), img.height());
    let mut out = Vec::with_capacity((w * h) as usize);
    for p in img.to_rgba8().pixels() {
        let c = p.0;
        out.push([
            aurastitch_core::color::transfer::srgb_u8_to_linear_f32(c[0]) as f64,
            aurastitch_core::color::transfer::srgb_u8_to_linear_f32(c[1]) as f64,
            aurastitch_core::color::transfer::srgb_u8_to_linear_f32(c[2]) as f64,
        ]);
    }
    Ok((w, h, out))
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let idx = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

/// Binary erosion with a square structuring element (radius `r`) on a
/// row-major boolean mask.
fn erode(mask: &[bool], w: u32, h: u32, r: u32) -> Vec<bool> {
    let (w, h) = (w as usize, h as usize);
    let mut out = vec![false; mask.len()];
    let ri = r as i64;
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let mut ok = true;
            'outer: for dy in -ri..=ri {
                for dx in -ri..=ri {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0
                        || ny < 0
                        || nx >= w as i64
                        || ny >= h as i64
                        || !mask[(ny as usize) * w + nx as usize]
                    {
                        ok = false;
                        break 'outer;
                    }
                }
            }
            out[y as usize * w + x as usize] = ok;
        }
    }
    out
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct RegionStats {
    region: String,
    count: u64,
    median_abs_err: Option<f64>,
    p95_abs_err: Option<f64>,
    max_abs_err: Option<f64>,
    median_signed_err: Option<f64>,
}

/// Compare cell vs truth output on truth-value-defined regions. Both are
/// decoded sRGB-8 PNGs of identical size (same cameras + framing). Also
/// returns a 8x-scaled |Δ| error map for the evidence directory.
#[allow(clippy::too_many_arguments)]
fn compare_outputs(
    truth: &[[f64; 3]],
    cell: &[[f64; 3]],
    w: u32,
    h: u32,
    scene_ref: [f64; 3],
    g_truth: [f64; 3],
    normalize_gauge: bool,
    flat0_expected_factor: f64,
) -> anyhow::Result<(Vec<RegionStats>, image::GrayImage, f64)> {
    let n = (w * h) as usize;
    anyhow::ensure!(truth.len() == n && cell.len() == n, "output size mismatch");

    // Expected cell value per pixel: the truth render shows
    // g_truth . L_scene, the cell should show scene_ref . L_scene (with
    // scene_ref = g(K_cell) . capture_cast). The expected cell value is
    // therefore truth * scene_ref/g_truth, and region masks select on the
    // EXPECTED values so every cell shares the same scene regions.
    let ratio = [
        scene_ref[0] / g_truth[0],
        scene_ref[1] / g_truth[1],
        scene_ref[2] / g_truth[2],
    ];
    let g = scene_ref;
    let near = |v: f64, t: f64, tol: f64| (v - t).abs() <= tol;

    let mut flat0 = vec![false; n];
    let mut flat1 = vec![false; n];
    let mut grad = vec![false; n];
    let mut errmap = image::GrayImage::new(w, h);
    let mut abs_luma_err = vec![0.0f64; n];
    for i in 0..n {
        let t = truth[i];
        let expected = [t[0] * ratio[0], t[1] * ratio[1], t[2] * ratio[2]];
        let c = cell[i];
        let mut sum = 0.0f64;
        for ch in 0..3 {
            sum += (c[ch] - expected[ch]).abs();
        }
        abs_luma_err[i] = sum / 3.0;
        let v = (255.0 * (abs_luma_err[i] * 8.0).clamp(0.0, 1.0)).round() as u8;
        errmap.put_pixel((i as u32) % w, (i as u32) / w, image::Luma([v]));

        let is_flat0 = (0..3).all(|ch| near(expected[ch], 0.35 * g[ch], 0.03));
        let is_flat1 = (0..3).all(|ch| near(expected[ch], 0.30 * g[ch], 0.03));
        let is_grad = expected[0] >= 0.53 * g[0] - 0.02
            && expected[0] <= 0.92 * g[0] + 0.02
            && (0..3).all(|ch| {
                near(
                    expected[ch] / expected[0].max(1e-9),
                    g[ch] / g[0].max(1e-9),
                    0.15,
                )
            });
        flat0[i] = is_flat0;
        flat1[i] = is_flat1;
        grad[i] = is_grad && !is_flat0 && !is_flat1;
    }

    let r = 6u32;

    // Gauge diagnostic (and normalization for the EMoR cells): the fitted
    // response curve carries a gauge freedom (response amplitude vs common
    // exposure scale, anchored by the mean-curve prior), so an EMoR render's
    // ABSOLUTE level differs from the fixed-decode path while staying
    // relatively consistent. Measure the cell/truth luma ratio over the
    // eroded flat0 region (divided by any expected override factor there);
    // when `normalize_gauge` the cell is divided by it before the region
    // stats, isolating shape errors from the gauge.
    let mut ratios: Vec<f64> = {
        let eroded = erode(&flat0, w, h, r);
        eroded
            .iter()
            .zip(cell.iter().zip(truth.iter()))
            .filter(|(m, _)| **m)
            .map(|(_, (c, t))| {
                let cl: f64 = c.iter().sum::<f64>() / 3.0;
                let el: f64 = (t[0] * ratio[0] + t[1] * ratio[1] + t[2] * ratio[2]) / 3.0;
                if el > 1e-6 {
                    cl / el
                } else {
                    f64::NAN
                }
            })
            .filter(|v| v.is_finite())
            .collect()
    };
    ratios.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut gauge_ratio = percentile(&ratios, 0.5) / flat0_expected_factor;
    if !gauge_ratio.is_finite() || gauge_ratio <= 0.0 {
        gauge_ratio = 1.0;
    }
    let cell: Vec<[f64; 3]> = if normalize_gauge {
        cell.iter()
            .map(|p| [p[0] / gauge_ratio, p[1] / gauge_ratio, p[2] / gauge_ratio])
            .collect()
    } else {
        cell.to_vec()
    };

    let regions = [
        ("flat0_img0_sole", flat0),
        ("flat1_img1_sole", flat1),
        ("gradient_img2_sole", grad),
    ];
    let mut stats = Vec::new();
    for (name, mask) in regions {
        let eroded = erode(&mask, w, h, r);
        let mut errs: Vec<f64> = eroded
            .iter()
            .zip(abs_luma_err.iter())
            .filter(|(m, _)| **m)
            .map(|(_, e)| *e)
            .collect();
        errs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let count = errs.len() as u64;
        let (median, p95, max, signed_median) = if errs.is_empty() {
            (f64::NAN, f64::NAN, f64::NAN, f64::NAN)
        } else {
            let median = percentile(&errs, 0.5);
            let mut signed: Vec<f64> = eroded
                .iter()
                .zip(cell.iter().zip(truth.iter()))
                .filter(|(m, _)| **m)
                .map(|(_, (c, t))| {
                    let cl: f64 = c.iter().sum::<f64>() / 3.0;
                    let el: f64 = (t[0] * ratio[0] + t[1] * ratio[1] + t[2] * ratio[2]) / 3.0;
                    cl - el
                })
                .collect();
            signed.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            (
                median,
                percentile(&errs, 0.95),
                *errs.last().unwrap(),
                percentile(&signed, 0.5),
            )
        };
        stats.push(RegionStats {
            region: name.to_string(),
            count,
            median_abs_err: if count > 0 { Some(median) } else { None },
            p95_abs_err: if count > 0 { Some(p95) } else { None },
            max_abs_err: if count > 0 { Some(max) } else { None },
            median_signed_err: if count > 0 { Some(signed_median) } else { None },
        });
    }
    Ok((stats, errmap, gauge_ratio))
}

// ---------------------------------------------------------------------------
// Cell execution
// ---------------------------------------------------------------------------

#[derive(serde::Serialize, serde::Deserialize)]
struct CellReport {
    name: String,
    group: String,
    config: serde_json::Value,
    solved_gains: Vec<[f32; 3]>,
    expected_gains: Vec<[f64; 3]>,
    gain_log_err: Vec<f64>,
    regions: Vec<RegionStats>,
    wall_ms: u64,
    peak_rss_bytes: Option<u64>,
    computed: BTreeMap<String, u64>,
    reused: BTreeMap<String, u64>,
    warnings: Vec<String>,
    vignetting_report: serde_json::Value,
    gauge_ratio: f64,
}

fn run_cell(out_dir: &Path, cfg: &CellConfig) -> anyhow::Result<CellReport> {
    let t0 = Instant::now();
    let cell_dir = out_dir.join(format!("cell_{}", cfg.name));
    std::fs::create_dir_all(&cell_dir)?;

    let cams = cameras_for(cfg);
    // Truth render: neutral capture through the identical pipeline.
    let truth_dir = cell_dir.join("truth_proj");
    // Truth render: neutral capture, fixed 5500 K matrix reference WB.
    let (truth_project, truth_path, _) =
        build_project(&truth_dir, cfg, &neutral_capture(), &cams, false, 5500)?;
    // Cell render: distorted capture.
    let proj_dir = cell_dir.join("cell_proj");
    let (project, project_path, src_paths) = build_project(
        &proj_dir,
        cfg,
        &cell_capture(cfg),
        &cams,
        true,
        cfg.user_wb_kelvin,
    )?;

    let cache = cell_dir.join("cache");
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache);
    let truth_res = pipeline.stitch_preview(
        &truth_path,
        &truth_project,
        aurastitch_core::ba_backend::BaBackend::Noop,
    )?;
    let cell_res = pipeline.stitch_preview(
        &project_path,
        &project,
        aurastitch_core::ba_backend::BaBackend::Noop,
    )?;

    std::fs::write(cell_dir.join("truth.png"), &truth_res.preview_png)?;
    std::fs::write(cell_dir.join("output.png"), &cell_res.preview_png)?;

    let (tw, th, truth_lin) = decode_png_linear(&truth_res.preview_png)?;
    let (cw, chh, cell_lin) = decode_png_linear(&cell_res.preview_png)?;
    anyhow::ensure!(
        (tw, th) == (cw, chh),
        "truth/cell output size differs: {tw}x{th} vs {cw}x{chh}"
    );

    let wb_gains =
        aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(cfg.user_wb_kelvin, 0.0);
    let flat0_expected_factor = match cfg.per_image_override {
        Some((0, g)) => (g[0] as f64 + g[1] as f64 + g[2] as f64) / 3.0,
        _ => 1.0,
    };
    // scene_ref = g(K_cell) . capture_cast: the multiplier the cell's OUTPUT
    // should carry relative to the scene radiance (exposure gauge at image 0
    // = 1 by construction).
    let g_truth = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    let cast = cell_capture(cfg).cast_gains;
    let scene_ref = [
        wb_gains[0] as f64 * cast[0],
        wb_gains[1] as f64 * cast[1],
        wb_gains[2] as f64 * cast[2],
    ];
    let (regions, errmap, gauge_ratio) = compare_outputs(
        &truth_lin,
        &cell_lin,
        tw,
        th,
        scene_ref,
        g_truth.map(f64::from),
        cfg.response == "emor",
        flat0_expected_factor,
    )?;
    errmap.save(cell_dir.join("errmap.png"))?;

    // Expected post-WB gains: solved-relative (E_0/E_i) x WB, with
    // overrides replacing the solved value wholesale (semantics).
    let g = wb_gains.map(f64::from);
    let mut expected_eff: Vec<[f64; 3]> = (0..3)
        .map(|i| {
            let base = cfg.exposures[0] / cfg.exposures[i];
            [base * g[0], base * g[1], base * g[2]]
        })
        .collect();
    if let Some((id, gains)) = cfg.per_image_override {
        for c in 0..3 {
            expected_eff[id as usize][c] = gains[c] as f64 * g[c];
        }
    }
    let gain_log_err: Vec<f64> = cell_res
        .exposure
        .gains
        .iter()
        .zip(expected_eff.iter())
        .map(|(got, want)| {
            got.gain_rgb
                .iter()
                .zip(want.iter())
                .map(|(&gv, &wv)| (gv as f64 / wv).abs().ln().abs())
                .fold(0.0f64, f64::max)
        })
        .collect();

    // Replicate the vignetting fit for reporting (same inputs the pipeline
    // used: preview cameras + solved gains).
    let mut vignetting_report = serde_json::json!(null);
    if cfg.vignetting_mode == VigMode::Estimate {
        let images: Vec<image::DynamicImage> = src_paths
            .iter()
            .map(|p| aurastitch_core::input::load_any_image(p, None, None))
            .collect::<Result<Vec<_>, _>>()?;
        let group_ids = vec!["g0".to_string(); 3];
        let empty_masks = BTreeMap::new();
        let ctx = aurastitch_core::photometric::vignetting::VignettingEstimationContext {
            images: &images,
            cameras: &cell_res.cameras,
            masks: &empty_masks,
            gains: &cell_res.exposure.gains,
            image_lens_group_ids: group_ids,
            enabled: true,
            terms: 3,
            lambda: 0.1,
            samples_per_pair: 1500,
            input_decode: if cfg.input_assume == "linear" {
                aurastitch_core::color::InputDecodePolicy::AssumeLinear
            } else {
                aurastitch_core::color::InputDecodePolicy::AssumeSRGB
            },
            viewpoint_plane_axis: cfg
                .translated
                .map(|(_, a)| a.to_string())
                .unwrap_or_else(|| "z".to_string()),
            regularization: Default::default(),
            saturation_threshold: 0.999,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        match aurastitch_core::photometric::vignetting::estimate_vignetting(&ctx) {
            Ok(res) => {
                vignetting_report = serde_json::json!({
                    "fitted": res.by_lens_group.get("g0")
                        .map(|p| [p.b1, p.b2, p.b3]),
                    "truth": cfg.vignetting_capture,
                });
            }
            Err(e) => {
                vignetting_report = serde_json::json!({"error": format!("{e}")});
            }
        }
    }

    Ok(CellReport {
        name: cfg.name.to_string(),
        group: cfg.group.to_string(),
        config: serde_json::json!({
            "depth": format!("{:?}", cfg.depth),
            "exposures": cfg.exposures,
            "cast_kelvin": cfg.cast_kelvin,
            "vignetting_capture": cfg.vignetting_capture,
            "vignetting_mode": format!("{:?}", cfg.vignetting_mode),
            "user_wb_kelvin": cfg.user_wb_kelvin,
            "per_image_override": cfg.per_image_override,
            "response": cfg.response,
            "input_assume": cfg.input_assume,
            "sensor_whites": cfg.sensor_whites,
            "translated": cfg.translated,
            "scene": format!("{:?}", cfg.scene),
        }),
        solved_gains: cell_res.exposure.gains.iter().map(|g| g.gain_rgb).collect(),
        expected_gains: expected_eff,
        gain_log_err,
        regions,
        wall_ms: t0.elapsed().as_millis() as u64,
        peak_rss_bytes: None, // filled in by the driver
        computed: cell_res.stats.computed.clone(),
        reused: cell_res.stats.reused.clone(),
        warnings: cell_res.exposure.warnings.clone(),
        vignetting_report,
        gauge_ratio,
    })
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut out_dir = PathBuf::from("photometric_matrix");
    let mut mode = String::from("driver");
    let mut cell_name = String::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => out_dir = PathBuf::from(args.next().expect("--out needs a value")),
            "--cell" => {
                mode = "cell".into();
                cell_name = args.next().expect("--cell needs a name");
            }
            "--emor-scaling" => mode = "emor-scaling".into(),
            "--saturation-analysis" => mode = "saturation".into(),
            "--wb-packet" => mode = "wb-packet".into(),
            "--list" => {
                for c in cells() {
                    println!("{}", c.name);
                }
                return Ok(());
            }
            other => anyhow::bail!("unknown arg {other}"),
        }
    }
    std::fs::create_dir_all(&out_dir)?;

    match mode.as_str() {
        "cell" => {
            let cfg = cells()
                .into_iter()
                .find(|c| c.name == cell_name)
                .ok_or_else(|| anyhow::anyhow!("unknown cell {cell_name}"))?;
            let report = run_cell(&out_dir, &cfg)?;
            std::fs::write(
                out_dir.join(format!("cell_{}.json", cfg.name)),
                serde_json::to_vec_pretty(&report)?,
            )?;
            println!("cell {} done", cfg.name);
        }
        "driver" => run_driver(&out_dir)?,
        "emor-scaling" => run_emor_scaling(&out_dir)?,
        "saturation" => run_saturation_analysis(&out_dir)?,
        "wb-packet" => run_wb_packet(&out_dir)?,
        _ => unreachable!(),
    }
    Ok(())
}

/// Resident set size of `pid` in bytes (same approach as the stress harness:
/// proc_pidinfo on macOS, /proc statm on Linux).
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
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

fn run_driver(out_dir: &Path) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let mut reports = Vec::new();
    for cfg in cells() {
        println!("=== cell {} ===", cfg.name);
        let mut child = Command::new(&exe)
            .arg("--out")
            .arg(out_dir)
            .arg("--cell")
            .arg(cfg.name)
            .spawn()?;
        let pid = child.id();
        let sampler = std::thread::spawn(move || {
            let mut peak = 0u64;
            while let Some(rss) = sample_rss_bytes(pid) {
                peak = peak.max(rss);
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            peak
        });
        let status = child.wait()?;
        let peak = sampler.join().unwrap_or(0);
        let path = out_dir.join(format!("cell_{}.json", cfg.name));
        let mut report: CellReport = serde_json::from_slice(&std::fs::read(&path)?)?;
        report.peak_rss_bytes = Some(peak);
        std::fs::write(&path, serde_json::to_vec_pretty(&report)?)?;
        if !status.success() {
            anyhow::bail!("cell {} failed with {status}", cfg.name);
        }
        reports.push(report);
    }

    let mut summary = String::from(
        "| cell | group | gain log-err img1 | flat0 med | flat1 med | grad med | wall ms | peak RSS MiB |\n\
         |---|---|---|---|---|---|---|---|\n",
    );
    for r in &reports {
        let reg = |name: &str| {
            r.regions
                .iter()
                .find(|s| s.region == name)
                .map(|s| {
                    s.median_abs_err
                        .map(|v| format!("{v:.5}"))
                        .unwrap_or_else(|| "-".into())
                })
                .unwrap_or_else(|| "-".into())
        };
        summary.push_str(&format!(
            "| {} | {} | {:.4} | {} | {} | {} | {} | {} |\n",
            r.name,
            r.group,
            r.gain_log_err.get(1).copied().unwrap_or(f64::NAN),
            reg("flat0_img0_sole"),
            reg("flat1_img1_sole"),
            reg("gradient_img2_sole"),
            r.wall_ms,
            r.peak_rss_bytes.unwrap_or(0) / (1024 * 1024),
        ));
    }
    let doc = serde_json::json!({
        "cells": reports,
        "summary_markdown": summary,
    });
    std::fs::write(
        out_dir.join("matrix.json"),
        serde_json::to_vec_pretty(&doc)?,
    )?;
    println!("{summary}");
    println!("matrix.json written to {}", out_dir.display());
    Ok(())
}

// ---------------------------------------------------------------------------
// EMoR dense-Jacobian scaling sweep (resolve item c)
// ---------------------------------------------------------------------------

/// One synthetic strip scene for the fit sweep: `n` small linear images,
/// yaw step 8°, ~45° FOV (≈ 2-3 kept neighbors per image so the pair count
/// grows ~linearly), uniform exposure (no saturation drops — the full
/// sample set survives so the dense-Jacobian size is the predicted one).
fn sweep_images(
    n: usize,
    tmp: &Path,
) -> anyhow::Result<(Vec<image::DynamicImage>, Vec<CameraPose>)> {
    let _ = tmp;
    let (w, h) = (128u32, 96u32);
    let focal = 153.0;
    let mut images = Vec::new();
    let mut cams = Vec::new();
    for i in 0..n {
        let yaw = i as f64 * 8.0;
        let (s, c) = yaw.to_radians().sin_cos();
        cams.push(CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        });
        let mut img = image::RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x as f32) / (w as f32 - 1.0);
                // A smooth ramp — mid-band values the fit can see (no
                // saturation, uniform exposure).
                let lin = 0.1 + 0.55 * t * t;
                let q = (lin.clamp(0.0, 1.0) * 255.0).round() as u8;
                img.put_pixel(x, y, image::Rgb([q, q, q]));
            }
        }
        let _ = tmp.join(format!("sweep_src_{i}.png"));
        images.push(image::DynamicImage::ImageRgb8(img));
    }
    Ok((images, cams))
}

fn run_emor_scaling(out_dir: &Path) -> anyhow::Result<()> {
    let tmp_dir = std::env::temp_dir().join(format!("p6-emor-scaling-{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir)?;
    let tmp_dir_for_cleanup = tmp_dir.clone();
    let mut rows = Vec::new();
    // 160/200 extend past the historical dense-Jacobian OOM threshold
    // (~175 images, P6 evidence) to demonstrate the sparse solver's reach.
    for &n in &[9usize, 25, 49, 100, 128, 160, 200] {
        let (images, cams) = sweep_images(n, &tmp_dir)?;
        let group_ids = vec!["g0".to_string(); n];
        let seed: Vec<aurastitch_core::photometric::exposure::ImageGain> = (0..n)
            .map(|i| {
                let base = (-(i as f64) * 0.13).exp().clamp(0.5, 2.0) as f32;
                aurastitch_core::photometric::exposure::ImageGain {
                    gain_rgb: [base, base, base],
                    enabled: true,
                    group_id: None,
                }
            })
            .collect();
        let params = aurastitch_core::photometric::response_fit::ResponseFitParams {
            emor_coefficients: 3,
            fit_white_balance: false,
            fit_flare: false,
            fit_vignetting: true,
            vignetting_terms: 3,
            max_iterations: 12, // bound wall time; per-iteration cost is the metric
            ..Default::default()
        };
        let ctx = aurastitch_core::photometric::response_fit::ResponseFitContext {
            images: &images,
            cameras: &cams,
            masks: &Default::default(),
            seed_gains: &seed,
            reference_image_idx: 0,
            excluded_images: &[],
            image_lens_group_ids: Some(&group_ids),
            vignetting_seed: None,
            params,
            input_decode: aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            projection: Projection::Spherical,
            sample_grid: 32,
            samples_per_pair: 1500,
            overlap_threshold: 0.01,
            viewpoint_plane_axis: "z".to_string(),

            sensor_clip_levels: None,

            sensor_clipping: None,

            cancel: None,
        };
        let t0 = Instant::now();
        let res = aurastitch_core::photometric::response_fit::fit_response(&ctx);
        let wall = t0.elapsed();
        // Peak RSS high-water of THIS process (monotonically increasing
        // sweep: the high-water after scale n is the peak of scale n).
        let mut rss = libc::rusage {
            ru_utime: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            ru_stime: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            ru_maxrss: 0,
            ru_ixrss: 0,
            ru_idrss: 0,
            ru_isrss: 0,
            ru_minflt: 0,
            ru_majflt: 0,
            ru_nswap: 0,
            ru_inblock: 0,
            ru_oublock: 0,
            ru_msgsnd: 0,
            ru_msgrcv: 0,
            ru_nsignals: 0,
            ru_nvcsw: 0,
            ru_nivcsw: 0,
        };
        let rss_peak = unsafe {
            if libc::getrusage(libc::RUSAGE_SELF, &mut rss) == 0 {
                // macOS reports bytes; Linux reports KiB.
                if cfg!(target_os = "macos") {
                    rss.ru_maxrss
                } else {
                    rss.ru_maxrss * 1024
                }
            } else {
                0
            }
        };

        match res {
            Ok(fit) => {
                // m (residual rows) ≈ 3 x gathered samples; n_p = n images +
                // 3 coeffs + 3 vignetting. Predicted dense-J bytes.
                let n_p = n + 3 + 3;
                // samples: count pairs by overlap using the same sampler the
                // fit uses, at the same cap.
                let mut samples = 0usize;
                let mut pairs = 0usize;
                for a in 0..n {
                    for b in (a + 1)..n {
                        let (aw, ah) = images[a].dimensions();
                        let (bw, bh) = images[b].dimensions();
                        let pair =
                            aurastitch_core::photometric::sampling::pair_correspondence_samples(
                                &cams[a],
                                &cams[b],
                                (aw, ah),
                                (bw, bh),
                                1500 * 16,
                                1500,
                                "z",
                            );
                        if !pair.samples.is_empty() {
                            pairs += 1;
                            samples += pair.samples.len();
                        }
                    }
                }
                let m = samples * 3;
                let jac_bytes = m * n_p * 8;
                // Residual-sweep cost per Jacobian: 2 * n_p sweeps over m.
                rows.push(serde_json::json!({
                    "images": n,
                    "pairs": pairs,
                    "samples": samples,
                    "residual_rows_m": m,
                    "params_n_p": n_p,
                    "predicted_dense_jacobian_bytes": jac_bytes,
                    "wall_ms": wall.as_millis() as u64,
                    "iterations": fit.iterations,
                    "ms_per_iteration": wall.as_millis() as f64 / fit.iterations.max(1) as f64,
                    "converged": fit.converged,
                    "used_fallback": fit.used_fallback,
                    "warnings": fit.warnings,
                    "peak_rss_bytes_after_scale": rss_peak,
                }));
                println!(
                    "n={n} pairs={pairs} samples={samples} m={m} n_p={n_p} jac≈{:.1} MiB wall={}ms iters={} ms/it={:.0} rss≈{:.0} MiB",
                    jac_bytes as f64 / (1024.0 * 1024.0),
                    wall.as_millis(),
                    fit.iterations,
                    wall.as_millis() as f64 / fit.iterations.max(1) as f64,
                    rss_peak as f64 / (1024.0 * 1024.0),
                );
            }
            Err(e) => {
                rows.push(serde_json::json!({"images": n, "error": format!("{e}")}));
                println!("n={n} fit error: {e}");
            }
        }
    }
    std::fs::write(
        out_dir.join("emor_jacobian_scaling.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "method": "direct fit_response sweeps over synthetic strips; \
                       per-iteration wall time and process peak RSS (getrusage); \
                       max_iterations capped at 12 to bound wall time — the \
                       per-iteration cost is the scaling metric",
            "rows": rows,
        }))?,
    )?;
    let _ = std::fs::remove_dir_all(&tmp_dir_for_cleanup);
    println!(
        "emor_jacobian_scaling.json written to {}",
        out_dir.display()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Saturation-threshold / scene-linear clip quantification (resolve item b)
// ---------------------------------------------------------------------------

fn run_saturation_analysis(out_dir: &Path) -> anyhow::Result<()> {
    let whites = [2.0f64, 1.0, 1.5];
    // Fraction of each channel's unclipped sensor range excluded by the
    // default 0.999 threshold, and the clipped-band check.
    let channel_names = ["r", "g", "b"];
    let channel_rows: Vec<serde_json::Value> = whites
        .iter()
        .enumerate()
        .map(|(c, &w)| {
            let excluded_valid_band = if w > 0.999 { (w - 0.999) / w } else { 0.0 };
            let clipped_is_excluded = w >= 0.999;
            serde_json::json!({
                "channel": channel_names[c],
                "sensor_white_post_wb": w,
                "valid_band_excluded_by_0p999": excluded_valid_band,
                "clipped_samples_excluded": clipped_is_excluded,
            })
        })
        .collect();

    let (w, h) = (256u32, 192u32);
    // Two RAW-like f32 overlap pairs, per-channel sensor whites.
    // The exposure pair is CLIP-FREE by construction (max value 1.76 < every
    // white), isolating the over-exclusion effect from clipping; the
    // vignetting pair puts the bright, excluded band at the image CENTERS so
    // the radius-correlated exclusion the vignetting solve suffers becomes
    // measurable.
    let exposure_pair = |scale: f64| {
        // The scene lives in WORLD space (sampled through each camera's
        // bearings, exactly like the matrix capture) so matched pixels show
        // the same scene value; the pixel-space ramp above would instead
        // shift with the 2-degree camera offset and corrupt the ratios.
        // Scene over world yaw (the overlap spans about [-5, +5] degrees for
        // the 9.7-degree FOV / 2-degree-offset pair):
        // - red crosses the 0.999 threshold at the overlap CENTER and tops
        //   out at 1.45 (x1.1 in image B: 1.6) — inside the [0.999, 2.0)
        //   valid-but-excluded band, never clipped;
        // - green/blue stay <= 0.94 in both images: never excluded, never
        //   clipped.
        let e_b = 1.1f64;
        let scene = |dir: &nalgebra::Vector3<f64>| -> [f64; 3] {
            let d = dir.normalize();
            let yaw = d.x.atan2(d.z).to_degrees();
            let t = ((yaw + 5.0) / 10.0).clamp(0.0, 1.0);
            [
                (0.55 + 0.09 * (yaw + 5.0)) * scale,
                0.85 * (1.0 - 0.3 * t) * scale,
                0.75 * (1.0 - 0.2 * t) * scale,
            ]
        };
        let cams = [yaw_camera(0.0, None), yaw_camera(2.0, None)];
        let mut a = image::Rgb32FImage::new(w, h);
        let mut b = image::Rgb32FImage::new(w, h);
        for (img, cam, e) in [(&mut a, &cams[0], 1.0), (&mut b, &cams[1], e_b)] {
            for y in 0..h {
                for x in 0..w {
                    let bear =
                        aurastitch_core::render::bearing_from_pixel(cam, w, h, x as f64, y as f64)
                            .expect("bearing");
                    let rot = aurastitch_core::render::camera_rotation_matrix(cam);
                    let v = scene(&(rot * bear));
                    img.put_pixel(
                        x,
                        y,
                        image::Rgb([(v[0] * e) as f32, (v[1] * e) as f32, (v[2] * e) as f32]),
                    );
                }
            }
        }
        (
            image::DynamicImage::ImageRgb32F(a),
            image::DynamicImage::ImageRgb32F(b),
        )
    };
    let vignetting_pair = || {
        let mut a = image::Rgb32FImage::new(w, h);
        let mut b = image::Rgb32FImage::new(w, h);
        let cams = [yaw_camera(0.0, None), yaw_camera(3.0, None)];
        // Bright base so CENTER samples sit in the [0.999, 2.0) red band:
        // excluded by the default threshold exactly where vignetting is
        // smallest (radius-correlated data loss).
        let base = 1.3f64;
        let v = |cam: &CameraPose, x: f64, y: f64| {
            let r =
                aurastitch_core::photometric::vignetting::radius_norm_for_pixel(cam, w, h, x, y);
            base * (-0.8 * r * r).exp()
        };
        for y in 0..h {
            for x in 0..w {
                let va = v(&cams[0], x as f64, y as f64);
                let vb = v(&cams[1], x as f64, y as f64);
                a.put_pixel(x, y, image::Rgb([va as f32, va as f32, va as f32]));
                b.put_pixel(x, y, image::Rgb([vb as f32, vb as f32, vb as f32]));
            }
        }
        (
            vec![
                image::DynamicImage::ImageRgb32F(a),
                image::DynamicImage::ImageRgb32F(b),
            ],
            cams.to_vec(),
        )
    };

    let solved = |thr: f64| -> anyhow::Result<[f64; 3]> {
        let (ia, ib) = exposure_pair(1.0);
        let images = vec![ia, ib];
        let cams = vec![yaw_camera(0.0, None), yaw_camera(2.0, None)];
        let params = aurastitch_core::photometric::exposure::ExposureCompParams {
            strength: aurastitch_core::photometric::exposure::ExposureCompStrength::On,
            mode: aurastitch_core::photometric::exposure::ExposureMode::Rgb,
            reference_image_idx: None,
            per_image_gains: BTreeMap::new(),
            saturation_threshold: thr,
        };
        let ctx = aurastitch_core::photometric::exposure::ExposureContext {
            images: &images,
            cameras: &cams,
            masks: &Default::default(),
            projection: Projection::Spherical,
            params: &params,
            image_group_ids: None,
            sample_grid: 32,
            samples_per_edge: 2000,
            overlap_threshold: 0.01,
            input_decode: aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            viewpoint_plane_axis: "z".to_string(),
            excluded_images: None,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        let res =
            aurastitch_core::photometric::exposure::CpuExposureCompensator.compute_gains(&ctx)?;
        Ok([
            res.gains[1].gain_rgb[0] as f64,
            res.gains[1].gain_rgb[1] as f64,
            res.gains[1].gain_rgb[2] as f64,
        ])
    };
    let with_default = solved(0.999)?;
    let disabled = solved(2.0)?;
    let truth = [1.0 / 1.1; 3];
    let rel = |g: [f64; 3]| [g[0] / truth[0], g[1] / truth[1], g[2] / truth[2]];
    let r_def = rel(with_default);
    let r_dis = rel(disabled);

    // Vignetting fit bias: same thresholds, fitted b1 with default vs
    // disabled exclusion on the bright-center pair.
    let vig_fit = |thr: f64| -> anyhow::Result<[f64; 3]> {
        let (images, cams) = vignetting_pair();
        let ctx = aurastitch_core::photometric::vignetting::VignettingEstimationContext {
            images: &images,
            cameras: &cams,
            masks: &Default::default(),
            gains: &[
                aurastitch_core::photometric::exposure::ImageGain::default(),
                aurastitch_core::photometric::exposure::ImageGain::default(),
            ],
            image_lens_group_ids: vec!["g0".to_string(), "g0".to_string()],
            enabled: true,
            terms: 3,
            lambda: 0.1,
            samples_per_pair: 1500,
            input_decode: aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            viewpoint_plane_axis: "z".to_string(),
            regularization: Default::default(),
            saturation_threshold: thr,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        let res = aurastitch_core::photometric::vignetting::estimate_vignetting(&ctx)?;
        let p = res.by_lens_group["g0"];
        Ok([p.b1, p.b2, p.b3])
    };
    let vig_default = vig_fit(0.999)?;
    let vig_disabled = vig_fit(2.0)?;
    let vig_truth = [-0.8, 0.0, 0.0];

    let doc = serde_json::json!({
        "scenario": {
            "sources": "f32 linear (RAW-like), per-channel post-WB sensor whites [2.0, 1.0, 1.5] (daylight-K RAW scenario)",
            "exposure_pair": "clip-free (max 1.76 < every white); image B = 1.1x image A, RGB mode; red ramp crosses 0.999 but never clips",
            "vignetting_pair": "bright base 1.3, capture V = exp(-0.8 r^2); center samples sit in the [0.999, 2.0) valid band so the default threshold removes exactly the low-radius samples",
        },
        "channel_exclusion_table": channel_rows,
        "exposure_solve": {
            "truth_gain_b": truth,
            "solved_gain_b_default_threshold_0p999": with_default,
            "solved_gain_b_threshold_disabled_2p0": disabled,
            "relative_error_default": {"r": r_def[0], "g": r_def[1], "b": r_def[2]},
            "relative_error_disabled": {"r": r_dis[0], "g": r_dis[1], "b": r_dis[2]},
        },
        "vignetting_fit": {
            "truth_coeffs": vig_truth,
            "fitted_default_threshold_0p999": vig_default,
            "fitted_threshold_disabled_2p0": vig_disabled,
        },
        "interpretation": {
            "over_exclusion": "the 0.999 threshold excludes the VALID bright band of every channel whose post-WB white exceeds 0.999 (red 50.1%, blue 33.4% here); genuine clips are still excluded (under-exclusion: none)",
            "multiplicative_scenes": "a purely multiplicative (clip-free, linear) scene is scale-invariant, so over-exclusion alone does not bias the exposure ratios — the cost is data availability",
            "vignetting": "with vignetting, exclusion correlates with RADIUS: the default threshold removed the low-radius half of the data and the fit extrapolates the curve inward — the fitted b1 shifts toward 0 (under-corrected vignetting)",
            "note": "u8/u16 sources are unaffected: decode(255/65535) = 1.0, so the encoded near-clip band IS the region >= 0.999 ",
        },
    });
    std::fs::write(
        out_dir.join("saturation_threshold_analysis.json"),
        serde_json::to_vec_pretty(&doc)?,
    )?;
    println!(
        "saturation: exposure gain rel err default r={:.4} vs disabled r={:.4}; vignetting b1 default={:.4} disabled={:.4} (truth -0.8)",
        r_def[0], r_dis[0], vig_default[0], vig_disabled[0]
    );
    println!(
        "saturation_threshold_analysis.json written to {}",
        out_dir.display()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 5500 K comparison packet
// ---------------------------------------------------------------------------

fn run_wb_packet(out_dir: &Path) -> anyhow::Result<()> {
    let cell_dir = out_dir.join("wb_packet");
    std::fs::create_dir_all(&cell_dir)?;

    let cfg = CellConfig {
        name: "wb_packet",
        group: "packet",
        depth: SourceDepth::U8Srgb,
        exposures: [1.0, 1.26, 0.79],
        cast_kelvin: None,
        vignetting_capture: None,
        vignetting_mode: VigMode::Off,
        user_wb_kelvin: 5500,
        per_image_override: None,
        response: "srgb",
        input_assume: "srgb",
        sensor_whites: None,
        translated: None,
        scene: SceneFlavor::Standard,
    };
    let cams = cameras_for(&cfg);
    let proj_dir = cell_dir.join("proj");
    let (mut project, project_path, _) =
        build_project(&proj_dir, &cfg, &neutral_capture(), &cams, false, 5500)?;

    let mut arms: Vec<(String, Vec<u8>)> = Vec::new();
    for (label, kelvin) in [("wb5500_default", 5500u32), ("wb6500", 6500u32)] {
        project.photometric.wb_kelvin = kelvin;
        project.save_json(&project_path)?;
        let mut pipeline =
            aurastitch_pipeline::Pipeline::new(cell_dir.join(format!("cache_{kelvin}")));
        let res = pipeline.stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )?;
        std::fs::write(cell_dir.join(format!("{label}.png")), &res.preview_png)?;
        arms.push((label.to_string(), res.preview_png));
    }

    // Neutral arm (harness-side simulation of the proposed identity
    // default): the 5500 K render divided by g(5500) in linear space. This
    // is exactly what the migration proposal's relative-gain change would
    // produce at the default setting (proposed_gains(5500) = identity).
    let g5500 = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    let (w, h, neutral_lin) = {
        let (w, h, lin) = decode_png_linear(&arms[0].1)?;
        let lin: Vec<[f64; 3]> = lin
            .iter()
            .map(|p| {
                [
                    p[0] / g5500[0] as f64,
                    p[1] / g5500[1] as f64,
                    p[2] / g5500[2] as f64,
                ]
            })
            .collect();
        (w, h, lin)
    };
    let mut neutral_img = image::RgbImage::new(w, h);
    for (i, p) in neutral_lin.iter().enumerate() {
        let x = (i as u32) % w;
        let y = (i as u32) / w;
        let enc = |v: f64| {
            aurastitch_core::color::transfer::linear_f32_to_srgb_u8((v as f32).clamp(0.0, 1.0))
        };
        neutral_img.put_pixel(x, y, image::Rgb([enc(p[0]), enc(p[1]), enc(p[2])]));
    }
    neutral_img.save(cell_dir.join("neutral_identity.png"))?;

    // Side-by-side: neutral | 5500 (default) | 6500.
    let mut sbs = image::RgbImage::new(w * 3 + 8, h);
    for (idx, (label, png)) in arms.iter().enumerate() {
        let xoff = (idx as u32) * (w + 4);
        let src = image::load_from_memory(png)?.to_rgb8();
        if idx == 0 {
            image::imageops::replace(&mut sbs, &neutral_img, xoff as i64, 0);
        } else {
            image::imageops::replace(&mut sbs, &src, xoff as i64, 0);
        }
        let _ = label;
    }
    sbs.save(cell_dir.join("side_by_side_neutral_5500_6500.png"))?;

    // Gain tables for the proposal.
    let luma = |g: [f32; 3]| 0.2126 * g[0] as f64 + 0.7152 * g[1] as f64 + 0.0722 * g[2] as f64;
    let kelvins = [2000u32, 3200, 4000, 5000, 5500, 6500, 7500, 10000];
    let gain_rows: Vec<serde_json::Value> = kelvins
        .iter()
        .map(|&k| {
            let g = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(k, 0.0);
            let rel: [f64; 3] = [
                (g[0] / g5500[0]) as f64,
                (g[1] / g5500[1]) as f64,
                (g[2] / g5500[2]) as f64,
            ];
            serde_json::json!({
                "kelvin": k,
                "current_gains": g,
                "current_luma_multiplier": luma(g),
                "proposed_relative_gains_g_over_g5500": rel,
                "proposed_luma_multiplier": luma(g) / luma(g5500),
            })
        })
        .collect();

    let doc = serde_json::json!({
        "arms": {
            "neutral_identity": "harness-side simulation: 5500 K render decoded to linear and divided by g(5500) — what the migration proposal produces at the default",
            "wb5500_default": "pipeline render, shipped default wb_kelvin=5500",
            "wb6500": "pipeline render, wb_kelvin=6500",
        },
        "g5500": g5500,
        "g5500_luma_multiplier": luma(g5500),
        "g6500": aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(6500, 0.0),
        "gain_table": gain_rows,
        "files": {
            "neutral": "neutral_identity.png",
            "default_5500": "wb5500_default.png",
            "alt_6500": "wb6500.png",
            "side_by_side": "side_by_side_neutral_5500_6500.png (left=neutral, middle=default 5500, right=6500)",
        },
    });
    std::fs::write(
        out_dir.join("wb_5500k_packet.json"),
        serde_json::to_vec_pretty(&doc)?,
    )?;
    println!(
        "wb packet: g5500={:?} luma={:.4}; side-by-side written",
        g5500,
        luma(g5500)
    );
    println!("wb_5500k_packet.json written to {}", out_dir.display());
    Ok(())
}
