//! Photometric stages: exposure/white balance, vignetting, EMoR response
//! fit, chromatic aberration, local warp mesh, deghost bias and the seam.

use super::*;

pub(crate) fn apply_deghost_preset(
    mut params: aurastitch_core::deghost::DeghostParams,
    preset: &str,
) -> aurastitch_core::deghost::DeghostParams {
    match preset {
        // Default behavior: respect explicit numeric fields.
        "custom" => params,

        // Motion-aware presets. These are intentionally conservative and deterministic.
        // Note: ghost_res remains user-controlled.
        "crowds" => {
            params.mode = aurastitch_core::deghost::DeghostMode::Hard;
            params.threshold = 0.08;
            params.bias_weight = 1.5;
            params.smooth_radius = 1;
            params.min_views = params.min_views.max(2);
            params.texture_grad_min = 0.01;
            params
        }
        "foliage" => {
            params.mode = aurastitch_core::deghost::DeghostMode::Soft;
            params.threshold = 0.10;
            params.bias_weight = 1.2;
            params.smooth_radius = 3;
            params.min_views = params.min_views.max(2);
            params.texture_grad_min = 0.0;
            params
        }
        "waves" => {
            params.mode = aurastitch_core::deghost::DeghostMode::Soft;
            params.threshold = 0.06;
            params.bias_weight = 2.0;
            params.smooth_radius = 2;
            params.min_views = params.min_views.max(2);
            params.texture_grad_min = 0.0;
            params
        }

        // Unknown values are treated as custom; validation happens in aurastitch-project.
        _ => params,
    }
}

pub(crate) fn raw_capture_tone_references(
    images: &[image::DynamicImage],
    gains: &[aurastitch_core::photometric::exposure::ImageGain],
    sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
) -> Option<RawCaptureToneReferences> {
    // A low-key scene can be exposed as intended even with a low median.
    // Require a reference above 18% linear luma in at least 5% of the frame
    // across half the capture before applying shadow lift. Sample equally
    // across frames at source resolution so changing the display crop or
    // zoom does not alter the rendering of a shared ray. Give each frame
    // one vote on the shadow anchor, regardless of source resolution.
    const GRID: u32 = 48;
    let mut usable: usize = 0;
    let mut bright: usize = 0;
    let mut headroom: usize = 0;
    let mut shadows = Vec::with_capacity(images.len());
    let mut midtones = Vec::with_capacity(images.len());
    let mut highlights = Vec::with_capacity(images.len());
    let mut samples = Vec::with_capacity((GRID * GRID) as usize);
    for (index, image) in images.iter().enumerate() {
        let Some(rgb) = image.as_rgb32f() else {
            continue;
        };
        let (w, h) = rgb.dimensions();
        if w == 0 || h == 0 {
            continue;
        }
        usable += 1;
        let gain = gains
            .get(index)
            .filter(|gain| gain.enabled)
            .map_or([1.0; 3], |gain| gain.gain_rgb);
        // A sensor-clipped sample has no headroom: above white it only
        // carries a gain applied to the clip level (DNG lens shading lifts
        // clipped sky to several times white in the frame corners).
        let clipping = sensor_clipping
            .get(index)
            .and_then(Option::as_deref)
            .filter(|clipping| clipping.dimensions() == (w, h));
        let (cols, rows) = (w.min(GRID), h.min(GRID));
        let coordinate = |i: u32, length: u32, n: u32| {
            ((u64::from(2 * i + 1) * u64::from(length)) / u64::from(2 * n)) as u32
        };
        let required = (cols * rows).div_ceil(20) as usize;
        let sampled = (0..rows).flat_map(|row| {
            let y = coordinate(row, h, rows);
            (0..cols).map(move |col| (coordinate(col, w, cols), y))
        });
        samples.clear();
        let mut above_white = 0;
        for (x, y) in sampled {
            let [r, g, b] = rgb.get_pixel(x, y).0;
            let (r, g, b) = (r * gain[0], g * gain[1], b * gain[2]);
            let full_luma = 0.2126 * r.max(0.0) + 0.7152 * g.max(0.0) + 0.0722 * b.max(0.0);
            above_white += usize::from(
                full_luma.is_finite()
                    && full_luma > 1.0
                    && !clipping
                        .is_some_and(|clipping| clipping.sample(f64::from(x), f64::from(y))),
            );
            let luma = 0.2126 * r.clamp(0.0, 1.0)
                + 0.7152 * g.clamp(0.0, 1.0)
                + 0.0722 * b.clamp(0.0, 1.0);
            if luma.is_finite() {
                samples.push(luma);
            }
        }
        // Require coherent highlight coverage across the capture before
        // using scene headroom to guide the photographic display view.
        headroom += usize::from(above_white >= required);
        let hits = samples
            .iter()
            .filter(|&&luma| luma >= 0.18)
            .take(required)
            .count();
        bright += usize::from(hits == required);
        if !samples.is_empty() {
            let index = ((samples.len() - 1) as f32 * 0.10).round() as usize;
            let (_, value, _) = samples.select_nth_unstable_by(index, f32::total_cmp);
            shadows.push(*value);
            let middle = samples.len() / 2;
            let (_, value, _) = samples.select_nth_unstable_by(middle, f32::total_cmp);
            midtones.push(*value);
            let high = ((samples.len() - 1) as f32 * 0.95).round() as usize;
            let (_, value, _) = samples.select_nth_unstable_by(high, f32::total_cmp);
            highlights.push(*value);
        }
    }
    if midtones.is_empty() {
        return None;
    }
    let median = |samples: &mut [f32]| {
        samples.sort_unstable_by(f32::total_cmp);
        let n = samples.len();
        0.5 * (samples[(n - 1) / 2] + samples[n / 2])
    };
    Some(RawCaptureToneReferences {
        shadow_luma: median(&mut shadows),
        median_luma: median(&mut midtones),
        highlight_luma: median(&mut highlights),
        has_bright_reference: bright >= usable.div_ceil(2),
        has_highlight_headroom: headroom >= usable.div_ceil(4).max(2),
    })
}

pub(crate) fn group_id_maps_from_project(
    project: &aurastitch_project::AuraProjectV1,
) -> (BTreeMap<u32, String>, BTreeMap<u32, String>) {
    let mut exp = BTreeMap::new();
    let mut wb = BTreeMap::new();
    for img in &project.images {
        if let Some(gid) = &img.exposure_group_id {
            exp.insert(img.id, gid.clone());
        }
        if let Some(gid) = &img.wb_group_id {
            wb.insert(img.id, gid.clone());
        }
    }
    (exp, wb)
}

/// Global + per-image white-balance parameters exactly as the exposure
/// stage applies them. Shared with the EMoR replacement
/// stage, which must un-apply the same multipliers to recover
/// exposure-only seed gains for the fit.
pub(crate) fn white_balance_params_from_project(
    project: &aurastitch_project::AuraProjectV1,
) -> (
    aurastitch_core::photometric::white_balance::WhiteBalanceParams,
    BTreeMap<u32, aurastitch_core::photometric::white_balance::PerImageWhiteBalance>,
) {
    use aurastitch_core::photometric::white_balance::{PerImageWhiteBalance, WhiteBalanceParams};
    let global_wb = WhiteBalanceParams {
        kelvin: project.photometric.wb_kelvin,
        tint: project.photometric.wb_tint,
    };
    let mut per_image_wb = BTreeMap::new();
    for img in &project.images {
        per_image_wb.insert(
            img.id,
            PerImageWhiteBalance {
                kelvin_offset: img.wb_kelvin_offset,
                tint_offset: img.wb_tint_offset,
            },
        );
    }
    (global_wb, per_image_wb)
}

