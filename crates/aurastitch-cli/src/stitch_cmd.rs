//! The `stitch` command (and the flagless root flow): argument-to-project
//! mapping, overrides and the one-shot align + frame + export run.

use super::*;

pub(crate) fn stitch_params_from_args(
    args: &StitchArgs,
) -> anyhow::Result<aurastitch_core::types::StitchParams> {
    let sp = aurastitch_core::StitchParams {
        feature_detector: match args.detector.trim().to_ascii_lowercase().as_str() {
            "sift" => aurastitch_core::FeatureDetector::Sift,
            "orb" => aurastitch_core::FeatureDetector::Orb,
            "akaze" => aurastitch_core::FeatureDetector::Akaze,
            "orb_rust" | "orb-rust" => aurastitch_core::FeatureDetector::OrbRust,
            other => {
                anyhow::bail!("unknown --detector '{other}' (supported: orb_rust; historical fixture aliases stay accepted)")
            }
        },
        confidence_threshold: args.confidence,
        projection: parse_projection(args.projection.as_str())?,
        blend_strength: args.blend_strength,
        force: args.force,
        allow_fisheye: args.allow_fisheye,
        fisheye_output_fov_deg: args.fisheye_fov,
        preview_max_dimension: None,
        control_points: None,
        exposure_comp: aurastitch_core::photometric::exposure::ExposureCompParams {
            strength: match args.exposure_comp.trim().to_ascii_lowercase().as_str() {
                "off" => aurastitch_core::photometric::exposure::ExposureCompStrength::Off,
                "strong" => aurastitch_core::photometric::exposure::ExposureCompStrength::Strong,
                "on" => aurastitch_core::photometric::exposure::ExposureCompStrength::On,
                other => {
                    anyhow::bail!("unknown --exposure-comp '{other}' (supported: on|off|strong)")
                }
            },
            mode: match args.exposure_mode.trim().to_ascii_lowercase().as_str() {
                "rgb" => aurastitch_core::photometric::exposure::ExposureMode::Rgb,
                "scalar" => aurastitch_core::photometric::exposure::ExposureMode::Scalar,
                other => anyhow::bail!("unknown --exposure-mode '{other}' (supported: scalar|rgb)"),
            },
            reference_image_idx: args.exposure_ref,
            saturation_threshold: args.saturation_threshold.unwrap_or(0.999),
            per_image_gains: {
                let mut m = std::collections::BTreeMap::new();
                for s in &args.exposure_gain {
                    if let Some((k, v)) = s.split_once('=') {
                        if let (Ok(idx), parts) =
                            (k.parse::<u32>(), v.split(',').collect::<Vec<_>>())
                        {
                            if parts.len() == 3 {
                                if let (Ok(r), Ok(g), Ok(b)) = (
                                    parts[0].parse::<f32>(),
                                    parts[1].parse::<f32>(),
                                    parts[2].parse::<f32>(),
                                ) {
                                    m.insert(
                                        idx,
                                        aurastitch_core::photometric::exposure::ImageGain {
                                            gain_rgb: [r, g, b],
                                            enabled: true,
                                            group_id: None,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
                m
            },
        },
        white_balance: aurastitch_core::photometric::white_balance::WhiteBalanceParams {
            kelvin: args.wb_kelvin,
            tint: args.wb_tint,
        },
        per_image_white_balance: {
            let mut m = std::collections::BTreeMap::new();
            for s in &args.wb_offset {
                if let Some((k, v)) = s.split_once('=') {
                    if let (Ok(idx), Some((ks, ts))) = (k.parse::<u32>(), v.split_once(',')) {
                        if let (Ok(k_off), Ok(t_off)) = (ks.parse::<i32>(), ts.parse::<f32>()) {
                            m.insert(
                                idx,
                                aurastitch_core::photometric::white_balance::PerImageWhiteBalance {
                                    kelvin_offset: k_off,
                                    tint_offset: t_off,
                                },
                            );
                        }
                    }
                }
            }
            m
        },
        vignetting: if args.vignetting.as_deref().unwrap_or("off") != "off" {
            use aurastitch_core::photometric::vignetting::{
                VignettingParams, VignettingRegularization,
            };
            let mut regularization = VignettingRegularization::default();
            if let Some(v) = args.vignetting_anchor_weight {
                regularization.anchor_min_radius_weight = v;
            }
            if let Some(v) = args.vignetting_smoothness_weight {
                regularization.smoothness_weight = v;
            }
            if let Some(v) = args.vignetting_monotone_weight {
                regularization.monotone_weight = v;
            }
            if let Some(v) = args.vignetting_endlimit {
                regularization.endlimit = v;
            }
            if let Some(v) = args.vignetting_endlimit_weight {
                regularization.endlimit_weight = v;
            }
            Some(VignettingParams {
                enabled: args.vignetting.as_deref().unwrap_or("off") == "on",
                terms: args.vignetting_terms.unwrap_or(3),
                strength: args.vignetting_strength,
                regularization,
                saturation_threshold: args.saturation_threshold.unwrap_or(0.999),
                ..Default::default()
            })
        } else {
            None
        },
        exposure_group_ids: Default::default(),
        white_balance_group_ids: Default::default(),
        vignette_group_ids: Default::default(),
        hdr_workflow: parse_hdr_workflow(&args.hdr_workflow)?,
        tonemap: aurastitch_core::hdr::ToneMapParams {
            exposure: args.tm_exposure,
            gamma: args.tm_gamma,
            operator: parse_tonemap_operator(&args.tonemap_operator)?,
            white_point: args.tm_white_point,
            ..Default::default()
        },
        raw_preprocess: raw_preprocess_from_args(
            &args.raw_nr,
            &args.raw_ca,
            args.raw_ca_scales.as_deref(),
            args.raw_highlight_recovery,
        )?,
        viewpoint_plane_axis: args.viewpoint_plane.clone(),
    };

    Ok(sp)
}

/// Parse the lens-model flags into a concrete `(kind, circle params)` pair.
/// `Ok(None)` when no flag was given (keep the project's lens model).
pub(crate) fn parse_lens_model_flags(
    flags: &LensModelFlagArgs,
) -> anyhow::Result<
    Option<(
        aurastitch_core::lens::LensModelKind,
        aurastitch_core::lens::FisheyeCircleParams,
    )>,
> {
    use aurastitch_core::lens::{FisheyeCircleParams, LensModelKind};
    let Some(kind_str) = flags.lens_kind.as_deref() else {
        if !flags.is_unset() {
            anyhow::bail!("--lens-circle/--lens-fov-deg require --lens-kind");
        }
        return Ok(None);
    };
    let kind = match kind_str.trim().to_ascii_lowercase().as_str() {
        "pinhole-radtan" | "pinhole_radtan" => LensModelKind::PinholeRadtan,
        "fisheye-equidistant" | "fisheye_equidistant" => LensModelKind::FisheyeEquidistant,
        other => anyhow::bail!(
            "invalid --lens-kind '{other}' (expected pinhole-radtan|fisheye-equidistant)"
        ),
    };
    let fisheye = if kind == LensModelKind::FisheyeEquidistant {
        let format = match flags
            .lens_circle
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
        {
            None => aurastitch_core::lens::FisheyeFormat::Circular,
            Some(ref s) if s == "circular" => aurastitch_core::lens::FisheyeFormat::Circular,
            Some(ref s) if s == "fullframe" || s == "full-frame" || s == "full_frame" => {
                aurastitch_core::lens::FisheyeFormat::Fullframe
            }
            Some(other) => {
                anyhow::bail!("invalid --lens-circle '{other}' (expected circular|fullframe)")
            }
        };
        let fov_deg = flags.lens_fov_deg.unwrap_or(180.0);
        if !(fov_deg.is_finite() && fov_deg > 1.0 && fov_deg < 359.0) {
            anyhow::bail!("--lens-fov-deg must be a finite value in (1, 359); got {fov_deg}");
        }
        FisheyeCircleParams {
            format,
            fov_deg,
            fisheye_factor: 0.0,
        }
    } else {
        if flags.lens_circle.is_some() || flags.lens_fov_deg.is_some() {
            anyhow::bail!(
                "--lens-circle/--lens-fov-deg apply to --lens-kind fisheye-equidistant only"
            );
        }
        FisheyeCircleParams::default()
    };
    Ok(Some((kind, fisheye)))
}

/// Apply the lens-model flags to every lens group (the lens type is a
/// per-project choice here; per-image overrides come through the lens DB /
/// calibration). The per-group image size drives the equidistant-focal
/// re-derivation.
pub(crate) fn apply_lens_model_flags(
    project_dir: &Path,
    project: &mut aurastitch_project::AuraProjectV1,
    flags: &LensModelFlagArgs,
) -> anyhow::Result<()> {
    let Some((kind, fisheye)) = parse_lens_model_flags(flags)? else {
        return Ok(());
    };
    let sizes: std::collections::BTreeMap<String, Option<(u32, u32)>> = project
        .lens_groups
        .iter()
        .map(|g| {
            (
                g.id.clone(),
                aurastitch_project::lens_db::probe_group_image_size(project_dir, project, &g.id),
            )
        })
        .collect();
    for group in project.lens_groups.iter_mut() {
        let size = sizes.get(&group.id).copied().flatten();
        if kind == aurastitch_core::lens::LensModelKind::FisheyeEquidistant && size.is_none() {
            tracing::warn!(
                lens_group = %group.id,
                "lens-model flag: no image dimensions available; \
                 switching the model without re-deriving the focal"
            );
        }
        aurastitch_project::lens_db::set_lens_group_model(group, kind, fisheye, size);
    }
    Ok(())
}

pub(crate) fn ensure_project_lens_groups(
    project_dir: &Path,
    project: &mut aurastitch_project::AuraProjectV1,
) -> anyhow::Result<()> {
    if project.lens_groups.is_empty() {
        let mut sizes = Vec::with_capacity(project.images.len());
        for img in &project.images {
            let abs = resolve_project_path(project_dir, &img.image.path);
            // RAW-aware dimensions (DNG/CR2/... are rejected by
            // image::image_dimensions' extension sniffing).
            let (w, h) = aurastitch_core::input::load_image_dimensions(&abs).map_err(|e| {
                anyhow::anyhow!("failed to read dimensions for {}: {e}", abs.display())
            })?;
            sizes.push((w, h));
        }
        let exif: Vec<Option<aurastitch_core::exif::ExifSummary>> =
            project.images.iter().map(|i| i.exif.clone()).collect();

        let optimize = project.optimize.clone().unwrap_or_default();
        let mode = match optimize.lens_grouping.as_str() {
            "single" => aurastitch_core::lens::grouping::LensGroupingMode::Single,
            "dimensions" => aurastitch_core::lens::grouping::LensGroupingMode::Dimensions,
            _ => aurastitch_core::lens::grouping::LensGroupingMode::Exif,
        };
        let opts = aurastitch_core::lens::grouping::LensGroupingOptions {
            mode,
            focal_bin_mm: optimize.focal_bin_mm,
        };

        let (groups, mapping) =
            aurastitch_core::lens::grouping::infer_lens_groups(&sizes, &exif, &opts);
        project.lens_groups = groups;
        for (idx, gid) in mapping.into_iter().enumerate() {
            if let Some(img) = project.images.get_mut(idx) {
                img.lens_group_id = Some(gid);
            }
        }
        aurastitch_project::resolve_project_camera_metadata(
            project,
            &load_global_camera_sensor_db()?,
            None,
            aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
        )?;
        return Ok(());
    }

    // If lens groups are present but mapping is missing, assign deterministically.
    let fallback = project
        .lens_groups
        .first()
        .map(|g| g.id.clone())
        .unwrap_or_else(|| "lg0".to_string());
    for img in &mut project.images {
        if img.lens_group_id.is_none() {
            img.lens_group_id = Some(fallback.clone());
        }
    }
    aurastitch_project::resolve_project_camera_metadata(
        project,
        &load_global_camera_sensor_db()?,
        None,
        aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
    )?;
    Ok(())
}

/// The clap-default `StitchArgs` for the current build, obtained by parsing an
/// empty argv so every `default_value` lands in the struct.
pub(crate) fn stitch_arg_defaults() -> StitchArgs {
    use clap::{CommandFactory, FromArgMatches};
    let cmd = StitchArgs::command().no_binary_name(true);
    let matches = cmd.get_matches_from(Vec::<std::ffi::OsString>::new());
    StitchArgs::from_arg_matches(&matches).expect("clap default args always parse")
}

/// Apply CLI stitch flags onto a project.
///
/// `project_loaded` marks the `--project <file>` path: clap reports
/// `default_value`s for flags the user never passed, so assigning them
/// unconditionally clobbered the project's own settings (a saved project with
/// `feather_radius = 37` rendered at the default `0`). In that mode only
/// fields that DIFFER from the clap defaults are treated as overrides; for a
/// fresh (non-project) run the CLI is the source of truth and everything is
/// applied as before.
pub(crate) fn apply_stitch_overrides_to_project(
    args: &StitchArgs,
    project_dir: &Path,
    project: &mut aurastitch_project::AuraProjectV1,
    project_loaded: bool,
) -> anyhow::Result<()> {
    let defaults = stitch_arg_defaults();
    macro_rules! override_field {
        ($target:expr, $field:ident) => {
            if !project_loaded || args.$field != defaults.$field {
                $target = args.$field.clone();
            }
        };
        ($target:expr, $field:ident, move) => {
            if !project_loaded || args.$field != defaults.$field {
                $target = args.$field;
            }
        };
    }
    override_field!(project.photometric.exposure_comp, exposure_comp);
    override_field!(project.photometric.exposure_mode, exposure_mode);
    override_field!(project.photometric.response, photometric_response);
    override_field!(project.photometric.seam, seam);
    override_field!(project.photometric.seam_mode, seam_mode);
    override_field!(project.photometric.seam_mincut_band, seam_mincut_band, move);
    override_field!(project.photometric.seam_precision, seam_precision, move);
    if !project_loaded || args.seam_align != defaults.seam_align {
        project.photometric.seam_align = args.seam_align == "on";
    }
    if !project_loaded || args.seam_level != defaults.seam_level {
        project.photometric.seam_level = args.seam_level == "on";
    }
    override_field!(project.photometric.blend, blend);
    override_field!(project.photometric.multiband_levels, multiband_levels, move);
    override_field!(project.photometric.feather_radius, feather_radius, move);
    override_field!(project.photometric.exposure_fusion, exposure_fusion, move);
    override_field!(
        project.photometric.exposure_fusion_single,
        exposure_fusion_single,
        move
    );
    if !project_loaded || args.exposure_fusion_algorithm != defaults.exposure_fusion_algorithm {
        project.photometric.exposure_fusion_algorithm =
            parse_exposure_fusion_algorithm(&args.exposure_fusion_algorithm)?;
    }
    override_field!(project.photometric.localwarp, localwarp);
    override_field!(project.photometric.overlap_min, overlap_min, move);
    override_field!(project.photometric.flow_pairs_max, flow_pairs_max, move);
    override_field!(project.photometric.flow_res, flow_res, move);
    override_field!(project.photometric.flow_algo, flow_algo);
    override_field!(project.photometric.flow_max_mag_px, flow_max_mag_px, move);
    override_field!(project.photometric.flow_sample_step, flow_sample_step, move);
    override_field!(
        project.photometric.flow_patch_radius,
        flow_patch_radius,
        move
    );
    override_field!(project.photometric.flow_conf_min, flow_conf_min, move);
    override_field!(
        project.photometric.flow_texture_grad_min,
        flow_texture_grad_min,
        move
    );
    override_field!(project.photometric.mesh_nx, mesh_nx, move);
    override_field!(project.photometric.mesh_ny, mesh_ny, move);
    override_field!(
        project.photometric.mesh_fit_iterations,
        mesh_fit_iterations,
        move
    );
    override_field!(project.photometric.mesh_fit_step, mesh_fit_step, move);
    override_field!(
        project.photometric.mesh_lambda_smooth,
        mesh_lambda_smooth,
        move
    );
    override_field!(project.photometric.mesh_lambda_mag, mesh_lambda_mag, move);
    override_field!(project.photometric.mesh_max_disp_px, mesh_max_disp_px, move);
    override_field!(project.photometric.mesh_conf_min, mesh_conf_min, move);
    override_field!(project.photometric.deghost, deghost);
    override_field!(project.photometric.deghost_preset, deghost_preset);
    override_field!(project.photometric.ghost_res, ghost_res, move);
    override_field!(project.photometric.deghost_mode, deghost_mode);
    override_field!(
        project.photometric.deghost_bias_weight,
        deghost_bias_weight,
        move
    );
    override_field!(
        project.photometric.deghost_smooth_radius,
        deghost_smooth_radius,
        move
    );
    override_field!(
        project.photometric.deghost_min_views,
        deghost_min_views,
        move
    );
    override_field!(
        project.photometric.deghost_threshold,
        deghost_threshold,
        move
    );
    override_field!(project.photometric.deghost_dev_max, deghost_dev_max, move);
    override_field!(
        project.photometric.deghost_texture_grad_min,
        deghost_texture_grad_min,
        move
    );
    override_field!(project.photometric.hole_fill, hole_fill);
    override_field!(
        project.photometric.hole_fill_iterations,
        hole_fill_iterations,
        move
    );
    override_field!(
        project.photometric.hole_fill_max_area,
        hole_fill_max_area,
        move
    );
    override_field!(project.photometric.wb_kelvin, wb_kelvin, move);
    override_field!(project.photometric.wb_tint, wb_tint, move);
    override_field!(
        project.photometric.exposure_reference_id,
        exposure_ref,
        move
    );
    override_field!(
        project.photometric.vignetting_strength,
        vignetting_strength,
        move
    );
    if !project_loaded || args.hdr_workflow != defaults.hdr_workflow {
        project.photometric.hdr_workflow = parse_hdr_workflow(&args.hdr_workflow)?;
    }
    if !project_loaded
        || args.tm_exposure != defaults.tm_exposure
        || args.tm_gamma != defaults.tm_gamma
        || args.tonemap_operator != defaults.tonemap_operator
        || args.tm_white_point != defaults.tm_white_point
    {
        project.photometric.tonemap = aurastitch_core::hdr::ToneMapParams {
            exposure: args.tm_exposure,
            gamma: args.tm_gamma,
            operator: parse_tonemap_operator(&args.tonemap_operator)?,
            white_point: args.tm_white_point,
            ..Default::default()
        };
    }
    if !project_loaded
        || args.raw_nr != defaults.raw_nr
        || args.raw_ca != defaults.raw_ca
        || args.raw_ca_scales != defaults.raw_ca_scales
        || args.raw_highlight_recovery != defaults.raw_highlight_recovery
    {
        project.photometric.raw_preprocess = raw_preprocess_from_args(
            &args.raw_nr,
            &args.raw_ca,
            args.raw_ca_scales.as_deref(),
            args.raw_highlight_recovery,
        )?;
    }
    if !project_loaded || args.output_format != defaults.output_format {
        project.output.format = match args.output_format.trim().to_ascii_lowercase().as_str() {
            "jpg" => "jpeg".to_string(),
            "tif" => "tiff16".to_string(),
            "tif16f" | "tiff16f" => "tiff16f".to_string(),
            "tiff32" => "tiff32f".to_string(),
            "j2k" => "jp2".to_string(),
            other => other.to_string(),
        };
    }
    override_field!(project.output.colorspace, colorspace);
    if !project_loaded || args.seam_init != defaults.seam_init {
        project.photometric.seam_init = parse_seam_init(&args.seam_init)?;
    }
    if let Some(v) = args.ldr_profile.as_deref() {
        project.output.ldr_profile = Some(v.to_string());
    }
    if let Some(v) = args.hdr_profile.as_deref() {
        project.output.hdr_profile = Some(v.to_string());
    }
    if let Some(v) = args.input_assume.as_deref() {
        project.output.input_assume = v.to_string();
    }

    let rs_touched = args.rolling_shutter.as_str() != "off"
        || args.optimize_rolling_shutter
        || args.rolling_shutter_yaw_rad.abs() > 1e-12
        || args.rolling_shutter_pitch_rad.abs() > 1e-12
        || args.rolling_shutter_roll_rad.abs() > 1e-12;

    if args.optimize_lens
        || args.optimize_distortion
        || args.optimize_principal_point
        || args.optimize_shift
        || args.optimize_viewpoint
        || !args.fixed_images.is_empty()
        || args.lens_grouping.is_some()
        || args.focal_bin_mm.is_some()
        || args.self_calib.is_some()
        || args.self_calib_iters.is_some()
        || args.vignetting.is_some()
        || args.vignetting_terms.is_some()
        || args.vignetting_lambda.is_some()
        || args.vignetting_anchor_weight.is_some()
        || args.vignetting_smoothness_weight.is_some()
        || args.vignetting_monotone_weight.is_some()
        || args.vignetting_endlimit.is_some()
        || args.vignetting_endlimit_weight.is_some()
        || args.saturation_threshold.is_some()
        || args.ca.is_some()
        || args.ca_model.is_some()
        || rs_touched
    {
        let mut opt = project.optimize.clone().unwrap_or_default();
        if let Some(v) = args.lens_grouping.as_deref() {
            opt.lens_grouping = v.to_string();
        }
        if let Some(v) = args.focal_bin_mm {
            opt.focal_bin_mm = v;
        }
        opt.optimize_poses = args.optimize_poses;
        if !args.fixed_images.is_empty() {
            opt.fixed_images = args.fixed_images.clone();
        }
        if args.optimize_lens {
            opt.optimize_lens = true;
        }
        if args.optimize_distortion {
            opt.optimize_distortion = true;
        }
        if args.optimize_principal_point {
            opt.optimize_principal_point = true;
        }
        if args.optimize_shift {
            opt.optimize_shift = true;
        }
        if args.optimize_viewpoint {
            opt.optimize_viewpoint = true;
        }
        opt.viewpoint_plane_axis = args.viewpoint_plane.clone();
        if let Some(v) = args.self_calib.as_deref() {
            opt.self_calib = v.to_string();
        }
        if let Some(v) = args.self_calib_iters {
            opt.self_calib_iters = v;
        }
        if let Some(v) = args.vignetting.as_deref() {
            opt.vignetting = v.to_string();
        }
        if let Some(v) = args.vignetting_terms {
            opt.vignetting_terms = v;
        }
        if let Some(v) = args.vignetting_lambda {
            opt.vignetting_lambda = v;
        }
        if let Some(v) = args.vignetting_anchor_weight {
            opt.vignetting_anchor_weight = v;
        }
        if let Some(v) = args.vignetting_smoothness_weight {
            opt.vignetting_smoothness_weight = v;
        }
        if let Some(v) = args.vignetting_monotone_weight {
            opt.vignetting_monotone_weight = v;
        }
        if let Some(v) = args.vignetting_endlimit {
            opt.vignetting_endlimit = v;
        }
        if let Some(v) = args.vignetting_endlimit_weight {
            opt.vignetting_endlimit_weight = v;
        }
        if let Some(v) = args.saturation_threshold {
            project.photometric.saturation_threshold = v;
        }
        if let Some(v) = args.ca.as_deref() {
            opt.ca = v.to_string();
        }
        if let Some(v) = args.ca_model.as_deref() {
            opt.ca_model = v.to_string();
        }

        if rs_touched {
            if args.optimize_rolling_shutter {
                opt.optimize_rolling_shutter = true;
            }
            if args.rolling_shutter.as_str() == "off" {
                opt.rolling_shutter_default = None;
            } else {
                let scan = match args.rolling_shutter_scan.as_str() {
                    "bottom_to_top" => {
                        aurastitch_core::lens::RollingShutterScanDirectionV1::BottomToTop
                    }
                    _ => aurastitch_core::lens::RollingShutterScanDirectionV1::TopToBottom,
                };
                opt.rolling_shutter_default = Some(aurastitch_core::lens::RollingShutterParamsV1 {
                    enabled: true,
                    scan_direction: scan,
                    yaw_rad: args.rolling_shutter_yaw_rad.clamp(-0.5, 0.5),
                    pitch_rad: args.rolling_shutter_pitch_rad.clamp(-0.5, 0.5),
                    roll_rad: args.rolling_shutter_roll_rad.clamp(-0.5, 0.5),
                });
            }
        }
        project.optimize = Some(opt);
    }

    if !args.viewpoint_images.is_empty() {
        for &idx in &args.viewpoint_images {
            if let Some(img) = project.images.get_mut(idx as usize) {
                img.viewpoint_correction = true;
            }
        }
    }

    if !args.v_line.is_empty() || !args.h_line.is_empty() {
        let mut constraints = project.straighten_constraints.clone().unwrap_or_default();
        for s in &args.v_line {
            if let Some((k, v)) = s.split_once('=') {
                if let (Ok(idx), parts) = (k.parse::<u32>(), v.split(',').collect::<Vec<_>>()) {
                    if parts.len() == 4 {
                        if let (Ok(x1), Ok(y1), Ok(x2), Ok(y2)) = (
                            parts[0].parse::<f64>(),
                            parts[1].parse::<f64>(),
                            parts[2].parse::<f64>(),
                            parts[3].parse::<f64>(),
                        ) {
                            constraints.push(
                                aurastitch_core::types::StraightenConstraint::VerticalLine {
                                    image_idx: idx,
                                    point_a: [x1, y1],
                                    point_b: [x2, y2],
                                },
                            );
                        }
                    }
                }
            }
        }
        for s in &args.h_line {
            if let Some((k, v)) = s.split_once('=') {
                if let (Ok(idx), parts) = (k.parse::<u32>(), v.split(',').collect::<Vec<_>>()) {
                    if parts.len() == 4 {
                        if let (Ok(x1), Ok(y1), Ok(x2), Ok(y2)) = (
                            parts[0].parse::<f64>(),
                            parts[1].parse::<f64>(),
                            parts[2].parse::<f64>(),
                            parts[3].parse::<f64>(),
                        ) {
                            constraints.push(
                                aurastitch_core::types::StraightenConstraint::HorizontalLine {
                                    image_idx: idx,
                                    point_a: [x1, y1],
                                    point_b: [x2, y2],
                                },
                            );
                        }
                    }
                }
            }
        }
        project.straighten_constraints = if constraints.is_empty() {
            None
        } else {
            Some(constraints)
        };
    }

    if !project_loaded || args.yaw != defaults.yaw {
        project.editor.global_yaw_deg = args.yaw;
    }
    if !project_loaded || args.pitch != defaults.pitch {
        project.editor.global_pitch_deg = args.pitch;
    }
    if !project_loaded || args.roll != defaults.roll {
        project.editor.global_roll_deg = args.roll;
    }
    if let Some(c) = args.crop.as_deref() {
        project.editor.crop_rect = Some(parse_crop_rect(c)?);
    }
    if let Some(v) = args.rectilinear_hfov {
        project.editor.rectilinear_hfov_deg = Some(v);
    }
    if !project_loaded || args.projection != defaults.projection {
        project.editor.projection = parse_projection(args.projection.as_str())?;
    }
    if let (Some(w), Some(h)) = (args.final_width, args.final_height) {
        if w > 0 && h > 0 {
            project.editor.output_width = w;
            project.editor.output_height = h;
        }
    }

    if let Some(cp) = args.control_points.as_ref() {
        project.control_points = Some(load_control_points(cp.as_path())?);
    }

    if !args.wb_offset.is_empty() {
        for s in &args.wb_offset {
            let (k, v) = s.split_once('=').ok_or_else(|| {
                anyhow::anyhow!("invalid --wb-offset value (expected idx=kelvin,tint): {s}")
            })?;
            let idx: u32 = k
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid wb-offset index {k}: {e}"))?;
            let (ks, ts) = v.split_once(',').ok_or_else(|| {
                anyhow::anyhow!("invalid --wb-offset value (expected kelvin,tint): {v}")
            })?;
            let k_off: i32 = ks
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid kelvin offset {ks}: {e}"))?;
            let t_off: f32 = ts
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid tint offset {ts}: {e}"))?;

            if let Some(img) = project.images.get_mut(idx as usize) {
                img.wb_kelvin_offset = k_off;
                img.wb_tint_offset = t_off;
            } else {
                anyhow::bail!("wb-offset references unknown image id {idx}");
            }
        }
    }

    if !args.exposure_gain.is_empty() {
        for s in &args.exposure_gain {
            let (k, v) = s.split_once('=').ok_or_else(|| {
                anyhow::anyhow!("invalid --exposure-gain value (expected idx=r,g,b): {s}")
            })?;
            let idx: u32 = k
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid exposure-gain index {k}: {e}"))?;
            let parts: Vec<&str> = v.split(',').collect();
            if parts.len() != 3 {
                anyhow::bail!("invalid --exposure-gain value (expected 3 components): {v}");
            }
            let r: f32 = parts[0]
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid red gain {}: {e}", parts[0]))?;
            let g: f32 = parts[1]
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid green gain {}: {e}", parts[1]))?;
            let b: f32 = parts[2]
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid blue gain {}: {e}", parts[2]))?;

            if let Some(img) = project.images.get_mut(idx as usize) {
                img.exposure_gain_rgb = Some([r, g, b]);
            } else {
                anyhow::bail!("exposure-gain references unknown image id {idx}");
            }
        }
    }

    if !args.patch.is_empty() {
        for p_str in &args.patch {
            // Malformed specs are an error, matching the strict --mask parsing.
            let Some((k, v)) = p_str.split_once('=') else {
                anyhow::bail!("invalid --patch '{}' (expected key=x,y,w,h[...])", p_str);
            };
            {
                let _ = (&k, &v);
                let source = if k == "clone" {
                    if let Some((rect_str, coords)) = v.split_once('@') {
                        let parts: Vec<&str> = coords.split(',').collect();
                        if parts.len() == 2 {
                            let yaw: f64 = parts[0]
                                .parse()
                                .map_err(|_| anyhow::anyhow!("invalid clone yaw"))?;
                            let pitch: f64 = parts[1]
                                .parse()
                                .map_err(|_| anyhow::anyhow!("invalid clone pitch"))?;
                            let rect = parse_crop_rect(rect_str)?;
                            (
                                rect,
                                aurastitch_core::patch::PatchSource::Clone {
                                    source_yaw_deg: yaw,
                                    source_pitch_deg: pitch,
                                    clone_image_id: None,
                                },
                            )
                        } else {
                            anyhow::bail!("invalid clone coordinates (expected yaw,pitch)");
                        }
                    } else {
                        anyhow::bail!("invalid clone patch (expected clone=x,y,w,h@yaw,pitch)");
                    }
                } else {
                    let idx: u32 = k
                        .parse()
                        .map_err(|_| anyhow::anyhow!("invalid patch image index"))?;
                    let rect = parse_crop_rect(v)?;
                    (
                        rect,
                        aurastitch_core::patch::PatchSource::Image {
                            image_id: idx,
                            viewpoint_correction: false,
                        },
                    )
                };

                let (region, src) = source;
                // Deterministic id (NOT a random uuid): identical CLI runs must
                // produce identical project bytes, or the final-render resume
                // key never matches for patch-using projects.
                let patch_id = {
                    use sha2::Digest as _;
                    let mut hasher = sha2::Sha256::new();
                    hasher.update(project.patches.len().to_le_bytes());
                    hasher.update(p_str.as_bytes());
                    format!("patch-{}", hex::encode(&hasher.finalize()[..8]))
                };
                project.patches.push(aurastitch_core::patch::Patch::new(
                    patch_id,
                    format!("Patch {}", project.patches.len() + 1),
                    region,
                    src,
                ));
            }
        }
    }

    if !args.mask.is_empty() {
        // Ensure image hashes exist for deterministic asset names.
        for img in &mut project.images {
            let abs = resolve_project_path(project_dir, &img.image.path);
            if img.image.content_hash.is_none() && abs.is_file() {
                let h = aurastitch_project::compute_image_hash_first_1mb(&abs)?;
                img.image.content_hash = Some(h);
                if let Ok(md) = std::fs::metadata(&abs) {
                    if let Ok(m) = md.modified() {
                        if let Ok(s) = m.duration_since(std::time::SystemTime::UNIX_EPOCH) {
                            img.image.hash_mtime = Some(s.as_secs());
                        }
                    }
                }
            }
        }

        // Load source images for dims validation.
        let mut dims: std::collections::BTreeMap<u32, (u32, u32)> =
            std::collections::BTreeMap::new();
        for img in &project.images {
            let abs = resolve_project_path(project_dir, &img.image.path);
            let di = aurastitch_core::input::load_any_image(&abs, None, None)
                .map_err(|e| anyhow::anyhow!("decode {}: {e}", abs.display()))?;
            dims.insert(img.id, di.dimensions());
        }

        for m in &args.mask {
            let (k, v) = m
                .split_once('=')
                .ok_or_else(|| anyhow::anyhow!("invalid --mask value (expected idx=path): {m}"))?;
            let idx: u32 = k
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid mask index {k}: {e}"))?;
            let Some(image_info) = project.images.iter().find(|im| im.id == idx) else {
                anyhow::bail!("mask references unknown image id {idx}");
            };
            let Some((iw, ih)) = dims.get(&idx).copied() else {
                anyhow::bail!("missing image dimensions for image id {idx}");
            };

            let img = aurastitch_core::input::load_image(Path::new(v))
                .map_err(|e| anyhow::anyhow!("decode mask {v}: {e}"))?;
            if img.dimensions() != (iw, ih) {
                anyhow::bail!(
                    "mask {v} has wrong dimensions {:?}; expected {iw}x{ih} for image id {idx}",
                    img.dimensions()
                );
            }
            let mask = aurastitch_core::render::MaskImage::from_image_rgb(&img);
            let img_hash = image_info.image.content_hash.as_deref().unwrap_or("nohash");
            let mr = aurastitch_project::write_mask_asset_png(project_dir, idx, img_hash, &mask)?;
            project.masks.insert(idx, mr);
        }
    }

    Ok(())
}

pub(crate) fn build_project_from_stitch_args(
    args: &StitchArgs,
) -> anyhow::Result<(aurastitch_project::AuraProjectV1, PathBuf)> {
    let project_path = default_project_path(args)?;
    let project_dir = project_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut project = if let Some(p) = &args.project {
        let loaded = aurastitch_project::AuraProjectV1::load_json(p)?;
        // Disabled images must not join the panorama: the desktop
        // normalizes to enabled-only before every render, and the CLI paths
        // (`stitch --project`, `export --project`) share the pipeline the
        // desktop feeds. No disabled images → unchanged project.
        aurastitch_project::project_enabled_only(&loaded).0
    } else {
        if args.input.len() < 2 && !args.hdr_merge {
            anyhow::bail!(
                "at least 2 input images are required (got {})",
                args.input.len()
            );
        }
        let mut sp = stitch_params_from_args(args)?;
        if let Some(cp_path) = &args.control_points {
            sp.control_points = Some(load_control_points(cp_path.as_path())?);
        }

        let images: Vec<aurastitch_project::ProjectImageV1> = args
            .input
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (exif, embedded_lens_profile) =
                    aurastitch_core::input::summarize_input_metadata(p).unwrap_or((None, None));
                let source_metadata = exif.clone();

                aurastitch_project::ProjectImageV1 {
                    id: i as u32,
                    image: aurastitch_project::ImageRef {
                        path: p.clone(),
                        content_hash: None,
                        hash_algorithm: "sha256-first-1mb".to_string(),
                        hash_mtime: None,
                        hash_size: None,
                    },
                    exif,
                    source_metadata,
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
                    embedded_lens_profile,
                    unplaced: None,
                }
            })
            .collect();

        let photometric = aurastitch_project::PhotometricSettingsV1::for_new_capture();

        aurastitch_project::AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images,
            lens_groups: Vec::new(),
            lens_group_camera_overrides: std::collections::BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: std::collections::BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: sp.control_points.clone(),
            masks: std::collections::BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric,
            output: aurastitch_project::OutputSettingsV1::default(),
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                projection: sp.projection,
                ..aurastitch_core::panorama::EditorState::default()
            },
            parallax: Default::default(),
            editor_ui: aurastitch_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: Some(sp),
            camera_solution: None,
            seam_constraints: None,
        }
    };

    if let Some(project_path) = args.project.as_ref().filter(|_| !args.input.is_empty()) {
        // Replacing the image list invalidates any existing alignment/masks;
        // say so loudly instead of silently discarding them.
        if project.control_points.is_some() || !project.masks.is_empty() {
            eprintln!(
                "warning: --input replaces the project image set; dropping {} control points and {} masks from '{}'",
                match project.control_points.as_ref() {
                    Some(aurastitch_core::control_points::ControlPoints::V1(v)) => v.points.len(),
                    Some(aurastitch_core::control_points::ControlPoints::V2(v)) => v.points.len(),
                    None => 0,
                },
                project.masks.len(),
                project_path.display(),
            );
        }
        project.images = args
            .input
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (source_metadata, embedded_lens_profile) =
                    aurastitch_core::input::summarize_input_metadata(p).unwrap_or((None, None));
                aurastitch_project::ProjectImageV1 {
                    id: i as u32,
                    image: aurastitch_project::ImageRef {
                        path: p.clone(),
                        content_hash: None,
                        hash_algorithm: "sha256-first-1mb".to_string(),
                        hash_mtime: None,
                        hash_size: None,
                    },
                    exif: source_metadata.clone(),
                    source_metadata,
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
                    embedded_lens_profile,
                    unplaced: None,
                }
            })
            .collect();
        project.control_points = None;
        project.masks.clear();
    }

    if let Some(tpath) = &args.template {
        let t = aurastitch_project::TemplateV1::load_json(tpath)?;
        t.settings.apply_to_project(&mut project);
    }

    let project_loaded = args.project.is_some();
    apply_stitch_overrides_to_project(args, &project_dir, &mut project, project_loaded)?;
    ensure_project_lens_groups(&project_dir, &mut project)?;
    apply_lens_model_flags(
        &project_dir,
        &mut project,
        &LensModelFlagArgs {
            lens_kind: args.lens_kind.clone(),
            lens_circle: args.lens_circle.clone(),
            lens_fov_deg: args.lens_fov_deg,
        },
    )?;

    if args.auto_detect_brackets {
        let pipeline = aurastitch_pipeline::Pipeline::new(default_cache_dir(args, &project_path));
        match pipeline.auto_detect_brackets(&mut project) {
            Ok(n) => tracing::info!("auto-detected {n} brackets"),
            Err(e) => tracing::warn!("bracket auto-detection failed: {e}"),
        }
    }

    // `--no-auto-level` overrides the project setting for this run: the flag
    // flips `metadata_placement.auto_level`, which also feeds the solution
    // inputs hash, so a stored (leveled) camera solution correctly goes stale
    // and the run re-solves without leveling.
    if args.no_auto_level {
        project.metadata_placement.auto_level = false;
    }
    if args.level_from_lines {
        project.metadata_placement.level_from_lines = true;
    }

    project.validate_basic()?;
    Ok((project, project_path))
}

pub(crate) fn load_project_inputs_abs(
    project_path: &Path,
    project: &aurastitch_project::AuraProjectV1,
) -> Vec<PathBuf> {
    let dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    project
        .images
        .iter()
        .map(|img| resolve_project_path(dir, &img.image.path))
        .collect()
}

pub(crate) fn load_project_masks_abs(
    project_path: &Path,
    project: &aurastitch_project::AuraProjectV1,
) -> anyhow::Result<std::collections::BTreeMap<u32, aurastitch_core::render::MaskImage>> {
    let dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let mut out = std::collections::BTreeMap::new();
    for (id, mr) in &project.masks {
        let abs = resolve_project_path(dir, &mr.path);
        let img = aurastitch_core::input::load_image(&abs)
            .map_err(|e| anyhow::anyhow!("decode mask {}: {e}", abs.display()))?;
        out.insert(
            *id,
            aurastitch_core::render::MaskImage::from_image_rgb(&img),
        );
    }
    Ok(out)
}

/// Parses the `--seam-init` value.
pub(crate) fn parse_seam_init(s: &str) -> anyhow::Result<aurastitch_core::seam::SeamInit> {
    match s {
        "greedy" => Ok(aurastitch_core::seam::SeamInit::Greedy),
        "watershed" => Ok(aurastitch_core::seam::SeamInit::Watershed),
        other => anyhow::bail!("unsupported --seam-init {other} (supported: greedy, watershed)"),
    }
}

/// Parses the `--exposure-fusion-algorithm` value (the default recipe or
/// `ptgui12`, the exposure-weighted one).
pub(crate) fn parse_exposure_fusion_algorithm(
    s: &str,
) -> anyhow::Result<aurastitch_core::blend::score::FusionAlgorithm> {
    match s {
        "default" => Ok(aurastitch_core::blend::score::FusionAlgorithm::Default),
        "ptgui12" => Ok(aurastitch_core::blend::score::FusionAlgorithm::ExposureWeighted),
        other => anyhow::bail!(
            "unsupported --exposure-fusion-algorithm {other} (supported: default, ptgui12)"
        ),
    }
}

/// The `stitch` subcommand's exposure-fusion photometric flags onto its
/// freshly aligned project.
///
/// `run_align` always builds a brand-new project on this surface (there is no
/// `--project` load), so unlike `apply_stitch_overrides_to_project` there is
/// no clap-default passthrough arm: every field applies unconditionally,
/// exactly like the flattened flow's fresh-run arm (`project_loaded =
/// false`), including the CLI defaults when the flags are absent. The
/// algorithm value is strictly parsed so an invalid
/// `--exposure-fusion-algorithm` errors instead of being silently ignored.
pub(crate) fn apply_stitch_subcommand_exposure_fusion(
    project: &mut aurastitch_project::AuraProjectV1,
    exposure_fusion: bool,
    exposure_fusion_single: bool,
    exposure_fusion_algorithm: &str,
) -> anyhow::Result<()> {
    project.photometric.exposure_fusion = exposure_fusion;
    project.photometric.exposure_fusion_single = exposure_fusion_single;
    project.photometric.exposure_fusion_algorithm =
        parse_exposure_fusion_algorithm(exposure_fusion_algorithm)?;
    Ok(())
}

pub(crate) fn run_stitch(mut args: StitchArgs, metrics_on: bool) -> anyhow::Result<()> {
    // Command-line source paths are relative to the invocation directory.
    // The in-memory project may live next to an output in another directory.
    for path in &mut args.input {
        *path = std::path::absolute(&*path)?;
    }
    if args.seam_mode != "simple" && args.seam_mode != "graphcut" {
        anyhow::bail!(
            "unsupported --seam-mode {} (supported: simple, graphcut)",
            args.seam_mode
        );
    }
    if args.seam_mincut_band > 256 {
        anyhow::bail!(
            "unsupported --seam-mincut-band {} (supported: 0..=256)",
            args.seam_mincut_band
        );
    }
    if args.seam_align != "on" && args.seam_align != "off" {
        anyhow::bail!(
            "unsupported --seam-align {} (supported: off, on)",
            args.seam_align
        );
    }
    if args.seam_level != "on" && args.seam_level != "off" {
        anyhow::bail!(
            "unsupported --seam-level {} (supported: off, on)",
            args.seam_level
        );
    }
    if args.seam_precision > 0 {
        anyhow::bail!(
            "unsupported --seam-precision {} (must be <= 0: negative log2 downscale of the seam solve, 0 = full resolution)",
            args.seam_precision
        );
    }
    parse_seam_init(&args.seam_init)?;
    parse_exposure_fusion_algorithm(&args.exposure_fusion_algorithm)?;
    // A typo in --blend must not silently render as multiband (every
    // downstream match has a `_ => Multiband` arm) and get persisted via
    // --write-project with no signal.
    if !matches!(
        args.blend.as_str(),
        "feather" | "linear" | "multiband" | "gradient"
    ) {
        anyhow::bail!(
            "unsupported --blend {} (supported: feather, linear, multiband, gradient)",
            args.blend
        );
    }
    let (gpu_on, gpu_device_id) = parse_gpu_selection(&args.gpu)?;
    // Subcommand-local --gpu (with device:id) must take effect: the runners
    // read AURASTITCH_GPU_DEVICE_ID, which real_main set/cleared from the
    // ROOT flag — without this re-set a subcommand device choice was
    // silently dropped in favor of the root value.
    match gpu_device_id.as_ref() {
        Some(id) => std::env::set_var("AURASTITCH_GPU_DEVICE_ID", id),
        None => std::env::remove_var("AURASTITCH_GPU_DEVICE_ID"),
    }

    if args.hdr_merge {
        let out = args
            .output
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("--hdr-merge requires --output"))?;
        if args.input.len() < 2 {
            anyhow::bail!("--hdr-merge requires at least 2 inputs");
        }
        let mut ignored: Vec<&str> = Vec::new();
        if args.hdr_workflow == "fusion" {
            ignored.push("--hdr-workflow fusion (always merge-to-HDR here)");
        }
        if args.raw_nr != "off" {
            ignored.push("--raw-nr");
        }
        if args.raw_ca != "off" {
            ignored.push("--raw-ca");
        }
        if args.raw_ca_scales.is_some() {
            ignored.push("--raw-ca-scales");
        }
        if args.raw_highlight_recovery {
            ignored.push("--raw-highlight-recovery");
        }
        if args.auto_detect_brackets {
            ignored.push("--auto-detect-brackets");
        }
        if !ignored.is_empty() {
            tracing::warn!(
                "--hdr-merge ignores: {} (performs merge + tone map only)",
                ignored.join(", ")
            );
        }
        let images: Vec<image::DynamicImage> = args
            .input
            .iter()
            .map(|p| {
                aurastitch_core::input::load_any_image(p, None, None)
                    .map_err(|e| anyhow::anyhow!("decode {}: {e}", p.display()))
            })
            .collect::<anyhow::Result<_>>()?;
        let exposure = if args.exposure.is_empty() {
            vec![1.0; images.len()]
        } else {
            args.exposure.clone()
        };
        let tm_params = aurastitch_core::hdr::ToneMapParams {
            exposure: args.tm_exposure,
            gamma: args.tm_gamma,
            operator: parse_tonemap_operator(&args.tonemap_operator)?,
            white_point: args.tm_white_point,
            ..Default::default()
        };
        let merged = aurastitch_core::hdr::merge_hdr_images(
            &images,
            &exposure,
            aurastitch_core::hdr::HdrMergeMethod::WeightedAverage,
            &tm_params,
        )?;
        merged.save(out)?;
        return Ok(());
    }

    let (project, project_path) = build_project_from_stitch_args(&args)?;
    let cache_dir = default_cache_dir(&args, &project_path);
    let backend = ba_backend_from_args(&args)?;
    let ram_cap_bytes = args.ram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024));
    let vram_cap_bytes = args.vram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024));
    let cache_compression = parse_cache_compression(&args.cache_compression)?;
    let cache_verify = parse_cache_verify_mode(&args.cache_verify)?;

    if let Some(p) = &args.write_project {
        project.save_json(p)?;
        tracing::info!("wrote project to {}", p.display());
        // If user only wanted a project, allow omitting --output.
        if args.output.is_none() && !args.final_render {
            return Ok(());
        }
    }

    let out_path = args
        .output
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing --output"))?
        .clone();
    let hdr_sample_format = parse_hdr_sample_format(&args.hdr_sample_format)?;
    let dng_f16_shift = match args.dng_f16_shift.as_deref() {
        Some(s) => parse_dng_f16_shift(s)?,
        None => None,
    };
    let mut tiff_opts = parse_tiff_opts(
        &args.compression,
        &args.bigtiff,
        hdr_sample_format,
        dng_f16_shift,
    )?;
    if project.output.format == "tiff16f" {
        tiff_opts.hdr_sample_format = aurastitch_core::export::options::HdrSampleFormat::Float16;
    }
    let exr_opts = parse_exr_opts(&args.exr_compression)?;

    if args.final_render {
        match args.final_render_profile {
            FinalRenderProfile::Baseline => {
                let (w, h) = project.editor.output_size();
                if w == 0 || h == 0 {
                    anyhow::bail!("final output size must be non-zero");
                }
                let inputs = load_project_inputs_abs(&project_path, &project);
                let masks = load_project_masks_abs(&project_path, &project)?;
                let params = match project.stitch_params.clone() {
                    Some(p) => p,
                    // Surface the validation error instead of panicking.
                    None => stitch_params_from_args(&args)?,
                };

                let result = aurastitch_core::final_render_baseline::render_baseline_panorama(
                    &inputs,
                    params,
                    aurastitch_core::final_render_baseline::BaselineRenderParams {
                        ba_backend: backend.clone(),
                        editor: project.editor.clone(),
                        masks,
                        patches: project.patches.clone(),
                        tile_size: args
                            .tile_size
                            .unwrap_or_else(|| {
                                let (w, h) = project.editor.output_size();
                                aurastitch_core::final_render_quality::final_render_tile_size_for(
                                    w, h,
                                )
                            })
                            .max(1),
                    },
                )?;
                result.preview_image.save(&out_path)?;
                if let Some(metrics_path) = args.metrics {
                    std::fs::write(
                        &metrics_path,
                        serde_json::to_string_pretty(&result.metrics)?,
                    )?;
                    tracing::info!("wrote metrics to {}", metrics_path.display());
                }
                return Ok(());
            }
            FinalRenderProfile::Quality => {
                let (w, h) = project.editor.output_size();
                let is_hdr_output = matches!(
                    project.output.format.as_str(),
                    "exr" | "tiff16f" | "tiff32f" | "dng"
                );
                let workflow = project.photometric.hdr_workflow;

                let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
                pipeline.set_gpu_enabled(gpu_on);
                pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes);
                pipeline.set_metrics_enabled(metrics_on);
                pipeline.set_memory_budget_bytes(ram_cap_bytes);
                configure_pipeline_cache(
                    &mut pipeline,
                    cache_compression,
                    cache_verify,
                    args.cache_shared,
                );

                if is_hdr_output && workflow == aurastitch_core::hdr::HdrWorkflow::MergeToHdr {
                    let raw_path = out_path.with_extension("rgbf32.raw");
                    let ckpt_path =
                        aurastitch_pipeline::render_checkpoint::checkpoint_path_for_raw(&raw_path);

                    let job_key = checkpoint_job_key(
                        "final_render_quality_rgbf32_v1",
                        &project,
                        w,
                        h,
                        gpu_on,
                    )?;

                    let mut tile_size = args
                        .tile_size
                        .unwrap_or_else(|| {
                            aurastitch_core::final_render_quality::final_render_tile_size_for(w, h)
                        })
                        .max(1);
                    if let Some(cap) = ram_cap_bytes {
                        let d = aurastitch_core::render::plan_memory_budget(
                            aurastitch_core::render::MemoryBudgetRequest {
                                // The RGB f32 (HDR) inner renders its tiles
                                // sequentially (only the u8 inner runs the
                                // worker pool), so its working set is not
                                // multiplied by a worker count.
                                threads: 1,
                                width: w,
                                height: h,
                                pixel_layout: aurastitch_core::render::RenderPixelLayout::RgbF32,
                                requested_tile_size: tile_size,
                                min_tile_size: 16,
                                scratch_tiles: 12,
                                prefer_spill_to_disk: true,
                                cap_bytes: Some(cap),
                            },
                        );
                        if !d.within_budget {
                            anyhow::bail!(
                                "final render RAM cap too low: cap={} estimated_peak={} min_tile={}",
                                cap,
                                d.estimated_peak_bytes,
                                d.effective_tile_size
                            );
                        }
                        tile_size = d.effective_tile_size;
                        tracing::info!(
                            cap_bytes = cap,
                            tile_size = tile_size,
                            spill_to_disk = d.spill_to_disk,
                            estimated_peak_bytes = d.estimated_peak_bytes,
                            "HDR final render memory budget decision"
                        );
                    }
                    pipeline.set_final_render_tile_size(tile_size);
                    let mut ckpt = aurastitch_pipeline::render_checkpoint::RenderCheckpointV1::new(
                        job_key.clone(),
                        w,
                        h,
                        tile_size,
                    );
                    if let Ok(Some(existing)) =
                        aurastitch_pipeline::render_checkpoint::load_checkpoint(&ckpt_path)
                    {
                        if existing.version == 1
                            && existing.job_key == job_key
                            && existing.out_w == w
                            && existing.out_h == h
                            && existing.tile_size == tile_size
                        {
                            ckpt = existing;
                            tracing::info!(
                                "resuming HDR final render from checkpoint {} ({} tiles done)",
                                ckpt_path.display(),
                                ckpt.completed_tiles.len()
                            );
                        } else {
                            tracing::warn!(
                                "ignoring incompatible checkpoint {}; starting new HDR render",
                                ckpt_path.display()
                            );
                            let _ = std::fs::remove_file(&ckpt_path);
                            let _ = std::fs::remove_file(&raw_path);
                        }
                    }

                    let resume_enabled = ckpt.prepare_resume(&raw_path, 12);
                    let mut mem = if resume_enabled {
                        aurastitch_core::render::MemmapTiledOutputRgbF32::new_resumable(
                            raw_path.clone(),
                        )
                    } else {
                        aurastitch_core::render::MemmapTiledOutputRgbF32::new(raw_path.clone())
                    };

                    let (metrics, _cameras, _exposure, _seam, run_stats, run_report) = {
                        let mut out = aurastitch_pipeline::render_checkpoint::
                            CheckpointingTiledOutputRgbF32::new(
                                &mut mem,
                                ckpt_path.clone(),
                                ckpt,
                                8,
                            );
                        let done = out.completed_set().clone();
                        let tiles_x = out.checkpoint().tiles_x();
                        let tile_filter = move |x: u32, y: u32, _tw: u32, _th: u32| {
                            let tx = x / tile_size.max(1);
                            let ty = y / tile_size.max(1);
                            let idx = ty.saturating_mul(tiles_x).saturating_add(tx);
                            !done.contains(&idx)
                        };

                        let res = pipeline.render_final_to_output_rgb_f32_filtered(
                            &project_path,
                            &project,
                            backend.clone(),
                            &mut out,
                            tile_filter,
                        )?;
                        out.flush()?;
                        res
                    };
                    mem.flush()?;
                    let rgb_f32 = mem.as_f32_slice()?;
                    let export_color =
                        resolve_export_color_for_format(&project, &project.output.format);
                    let xmp = build_xmp_for_output(&project, w, h, false);
                    encode_and_write_output_f32(
                        &out_path,
                        &project.output.format,
                        w,
                        h,
                        rgb_f32,
                        tiff_opts,
                        exr_opts,
                        export_color.primaries,
                        Some(export_color.icc_profile.as_slice()),
                        project_dng_camera_model(&project).as_deref(),
                        xmp.as_deref(),
                    )?;
                    if project.output.format.eq_ignore_ascii_case("exr") {
                        let mut icc_path = out_path.clone();
                        icc_path.set_extension("icc");
                        let _ = std::fs::write(icc_path, &export_color.icc_profile);
                    }
                    let _ = std::fs::remove_file(raw_path);
                    let _ = std::fs::remove_file(ckpt_path);

                    // (Optional: write metrics/gains/etc similar to below)
                    if let Some(metrics_path) = args.metrics.as_ref() {
                        let out = serde_json::json!({
                            "final_render_profile": "quality-hdr",
                            "metrics": metrics,
                            "pipeline": run_stats,
                            "run_report": run_report,
                            "cache": pipeline.cache.stats(),
                        });
                        std::fs::write(metrics_path, serde_json::to_string_pretty(&out)?)?;
                    }
                    return Ok(());
                }

                let raw_path = out_path.with_extension("rgba8.raw");
                let ckpt_path =
                    aurastitch_pipeline::render_checkpoint::checkpoint_path_for_raw(&raw_path);

                // Resume key: stable across restarts for the same project settings.
                let job_key =
                    checkpoint_job_key("final_render_quality_rgba8_v1", &project, w, h, gpu_on)?;

                let mut tile_size = args
                    .tile_size
                    .unwrap_or_else(|| {
                        aurastitch_core::final_render_quality::final_render_tile_size_for(w, h)
                    })
                    .max(1);
                if let Some(cap) = ram_cap_bytes {
                    let d = aurastitch_core::render::plan_memory_budget(
                        aurastitch_core::render::MemoryBudgetRequest {
                            threads: aurastitch_core::final_render_quality::default_render_threads()
                                as u32,
                            width: w,
                            height: h,
                            pixel_layout: aurastitch_core::render::RenderPixelLayout::Rgba8,
                            requested_tile_size: tile_size,
                            min_tile_size: 16,
                            scratch_tiles: 12,
                            prefer_spill_to_disk: true,
                            cap_bytes: Some(cap),
                        },
                    );
                    if !d.within_budget {
                        anyhow::bail!(
                            "final render RAM cap too low: cap={} estimated_peak={} min_tile={}",
                            cap,
                            d.estimated_peak_bytes,
                            d.effective_tile_size
                        );
                    }
                    tile_size = d.effective_tile_size;
                    tracing::info!(
                        cap_bytes = cap,
                        tile_size = tile_size,
                        spill_to_disk = d.spill_to_disk,
                        estimated_peak_bytes = d.estimated_peak_bytes,
                        "final render memory budget decision"
                    );
                }
                pipeline.set_final_render_tile_size(tile_size);
                let mut ckpt = aurastitch_pipeline::render_checkpoint::RenderCheckpointV1::new(
                    job_key.clone(),
                    w,
                    h,
                    tile_size,
                );
                if let Ok(Some(existing)) =
                    aurastitch_pipeline::render_checkpoint::load_checkpoint(&ckpt_path)
                {
                    if existing.version == 1
                        && existing.job_key == job_key
                        && existing.out_w == w
                        && existing.out_h == h
                        && existing.tile_size == tile_size
                    {
                        ckpt = existing;
                        tracing::info!(
                            "resuming final render from checkpoint {} ({} tiles done)",
                            ckpt_path.display(),
                            ckpt.completed_tiles.len()
                        );
                    } else {
                        tracing::warn!(
                            "ignoring incompatible checkpoint {}; starting new render",
                            ckpt_path.display()
                        );
                        let _ = std::fs::remove_file(&ckpt_path);
                        let _ = std::fs::remove_file(&raw_path);
                    }
                }

                let resume_enabled = ckpt.prepare_resume(&raw_path, 4);
                let mut mem = if resume_enabled {
                    aurastitch_core::render::MemmapTiledOutput::new_resumable(raw_path.clone())
                } else {
                    aurastitch_core::render::MemmapTiledOutput::new(raw_path.clone())
                };
                let (metrics, _cameras, _exposure, _seam, run_stats, run_report) = {
                    let mut out =
                        aurastitch_pipeline::render_checkpoint::CheckpointingTiledOutput::new(
                            &mut mem,
                            ckpt_path.clone(),
                            ckpt,
                            8,
                        );
                    let done = out.completed_set().clone();
                    let tiles_x = out.checkpoint().tiles_x();
                    let tile_filter = move |x: u32, y: u32, _tw: u32, _th: u32| {
                        let tx = x / tile_size.max(1);
                        let ty = y / tile_size.max(1);
                        let idx = ty.saturating_mul(tiles_x).saturating_add(tx);
                        !done.contains(&idx)
                    };

                    let res = pipeline.render_final_to_output_filtered(
                        &project_path,
                        &project,
                        backend.clone(),
                        &mut out,
                        tile_filter,
                    )?;
                    out.flush()?;
                    res
                };
                mem.flush()?;
                let rgba = mem.as_rgba8_slice()?;
                let xmp = build_xmp_for_output(&project, w, h, false);
                let export_color =
                    resolve_export_color_for_format(&project, &project.output.format);
                encode_and_write_output(
                    &out_path,
                    &project.output.format,
                    w,
                    h,
                    rgba,
                    aurastitch_core::export::options::JpegOptions {
                        quality: 95,
                        ..Default::default()
                    },
                    tiff_opts,
                    exr_opts,
                    xmp.as_deref(),
                    export_color.primaries,
                    Some(("AuraStitch", export_color.icc_profile.as_slice())),
                    project_dng_camera_model(&project).as_deref(),
                    aurastitch_core::export::formats::jxl::JxlColorSpec::from_output(
                        export_color.primaries,
                        export_color.encoding,
                    ),
                )?;
                if project.output.format.eq_ignore_ascii_case("exr") {
                    let mut icc_path = out_path.clone();
                    icc_path.set_extension("icc");
                    let _ = std::fs::write(icc_path, &export_color.icc_profile);
                }
                let _ = write_color_sidecar_json(&out_path, &project, &project.output.format);

                let base = out_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("panorama")
                    .to_string();
                let dir = out_path.parent().unwrap_or_else(|| Path::new("."));

                if let Some(exp) = _exposure.as_ref() {
                    let gains_path = dir.join(format!("{base}.gains.json"));
                    std::fs::write(&gains_path, serde_json::to_string_pretty(exp)?)?;
                    tracing::info!("wrote gains to {}", gains_path.display());
                }
                if let Some(seam_map) = _seam.as_ref() {
                    let seam_path = dir.join(format!("{base}.seam.png"));
                    std::fs::write(&seam_path, seam_preview_png_bytes(seam_map)?)?;
                    tracing::info!("wrote seam preview to {}", seam_path.display());
                }
                if let Some(out_dir) = args.mask_suggest_out.as_ref() {
                    let suggested = pipeline.suggest_exclude_masks(
                        &project_path,
                        &project,
                        backend.clone(),
                        args.mask_suggest_ghost_threshold,
                        args.mask_suggest_dev_ratio,
                    )?;
                    write_mask_images_to_dir(out_dir.as_path(), &suggested)?;

                    if let Some(plugin_id) = args.mask_suggest_semantic_plugin.as_deref() {
                        match pipeline.suggest_semantic_masks(&project_path, &project, plugin_id) {
                            Ok(suggested) => {
                                let tag = sanitize_id_for_filename(plugin_id);
                                let semantic_dir = out_dir.join(format!("semantic_{tag}"));
                                tracing::info!(
                                    plugin_id,
                                    count = suggested.len(),
                                    out_dir = %semantic_dir.display(),
                                    "computed semantic mask suggestions"
                                );
                                write_mask_images_to_dir(semantic_dir.as_path(), &suggested)?;
                            }
                            Err(e) => {
                                tracing::warn!(
                                    plugin_id,
                                    error = %e,
                                    "semantic mask suggestion failed; continuing"
                                );
                            }
                        }
                    }
                }
                if let Some(metrics_path) = args.metrics.as_ref() {
                    let out = serde_json::json!({
                        "final_render_profile": "quality",
                        "metrics": metrics,
                        "pipeline": run_stats,
                        "run_report": run_report,
                        "cache": pipeline.cache.stats(),
                    });
                    std::fs::write(metrics_path, serde_json::to_string_pretty(&out)?)?;
                    tracing::info!("wrote metrics to {}", metrics_path.display());
                }

                maybe_write_calibrated_project(
                    &args,
                    &project_path,
                    &project,
                    &mut pipeline,
                    backend.clone(),
                )?;

                let _ = std::fs::remove_file(raw_path);
                let _ = std::fs::remove_file(ckpt_path);
                return Ok(());
            }
        }
    }

    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(gpu_on);
    pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes);
    pipeline.set_metrics_enabled(metrics_on);
    pipeline.set_memory_budget_bytes(ram_cap_bytes);
    configure_pipeline_cache(
        &mut pipeline,
        cache_compression,
        cache_verify,
        args.cache_shared,
    );
    pipeline.set_preview_render_tile_size(
        args.tile_size
            .unwrap_or(aurastitch_core::final_render_quality::SMALL_OUTPUT_FINAL_RENDER_TILE_SIZE)
            .max(1),
    );
    let preview = pipeline.stitch_preview(&project_path, &project, backend.clone())?;
    let img = image::load_from_memory(&preview.preview_png)?;
    let rgba = img.to_rgba8();
    let xmp = build_xmp_for_output(&project, rgba.width(), rgba.height(), false);
    let export_color = resolve_export_color_for_format(&project, &project.output.format);
    encode_and_write_output(
        &out_path,
        &project.output.format,
        rgba.width(),
        rgba.height(),
        &rgba,
        aurastitch_core::export::options::JpegOptions {
            quality: 95,
            ..Default::default()
        },
        tiff_opts,
        exr_opts,
        xmp.as_deref(),
        export_color.primaries,
        Some(("AuraStitch", export_color.icc_profile.as_slice())),
        project_dng_camera_model(&project).as_deref(),
        aurastitch_core::export::formats::jxl::JxlColorSpec::from_output(
            export_color.primaries,
            export_color.encoding,
        ),
    )?;
    if project.output.format.eq_ignore_ascii_case("exr") {
        let mut icc_path = out_path.clone();
        icc_path.set_extension("icc");
        let _ = std::fs::write(icc_path, &export_color.icc_profile);
    }
    let _ = write_color_sidecar_json(&out_path, &project, &project.output.format);

    if let Some(out_dir) = args.mask_suggest_out.as_ref() {
        let suggested = pipeline.suggest_exclude_masks(
            &project_path,
            &project,
            backend.clone(),
            args.mask_suggest_ghost_threshold,
            args.mask_suggest_dev_ratio,
        )?;
        write_mask_images_to_dir(out_dir.as_path(), &suggested)?;

        if let Some(plugin_id) = args.mask_suggest_semantic_plugin.as_deref() {
            match pipeline.suggest_semantic_masks(&project_path, &project, plugin_id) {
                Ok(suggested) => {
                    let tag = sanitize_id_for_filename(plugin_id);
                    let semantic_dir = out_dir.join(format!("semantic_{tag}"));
                    tracing::info!(
                        plugin_id,
                        count = suggested.len(),
                        out_dir = %semantic_dir.display(),
                        "computed semantic mask suggestions"
                    );
                    write_mask_images_to_dir(semantic_dir.as_path(), &suggested)?;
                }
                Err(e) => {
                    tracing::warn!(
                        plugin_id,
                        error = %e,
                        "semantic mask suggestion failed; continuing"
                    );
                }
            }
        }
    }

    if let Some(metrics_path) = args.metrics.as_ref() {
        let out = serde_json::json!({
            "mode": "preview",
            "pipeline_stats": preview.stats,
            "run_report": preview.run_report,
            "cache": pipeline.cache.stats(),
        });
        std::fs::write(metrics_path, serde_json::to_string_pretty(&out)?)?;
        tracing::info!("wrote metrics to {}", metrics_path.display());
    }

    maybe_write_calibrated_project(
        &args,
        &project_path,
        &project,
        &mut pipeline,
        backend.clone(),
    )?;

    Ok(())
}

