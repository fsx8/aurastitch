//! The `align` command, rig templates and project image management.

use super::*;

/// Parse `idx=x1,y1,x2,y2` straighten-constraint flag values into typed
/// constraints (vertical lines first, then horizontal — the same order the
/// legacy root-stitch parser produces). Malformed values error: the align/
/// stitch subcommand flags are a fresh surface and a typo'd constraint
/// silently doing nothing would be worse than a loud failure.
pub(crate) fn parse_straighten_constraint_flag_values(
    h_line: &[String],
    v_line: &[String],
) -> anyhow::Result<Vec<aurastitch_core::types::StraightenConstraint>> {
    fn parse_kind(
        kind: &'static str,
        values: &[String],
    ) -> anyhow::Result<Vec<aurastitch_core::types::StraightenConstraint>> {
        let mut out = Vec::new();
        for s in values {
            let fail = |msg: String| anyhow::anyhow!("invalid --{kind}-line value '{s}': {msg}");
            let (k, v) = s
                .split_once('=')
                .ok_or_else(|| fail("expected idx=x1,y1,x2,y2".to_string()))?;
            let image_idx: u32 = k
                .parse()
                .map_err(|e| fail(format!("bad image index: {e}")))?;
            let parts: Vec<&str> = v.split(',').collect();
            if parts.len() != 4 {
                return Err(fail("expected idx=x1,y1,x2,y2".to_string()));
            }
            let mut coords = [0.0f64; 4];
            for (slot, p) in coords.iter_mut().zip(parts.iter()) {
                *slot = p
                    .parse::<f64>()
                    .map_err(|e| fail(format!("bad coordinate: {e}")))?;
            }
            out.push(match kind {
                "v" => aurastitch_core::types::StraightenConstraint::VerticalLine {
                    image_idx,
                    point_a: [coords[0], coords[1]],
                    point_b: [coords[2], coords[3]],
                },
                _ => aurastitch_core::types::StraightenConstraint::HorizontalLine {
                    image_idx,
                    point_a: [coords[0], coords[1]],
                    point_b: [coords[2], coords[3]],
                },
            });
        }
        Ok(out)
    }

    let mut constraints = parse_kind("v", v_line)?;
    constraints.extend(parse_kind("h", h_line)?);
    Ok(constraints)
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_align(
    input: Vec<PathBuf>,
    output: PathBuf,
    template: Option<PathBuf>,
    preset: String,
    detector: String,
    report: Option<PathBuf>,
    debug_dir: Option<PathBuf>,
    dual_fisheye: bool,
    fisheye_model: String,
    max_dimension: u32,
    target_keypoints: u32,
    ransac_threshold: f32,
    min_inlier_ratio: f32,
    ba_iterations: u32,
    ba_convergence: f64,
    assume_sequence: bool,
    circular: bool,
    no_auto_level: bool,
    level_from_lines: bool,
    raw_preprocess: Option<aurastitch_core::raw::RawPreprocessParams>,
    lens_model: LensModelFlagArgs,
    level_second_pass: bool,
    h_line: Vec<String>,
    v_line: Vec<String>,
    emit_summary_to_stdout: bool,
) -> anyhow::Result<()> {
    use aurastitch_core::alignment::*;

    // Straighten-constraint flag values (strict parse: the subcommand flags
    // are a fresh surface, so malformed values error instead of being
    // silently skipped like the legacy root-stitch parser does).
    let straighten_constraints = parse_straighten_constraint_flag_values(&h_line, &v_line)?;

    let mut input = input;
    let tmpl: Option<aurastitch_project::TemplateV1> = if let Some(tpath) = template.as_ref() {
        Some(
            aurastitch_project::TemplateV1::load_json(tpath)
                .map_err(|e| ExitCodeError::new(11, format!("template load failed: {e:#}")))?,
        )
    } else {
        None
    };
    let mut rig_for_project: Option<aurastitch_project::ProjectRigV1> = None;
    if let Some(t) = tmpl.as_ref() {
        if let Some(rig) = t.settings.rig.as_ref() {
            if !dual_fisheye {
                let dir = common_parent_dir(&input);
                let (ordered, proj_rig) =
                    build_rig_project_from_template_single_instance(rig, &input, dir.as_deref())?;
                input = ordered;
                rig_for_project = Some(proj_rig);
            } else {
                tracing::warn!("rig template ignored for --dual-fisheye align");
            }
        }
    }

    if input.is_empty() || (input.len() < 2 && !dual_fisheye) {
        return Err(
            aurastitch_core::alignment::AlignmentError::InsufficientImages(input.len()).into(),
        );
    }

    // Build alignment config based on preset
    let preset_key = preset.trim().to_ascii_lowercase();
    let mut config = match preset_key.as_str() {
        "fast" => AlignmentPipelineConfig::fast(),
        "accurate" => AlignmentPipelineConfig::accurate(),
        "balanced" | "default" => AlignmentPipelineConfig::default(),
        other => anyhow::bail!("unknown --preset '{other}' (supported: fast|balanced|accurate)"),
    };

    // Override with specific parameters
    config.feature_config.max_dimension = max_dimension;
    config.feature_config.target_keypoints = target_keypoints;
    config.feature_config.detector = match detector.trim().to_ascii_lowercase().as_str() {
        "orb" => features::FeatureDetector::Orb,
        "sift" => features::FeatureDetector::Sift,
        "akaze" => features::FeatureDetector::Akaze,
        "orb_rust" | "orb-rust" => features::FeatureDetector::OrbRust,
        other => anyhow::bail!("unknown --detector '{other}' (supported: orb_rust; historical fixture aliases stay accepted)"),
    };
    config.ransac_config.inlier_threshold_px = ransac_threshold;
    config.ransac_config.min_inlier_ratio = min_inlier_ratio;
    config.placement_config.max_iterations = ba_iterations;
    config.placement_config.convergence_threshold = ba_convergence;
    config.generate_debug_artifacts = debug_dir.is_some();
    // `--no-auto-level`: metadata placement stays enabled (priors still seed
    // the solve), but the gravity-consistent leveling of the solved poses is
    // suppressed. Passing a config here is behavior-neutral otherwise: the
    // pipeline merges file-derived priors over it with the same defaults the
    // no-config path would use.
    if no_auto_level {
        config.metadata_placement = Some(aurastitch_core::alignment::MetadataPlacementConfig {
            auto_level: false,
            ..Default::default()
        });
    }

    // The line estimator assumes rotation-only panorama geometry and pinhole
    // bearings. Explicit leveling constraints and the second pass take
    // precedence; the project pipeline makes the same eligibility decision.
    let template_allows_line_level = tmpl.as_ref().is_none_or(|t| {
        matches!(
            t.settings.stitch_mode,
            aurastitch_core::types::StitchMode::Panorama
        ) && t.settings.rig.is_none()
            && t.settings.stereo.is_none()
            && !t.settings.optimize.as_ref().is_some_and(|o| {
                o.level_second_pass || o.optimize_viewpoint || !o.fixed_images.is_empty()
            })
            && (lens_model.lens_kind.is_some()
                || t.settings
                    .lens_groups
                    .iter()
                    .all(|g| g.kind == aurastitch_core::lens::LensModelKind::PinholeRadtan))
    });
    // The camera-up fallback needs the same rotation-only, constraint-free
    // geometry as the line estimator but no pinhole bearings.
    config.camera_up_level_fallback = !no_auto_level
        && !dual_fisheye
        && rig_for_project.is_none()
        && !level_second_pass
        && straighten_constraints.is_empty()
        && tmpl.as_ref().is_none_or(|t| {
            matches!(
                t.settings.stitch_mode,
                aurastitch_core::types::StitchMode::Panorama
            ) && t.settings.rig.is_none()
                && t.settings.stereo.is_none()
                && !t.settings.optimize.as_ref().is_some_and(|o| {
                    o.level_second_pass || o.optimize_viewpoint || !o.fixed_images.is_empty()
                })
        });
    let lens_allows_line_level = parse_lens_model_flags(&lens_model)?
        .is_none_or(|(kind, _)| kind == aurastitch_core::lens::LensModelKind::PinholeRadtan);
    config.line_level_fallback = level_from_lines
        && !no_auto_level
        && !dual_fisheye
        && rig_for_project.is_none()
        && !level_second_pass
        && straighten_constraints.is_empty()
        && matches!(
            config.feature_config.detector,
            features::FeatureDetector::OrbRust
        )
        && template_allows_line_level
        && lens_allows_line_level;

    // Pair selection
    if assume_sequence {
        config.pair_config.heuristic = pairs::PairSelectionHeuristic::Sequential;
    }
    // Circular panoramas connect the first and last image; controlled by
    // --circular (previously accepted but silently ignored).
    config.pair_config.circular = circular;

    // Apply control point assistant settings from template.
    if let Some(t) = tmpl.as_ref() {
        let s = t
            .settings
            .control_point_assistant
            .sensitivity_preset
            .trim()
            .to_ascii_lowercase();
        config.sensitivity_preset = match s.as_str() {
            "dark_low_texture" | "dark" | "night" => MatchingSensitivityPreset::DarkLowTexture,
            _ => MatchingSensitivityPreset::Default,
        };
        config.assistant.missing_pairs_cap =
            t.settings.control_point_assistant.missing_pairs_cap.max(1);
        config.cp_exclusion.exclude_from_mask_red =
            t.settings.control_point_assistant.exclude_from_mask_red;
        config.cp_exclusion.mask_red_threshold =
            t.settings.control_point_assistant.mask_red_threshold;
    }

    // The one-shot rig solve reuses the configured detector; `config` itself
    // moves into the pipeline below. (`FeatureDetector` is Copy.)
    let oneshot_detector = config.feature_config.detector;
    let pipeline = AlignmentPipeline::new(config);

    // Run alignment
    /// What the one-shot rig solve contributes to the project build (the
    /// full solve result is consumed by the report conversion above).
    struct OneshotRigAlignInfo {
        lens: aurastitch_core::lens::LensParams,
        mean_residual_px: Option<f64>,
    }
    let mut oneshot_rig: Option<OneshotRigAlignInfo> = None;

    let (mut result, final_inputs, final_masks): (
        AlignmentResult,
        Vec<PathBuf>,
        std::collections::BTreeMap<u32, PathBuf>,
    ) = if dual_fisheye {
        let base_params = match fisheye_model.trim().to_ascii_lowercase().as_str() {
            // The committed flag default: a plain circular-fisheye rig at the
            // canonical yaw placement (0/180, split halves, auto mask, back
            // flip) — same geometry the presets carry, without their
            // vendor-specific resize. ('' tolerates an empty override.)
            "circular" | "" => dual_fisheye::DualFisheyeParams::default(),
            "ricoh_theta" | "rico-theta" => dual_fisheye::Oneshot360Config::ricoh_theta().params,
            "insta360" => dual_fisheye::Oneshot360Config::insta360().params,
            "gopro_max" | "gopro-max" => dual_fisheye::Oneshot360Config::gopro_max().params,
            other => anyhow::bail!(
                "unknown --fisheye-model '{other}' (supported: circular|ricoh_theta|insta360|gopro_max)"
            ),
        };

        // We need to save the split images so they can be used in the project.
        let project_dir = output.parent().unwrap_or_else(|| Path::new("."));
        let assets_dir = project_dir.join("assets");
        std::fs::create_dir_all(&assets_dir)?;

        // Flat per-output list: (project path, alignment image, mask path).
        // Sequential ids preserve the historical front=2i/back=2i+1
        // numbering for inputs that split; .insp sources that pass through
        // (stitched equirect / single-eye) occupy one slot instead of two.
        let mut outputs: Vec<(PathBuf, image::DynamicImage, Option<PathBuf>)> = Vec::new();

        for (i, path) in input.iter().enumerate() {
            if aurastitch_core::insp::is_insp_path(path) {
                // .insp 360-photo ingest (read directly, no extension
                // renaming). The detected variant decides between splitting and
                // pass-through; recognized rig quirks adjust the split params
                // (eye centering, rotation fix).
                match aurastitch_core::insp::plan_insp_ingest(path, &base_params)? {
                    aurastitch_core::insp::InspIngestDecision::SplitDualFisheye(params) => {
                        tracing::info!(
                            "one-shot ingest: {} split as dual-fisheye (front yaw {}, back yaw {}, rotate_180={})",
                            path.display(),
                            params.front_yaw_offset_deg,
                            params.back_yaw_offset_deg,
                            params.rotate_180
                        );
                        push_dual_fisheye_split(&mut outputs, path, i, &assets_dir, &params)?;
                    }
                    aurastitch_core::insp::InspIngestDecision::PassThrough { reason } => {
                        tracing::info!(
                            "one-shot ingest: {} passes through ({reason})",
                            path.display()
                        );
                        let image = aurastitch_core::input::load_any_image(path, None, None)?;
                        outputs.push((path.clone(), image, None));
                    }
                }
                continue;
            }
            push_dual_fisheye_split(&mut outputs, path, i, &assets_dir, &base_params)?;
        }

        let mut all_split_paths = Vec::new();
        let mut all_images = Vec::new();
        let mut all_masks = std::collections::BTreeMap::new();
        for (id, (path, image, mask)) in outputs.into_iter().enumerate() {
            all_split_paths.push(path);
            all_images.push(image);
            if let Some(mask) = mask {
                all_masks.insert(id as u32, mask);
            }
        }

        // Single stacked source (front + back eye): the split already knows
        // the rig geometry (yaw offsets + circular fisheye), so the poses
        // come from the rig prior and overlap-ring control points only
        // corroborate/refine. The generic free rotation solve is degenerate
        // for a 180°-apart pair (it lands on a ~180° roll at a swept focal
        // that misreads the fisheye eyes as narrow rectilinear views) and
        // must not define the geometry.
        let alignment_result = if all_images.len() == 2 {
            let rig_cfg = OneshotSolveConfig {
                detector: oneshot_detector,
                ..Default::default()
            };
            let rig = solve_oneshot_rig(&all_images, &base_params, &rig_cfg)?;
            tracing::info!(
                "one-shot rig solve: {} pair(s), CP-refined={}, ring CPs={}, lens {:?} {:?} fov {:.0}deg",
                rig.stats.pairs.len(),
                rig.stats.refined,
                rig.stats.control_points,
                rig.lens.kind,
                rig.lens.fisheye.format,
                rig.lens.fisheye.fov_deg
            );
            oneshot_rig = Some(OneshotRigAlignInfo {
                lens: rig.lens,
                mean_residual_px: rig.mean_residual_px(),
            });
            rig.to_alignment_result()?
        } else {
            pipeline.align_images(&all_images, None)?
        };
        (alignment_result, all_split_paths, all_masks)
    } else {
        (
            // RAW preprocess flags thread into the alignment loading path too
            // (raster inputs ignore them); the dual-fisheye branch has its own
            // import pipeline and does not take them.
            pipeline.align_paths_with_raw_preprocess(&input, raw_preprocess.as_ref())?,
            input.clone(),
            std::collections::BTreeMap::new(),
        )
    };

    // Create project from alignment result
    let project_dir = output.parent().unwrap_or_else(|| Path::new("."));
    // Ensure output dir exists so we can canonicalize it for robust relative path generation.
    std::fs::create_dir_all(project_dir)
        .with_context(|| format!("create {}", project_dir.display()))?;
    let mut masks = std::collections::BTreeMap::new();
    for (id, path) in final_masks {
        let rel_path = project_rel_path(project_dir, &path)
            .with_context(|| format!("relativize mask path {}", path.display()))?;
        masks.insert(
            id,
            aurastitch_project::MaskRefV1 {
                path: rel_path,
                content_hash: None, // Could compute but let's keep it simple
                width: None,
                height: None,
            },
        );
    }

    let images = final_inputs
        .iter()
        .enumerate()
        .map(|(i, p): (usize, &PathBuf)| {
            let (source_metadata, embedded_lens_profile) =
                aurastitch_core::input::summarize_input_metadata(p.as_path())
                    .unwrap_or((None, None));
            aurastitch_project::ProjectImageV1 {
                id: i as u32,
                image: aurastitch_project::ImageRef {
                    path: project_rel_path(project_dir, p).unwrap_or_else(|_| p.clone()),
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

    let control_points = if !result.control_points.is_empty() {
        let cps: Vec<aurastitch_core::control_points::ControlPoint> = result
            .control_points
            .iter()
            .enumerate()
            .map(|(i, cp)| aurastitch_core::control_points::ControlPoint {
                id: Some(format!("auto_{}", i)),
                image_i: cp.image_i,
                image_j: cp.image_j,
                point_i: [cp.x_i as f64, cp.y_i as f64],
                point_j: [cp.x_j as f64, cp.y_j as f64],
                enabled: Some(true),
                weight: Some(1.0),
            })
            .collect();
        Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: cps,
            },
        ))
    } else {
        None
    };

    let mut project = aurastitch_project::AuraProjectV1 {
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
        control_points,
        masks,
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::for_new_capture(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            projection: aurastitch_core::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    if let Some(t) = tmpl.as_ref() {
        t.settings.apply_to_project(&mut project);
    }

    if no_auto_level {
        project.metadata_placement.auto_level = false;
    }
    if level_from_lines {
        project.metadata_placement.level_from_lines = true;
    }

    // Explicit `--raw-*` flags win over template photometric defaults: the
    // flags fed the alignment decode above, so the render must decode the
    // same way.
    if let Some(raw_preprocess) = raw_preprocess.as_ref() {
        project.photometric.raw_preprocess = raw_preprocess.clone();
    }

    if rig_for_project.is_some() {
        project.rig = rig_for_project;
    }

    if let Some(rig) = oneshot_rig.as_ref() {
        // One-shot rig path: the lens model is part of the rig geometry
        // (circular equidistant fisheye), not an inference from image sizes.
        // One shared fisheye group bound to every split eye; the explicit
        // --lens-kind flags below can still override the user's choice.
        // `rig.lens` was derived from the split eye's full dimensions in the
        // solver, so it matches the stored PNGs exactly.
        let group = aurastitch_core::lens::LensGroup {
            id: "lg0".to_string(),
            kind: rig.lens.kind,
            params: rig.lens,
            locks: Default::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };
        for img in project.images.iter_mut() {
            img.lens_group_id = Some(group.id.clone());
        }
        project.lens_groups = vec![group];
    }
    ensure_project_lens_groups(project_dir, &mut project)?;
    apply_lens_model_flags(project_dir, &mut project, &lens_model)?;
    aurastitch_project::resolve_project_camera_metadata(
        &mut project,
        &load_global_camera_sensor_db()?,
        None,
        aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
    )?;
    aurastitch_project::refresh_project_metadata_placement(&mut project, None, true);

    // Straighten constraints from the subcommand flags. Inert for the solve
    // itself: they feed the level-in-second-pass pass below (while its flag
    // is on) and stay recorded on the project for later PE editing. The
    // persisted-solution inputs hash covers them only while the flag is on,
    // so default-off projects keep their historical hash bytes.
    if !straighten_constraints.is_empty() {
        project.straighten_constraints = Some(straighten_constraints);
    }

    // Level-in-second-pass (horizon from line constraints): the CLI flag sets
    // the project field, and a project that carries the flag (CLI flag or
    // template optimize) levels the freshly solved poses BEFORE the camera
    // solution is persisted — the persisted-solution echo path skips both BA
    // and the pass, so an unleveled stored solution would stay unleveled
    // forever. Framing below then sees the same leveled poses the stored
    // solution carries (ADR-0004 keeps framing here, out of render). The
    // one-shot rig prior solve is skipped explicitly: the rig geometry holds
    // those poses intentionally (same policy as the pipeline stage's
    // pose-preservation contracts, which a template-rig project hits inside the
    // stage with the same warning style).
    let mut level_pass_warnings: Vec<String> = Vec::new();
    if level_second_pass {
        project
            .optimize
            .get_or_insert_with(aurastitch_project::ProjectOptimizeV1::default)
            .level_second_pass = true;
    }
    if project
        .optimize
        .as_ref()
        .is_some_and(|o| o.level_second_pass)
    {
        if oneshot_rig.is_some() {
            level_pass_warnings.push(
                "level_second_pass skipped for this solve: the one-shot rig prior holds the poses intentionally; poses left as solved".to_string(),
            );
        } else {
            let image_sizes: Vec<(u32, u32)> =
                result.detections.iter().map(|d| d.dimensions).collect();
            let (cameras, warnings) = aurastitch_pipeline::apply_level_second_pass_to_alignment(
                &project,
                image_sizes,
                std::mem::take(&mut result.cameras),
            )?;
            result.cameras = cameras;
            level_pass_warnings = warnings;
        }
    }
    // Surface the pass's skips the way alignment warnings surface: the
    // report's diagnostics channel (the `--report` JSON) plus the log.
    for w in &level_pass_warnings {
        tracing::warn!("{w}");
        result.report.diagnostics.push(AlignmentDiagnostic {
            level: aurastitch_core::alignment::report::DiagnosticLevel::Warning,
            category: aurastitch_core::alignment::report::DiagnosticCategory::Optimization,
            message: w.clone(),
            suggestion: None,
            affected_images: Vec::new(),
            affected_pairs: Vec::new(),
        });
    }

    // Non-pinhole lens groups (fisheye): the standalone solve above is
    // pinhole-only, so its poses and focal do not describe these lenses
    // (framing from them oversized a 180-degree fisheye set 2.2x against the
    // optimum). Re-solve through the model-aware pipeline BA, frame from those
    // cameras and persist them: they are exactly what the render would solve. A
    // throwaway cache keeps the project dir clean.
    let mut model_aware_solution: Option<(Vec<aurastitch_core::types::CameraPose>, f64)> = None;
    if oneshot_rig.is_none()
        && !dual_fisheye
        && project.control_points.is_some()
        && project
            .lens_groups
            .iter()
            .any(|g| g.kind != aurastitch_core::lens::LensModelKind::PinholeRadtan)
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let cache = std::env::temp_dir().join(format!(
            "aurastitch-align-lens-{}-{nanos}",
            std::process::id()
        ));
        let mut pipe = aurastitch_pipeline::Pipeline::new(cache.clone());
        let solved = pipe.compute_alignment_artifacts(
            &output,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        );
        drop(pipe);
        // Created for this call only.
        let _ = std::fs::remove_dir_all(&cache);
        match solved {
            Ok(art) if art.cameras.len() == result.cameras.len() => {
                tracing::info!(
                    "lens-model solve: {:.3} px mean reprojection ({} cameras)",
                    art.ba.mean_reprojection_error,
                    art.cameras.len()
                );
                result.cameras = art.cameras.clone();
                model_aware_solution = Some((art.cameras, art.ba.mean_reprojection_error));
            }
            Ok(art) => tracing::warn!(
                "lens-model solve returned {} cameras for {} images; framing from the pinhole solve",
                art.cameras.len(),
                result.cameras.len()
            ),
            Err(err) => tracing::warn!(
                "lens-model solve failed ({err:#}); framing from the pinhole solve"
            ),
        }
    }

    // Frame the output to the actual panorama content (optimal size plus crop).
    // Without this, a partial (<360deg) panorama is rendered into a full
    // 360x180 canvas, leaving large black borders. Skipped for dual-fisheye
    // (split images have their own framing), and skipped when a template pins
    // explicit output dimensions (the user asked for those).
    let template_pins_output = tmpl
        .as_ref()
        .map(|t| t.settings.editor.output_width > 0 && t.settings.editor.output_height > 0)
        .unwrap_or(false);
    if !dual_fisheye && !template_pins_output {
        let image_sizes: Vec<(u32, u32)> = result.detections.iter().map(|d| d.dimensions).collect();
        if let Some(opt) =
            aurastitch_core::panorama::compute_optimal_output(&result.cameras, &image_sizes)
        {
            opt.apply_to(&mut project.editor);
            tracing::info!(
                "optimal output: crop {}x{} on {}x{} base (global_yaw {:.1}deg, content hfov {:.0}deg vfov {:.0}deg, projection {:?})",
                opt.crop.width,
                opt.crop.height,
                opt.base_width,
                opt.base_height,
                opt.global_yaw_deg,
                opt.hfov_deg,
                opt.vfov_deg,
                opt.suggested_projection
            );
        }
    }

    // Persist the solved cameras so render/export can reuse the alignment
    // without re-solving. The stored inputs hash makes the copy
    // self-invalidating when control points or images change; workflows that
    // explicitly re-optimize (self-calibration, keep-existing) ignore it.
    // Content hashes are materialized first so the hash computed here matches
    // the one the render pipeline computes after its hash refresh (a
    // path-vs-content mismatch would make every solution look stale).
    // Full-content v2 identity:
    // legacy v1 prefix digests are upgraded here too, and the mtime+size
    // metadata is recorded so the saved project takes the refresh's warm
    // metadata-hint path (no per-operation re-hash until a source changes).
    // Dual-fisheye splits inputs, so pose/image counts may disagree — skip.
    // Files hash independently: in parallel (a 12 x 25 MB DNG set spent
    // ~0.7 s here sequentially).
    {
        use rayon::prelude::*;
        project.images.par_iter_mut().for_each(|img| {
            if img.image.content_hash.is_none()
                || img.image.hash_algorithm != aurastitch_project::HASH_ALGORITHM_FULL_V2
            {
                let abs = project_dir.join(&img.image.path);
                // Stat BEFORE hashing (same direction as the pipeline refresh):
                // if the file changes in the stat→hash window the recorded
                // mtime+size describe the OLDER file, so the next refresh sees a
                // metadata mismatch and re-hashes — self-correcting. Statting
                // after the hash would instead pin the NEWER mtime onto the
                // OLDER bytes' digest, and the warm hint would keep that stale
                // digest forever.
                let stat = std::fs::metadata(&abs).ok();
                let (mtime, size) = match &stat {
                    Some(m) => (
                        m.modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| aurastitch_project::image_mtime_key(&d)),
                        Some(m.len()),
                    ),
                    None => (None, None),
                };
                if let Ok(h) = aurastitch_project::compute_image_hash_v2(&abs) {
                    aurastitch_project::record_image_hash_v2(&mut img.image, h, mtime, size);
                }
            }
        });
    }
    // The standalone alignment solve above runs through the pinhole+radtan
    // mapping only. When the lens-model flags put the groups on a different
    // input model (fisheye-equidistant), the poses just solved do NOT match
    // the project's lens model — persisting them would let export/preview
    // reuse a wrong-model solution (the inputs hash covers the group values,
    // not the model the solve actually used). Skip persistence instead;
    // export/preview re-solve fresh through the pipeline BA, which is
    // model-aware. Pinhole projects keep the legacy persistence exactly.
    // The one-shot rig path persists even though its lens is fisheye: the
    // poses were solved THROUGH the fisheye model (each carries its lens
    // params), which is exactly the reuse check's non-pinhole condition.
    if oneshot_rig.is_some() {
        if let Some(solution) = aurastitch_project::build_camera_solution_with_placement(
            &project,
            &result.cameras,
            "align:oneshot_rig_prior",
            oneshot_rig
                .as_ref()
                .and_then(|r| r.mean_residual_px)
                .unwrap_or(0.0),
            None,
        ) {
            project.camera_solution = Some(solution);
        }
    } else if project
        .lens_groups
        .iter()
        .all(|g| g.kind == aurastitch_core::lens::LensModelKind::PinholeRadtan)
    {
        if let Some(solution) = aurastitch_project::build_camera_solution_with_placement(
            &project,
            &result.cameras,
            &format!("align:{}", detector.trim().to_ascii_lowercase()),
            result.report.summary.mean_reprojection_error_px as f64,
            result.report.placement_summary.clone(),
        ) {
            project.camera_solution = Some(solution);
        }
    } else if let Some((cameras, error)) = &model_aware_solution {
        if let Some(solution) = aurastitch_project::build_camera_solution(
            &project,
            cameras,
            "align:lens-model-pipeline",
            *error,
        ) {
            project.camera_solution = Some(solution);
        }
    } else {
        tracing::info!(
            "lens model is non-pinhole; not persisting the alignment solve \
             (export/preview re-solve through the model-aware pipeline BA)"
        );
    }

    project.save_json(&output)?;
    tracing::info!("Wrote aligned project to {}", output.display());

    // Write report if requested
    if let Some(report_path) = report {
        result.report.save_to_file(&report_path)?;
        tracing::info!("Wrote alignment report to {}", report_path.display());
    }

    // Save debug artifacts if requested
    if let Some(debug_path) = debug_dir {
        if let Some(artifacts) = result.debug_artifacts.as_ref() {
            artifacts.save_to_dir(&debug_path)?;
            tracing::info!("Wrote debug artifacts to {}", debug_path.display());
        }
    }

    // Print summary (stdout only when running the interactive align/create-project command).
    if emit_summary_to_stdout {
        println!("{}", result.report.human_summary());
    } else {
        tracing::info!("{}", result.report.human_summary());
    }

    if !result.success {
        return Err(ExitCodeError::new(
            12,
            "alignment failed (see report output / logs)".to_string(),
        )
        .into());
    }

    Ok(())
}

pub(crate) fn build_rig_project_from_template_single_instance(
    rig: &aurastitch_project::RigTemplateV1,
    inputs: &[PathBuf],
    input_dir: Option<&Path>,
) -> anyhow::Result<(Vec<PathBuf>, aurastitch_project::ProjectRigV1)> {
    use anyhow::Context as _;

    if rig.version != 1 {
        anyhow::bail!("unsupported rig template version {}", rig.version);
    }
    if rig.slots.is_empty() {
        anyhow::bail!("rig template slots must be non-empty");
    }

    // Resolve by manifest if present.
    let mut desired: Vec<(String, PathBuf)> = Vec::new();
    if let Some(dir) = input_dir {
        let manifest_path = dir.join(&rig.manifest_filename);
        if manifest_path.is_file() {
            let bytes = std::fs::read(&manifest_path)
                .with_context(|| format!("read {}", manifest_path.display()))?;
            let map: std::collections::BTreeMap<String, String> = serde_json::from_slice(&bytes)
                .with_context(|| format!("parse {}", manifest_path.display()))?;
            for s in &rig.slots {
                if let Some(name) = map.get(&s.id) {
                    let want = std::path::Path::new(name)
                        .file_name()
                        .and_then(|x| x.to_str())
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "invalid rig manifest filename for slot '{}': {}",
                                s.id,
                                name
                            )
                        })?;
                    let found = inputs
                        .iter()
                        .find(|p| p.file_name().and_then(|x| x.to_str()) == Some(want))
                        .cloned()
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "rig manifest slot '{}' references missing input filename '{}'",
                                s.id,
                                want
                            )
                        })?;
                    desired.push((s.id.clone(), found));
                } else if !rig.allow_partial {
                    anyhow::bail!(
                        "rig manifest missing slot '{}' (set allow_partial=true to allow)",
                        s.id
                    );
                }
            }
        }
    }

    if desired.is_empty() {
        // Fallback to per-slot glob matching on filenames.
        let mut used: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
        for s in &rig.slots {
            let Some(pat) = s.match_glob.as_deref() else {
                if rig.allow_partial {
                    continue;
                }
                anyhow::bail!(
                    "rig template slot '{}' is missing match_glob and no manifest was found",
                    s.id
                );
            };
            let matcher = globset::Glob::new(pat)
                .with_context(|| format!("invalid rig slot '{}' glob '{}'", s.id, pat))?
                .compile_matcher();
            let mut matches: Vec<PathBuf> = inputs
                .iter()
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|_| matcher.is_match(p.file_name().unwrap_or_default()))
                })
                .cloned()
                .collect();
            matches.sort();
            matches.retain(|p| !used.contains(p));
            if matches.is_empty() {
                if rig.allow_partial {
                    continue;
                }
                anyhow::bail!("no input matched rig slot '{}' (glob='{}')", s.id, pat);
            }
            if matches.len() > 1 {
                anyhow::bail!(
                    "rig slot '{}' glob='{}' matched multiple inputs: {:?}",
                    s.id,
                    pat,
                    matches
                        .iter()
                        .map(|p| p.file_name().and_then(|x| x.to_str()).unwrap_or("?"))
                        .collect::<Vec<_>>()
                );
            }
            let p = matches[0].clone();
            used.insert(p.clone());
            desired.push((s.id.clone(), p));
        }
    }

    // Build deterministic input ordering: slot order first, then any leftover inputs.
    let mut ordered: Vec<PathBuf> = Vec::new();
    let mut slot_to_path: std::collections::BTreeMap<String, PathBuf> =
        std::collections::BTreeMap::new();
    for (slot_id, p) in desired {
        slot_to_path.insert(slot_id, p);
    }

    if !rig.allow_partial {
        for s in &rig.slots {
            if !slot_to_path.contains_key(&s.id) {
                anyhow::bail!("rig template missing assignment for slot '{}'", s.id);
            }
        }
    }
    for s in &rig.slots {
        if let Some(p) = slot_to_path.get(&s.id).cloned() {
            ordered.push(p);
        }
    }
    let mut leftover: Vec<PathBuf> = inputs
        .iter()
        .filter(|p| !ordered.contains(p))
        .cloned()
        .collect();
    leftover.sort();

    if !rig.allow_partial && !leftover.is_empty() {
        anyhow::bail!(
            "rig template did not match all inputs (unmatched: {:?})",
            leftover
                .iter()
                .map(|p| p.file_name().and_then(|x| x.to_str()).unwrap_or("?"))
                .collect::<Vec<_>>()
        );
    }
    ordered.extend(leftover);

    // Build project rig with a single instance.
    let mut slots = Vec::with_capacity(rig.slots.len());
    for s in &rig.slots {
        slots.push(aurastitch_project::RigSlotV1 {
            id: s.id.clone(),
            label: s.label.clone(),
            rotation_rig_from_cam: s.rotation_rig_from_cam,
            translation_rig: s.translation_rig,
            lock_rotation: true,
            lock_translation: true,
        });
    }
    let mut inst = aurastitch_project::RigInstanceV1 {
        id: "capture0".to_string(),
        slots: std::collections::BTreeMap::new(),
    };
    for (slot_idx, s) in rig.slots.iter().enumerate() {
        let Some(p) = slot_to_path.get(&s.id) else {
            continue;
        };
        let Some(img_idx) = ordered.iter().position(|x| x == p) else {
            continue;
        };
        let _ = slot_idx;
        inst.slots.insert(s.id.clone(), img_idx as u32);
    }
    let proj_rig = aurastitch_project::ProjectRigV1 {
        version: 1,
        name: rig.name.clone(),
        slots,
        instances: vec![inst],
    };
    proj_rig.validate_basic(ordered.len())?;
    Ok((ordered, proj_rig))
}

