use crate::datasets::{ensure_parent, DatasetPaths};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
struct CalibrationDatasetConfig {
    version: u32,
    seed: u64,
    image_width: u32,
    image_height: u32,
    yaws_deg: Vec<f64>,
    /// Ground-truth lens used to synthesize observations.
    lens_truth: aurastitch_core::lens::LensParams,
    /// Initial lens provided to the solver.
    lens_initial: aurastitch_core::lens::LensParams,
    noise_px: f64,
    tracks: u32,
    #[serde(default)]
    preset: String, // fast|accurate
    #[serde(default)]
    tolerance: CalibrationTolerance,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct CalibrationTolerance {
    /// Focal length and distortion are held against the lens the samples were
    /// made with, the rest against the baseline.
    #[serde(default = "default_fx_abs")]
    fx_abs: f64,
    #[serde(default = "default_k_abs")]
    k_abs: f64,
    #[serde(default = "default_mean_err_abs")]
    mean_err_abs: f64,
    #[serde(default = "default_cov_abs")]
    cov_abs: f64,
}

fn default_fx_abs() -> f64 {
    5.0
}
fn default_k_abs() -> f64 {
    0.01
}
fn default_mean_err_abs() -> f64 {
    0.05
}
fn default_cov_abs() -> f64 {
    0.05
}

impl Default for CalibrationTolerance {
    fn default() -> Self {
        Self {
            fx_abs: default_fx_abs(),
            k_abs: default_k_abs(),
            mean_err_abs: default_mean_err_abs(),
            cov_abs: default_cov_abs(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CalibrationFitBaseline {
    version: u32,
    preset: String,
    lens_params: aurastitch_core::lens::LensParams,
    mean_reprojection_error_px: f64,
    rms_reprojection_error_px: f64,
    coverage_min: f64,
    coverage_mean: f64,
}

#[derive(Clone)]
struct XorShift64 {
    s: u64,
}

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self { s: seed.max(1) }
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.s;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.s = x;
        x
    }
    fn next_f64(&mut self) -> f64 {
        let v = self.next_u64() >> 11;
        (v as f64) / ((1u64 << 53) as f64)
    }
    fn range_f64(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next_f64()
    }
    fn normalish(&mut self) -> f64 {
        let mut s = 0.0;
        for _ in 0..12 {
            s += self.next_f64();
        }
        s - 6.0
    }
}

fn preset_from_str(s: &str) -> aurastitch_core::calibration::CalibrationPreset {
    match s.trim().to_ascii_lowercase().as_str() {
        "fast" => aurastitch_core::calibration::CalibrationPreset::Fast,
        _ => aurastitch_core::calibration::CalibrationPreset::Accurate,
    }
}

fn generate_observations(
    cfg: &CalibrationDatasetConfig,
) -> aurastitch_core::observations::schema::ObservationsV2 {
    use aurastitch_core::observations::schema::{ObservationV1, ObservationsV2};

    let w = cfg.image_width.max(1);
    let h = cfg.image_height.max(1);
    let mut rng = XorShift64::new(cfg.seed);

    let rotations: Vec<_> = cfg
        .yaws_deg
        .iter()
        .map(|&yaw| {
            aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(yaw, 0.0, 0.0)
        })
        .collect();
    let initial_cameras = rotations
        .iter()
        .map(|r| aurastitch_core::types::CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: cfg.lens_initial.fx,
            lens: Some(cfg.lens_initial),
            ca: None,
            translation: None,
        })
        .collect::<Vec<_>>();

    let lens_groups = vec![aurastitch_core::lens::LensGroup {
        id: "g0".to_string(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: cfg.lens_initial,
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    }];
    let image_lens_group_ids = cfg
        .yaws_deg
        .iter()
        .map(|_| "g0".to_string())
        .collect::<Vec<_>>();

    let ref_idx = (rotations.len() / 2).min(rotations.len().saturating_sub(1));
    let r_ref = rotations[ref_idx];

    let mut observations = Vec::new();
    let mut track_id = 0u32;
    for _ in 0..(cfg.tracks.max(1) * 10) {
        let u = rng.range_f64(10.0, (w as f64 - 11.0).max(11.0));
        let v = rng.range_f64(10.0, (h as f64 - 11.0).max(11.0));
        let Some(b_ref) = aurastitch_core::lens::bearing_from_pixel_radtan(&cfg.lens_truth, u, v)
        else {
            continue;
        };
        let wdir = r_ref * b_ref;
        if wdir.z.abs() <= 1e-9 {
            continue;
        }
        let world_pos = wdir * (1.0 / wdir.z);

        let mut obs_this = Vec::new();
        for (i, r_cam) in rotations.iter().enumerate() {
            let b = r_cam.transpose() * world_pos;
            if b.z <= 1e-9 {
                continue;
            }
            let Some((pu, pv)) =
                aurastitch_core::lens::project_bearing_to_pixel_radtan(&cfg.lens_truth, b)
            else {
                continue;
            };
            if pu < 5.0 || pv < 5.0 || pu > (w as f64 - 6.0) || pv > (h as f64 - 6.0) {
                continue;
            }
            let nu = pu + rng.normalish() * cfg.noise_px;
            let nv = pv + rng.normalish() * cfg.noise_px;
            obs_this.push(ObservationV1 {
                image_idx: i as u32,
                point_idx: track_id,
                x_px: nu,
                y_px: nv,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            });
        }
        if obs_this.len() >= 2 {
            observations.extend(obs_this);
            track_id += 1;
        }
        if track_id >= cfg.tracks {
            break;
        }
    }

    ObservationsV2 {
        version: 2,
        observations,
        image_sizes: cfg.yaws_deg.iter().map(|_| (w, h)).collect(),
        initial_cameras,
        lens_groups,
        image_lens_group_ids,
        optimize: aurastitch_core::observations::schema::OptimizeV1 {
            optimize_poses: false,
            fixed_images: vec![],
            optimize_lens: true,
            optimize_distortion: true,
            optimize_principal_point: false,
            optimize_shift: false,
            optimize_viewpoint: false,
            viewpoint_plane_axis: "z".to_string(),
            robust_loss: "huber".to_string(),
            lens_regularization: Default::default(),
            self_calib: "focal+dist".to_string(),
            self_calib_iters: 18,
            optimize_rolling_shutter: false,
            viewpoint_modes: Default::default(),
        },
        viewpoint_images: vec![],
        rig: None,
    }
}

pub fn run_calibration_fit_dataset(args: &crate::Args, ds: &DatasetPaths) -> anyhow::Result<()> {
    let cfg_path = ds
        .calibration_config
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing calibration_config for {}", ds.name))?;
    let bytes = std::fs::read(cfg_path)?;
    let cfg: CalibrationDatasetConfig = serde_json::from_slice(&bytes)?;
    if cfg.version != 1 {
        anyhow::bail!("unsupported calibration dataset version {}", cfg.version);
    }

    let obs = generate_observations(&cfg);
    let preset = preset_from_str(cfg.preset.as_str());
    let (p, analysis) = aurastitch_core::calibration::fit_lens_group_fixed_poses(
        &obs,
        &obs.initial_cameras,
        "g0",
        preset,
    )?;

    let out = CalibrationFitBaseline {
        version: 1,
        preset: cfg.preset.clone(),
        lens_params: p,
        mean_reprojection_error_px: analysis.metrics.mean_reprojection_error_px,
        rms_reprojection_error_px: analysis.metrics.rms_reprojection_error_px,
        coverage_min: analysis.metrics.coverage.min,
        coverage_mean: analysis.metrics.coverage.mean,
    };

    ensure_parent(&ds.baseline)?;
    if args.update_baseline {
        std::fs::write(&ds.baseline, serde_json::to_string_pretty(&out)?)?;
        tracing::info!("updated calibration baseline {}", ds.baseline.display());
        return Ok(());
    }

    let baseline_bytes = std::fs::read(&ds.baseline)
        .map_err(|e| anyhow::anyhow!("baseline missing {}: {e}", ds.baseline.display()))?;
    let baseline: CalibrationFitBaseline = serde_json::from_slice(&baseline_bytes)?;
    if baseline.version != 1 {
        anyhow::bail!("unsupported baseline version {}", baseline.version);
    }

    // Not against the baseline: a fit that is wrong in the same way as the
    // recorded one would pass.
    let tol = cfg.tolerance.clone();
    let truth = &cfg.lens_truth;
    let fx_diff = (out.lens_params.fx - truth.fx).abs();
    let fy_diff = (out.lens_params.fy - truth.fy).abs();
    let k1_diff = (out.lens_params.k1 - truth.k1).abs();
    let k2_diff = (out.lens_params.k2 - truth.k2).abs();
    let mean_diff = (out.mean_reprojection_error_px - baseline.mean_reprojection_error_px).abs();
    let cov_diff = (out.coverage_min - baseline.coverage_min).abs();

    if fx_diff > tol.fx_abs
        || fy_diff > tol.fx_abs
        || k1_diff > tol.k_abs
        || k2_diff > tol.k_abs
        || mean_diff > tol.mean_err_abs
        || cov_diff > tol.cov_abs
    {
        let artifact_path = args
            .artifacts_dir
            .join("metrics")
            .join(format!("{}.calibration.metrics.json", ds.name));
        ensure_parent(&artifact_path)?;
        std::fs::write(&artifact_path, serde_json::to_string_pretty(&out)?)?;
        anyhow::bail!(
            "calibration of {} is off: fx_diff={:.3} fy_diff={:.3} k1_diff={:.4} k2_diff={:.4} mean_diff={:.4} cov_diff={:.4} (artifact at {})",
            ds.name,
            fx_diff,
            fy_diff,
            k1_diff,
            k2_diff,
            mean_diff,
            cov_diff,
            artifact_path.display()
        );
    }

    Ok(())
}