pub(crate) fn maybe_write_calibrated_project(
    args: &StitchArgs,
    project_path: &Path,
    project: &aurastitch_project::AuraProjectV1,
    pipeline: &mut aurastitch_pipeline::Pipeline,
    backend: aurastitch_core::ba_backend::BaBackend,
) -> anyhow::Result<()> {
    let Some(out_path) = args.write_project.as_ref() else {
        return Ok(());
    };
    let optimize = project.optimize.clone().unwrap_or_default();
    let wants_calib = optimize.optimize_lens
        || optimize.optimize_distortion
        || optimize.optimize_principal_point
        || optimize.self_calib.as_str() != "off"
        || optimize.vignetting.as_str() == "estimate"
        || optimize.ca.as_str() == "estimate";
    if !wants_calib {
        return Ok(());
    }

    let artifacts = pipeline.compute_final_artifacts(project_path, project, backend)?;
    let mut updated = project.clone();
    updated.editor = artifacts.project.editor.clone();
    updated.optimize = artifacts.project.optimize.clone();
    updated.images = artifacts.project.images.clone();
    updated.lens_groups = artifacts.ba.lens_groups.clone();

    if let Some(v) = artifacts.vignetting.as_ref() {
        for g in &mut updated.lens_groups {
            if let Some(p) = v.by_lens_group.get(&g.id).copied() {
                g.vignetting = Some(p);
            }
        }
    }
    if let Some(ca) = artifacts.chromatic_aberration.as_ref() {
        for g in &mut updated.lens_groups {
            if let Some(p) = ca.get(&g.id).copied() {
                g.chromatic_aberration = Some(p);
            }
        }
    }

    updated.save_json(out_path)?;
    tracing::info!(
        "wrote calibrated project (lens/vignetting/CA) to {}",
        out_path.display()
    );
    Ok(())
}