pub(crate) fn build_rig_project_from_template_for_existing_project(
    rig: &aurastitch_project::RigTemplateV1,
    project_path: &Path,
    images: &[aurastitch_project::ProjectImageV1],
) -> anyhow::Result<aurastitch_project::ProjectRigV1> {
    use anyhow::Context as _;

    if rig.version != 1 {
        anyhow::bail!("unsupported rig template version {}", rig.version);
    }
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));

    let mut by_filename: std::collections::BTreeMap<String, u32> =
        std::collections::BTreeMap::new();
    for img in images {
        let name = img
            .image
            .path
            .file_name()
            .and_then(|x| x.to_str())
            .ok_or_else(|| anyhow::anyhow!("image {} has non-utf8 filename", img.id))?
            .to_string();
        if by_filename.insert(name.clone(), img.id).is_some() {
            anyhow::bail!(
                "multiple project images share the same filename '{name}'; rig assignment is ambiguous"
            );
        }
    }

    // Manifest takes precedence when present next to the project file.
    let manifest_path = project_dir.join(&rig.manifest_filename);
    let mut inst_slots: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    if manifest_path.is_file() {
        let bytes = std::fs::read(&manifest_path)
            .with_context(|| format!("read {}", manifest_path.display()))?;
        let map: std::collections::BTreeMap<String, String> = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse {}", manifest_path.display()))?;
        for s in &rig.slots {
            if let Some(name) = map.get(&s.id) {
                let want = std::path::Path::new(name)
                    .file_name()
                    .and_then(|x| x.to_str())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "invalid rig manifest filename for slot '{}': {}",
                            s.id,
                            name
                        )
                    })?
                    .to_string();
                let img_id = by_filename.get(&want).copied().ok_or_else(|| {
                    anyhow::anyhow!(
                        "rig manifest slot '{}' references missing project image filename '{}'",
                        s.id,
                        want
                    )
                })?;
                inst_slots.insert(s.id.clone(), img_id);
            } else if !rig.allow_partial {
                anyhow::bail!("rig manifest missing slot '{}'", s.id);
            }
        }
    } else {
        for s in &rig.slots {
            let Some(pat) = s.match_glob.as_deref() else {
                if rig.allow_partial {
                    continue;
                }
                anyhow::bail!("rig template slot '{}' is missing match_glob", s.id);
            };
            let matcher = globset::Glob::new(pat)
                .with_context(|| format!("invalid rig slot '{}' glob '{}'", s.id, pat))?
                .compile_matcher();
            let mut hits: Vec<u32> = by_filename
                .iter()
                .filter(|(name, _id)| matcher.is_match(name.as_str()))
                .map(|(_name, id)| *id)
                .collect();
            hits.sort();
            hits.dedup();
            if hits.is_empty() {
                if rig.allow_partial {
                    continue;
                }
                anyhow::bail!(
                    "no project image matched rig slot '{}' (glob='{}')",
                    s.id,
                    pat
                );
            }
            if hits.len() > 1 {
                anyhow::bail!(
                    "rig slot '{}' glob='{}' matched multiple project images (ids={hits:?})",
                    s.id,
                    pat
                );
            }
            inst_slots.insert(s.id.clone(), hits[0]);
        }
    }

    if !rig.allow_partial {
        for s in &rig.slots {
            if !inst_slots.contains_key(&s.id) {
                anyhow::bail!("rig template missing assignment for slot '{}'", s.id);
            }
        }
    }

    let slots = rig
        .slots
        .iter()
        .map(|s| aurastitch_project::RigSlotV1 {
            id: s.id.clone(),
            label: s.label.clone(),
            rotation_rig_from_cam: s.rotation_rig_from_cam,
            translation_rig: s.translation_rig,
            lock_rotation: true,
            lock_translation: true,
        })
        .collect::<Vec<_>>();
    let proj_rig = aurastitch_project::ProjectRigV1 {
        version: 1,
        name: rig.name.clone(),
        slots,
        instances: vec![aurastitch_project::RigInstanceV1 {
            id: "capture0".to_string(),
            slots: inst_slots,
        }],
    };
    proj_rig.validate_basic(images.len())?;
    Ok(proj_rig)
}