pub(crate) fn uses_motion_reference_white_balance(
    project: &aurastitch_project::AuraProjectV1,
) -> bool {
    project.photometric.deghost == "auto"
        && project.photometric.wb_kelvin
            == aurastitch_core::photometric::white_balance::WhiteBalanceParams::AS_SHOT_KELVIN
        && project.photometric.wb_tint == 0.0
        && project
            .images
            .iter()
            .all(|image| image.wb_kelvin_offset == 0 && image.wb_tint_offset == 0.0)
}

pub(crate) fn motion_analysis_gains<'a>(
    project: &aurastitch_project::AuraProjectV1,
    gains: &'a [aurastitch_core::photometric::exposure::ImageGain],
    motion_active: bool,
) -> std::borrow::Cow<'a, [aurastitch_core::photometric::exposure::ImageGain]> {
    use aurastitch_core::photometric::white_balance::{
        apply_white_balance_to_gains, WhiteBalanceParams,
    };
    if !motion_active || !uses_motion_reference_white_balance(project) {
        return std::borrow::Cow::Borrowed(gains);
    }

    // The motion thresholds were calibrated in the legacy 5500 K analysis
    // space. Keep the guide and subsequent seam costs in the same space
    // while the renderer keeps the camera's source colors.
    let mut guide = gains.to_vec();
    apply_white_balance_to_gains(
        &WhiteBalanceParams::default(),
        &BTreeMap::new(),
        None,
        &mut guide,
    );
    std::borrow::Cow::Owned(guide)
}

/// Per-image `exposure_gain_rgb` overrides keyed by image id, exactly as
/// the exposure stage consumes them (user-authored final absolute gains).
/// Shared with the EMoR replacement stage so both paths apply the same
/// map with the same precedence.
pub(crate) fn per_image_gain_overrides(
    project: &aurastitch_project::AuraProjectV1,
) -> BTreeMap<u32, aurastitch_core::photometric::exposure::ImageGain> {
    let mut m = BTreeMap::new();
    for img in &project.images {
        if let Some(gain) = img.exposure_gain_rgb {
            m.insert(
                img.id,
                aurastitch_core::photometric::exposure::ImageGain {
                    gain_rgb: gain,
                    enabled: true,
                    group_id: img.exposure_group_id.clone(),
                },
            );
        }
    }
    m
}

/// Exposure-only seed gains for the EMoR response fit: the pipeline
/// exposure result with the white-balance multipliers divided back out.
/// The fit's exposure prior seeds per-image log-exposures from these gains,
/// so the WB tint must not chase the prior — the user's white balance is
/// reapplied downstream by the replacement stage instead. `exposure.gains`
/// must be the pipeline exposure stage's output (WB applied last); feeding
/// already-raw gains would divide them a second time.
///
/// Non-positive factors (a fully desaturated tint extreme) keep the raw
/// gains instead of dividing by zero; the seed clamp in `fit_response`
/// bounds the result either way.
pub(crate) fn response_fit_seed_gains(
    project: &aurastitch_project::AuraProjectV1,
    exposure: &ExposureResult,
) -> Vec<aurastitch_core::photometric::exposure::ImageGain> {
    let (global_wb, per_image_wb) = white_balance_params_from_project(project);
    let (_exp_groups, wb_groups) = group_id_maps_from_project(project);
    let wb_factors = aurastitch_core::photometric::white_balance::white_balance_gain_factors(
        &global_wb,
        &per_image_wb,
        Some(&wb_groups),
        exposure.gains.len(),
    );
    exposure
        .gains
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let mut gain_rgb = g.gain_rgb;
            for (c, f) in wb_factors
                .get(i)
                .copied()
                .unwrap_or([1.0, 1.0, 1.0])
                .iter()
                .enumerate()
            {
                if *f > 1e-6 {
                    gain_rgb[c] /= f;
                }
            }
            aurastitch_core::photometric::exposure::ImageGain {
                gain_rgb,
                enabled: g.enabled,
                group_id: g.group_id.clone(),
            }
        })
        .collect()
}

/// True when any camera pose carries a NONZERO translation.
///
/// The 2026-11-11 P6(b) fix moved the photometric correspondence rays to
/// start at the source camera's position: sample sets changed for
/// translated-camera (viewpoint-corrected / rig) projects and stayed
/// bit-identical for zero-translation projects (pinned by test). This flag
/// goes into the exposure/vignetting/response-fit cache keys
/// (skip-serialized when false), so translated non-RAW projects recompute
/// their photometric stages once while non-translated projects keep their
/// byte-stable keys — stage-scoped invalidation without blanket bumps.
pub(crate) fn any_camera_translated(cameras: &[aurastitch_core::types::CameraPose]) -> bool {
    cameras
        .iter()
        .any(|c| c.translation.map(|t| t != [0.0, 0.0, 0.0]).unwrap_or(false))
}

pub(crate) fn use_developed_exposure_reference(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
) -> bool {
    use image::ColorType;
    let photo = &project.photometric;
    images.len() >= 3
        && project.stitch_mode == aurastitch_core::types::StitchMode::Panorama
        && project.stereo.as_ref().is_none_or(|stereo| !stereo.enabled)
        && project.rig.is_none()
        && !project.color_management.enabled
        && project.output.input_assume != "linear"
        && photo.exposure_comp != "off"
        && photo.exposure_mode != "rgb"
        && photo.exposure_reference_id.is_none()
        && photo.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::None
        && !photo.exposure_fusion
        && photo.response != "emor"
        && !photo.blend.starts_with("blend:")
        && images.iter().all(|image| {
            matches!(
                image.color(),
                ColorType::L8
                    | ColorType::La8
                    | ColorType::Rgb8
                    | ColorType::Rgba8
                    | ColorType::L16
                    | ColorType::La16
                    | ColorType::Rgb16
                    | ColorType::Rgba16
            )
        })
}

pub(crate) fn raised_developed_exposure_reference(
    project: &aurastitch_project::AuraProjectV1,
    gains: &[aurastitch_core::photometric::exposure::ImageGain],
) -> bool {
    let Some(reference) = gains.first().filter(|gain| gain.enabled) else {
        return false;
    };
    if project
        .images
        .iter()
        .any(|image| image.exposure_gain_rgb.is_some())
    {
        return false;
    }
    // The implicit anchor has exactly unity exposure gain until the solver
    // moves it. Compare with its white-balance factors to isolate exposure.
    let (global_wb, per_image_wb) = white_balance_params_from_project(project);
    let (_, wb_groups) = group_id_maps_from_project(project);
    let factors = aurastitch_core::photometric::white_balance::white_balance_gain_factors(
        &global_wb,
        &per_image_wb,
        Some(&wb_groups),
        gains.len(),
    );
    reference
        .gain_rgb
        .iter()
        .zip(factors[0])
        .any(|(&gain, white_balance)| gain > white_balance * 1.0001)
}