pub(crate) fn cmd_stitch(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        metrics_on,
        ..
    } = g;
    let Command::Stitch {
        input,
        out,
        project,
        template,
        preset,
        detector,
        assume_sequence,
        circular,
        dual_fisheye,
        fisheye_model,
        max_dimension,
        target_keypoints,
        ransac_threshold,
        min_inlier_ratio,
        ba_iterations,
        ba_convergence,
        format,
        jpeg_quality,
        jpeg_chroma,
        compression,
        bigtiff,
        hdr_sample_format,
        dng_f16_shift,
        exr_compression,
        bundle,
        dither,
        blend_planes,
        hdr_blend_planes,
        hdr_merge_using,
        exposure_fusion,
        exposure_fusion_single,
        exposure_fusion_algorithm,
        no_auto_level,
        level_from_lines,
        raw_nr,
        raw_ca,
        raw_ca_scales,
        raw_highlight_recovery,
        lens_kind,
        lens_circle,
        lens_fov_deg,
        level_second_pass,
        h_line,
        v_line,
        cache_dir,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let project_path = project.unwrap_or_else(|| {
        let stem = out
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("panorama")
            .to_string();
        out.with_file_name(format!("{stem}.aurastitch.json"))
    });
    let raw_preprocess = raw_preprocess_opt_from_args(
        &raw_nr,
        &raw_ca,
        raw_ca_scales.as_deref(),
        raw_highlight_recovery,
    )?;
    // Fail fast on a bad algorithm before the alignment spend
    // (the flattened flow validates up front in `run_stitch`).
    parse_exposure_fusion_algorithm(&exposure_fusion_algorithm)?;
    run_align(
        input,
        project_path.clone(),
        template,
        preset,
        detector,
        None,
        None,
        dual_fisheye,
        fisheye_model,
        max_dimension,
        target_keypoints,
        ransac_threshold,
        min_inlier_ratio,
        ba_iterations,
        ba_convergence,
        assume_sequence,
        circular,
        no_auto_level,
        level_from_lines,
        raw_preprocess,
        LensModelFlagArgs {
            lens_kind,
            lens_circle,
            lens_fov_deg,
        },
        level_second_pass,
        h_line,
        v_line,
        true,
    )?;
    // Exposure-fusion flags onto the freshly aligned project:
    // load-modify-save so the persisted intermediate project
    // carries the flags (a later `export --project` re-export
    // stays faithful — the flattened flow's `--write-project`
    // parity) and the render below sees the same photometric
    // state the flattened flow builds. `run_align` always wrote
    // a fresh project, so this is the fresh-run arm of
    // `apply_stitch_overrides_to_project`: unconditional, no
    // clap-default passthrough.
    {
        let mut proj = load_project_for_cli(&project_path)?;
        apply_stitch_subcommand_exposure_fusion(
            &mut proj,
            exposure_fusion,
            exposure_fusion_single,
            &exposure_fusion_algorithm,
        )?;
        proj.save_json(&project_path)?;
    }
    run_export(
        &project_path,
        out,
        format,
        jpeg_quality,
        jpeg_chroma,
        compression,
        bigtiff,
        hdr_sample_format,
        dng_f16_shift,
        exr_compression,
        bundle,
        None,
        cache_dir,
        "auto".to_string(),
        "auto".to_string(),
        dither,
        blend_planes,
        hdr_blend_planes,
        hdr_merge_using,
        false,
        gpu_on,
        metrics_on,
        vram_cap_bytes_global,
    )?;
    Ok(())
}