pub(crate) fn run_project_append(
    dst: PathBuf,
    incoming: PathBuf,
    out: Option<PathBuf>,
    id_conflict: AppendIdConflictMode,
    settings_conflict: AppendSettingsConflictMode,
) -> anyhow::Result<()> {
    let mut local = aurastitch_project::AuraProjectV1::load_json(&dst)?;
    let incoming_proj = aurastitch_project::AuraProjectV1::load_json(&incoming)?;

    let opts = aurastitch_project::append::AppendProjectOptions {
        id_conflict: match id_conflict {
            AppendIdConflictMode::Fail => aurastitch_project::append::IdConflictStrategy::Fail,
            AppendIdConflictMode::RenameIncoming => {
                aurastitch_project::append::IdConflictStrategy::RenameIncoming
            }
        },
        settings_conflict: match settings_conflict {
            AppendSettingsConflictMode::Fail => {
                aurastitch_project::append::SettingsConflictStrategy::Fail
            }
            AppendSettingsConflictMode::KeepLocal => {
                aurastitch_project::append::SettingsConflictStrategy::KeepLocal
            }
            AppendSettingsConflictMode::TakeIncoming => {
                aurastitch_project::append::SettingsConflictStrategy::TakeIncoming
            }
        },
        ..Default::default()
    };

    let rep = aurastitch_project::append::append_project_into(
        &dst,
        &mut local,
        &incoming,
        &incoming_proj,
        &opts,
    )?;
    let out_path = out.unwrap_or_else(|| dst.clone());
    local.save_json(&out_path)?;
    println!("{}", serde_json::to_string_pretty(&rep)?);
    tracing::info!("wrote appended project to {}", out_path.display());
    Ok(())
}