impl Pipeline {
    pub(crate) fn compute_exposure(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<ExposureResult> {
        let key = key_for_exposure(project, images, cameras, masks, sensor_clipping)?;
        if let Some(v) = self.cache.get_json::<ExposureResult>("exp", &key)? {
            stats.reused(EXPOSURE_V2);
            return Ok(v);
        }
        stats.computed(EXPOSURE_V2);

        let strength = match project.photometric.exposure_comp.as_str() {
            "off" => ExposureCompStrength::Off,
            "strong" => ExposureCompStrength::Strong,
            _ => ExposureCompStrength::On,
        };
        let mode = match project.photometric.exposure_mode.as_str() {
            "rgb" => ExposureMode::Rgb,
            _ => ExposureMode::Scalar,
        };

        let (exp_groups, wb_groups) = group_id_maps_from_project(project);

        let ctx = ExposureContext {
            images,
            cameras,
            masks,
            projection: project.editor.projection,
            params: &aurastitch_core::photometric::exposure::ExposureCompParams {
                strength,
                mode,
                reference_image_idx: project.photometric.exposure_reference_id,
                saturation_threshold: project.photometric.saturation_threshold,
                per_image_gains: per_image_gain_overrides(project),
            },
            image_group_ids: Some(&exp_groups),
            sample_grid: 32,
            samples_per_edge: 4000,
            overlap_threshold: 0.01,
            input_decode: match project.output.input_assume.as_str() {
                "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
                _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            },
            viewpoint_plane_axis: project
                .optimize
                .as_ref()
                .map(|o| o.viewpoint_plane_axis.clone())
                .unwrap_or_else(|| "z".to_string()),
            excluded_images: project.photometric.excluded_images.as_deref(),
            // Per-entry None (non-RAW sources) keeps the historical global
            // saturation test; RAW entries scale it per channel. The all-None
            // case is behavior-identical to None.
            sensor_clip_levels: None,
            sensor_clipping: Some(sensor_clipping),
        };
        let mut res = if use_developed_exposure_reference(project, images) {
            CpuExposureCompensator.compute_gains_for_developed_capture(&ctx)?
        } else {
            CpuExposureCompensator.compute_gains(&ctx)?
        };

        // Apply global and per-image White Balance adjustments.
        // Final step of the gain precedence: solved gains → gauge
        // normalization + strength clamp → per-image overrides → WB here.
        let (global_wb, per_image_wb) = white_balance_params_from_project(project);
        apply_white_balance_to_gains(&global_wb, &per_image_wb, Some(&wb_groups), &mut res.gains);

        warn_cache_store_error(self.cache.put_json("exp", &key, &res));
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_vignetting(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
        exposure: &ExposureResult,
        obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<Option<aurastitch_core::photometric::vignetting::VignettingResult>> {
        let optimize = project.optimize.clone().unwrap_or_default();
        let mode = project
            .optimize
            .as_ref()
            .map_or("auto", |o| o.vignetting.as_str());
        if mode == "off" {
            return Ok(None);
        }
        let mut limit_correction = false;
        if mode == "auto" {
            let gains = exposure.gains.iter().map(|gain| gain.gain_rgb[0]);
            let (low, high) = gains.fold((f32::INFINITY, 0.0f32), |(low, high), gain| {
                (low.min(gain), high.max(gain))
            });
            limit_correction = high < low * 8.0;
            // Existing vignetting profiles and authored radiometric settings
            // take precedence over an automatically fitted correction. A
            // geometry-only embedded profile (a DNG WarpRectilinear) does not.
            // Developed (non-RAW) inputs are fitted too, and the held-out
            // validation rejects curves the overlaps do not support (ADR-0041).
            // Three frames give two overlaps, enough for the held-out
            // validation below to judge the curve (Brava, ADR-0041).
            if images.len() < 3
                || (limit_correction && project.photometric.exposure_comp == "off")
                // An empty slice means "no RAW sources" (all None), which some
                // render entry points pass; only a partial vector is malformed.
                || (!sensor_clipping.is_empty() && sensor_clipping.len() != images.len())
                || project.photometric.exposure_reference_id.is_some()
                || project
                    .images
                    .iter()
                    .any(|im| {
                        im.exposure_gain_rgb.is_some()
                            || im
                                .embedded_lens_profile
                                .as_ref()
                                .is_some_and(|profile| !profile.vignetting.is_empty())
                    })
                || project
                    .lens_groups
                    .iter()
                    .any(|group| group.vignetting.is_some())
                // DNG GainMaps are the camera's own shading profile; they
                // take precedence like an embedded vignetting profile.
                || sensor_clipping
                    .iter()
                    .flatten()
                    .any(|clipping| clipping.lens_shading_applied())
                || Self::response_mode_is_emor(project)
            {
                return Ok(None);
            }
        }

        let finish_fit =
            |mut result: aurastitch_core::photometric::vignetting::VignettingResult| {
                if limit_correction {
                    result.by_lens_group.retain(|_, fit| fit.enabled);
                    for fit in result.by_lens_group.values_mut() {
                        // A large correction on similarly exposed frames can
                        // absorb parallax or local tone changes. Scale a
                        // validated curve down to one stop rather than dropping
                        // it.
                        cap_vignetting_curve(fit, std::f64::consts::LN_2);
                    }
                    if result.by_lens_group.is_empty() && result.warnings.is_empty() {
                        return None;
                    }
                }
                for fit in result.by_lens_group.values_mut() {
                    fit.strength = project.photometric.vignetting_strength;
                }
                Some(result)
            };

        if mode == "on" && project.lens_groups.is_empty() {
            return Ok(None);
        }

        if mode == "on" {
            let mut by = BTreeMap::new();
            for g in &project.lens_groups {
                if let Some(mut v) = g.vignetting {
                    v.strength = project.photometric.vignetting_strength;
                    by.insert(g.id.clone(), v);
                }
            }
            if by.is_empty() {
                return Ok(None);
            }
            return Ok(Some(
                aurastitch_core::photometric::vignetting::VignettingResult {
                    by_lens_group: by,
                    image_lens_group_ids: obs_schema.image_lens_group_ids.clone(),
                    warnings: Vec::new(),
                },
            ));
        }

        let key = key_for_vignetting(
            project,
            images,
            cameras,
            masks,
            sensor_clipping,
            exposure,
            obs_schema,
        )?;
        if let Some(v) = self
            .cache
            .get_json::<aurastitch_core::photometric::vignetting::VignettingResult>("vig", &key)?
        {
            stats.reused(VIGNETTING_V3);
            return Ok(finish_fit(v));
        }
        stats.computed(VIGNETTING_V3);

        let ctx = aurastitch_core::photometric::vignetting::VignettingEstimationContext {
            images,
            cameras,
            masks,
            gains: &exposure.gains,
            image_lens_group_ids: obs_schema.image_lens_group_ids.clone(),
            enabled: true,
            terms: optimize.vignetting_terms,
            lambda: optimize.vignetting_lambda,
            samples_per_pair: 1500,
            input_decode: match project.output.input_assume.as_str() {
                "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
                _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            },
            // Same plane axis the render path uses; only translated
            // (viewpoint-corrected) cameras consult it.
            viewpoint_plane_axis: optimize.viewpoint_plane_axis.clone(),
            regularization: aurastitch_core::photometric::vignetting::VignettingRegularization {
                anchor_min_radius_weight: optimize.vignetting_anchor_weight,
                smoothness_weight: optimize.vignetting_smoothness_weight,
                monotone_weight: optimize.vignetting_monotone_weight,
                endlimit: optimize.vignetting_endlimit,
                endlimit_weight: optimize.vignetting_endlimit_weight,
            },
            saturation_threshold: project.photometric.saturation_threshold,
            // Per-entry None (non-RAW sources) keeps the historical global
            // saturation test; RAW entries scale it per channel. Note: in EMoR
            // mode the standalone vignetting stage sees the LINEARIZED images
            // (sensor clips compressed to ~1.0 through the fitted curve), so
            // the caller passes no levels there.
            sensor_clip_levels: None,
            sensor_clipping: Some(sensor_clipping),
        };
        let res = if mode == "auto" {
            match aurastitch_core::photometric::vignetting::estimate_validated_vignetting(&ctx) {
                Err(error) if limit_correction => {
                    tracing::warn!(%error, "skipping optional automatic lens correction");
                    return Ok(None);
                }
                result => result?,
            }
        } else {
            aurastitch_core::photometric::vignetting::estimate_vignetting(&ctx)?
        };
        warn_cache_store_error(self.cache.put_json("vig", &key, &res));
        Ok(finish_fit(res))
    }

    /// The project's input response mode: `"emor"` runs the joint EMoR
    /// response + radiometric fit; everything else
    /// keeps today's fixed-decode behavior byte-identically.
    pub(crate) fn response_mode_is_emor(project: &aurastitch_project::AuraProjectV1) -> bool {
        project
            .photometric
            .response
            .trim()
            .eq_ignore_ascii_case("emor")
    }

    /// Compute (or reuse from cache) the joint EMoR response fit for an
    /// `"emor"` project. Seeds from the legacy exposure solve with the
    /// white-balance multipliers divided back out (see
    /// [`response_fit_seed_gains`]); falls back to that solve
    /// (`used_fallback`) when the data is degenerate.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_response_fit(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
        obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
        exposure: &ExposureResult,
        cancel: Option<&std::sync::atomic::AtomicBool>,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<aurastitch_core::photometric::response_fit::ResponseFitResult> {
        // The exposure-only seed is both a fit context input and part of the
        // cache key.
        let seed_gains = response_fit_seed_gains(project, exposure);
        let key = self.response_fit_cache_key(
            project,
            images,
            cameras,
            masks,
            sensor_clipping,
            obs_schema,
            &seed_gains,
            &exposure.edges_used,
        )?;
        if let Some(v) = self
            .cache
            .get_json::<aurastitch_core::photometric::response_fit::ResponseFitResult>(
                "resp", &key,
            )?
        {
            stats.reused(RESPONSE_FIT_V1);
            return Ok(v);
        }
        stats.computed(RESPONSE_FIT_V1);

        let optimize = project.optimize.clone().unwrap_or_default();
        let n = images.len();
        // Vignetting is fitted jointly in the estimate mode (the manual
        // "on" keeps the lens-group values, "off" stays off — same contract
        // as the standalone vignetting stage).
        let fit_vignetting =
            optimize.vignetting.as_str() == "estimate" && !project.lens_groups.is_empty();
        let params = aurastitch_core::photometric::response_fit::ResponseFitParams {
            emor_coefficients: 3,
            fit_white_balance: false,
            fit_flare: false,
            fit_vignetting,
            vignetting_terms: optimize.vignetting_terms,
            max_iterations: 50,
            regularization: aurastitch_core::photometric::vignetting::VignettingRegularization {
                anchor_min_radius_weight: optimize.vignetting_anchor_weight,
                smoothness_weight: optimize.vignetting_smoothness_weight,
                monotone_weight: optimize.vignetting_monotone_weight,
                endlimit: optimize.vignetting_endlimit,
                endlimit_weight: optimize.vignetting_endlimit_weight,
            },
            saturation_threshold: project.photometric.saturation_threshold,
            ..Default::default()
        };

        let ctx = aurastitch_core::photometric::response_fit::ResponseFitContext {
            images,
            cameras,
            masks,
            seed_gains: &seed_gains,
            reference_image_idx: project
                .photometric
                .exposure_reference_id
                .unwrap_or(0)
                .min(n.saturating_sub(1) as u32) as usize,
            excluded_images: project
                .photometric
                .excluded_images
                .as_deref()
                .unwrap_or(&[]),
            image_lens_group_ids: Some(&obs_schema.image_lens_group_ids),
            vignetting_seed: None,
            params,
            // The response model maps RAW normalized file values, always:
            // the fitted curve replaces the fixed input decode downstream.
            input_decode: aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            projection: project.editor.projection,
            sample_grid: 32,
            samples_per_pair: 1500,
            overlap_threshold: 0.01,
            viewpoint_plane_axis: optimize.viewpoint_plane_axis.clone(),
            // The fit samples RAW-normalized values of the UNlinearized images:
            // a channel saturates at its clip level. Per-entry None keeps the
            // historical global test.
            sensor_clip_levels: None,
            sensor_clipping: Some(sensor_clipping),
            cancel,
        };
        let res = aurastitch_core::photometric::response_fit::fit_response(&ctx)
            .map_err(|e| anyhow::anyhow!("response fit failed: {e}"))?;
        warn_cache_store_error(self.cache.put_json("resp", &key, &res));
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn response_fit_cache_key(
        &self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
        obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
        seed_gains: &[aurastitch_core::photometric::exposure::ImageGain],
        exposure_edges_used: &[(usize, usize)],
    ) -> anyhow::Result<CacheKey> {
        #[derive(serde::Serialize)]
        struct Inputs<'a> {
            response_mode: &'a str,
            projection: aurastitch_core::types::Projection,
            emor_coefficients: usize,
            fit_white_balance: bool,
            fit_flare: bool,
            fit_vignetting: bool,
            vignetting_terms: u8,
            anchor_weight: f64,
            smoothness_weight: f64,
            monotone_weight: f64,
            endlimit: f64,
            endlimit_weight: f64,
            saturation_threshold: f64,
            input_assume: &'a str,
            cameras: &'a [aurastitch_core::types::CameraPose],
            masks: Vec<(u32, String)>,
            image_sigs: Vec<(u32, String)>,
            image_lens_group_ids: &'a [String],
            // The legacy exposure solve seeds the fit: its edge set and
            // gains are part of the fit inputs.
            exposure_edges_used: &'a [(usize, usize)],
            exposure_gains: Vec<(usize, [f32; 3])>,
            exposure_reference_id: Option<u32>,
            photometric_excluded_images: Option<&'a [u32]>,
            // The fit's correspondence sampler and overlap estimates use
            // the render path's viewpoint plane axis (only translated
            // cameras consult it, but it is part of the sampler inputs).
            viewpoint_plane_axis: &'a str,
            // Sensor-space clipping convention; empty for
            // non-RAW projects so their keys stay byte-identical.
            #[serde(skip_serializing_if = "Vec::is_empty")]
            sensor_clipping_v1: Vec<bool>,
            // Translated-camera sampling convention; omitted
            // (false) so non-translated keys stay byte-identical.
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            translated_sampling: bool,
        }
        let optimize = project.optimize.clone().unwrap_or_default();
        let mut mask_hashes = Vec::new();
        for (id, m) in masks {
            mask_hashes.push((*id, aurastitch_project::compute_mask_hash(m)));
        }
        let image_sigs = image_sig_for_key(project, images)?;
        // image_sig_for_key covers len(image) — images len may exceed
        // project.images (bracket merges): key on positions.
        let exposure_gains = seed_gains
            .iter()
            .enumerate()
            .map(|(i, g)| (i, g.gain_rgb))
            .collect();
        let payload = stable_json_bytes(&Inputs {
            response_mode: project.photometric.response.as_str(),
            projection: project.editor.projection,
            emor_coefficients: 3,
            fit_white_balance: false,
            fit_flare: false,
            fit_vignetting: optimize.vignetting.as_str() == "estimate"
                && !project.lens_groups.is_empty(),
            vignetting_terms: optimize.vignetting_terms,
            anchor_weight: optimize.vignetting_anchor_weight,
            smoothness_weight: optimize.vignetting_smoothness_weight,
            monotone_weight: optimize.vignetting_monotone_weight,
            endlimit: optimize.vignetting_endlimit,
            endlimit_weight: optimize.vignetting_endlimit_weight,
            saturation_threshold: project.photometric.saturation_threshold,
            input_assume: project.output.input_assume.as_str(),
            cameras,
            masks: mask_hashes,
            image_sigs,
            image_lens_group_ids: &obs_schema.image_lens_group_ids,
            exposure_edges_used,
            exposure_gains,
            exposure_reference_id: project.photometric.exposure_reference_id,
            photometric_excluded_images: project.photometric.excluded_images.as_deref(),
            viewpoint_plane_axis: optimize.viewpoint_plane_axis.as_str(),
            sensor_clipping_v1: sensor_clipping_for_key(sensor_clipping),
            translated_sampling: any_camera_translated(cameras),
        })?;
        Ok(key_with_prefix("resp", RESPONSE_FIT_V1, &payload))
    }

    /// Opt-in `"emor"` response stage. Runs after
    /// the exposure stage; when the project is not in `"emor"` mode this is
    /// a no-op returning `(exposure, None)` so every caller keeps today's
    /// byte-identical behavior.
    ///
    /// # Gain precedence (composes with `compute_exposure`)
    ///
    /// The fitted result replaces the legacy exposure solve's output and
    /// then walks the SAME gain-precedence chain `compute_exposure` applies
    /// to its solved gains (see `photometric::exposure` docs):
    ///
    /// 1. **Response linearization** always applies in `"emor"` mode: the
    ///    inputs are linearized in place through the fitted curve (the
    ///    existing `ResponseCurveAssetV1` decode plumbing). This is the
    ///    point of the mode and is independent of exposure compensation.
    /// 2. **Fitted exposure gains** = `exp(wb_fit − x)` from the joint
    ///    solve, gauge-fixed at the project's `exposure_reference_id`
    ///    (default 0; the reference image's `x` is frozen at 0 by the fit,
    ///    so its gain is exactly 1 before white balance). The fitted gains
    ///    are already reference-normalized — no further gauge/clamp step is
    ///    applied (clamping to the strength range would break the joint
    ///    model's balance; the exposure prior toward the clamped legacy
    ///    seed keeps the fitted values near the legacy range).
    /// 3. **`photometric.exposure_comp = "off"`** freezes the fitted
    ///    exposure increment at 0: the gains are identity (the fit itself
    ///    still runs — the response curve and, when estimation is on, the
    ///    vignetting come out of it; only the per-image exposure
    ///    correction is discarded), matching `compute_exposure`'s `Off`
    ///    short-circuit.
    /// 4. **Per-image `exposure_gain_rgb` overrides** apply as final
    ///    absolute gains (same map, same precedence as the exposure stage).
    /// 5. **White balance** (global Kelvin/tint, per-image offsets, WB
    ///    groups) is applied last, exactly as `compute_exposure` does.
    ///
    /// The fit is seeded from the exposure stage's gains with the white
    /// balance divided back out (see `compute_response_fit`), so the
    /// exposure prior chases the exposure-only solution, not the user's
    /// white balance. A degenerate fit (`used_fallback`) keeps the
    /// exposure-only path unchanged — which already carries the overrides
    /// and white balance — and linearizes nothing.
    ///
    /// The fitted corrections are then BAKED into the images (output side — see
    /// [`Pipeline::response_fit_corrections`] for the precedence above and
    /// `bake_render_space_image` for the bake): the returned gains are identity
    /// and a jointly fitted vignetting result comes back disabled, because both
    /// already live in the pixels.
    ///
    /// The third value is a digest of the bake, `None` when the images are
    /// untouched. The gains no longer tell the later stages what happened to
    /// their inputs, so callers add it to those stages' keys
    /// ([`mark_images_changed`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_response_fit_stage(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &mut Vec<image::DynamicImage>,
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
        obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
        exposure: ExposureResult,
        cancel: Option<&std::sync::atomic::AtomicBool>,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<(
        ExposureResult,
        Option<aurastitch_core::photometric::vignetting::VignettingResult>,
        Option<String>,
    )> {
        let (mut exposure, vignetting, forward, bake_sig) = match self.response_fit_corrections(
            project,
            images,
            cameras,
            masks,
            sensor_clipping,
            obs_schema,
            exposure,
            cancel,
            stats,
        )? {
            ResponseFitOutcome::Unchanged(exposure) => return Ok((exposure, None, None)),
            ResponseFitOutcome::Fitted {
                exposure,
                vignetting,
                forward,
                bake_sig,
            } => (exposure, vignetting, forward, bake_sig),
        };

        // Output side: bake the gains and the jointly fitted
        // vignetting into the linearized images and re-encode them through
        // the reference image's forward response, expressed in the
        // renderer's sRGB-referred linear space. The renderer then writes
        // `f(E)` — the panorama goes out through the fitted camera curve
        // instead of through sRGB, which washed every non-sRGB fit out. A
        // project without a joint vignetting fit still runs the regular
        // vignetting stage on the baked images, exactly as the default mode
        // does on its inputs.
        let n = images.len().min(cameras.len()).min(exposure.gains.len());
        for (i, img) in images.iter_mut().enumerate().take(n) {
            let vig = vignetting
                .as_ref()
                .and_then(|v| v.params_for_image(i))
                .map(|(_, p)| p);
            *img = aurastitch_core::photometric::response_fit::bake_render_space_image(
                img,
                &cameras[i],
                &exposure.gains[i],
                vig,
                &forward,
            );
        }
        for gain in exposure.gains.iter_mut() {
            gain.gain_rgb = [1.0; 3];
        }
        let vignetting = vignetting.map(|mut v| {
            for p in v.by_lens_group.values_mut() {
                p.enabled = false;
            }
            v
        });
        Ok((exposure, vignetting, Some(bake_sig)))
    }

    /// The EMoR fit's effective corrections before the bake: linearizes
    /// `images` through the fitted per-image curves and returns the final
    /// per-image gains (precedence documented on
    /// [`Pipeline::apply_response_fit_stage`]), the jointly fitted
    /// vignetting (if any), and the reference forward response.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn response_fit_corrections(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &mut Vec<image::DynamicImage>,
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
        obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
        exposure: ExposureResult,
        cancel: Option<&std::sync::atomic::AtomicBool>,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<ResponseFitOutcome> {
        if !Self::response_mode_is_emor(project) {
            return Ok(ResponseFitOutcome::Unchanged(exposure));
        }
        let input_decode = match project.output.input_assume.as_str() {
            "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        };
        let excluded: Vec<u32> = project
            .photometric
            .excluded_images
            .clone()
            .unwrap_or_default();
        let comp_off = project.photometric.exposure_comp.as_str() == "off";
        let fit = self.compute_response_fit(
            project,
            images,
            cameras,
            masks,
            sensor_clipping,
            obs_schema,
            &exposure,
            cancel,
            stats,
        )?;
        if fit.used_fallback {
            tracing::warn!("photometric.response=emor: {}", fit.warnings.join("; "));
            return Ok(ResponseFitOutcome::Unchanged(exposure));
        }

        // Linearize the inputs through the per-image fitted curve (base
        // curve + that image's flare shift when fitted). The existing
        // exposure stage already ran on the raw images; the fitted gains
        // replace its result for the downstream stages.
        let linearized: Vec<image::DynamicImage> = images
            .iter()
            .enumerate()
            .map(|(i, img)| {
                let curve = fit.response_curve_asset_for_image(i, &excluded);
                aurastitch_core::photometric::response_fit::linearize_image_with_fit(
                    img,
                    input_decode,
                    &curve,
                    [0.0; 3],
                )
            })
            .collect();
        *images = linearized;

        // Step 2/3 of the precedence: fitted exposure gains, or identity
        // when exposure compensation is off (the fitted exposure increment
        // is frozen at 0; the response linearization above is unaffected).
        let n = images.len().min(cameras.len());
        let fitted_gains = fit.exposure_gains(&excluded);
        let gains = if comp_off || fitted_gains.len() != n {
            if !comp_off && fitted_gains.len() != n {
                tracing::warn!(
                    "photometric.response=emor: fitted gain count {} != image count {n}; \
                     keeping identity exposure gains",
                    fitted_gains.len()
                );
            }
            vec![aurastitch_core::photometric::exposure::ImageGain::default(); n]
        } else {
            fitted_gains
        };

        // Steps 4/5 of the precedence: per-image overrides as final
        // absolute gains, then white balance — the same order the legacy
        // exposure stage applies.
        let mut new_exposure = ExposureResult {
            gains,
            warnings: exposure.warnings,
            edges_used: exposure.edges_used,
        };
        new_exposure.warnings.extend(fit.warnings.iter().cloned());
        let overrides = per_image_gain_overrides(project);
        for (idx, gain) in new_exposure.gains.iter_mut().enumerate() {
            if let Some(override_gain) = overrides.get(&(idx as u32)) {
                *gain = override_gain.clone();
            }
        }
        let (global_wb, per_image_wb) = white_balance_params_from_project(project);
        let (_exp_groups, wb_groups) = group_id_maps_from_project(project);
        apply_white_balance_to_gains(
            &global_wb,
            &per_image_wb,
            Some(&wb_groups),
            &mut new_exposure.gains,
        );

        let vignetting = if fit.vignetting.is_empty() {
            None
        } else {
            let mut v = fit.vignetting_result();
            for p in v.by_lens_group.values_mut() {
                p.strength = project.photometric.vignetting_strength;
            }
            Some(v)
        };

        let ref_idx = project
            .photometric
            .exposure_reference_id
            .unwrap_or(0)
            .min(n.saturating_sub(1) as u32) as usize;
        let forward = aurastitch_core::photometric::response_fit::ForwardResponseLut::from_curve(
            &fit.response_curve_asset_for_image(ref_idx, &excluded),
        );
        let bake_sig = stable_json_sha256_hex(&(
            &fit,
            &new_exposure.gains,
            &vignetting,
            &excluded,
            ref_idx,
            &project.output.input_assume,
        ))?;
        Ok(ResponseFitOutcome::Fitted {
            exposure: new_exposure,
            vignetting,
            forward,
            bake_sig,
        })
    }

    pub(crate) fn compute_chromatic_aberration(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<Option<BTreeMap<String, aurastitch_core::color::ChromaticAberrationParams>>>
    {
        let optimize = project.optimize.clone().unwrap_or_default();
        let mode = optimize.ca.as_str();
        if mode == "off" {
            return Ok(None);
        }
        if optimize.ca_model.as_str() != "scale" {
            anyhow::bail!("unsupported optimize.ca_model={}", optimize.ca_model);
        }
        if mode == "on" && project.lens_groups.is_empty() {
            return Ok(None);
        }

        if mode == "on" {
            let mut by = BTreeMap::new();
            for g in &project.lens_groups {
                if let Some(ca) = g.chromatic_aberration {
                    if ca.enabled {
                        by.insert(g.id.clone(), ca);
                    }
                }
            }
            if by.is_empty() {
                return Ok(None);
            }
            return Ok(Some(by));
        }

        let key = key_for_ca(project, images, cameras, obs_schema)?;
        if let Some(v) = self
            .cache
            .get_json::<BTreeMap<String, aurastitch_core::color::ChromaticAberrationParams>>(
                "ca", &key,
            )?
        {
            stats.reused(CA_V1);
            return Ok(Some(v));
        }
        stats.computed(CA_V1);

        let input_decode = match project.output.input_assume.as_str() {
            "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        };

        // Use per-image optimized lens params if present; fall back to obs schema groups.
        let mut groups = obs_schema.lens_groups.clone();
        let mut by_id: BTreeMap<String, usize> = BTreeMap::new();
        for (idx, g) in groups.iter().enumerate() {
            by_id.insert(g.id.clone(), idx);
        }
        let n = cameras.len().min(obs_schema.image_lens_group_ids.len());
        for (i, cam) in cameras.iter().take(n).enumerate() {
            let Some(lens) = cam.lens else {
                continue;
            };
            let gid = &obs_schema.image_lens_group_ids[i];
            if let Some(&gidx) = by_id.get(gid) {
                if let Some(g) = groups.get_mut(gidx) {
                    g.params = lens;
                }
            }
        }

        let by = aurastitch_core::color::estimate_chromatic_aberration_for_lens_groups(
            images,
            &groups,
            &obs_schema.image_lens_group_ids,
            input_decode,
            aurastitch_core::color::ChromaticAberrationEstimateOptions::default(),
        );
        warn_cache_store_error(self.cache.put_json("ca", &key, &by));
        Ok(Some(by))
    }

    pub(crate) fn compute_localwarp_mesh(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        exposure: &ExposureResult,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<Option<aurastitch_core::localwarp::LocalWarpSet>> {
        if project.photometric.localwarp.as_str() != "mesh" {
            return Ok(None);
        }

        let key = key_for_localwarp(project, images, cameras, masks, exposure)?;
        if let Some(v) = self.cache.get_json::<CachedLocalWarp>("localwarp", &key)? {
            let set = aurastitch_core::localwarp::LocalWarpSet::new(v.meshes);
            let (out_w, out_h) = project.editor.output_size();
            let n = images.len().min(cameras.len());
            if set.validate_against(out_w, out_h, n)
                && v.retained.len() == n
                && v.retained.iter().all(|s| (0.0..=1.0).contains(s))
            {
                stats.localwarp_retained = v.retained;
                stats.reused(LOCALWARP_MESH_V1);
                return Ok(Some(set));
            }
        }
        stats.computed(LOCALWARP_MESH_V1);

        let (out_w, out_h) = project.editor.output_size();
        let mesh_nx = project
            .photometric
            .mesh_nx
            .unwrap_or_else(|| ((out_w as f32 / 2048.0) * 40.0).round().clamp(8.0, 80.0) as u32);
        let mesh_ny = project
            .photometric
            .mesh_ny
            .unwrap_or_else(|| ((out_h as f32 / 1024.0) * 20.0).round().clamp(4.0, 60.0) as u32);

        let overlap_res = project.photometric.flow_res.clamp(0.01, 1.0);
        let overlap_min = project.photometric.overlap_min.clamp(0.0, 1.0);
        let pairs_max = (project.photometric.flow_pairs_max as usize).max(1);
        let overlap = aurastitch_core::overlap::compute_overlap_graph(
            images,
            cameras,
            &project.editor,
            masks,
            None,
            overlap_res,
            overlap_min,
            pairs_max,
        )?;

        match project.photometric.flow_algo.as_str() {
            "block" | "block-v1" => {}
            other => anyhow::bail!("unsupported flow_algo={other} (supported: block)"),
        }
        let flow_params = aurastitch_core::flow::FlowParams {
            max_mag_px: project.photometric.flow_max_mag_px,
            sample_step: project.photometric.flow_sample_step,
            patch_radius: project.photometric.flow_patch_radius,
            conf_min: project.photometric.flow_conf_min,
            texture_grad_min: project.photometric.flow_texture_grad_min,
        };
        let mut pairs = Vec::new();
        for pair in &overlap.pairs {
            let flow_key = key_for_flow(
                project, images, cameras, masks, exposure, pair.i, pair.j, overlap.w, overlap.h,
            )?;
            let flow = if let Some(v) = self
                .cache
                .get_json::<aurastitch_core::flow::FlowField>("flow", &flow_key)?
            {
                if v.validate_basic() {
                    stats.reused(FLOW_BLOCK_V1);
                    v
                } else {
                    stats.computed(FLOW_BLOCK_V1);
                    let f = aurastitch_core::flow::compute_pairwise_flow_pano_space(
                        images,
                        cameras,
                        &project.editor,
                        masks,
                        &exposure.gains,
                        None,
                        pair.i,
                        pair.j,
                        overlap.w,
                        overlap.h,
                        &pair.mask_ij,
                        &flow_params,
                    )?;
                    warn_cache_store_error(self.cache.put_json("flow", &flow_key, &f));
                    f
                }
            } else {
                stats.computed(FLOW_BLOCK_V1);
                let f = aurastitch_core::flow::compute_pairwise_flow_pano_space(
                    images,
                    cameras,
                    &project.editor,
                    masks,
                    &exposure.gains,
                    None,
                    pair.i,
                    pair.j,
                    overlap.w,
                    overlap.h,
                    &pair.mask_ij,
                    &flow_params,
                )?;
                warn_cache_store_error(self.cache.put_json("flow", &flow_key, &f));
                f
            };

            pairs.push(aurastitch_core::localwarp::fit::FlowPair {
                i: pair.i,
                j: pair.j,
                flow,
            });
        }

        let fit_params = aurastitch_core::localwarp::fit::MeshFitParams {
            iterations: project.photometric.mesh_fit_iterations,
            step: project.photometric.mesh_fit_step,
            lambda_smooth: project.photometric.mesh_lambda_smooth,
            lambda_mag: project.photometric.mesh_lambda_mag,
            max_disp_px: project.photometric.mesh_max_disp_px,
            conf_min: project.photometric.mesh_conf_min,
        };
        let (set, retained) =
            aurastitch_core::localwarp::fit::fit_mesh_warps_from_flows_with_report(
                images.len().min(cameras.len()),
                out_w,
                out_h,
                mesh_nx,
                mesh_ny,
                &pairs,
                &fit_params,
            );

        for (image_idx, scale) in retained.iter().copied().enumerate() {
            if scale < 1.0 {
                tracing::info!(image_idx, scale, "local warp attenuated to prevent folding");
            }
        }
        let cached = CachedLocalWarp {
            meshes: set.meshes().values().cloned().collect(),
            retained,
        };
        warn_cache_store_error(self.cache.put_json("localwarp", &key, &cached));
        stats.localwarp_retained = cached.retained;
        Ok(Some(set))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_deghost_bias(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        exposure: &ExposureResult,
        localwarp: Option<&aurastitch_core::localwarp::LocalWarpSet>,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<Option<aurastitch_core::deghost::DeghostBias>> {
        let automatic = project.photometric.deghost == "auto";
        if !automatic && project.photometric.deghost != "on" {
            return Ok(None);
        }

        let localwarp_key = if localwarp.is_some() {
            Some(key_for_localwarp(
                project, images, cameras, masks, exposure,
            )?)
        } else {
            None
        };
        let capture_passes = capture_passes::for_auto_deghost(project);
        let key = deghost_key_with_passes(
            project,
            images,
            cameras,
            masks,
            exposure,
            localwarp_key.as_ref(),
            capture_passes.as_deref(),
        )?;
        let n = images.len().min(cameras.len());
        let (out_w, out_h) = project.editor.output_size();
        if let Some(bytes) = self.cache.get_bytes("deghost", &key, "json")? {
            // A cached JSON `null` is the explicit "computed; no bias applies"
            // marker: a hit, not a miss.
            if bytes.trim_ascii() == b"null" {
                stats.reused(DEGHOST_V1);
                return Ok(None);
            }
            if let Ok(v) = serde_json::from_slice::<aurastitch_core::deghost::DeghostBias>(&bytes) {
                if v.validate_basic(n, out_w, out_h) {
                    stats.reused(DEGHOST_V1);
                    return Ok(Some(v));
                }
            }
        }
        stats.computed(DEGHOST_V1);

        let mode = match project.photometric.deghost_mode.as_str() {
            "hard" => aurastitch_core::deghost::DeghostMode::Hard,
            _ => aurastitch_core::deghost::DeghostMode::Soft,
        };
        let params = aurastitch_core::deghost::DeghostParams {
            enabled: true,
            ghost_res: project.photometric.ghost_res.clamp(0.01, 1.0),
            smooth_radius: project.photometric.deghost_smooth_radius,
            min_views: project.photometric.deghost_min_views,
            bias_weight: project.photometric.deghost_bias_weight.max(0.0),
            mode,
            threshold: project.photometric.deghost_threshold,
            dev_max: project.photometric.deghost_dev_max,
            texture_grad_min: project.photometric.deghost_texture_grad_min,
        };

        let params = apply_deghost_preset(params, project.photometric.deghost_preset.as_str());

        let input_decode = match project.output.input_assume.as_str() {
            "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        };
        let plane_axis = project
            .optimize
            .as_ref()
            .map(|o| o.viewpoint_plane_axis.as_str())
            .unwrap_or("z");
        let analysis_gains = motion_analysis_gains(project, &exposure.gains, automatic);
        let bias = if automatic {
            aurastitch_core::deghost::compute_coherent_deghost_bias(
                images,
                cameras,
                &project.editor,
                masks,
                &analysis_gains,
                localwarp,
                &params,
                plane_axis,
                input_decode,
                capture_passes.as_deref(),
            )?
        } else {
            aurastitch_core::deghost::gather_deghost_lumas_with_decode(
                images,
                cameras,
                &project.editor,
                masks,
                &exposure.gains,
                localwarp,
                &params,
                plane_axis,
                input_decode,
            )?
            .as_ref()
            .map(|maps| aurastitch_core::deghost::finish_deghost_bias(maps, &params))
        };
        // Cache the computed-but-empty case too (JSON `null` marker) so
        // subsequent runs are cache hits instead of full recomputes.
        let payload = bias
            .as_ref()
            .map(|b| serde_json::to_vec(b).unwrap_or_else(|_| Vec::new()))
            .unwrap_or_else(|| b"null".to_vec());
        warn_cache_store_error(self.cache.put_bytes("deghost", &key, "json", &payload));
        Ok(bias)
    }

    /// The seam-off pins warning, shared by `compute_seam`'s early return
    /// (tracing + the run-report warnings channel) and the channel test, so
    /// the wording can never drift between the log and the report.
    pub(crate) fn seam_constraints_ignored_warning() -> String {
        "seam finding is disabled: seam constraint pins are ignored \
         (they only steer the optimum seam solver)"
            .to_string()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_seam(
        &mut self,
        project_dir: &Path,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        exposure: &ExposureResult,
        localwarp: Option<&aurastitch_core::localwarp::LocalWarpSet>,
        deghost: Option<&aurastitch_core::deghost::DeghostBias>,
        stats: &mut PipelineRunStats,
        warnings: &mut Vec<String>,
    ) -> anyhow::Result<Option<SeamMap>> {
        // Zero-overlap forces a seam even when the project disables it (shared
        // helper mirrors the render-side decision; the seam cache key already
        // covers zero_overlap via the photometric blob).
        if aurastitch_core::final_render_quality::seam_enabled_from_str(
            project.photometric.zero_overlap,
            aurastitch_core::final_render_quality::blend_mode_from_project_str(
                &project.photometric.blend,
            ),
            &project.photometric.seam,
        ) == aurastitch_core::final_render_quality::SeamEnable::Off
        {
            // Documented pin behavior: constraint pins
            // only steer the optimum seam solver, so with seam finding off
            // (our default) they are ignored — warn instead of failing; the
            // PE Seam section already blocks painting pins in this state and
            // the render falls back to the plain crossfade (where per-image
            // Blend Priority applies). The warning rides the caller's
            // run-report warnings channel (the same path the rotation-fit
            // and straightening warnings use) so UI/batch consumers see it,
            // not only the tracing log.
            if project.seam_constraints.is_some() {
                let message = Self::seam_constraints_ignored_warning();
                tracing::warn!("{message}");
                warnings.push(message);
            }
            return Ok(None);
        }

        // ADR-0032: materialize the authored constraint sidecar into
        // the solve's full-resolution pin field. Constraints ride the seam
        // cache key (content hash below) but never the camera solution.
        let seam_constraints = aurastitch_project::load_seam_constraints_field(
            project_dir,
            project,
            project.editor.output_size().0,
            project.editor.output_size().1,
        )?;

        let resolved = self.plugins.seam_by_id_with_api(
            project.photometric.seam_mode.as_str(),
            aurastitch_plugins::SEAM_FINDER_API_MAJOR,
        )?;
        let seam_plugin_sig = resolved
            .descriptor
            .cache_signature(resolved.negotiated_api_major);

        let localwarp_key = if localwarp.is_some() {
            Some(key_for_localwarp(
                project, images, cameras, masks, exposure,
            )?)
        } else {
            None
        };
        let deghost_key = if deghost.is_some() {
            Some(key_for_deghost(
                project,
                images,
                cameras,
                masks,
                exposure,
                localwarp_key.as_ref(),
            )?)
        } else {
            None
        };
        let key = key_for_seam(
            project,
            images,
            cameras,
            masks,
            exposure,
            localwarp_key.as_ref(),
            deghost_key.as_ref(),
            seam_plugin_sig.as_str(),
            // Key on the LOADED constraint state, not the project field: a
            // missing sidecar drops the constraints at load,
            // and keying the field would serve the cached pin-honoring map
            // for what is now an unpinned render.
            if seam_constraints.is_some() {
                project.seam_constraints.as_ref()
            } else {
                None
            },
        )?;
        let (out_w, out_h) = project.editor.output_size();
        if let Some(bytes) = self.cache.get_bytes("seam", &key, "bin")? {
            match decode_seam_map(&bytes) {
                Ok(v) => {
                    if v.dimensions() == (out_w, out_h) {
                        stats.reused(SEAM_V2);
                        return Ok(Some(v));
                    }
                }
                Err(_) => {
                    // Treat invalid cached bytes as a miss.
                }
            }
        }
        if let Some(v) = self.cache.get_json::<SeamMap>("seam", &key)? {
            // Back-compat for older cache entries.
            if v.dimensions() == (out_w, out_h) {
                let _ = self
                    .cache
                    .put_bytes("seam", &key, "bin", &encode_seam_map(&v)?)?;
                stats.reused(SEAM_V2);
                return Ok(Some(v));
            }
        }
        stats.computed(SEAM_V2);

        let input_decode = match project.output.input_assume.as_str() {
            "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        };
        let plane_axis = project
            .optimize
            .as_ref()
            .map(|o| o.viewpoint_plane_axis.as_str())
            .unwrap_or("z");
        let analysis_gains = motion_analysis_gains(project, &exposure.gains, deghost.is_some());
        let ctx = SeamContext {
            images,
            cameras,
            editor: &project.editor,
            viewpoint_plane_axis: plane_axis,
            parallax: Some(&project.parallax),
            masks,
            gains: &analysis_gains,
            priorities: Some(
                &project
                    .images
                    .iter()
                    .map(|i| i.priority)
                    .collect::<Vec<_>>(),
            ),
            seam_params: Some(aurastitch_core::seam::SeamParams {
                priority_weight: project.photometric.seam_priority_weight,
                smoothness_weight: project.photometric.seam_smoothness_weight,
                levels: project.photometric.seam_levels,
                mincut_band: project.photometric.seam_mincut_band,
                precision_log2: project.photometric.seam_precision,
                init: project.photometric.seam_init,
                mask_seam_only: project.photometric.mask_behavior == "seam_only",
            }),
            localwarp,
            deghost,
            input_decode,
            constraints: seam_constraints.as_ref(),
        };
        let seam = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            resolved.plugin.compute_seam(&ctx)
        })) {
            Ok(r) => r.map_err(|e| anyhow::anyhow!("{e}"))?,
            Err(_) => {
                anyhow::bail!("seam plugin panicked (id={})", resolved.descriptor.id)
            }
        };
        if seam.dimensions() != (out_w, out_h) {
            anyhow::bail!(
                "seam plugin produced wrong dimensions {:?} expected ({out_w},{out_h})",
                seam.dimensions()
            );
        }

        let seam_bytes = encode_seam_map(&seam)?;
        warn_cache_store_error(self.cache.put_bytes("seam", &key, "bin", &seam_bytes));

        // Record a deterministic run manifest for diagnostics/support bundles.
        let mut rec = aurastitch_metrics::PluginRunRecordV1::new(
            aurastitch_metrics::PluginRunKind::SeamFinder,
            resolved.descriptor.id,
            resolved.negotiated_api_major,
            resolved.descriptor.output_version,
        );
        rec.cache_signature = Some(
            resolved
                .descriptor
                .cache_signature(resolved.negotiated_api_major),
        );
        rec.capabilities = resolved
            .descriptor
            .capabilities
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        rec.input_digest_sha256 = Some(key.0.clone());
        rec.output_digest_sha256 = Some(sha256_hex_bytes(&seam_bytes));
        rec.deterministic = resolved.descriptor.capabilities.contains(&"deterministic");
        if !rec.deterministic {
            rec.non_determinism_reason = Some("plugin does not declare deterministic".to_string());
        }
        stats.plugin_runs.push(rec);
        Ok(Some(seam))
    }
}

/// Result of [`Pipeline::response_fit_corrections`].
pub(crate) enum ResponseFitOutcome {
    /// Not an EMoR project, or the fit fell back: the exposure-only result
    /// passes through and nothing was linearized.
    Unchanged(ExposureResult),
    /// The images are linearized; these are the effective corrections.
    Fitted {
        exposure: ExposureResult,
        vignetting: Option<aurastitch_core::photometric::vignetting::VignettingResult>,
        forward: aurastitch_core::photometric::response_fit::ForwardResponseLut,
        /// Digest of everything the bake writes into the pixels.
        bake_sig: String,
    },
}

/// Scale a fitted vignetting curve so its log transmission is no darker than
/// `-max_log` at any sampled radius (sixteenths of the normalized radius).
fn cap_vignetting_curve(
    fit: &mut aurastitch_core::photometric::vignetting::VignettingParams,
    max_log: f64,
) {
    let darkest = (1..=16)
        .map(|step| fit.log_v(f64::from(step) / 16.0))
        .fold(0.0f64, f64::min);
    if darkest < -max_log {
        let scale = -max_log / darkest;
        fit.b1 *= scale;
        fit.b2 *= scale;
        fit.b3 *= scale;
    }
}

#[cfg(test)]
mod vignetting_cap_tests {
    use aurastitch_core::photometric::vignetting::VignettingParams;

    #[test]
    fn an_over_cap_curve_is_scaled_to_the_cap_not_dropped() {
        let ln2 = std::f64::consts::LN_2;
        let mut fit = VignettingParams {
            enabled: true,
            terms: 3,
            b1: -1.155,
            b2: 0.727,
            b3: -0.291,
            ..VignettingParams::default()
        };
        super::cap_vignetting_curve(&mut fit, ln2);
        assert!((fit.log_v(1.0) + ln2).abs() < 1e-9, "{fit:?}");
        assert!(fit.log_v(0.5) < 0.0 && fit.log_v(0.5) > -ln2);
        // A curve inside the cap is untouched.
        let mut mild = VignettingParams {
            enabled: true,
            terms: 2,
            b1: -0.3,
            b2: 0.0,
            ..VignettingParams::default()
        };
        super::cap_vignetting_curve(&mut mild, ln2);
        assert_eq!(mild.b1, -0.3);
    }
}