#[cfg(test)]
mod stitch_override_tests {
    use super::*;

    fn project_from_json(dir: &tempfile::TempDir, json: &str) -> aurastitch_project::AuraProjectV1 {
        let path = dir.path().join("project.json");
        std::fs::write(&path, json).unwrap();
        aurastitch_project::AuraProjectV1::load_json(&path).unwrap()
    }

    fn stitch_args(extra: &[&str]) -> StitchArgs {
        let mut argv = vec!["stitch", "--output", "out.png"];
        argv.extend_from_slice(extra);
        StitchArgs::try_parse_from(argv).unwrap()
    }

    /// `stitch --project` with no overriding flags must keep the project's
    /// own settings: clap reports defaults for flags the user never passed,
    /// and the historical unconditional assignment block reset every one of
    /// these fields (feather 37 -> 0, blend -> multiband, yaw -> 0, ...).
    #[test]
    fn project_settings_survive_stitch_project_with_no_flag_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = project_from_json(
            &dir,
            r#"{
                "version": 1,
                "images": [],
                "photometric": {
                    "feather_radius": 37,
                    "blend": "multiband",
                    "seam": "on",
                    "seam_init": "watershed",
                    "multiband_levels": 5,
                    "deghost": "on",
                    "mesh_nx": 33
                },
                "editor": {
                    "output_width": 100,
                    "output_height": 50,
                    "global_yaw_deg": 12.5,
                    "global_pitch_deg": -3.0,
                    "global_roll_deg": 0.0,
                    "projection": "Rectilinear"
                }
            }"#,
        );
        let args = stitch_args(&[]);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut project, true).unwrap();

        assert_eq!(project.photometric.feather_radius, 37);
        assert_eq!(project.photometric.blend, "multiband");
        assert_eq!(project.photometric.seam, "on");
        assert_eq!(
            project.photometric.seam_init,
            aurastitch_core::seam::SeamInit::Watershed
        );
        assert_eq!(project.photometric.multiband_levels, Some(5));
        assert_eq!(project.photometric.deghost, "on");
        assert_eq!(project.photometric.mesh_nx, Some(33));
        // Absent in the project: off, although new stitches switch it on.
        assert!(!project.photometric.seam_align);
        assert!(!project.photometric.seam_level);
        assert_eq!(project.editor.global_yaw_deg, 12.5);
        assert_eq!(project.editor.global_pitch_deg, -3.0);
        assert_eq!(
            project.editor.projection,
            aurastitch_core::types::Projection::Rectilinear
        );
    }

    /// Explicit flags that differ from the clap defaults still override the
    /// loaded project; a fresh (non-project) run keeps the historical
    /// everything-applies behavior.
    #[test]
    fn explicit_flag_overrides_and_fresh_runs_still_apply() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = project_from_json(
            &dir,
            r#"{ "version": 1, "images": [], "photometric": { "feather_radius": 37 } }"#,
        );
        let args = stitch_args(&["--feather-radius", "5"]);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut project, true).unwrap();
        assert_eq!(project.photometric.feather_radius, 5);

        let mut fresh = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        let args = stitch_args(&[]);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut fresh, false).unwrap();
        assert_eq!(fresh.photometric.feather_radius, 0);
        assert_eq!(fresh.editor.global_yaw_deg, 0.0);
    }

    /// Fusion-single flag plumbing (`--exposure-fusion-single`): fresh runs
    /// default it off, the flag sets the project field, and a loaded project
    /// keeps its own value when the flag is not passed.
    #[test]
    fn exposure_fusion_single_flag_overrides_project_field() {
        let dir = tempfile::tempdir().unwrap();

        // Fresh run, no flag: default off.
        let mut fresh = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        let args = stitch_args(&[]);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut fresh, false).unwrap();
        assert!(!fresh.photometric.exposure_fusion_single);

        // Fresh run with the flag: on.
        let args = stitch_args(&["--exposure-fusion-single"]);
        let mut fresh_flagged = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut fresh_flagged, false).unwrap();
        assert!(fresh_flagged.photometric.exposure_fusion_single);

        // Loaded project with the field set keeps it when the flag is
        // absent (clap-default passthrough).
        let mut loaded = project_from_json(
            &dir,
            r#"{ "version": 1, "images": [], "photometric": { "exposure_fusion": true, "exposure_fusion_single": true } }"#,
        );
        let args = stitch_args(&[]);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut loaded, true).unwrap();
        assert!(loaded.photometric.exposure_fusion_single);
        assert!(loaded.photometric.exposure_fusion);
    }

    /// Exposure-fusion algorithm flag plumbing (`--exposure-fusion-algorithm`):
    /// fresh runs use the default recipe, the flag selects the
    /// exposure-weighted one, a loaded project keeps its own value when the
    /// flag is not passed, and unknown values (including the retired
    /// `"ptgui13"`) are rejected.
    #[test]
    fn exposure_fusion_algorithm_flag_overrides_project_field() {
        let dir = tempfile::tempdir().unwrap();

        // Fresh run, no flag: the default recipe.
        let mut fresh = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        let args = stitch_args(&[]);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut fresh, false).unwrap();
        assert_eq!(
            fresh.photometric.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::Default
        );

        // Fresh run with the flag: the exposure-weighted recipe.
        let args = stitch_args(&["--exposure-fusion-algorithm", "ptgui12"]);
        let mut fresh_flagged = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut fresh_flagged, false).unwrap();
        assert_eq!(
            fresh_flagged.photometric.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::ExposureWeighted
        );

        // Loaded project with the field set keeps it when the flag is
        // absent (clap-default passthrough).
        let mut loaded = project_from_json(
            &dir,
            r#"{ "version": 1, "images": [], "photometric": { "exposure_fusion": true, "exposure_fusion_algorithm": "ptgui12" } }"#,
        );
        let args = stitch_args(&[]);
        apply_stitch_overrides_to_project(&args, dir.path(), &mut loaded, true).unwrap();
        assert_eq!(
            loaded.photometric.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::ExposureWeighted
        );

        // Unknown values are rejected with the supported set named — including
        // the retired "ptgui13".
        let err = parse_exposure_fusion_algorithm("ptgui11").unwrap_err();
        assert!(format!("{err}").contains("default, ptgui12"));
        let err = parse_exposure_fusion_algorithm("ptgui13").unwrap_err();
        assert!(format!("{err}").contains("default, ptgui12"));
    }

    /// The `stitch` subcommand's exposure-fusion plumbing
    /// (`apply_stitch_subcommand_exposure_fusion`): `run_align` always
    /// writes a fresh project on this surface, so the flags apply
    /// unconditionally — the flattened flow's fresh-run arm — and an
    /// invalid algorithm value errors instead of being silently ignored.
    #[test]
    fn stitch_subcommand_exposure_fusion_flags_apply_to_fresh_project() {
        let dir = tempfile::tempdir().unwrap();

        // Fresh project, flags absent: the clap defaults apply (off / off /
        // the default fused recipe) — unconditional, like the flattened
        // flow's fresh runs.
        let mut fresh = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        apply_stitch_subcommand_exposure_fusion(&mut fresh, false, false, "default").unwrap();
        assert!(!fresh.photometric.exposure_fusion);
        assert!(!fresh.photometric.exposure_fusion_single);
        assert_eq!(
            fresh.photometric.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::Default
        );

        // Both flags on, the
        // exposure-weighted recipe selected.
        let mut flagged = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        apply_stitch_subcommand_exposure_fusion(&mut flagged, true, false, "ptgui12").unwrap();
        assert!(flagged.photometric.exposure_fusion);
        assert_eq!(
            flagged.photometric.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::ExposureWeighted
        );

        // Fusion-single rides along when passed together with the fusion
        // flag (the render consults it only when fusion is on).
        let mut single = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        apply_stitch_subcommand_exposure_fusion(&mut single, true, true, "default").unwrap();
        assert!(single.photometric.exposure_fusion);
        assert!(single.photometric.exposure_fusion_single);

        // An invalid algorithm value errors (the dispatch also fails fast
        // on it before the alignment spend) — the retired "ptgui13" too.
        let mut project = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        let err = apply_stitch_subcommand_exposure_fusion(&mut project, true, false, "ptgui11")
            .unwrap_err();
        assert!(format!("{err}").contains("default, ptgui12"));
        let mut project = project_from_json(&dir, r#"{ "version": 1, "images": [] }"#);
        let err = apply_stitch_subcommand_exposure_fusion(&mut project, true, false, "ptgui13")
            .unwrap_err();
        assert!(format!("{err}").contains("default, ptgui12"));
    }
}