pub(crate) fn run_project_add_images(
    project_path: PathBuf,
    images: Vec<PathBuf>,
    keep_existing_alignment: bool,
    out: Option<PathBuf>,
) -> anyhow::Result<()> {
    let mut proj = aurastitch_project::AuraProjectV1::load_json(&project_path)?;
    let old_n = proj.images.len() as u32;

    for p in images {
        if !p.is_file() {
            anyhow::bail!("file not found: {}", p.display());
        }
        let id = proj.images.len() as u32;
        let exif = aurastitch_core::exif::read_exif_summary(p.as_path())
            .ok()
            .flatten();
        let content_hash = aurastitch_project::compute_image_hash_first_1mb(p.as_path()).ok();
        let hash_mtime = std::fs::metadata(p.as_path())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        let source_metadata = exif.clone();
        proj.images.push(aurastitch_project::ProjectImageV1 {
            id,
            image: aurastitch_project::ImageRef {
                path: p,
                content_hash,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime,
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
            embedded_lens_profile: None,
            unplaced: None,
        });
    }

    if keep_existing_alignment && old_n > 0 {
        let opt = proj.optimize.get_or_insert_with(Default::default);
        opt.fixed_images = (0..old_n).collect();
    }

    let out_path = out.unwrap_or_else(|| project_path.clone());
    proj.save_json(&out_path)?;
    tracing::info!("wrote project to {}", out_path.display());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_project_align_to_reference(
    project_path: PathBuf,
    reference_image_id: u32,
    lock_pose: bool,
    lock_exposure: bool,
    validate: bool,
    cache_dir: Option<PathBuf>,
    ba_backend: String,
    out: Option<PathBuf>,
    gpu_on: bool,
    vram_cap_bytes: Option<u64>,
) -> anyhow::Result<()> {
    let mut proj = aurastitch_project::AuraProjectV1::load_json(&project_path)?;
    let n = proj.images.len() as u32;
    if reference_image_id >= n {
        anyhow::bail!("invalid reference_image_id: {reference_image_id}");
    }
    if !proj
        .images
        .get(reference_image_id as usize)
        .map(|i| i.enabled)
        .unwrap_or(false)
    {
        anyhow::bail!("reference_image_id points to a disabled image: {reference_image_id}");
    }

    if proj.stitch_mode == aurastitch_core::types::StitchMode::PlanarMosaic {
        proj.planar.reference_image_id = Some(reference_image_id);
    }
    if lock_pose {
        let opt = proj.optimize.get_or_insert_with(Default::default);
        let mut fixed = opt.fixed_images.clone();
        fixed.push(reference_image_id);
        fixed.sort();
        fixed.dedup();
        opt.fixed_images = fixed;
    }
    if lock_exposure {
        proj.photometric.exposure_reference_id = Some(reference_image_id);
    }

    let out_path = out.unwrap_or_else(|| project_path.clone());
    proj.save_json(&out_path)?;
    tracing::info!("updated reference settings in {}", out_path.display());

    if validate {
        let cache_dir = cache_dir.unwrap_or_else(|| {
            out_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(".aurastitch-cache")
        });
        let mut pipe = aurastitch_pipeline::Pipeline::new(cache_dir);
        pipe.set_gpu_enabled(gpu_on);
        pipe.set_gpu_vram_budget_bytes(vram_cap_bytes);
        let backend = parse_ba_backend(&ba_backend)?;
        let art = pipe.compute_alignment_artifacts(&out_path, &proj, backend)?;
        if !art.ba.mean_reprojection_error.is_finite() {
            anyhow::bail!("alignment validation produced non-finite reprojection error");
        }
        let out = serde_json::json!({
            "mean_reprojection_error_px": art.ba.mean_reprojection_error,
            "converged": art.ba.converged,
            "iterations": art.ba.iterations,
            "warnings": art.ba.warnings,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    }

    Ok(())
}

pub(crate) fn cmd_align(cmd: Command) -> anyhow::Result<()> {
    let Command::Align {
        input,
        output,
        template,
        preset,
        detector,
        report,
        debug_dir,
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
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    let raw_preprocess = raw_preprocess_opt_from_args(
        &raw_nr,
        &raw_ca,
        raw_ca_scales.as_deref(),
        raw_highlight_recovery,
    )?;
    run_align(
        input,
        output,
        template,
        preset,
        detector,
        report,
        debug_dir,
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
    Ok(())
}
