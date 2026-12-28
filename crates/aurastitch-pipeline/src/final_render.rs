//! Final renders (8-bit, 16-bit, float, stereo) and their artifacts, plus
//! the project-to-render parameter mapping (blend, fill, tonemap, view).

use super::*;

pub(crate) fn hole_fill_from_project(
    photometric: &aurastitch_project::PhotometricSettingsV1,
) -> aurastitch_core::fill::HoleFillParams {
    match photometric.hole_fill.as_str() {
        "diffuse" => aurastitch_core::fill::HoleFillParams {
            mode: aurastitch_core::fill::HoleFillMode::Diffuse,
            iterations: photometric.hole_fill_iterations.max(1),
            // Honored verbatim: 0 disables automatic filling entirely and
            // u32::MAX disables the area limit (fill/area.rs contract).
            max_area: photometric.hole_fill_max_area,
        },
        _ => aurastitch_core::fill::HoleFillParams::default(),
    }
}

pub(crate) fn automatic_blend_mode(
    project: &aurastitch_project::AuraProjectV1,
    blend: aurastitch_core::final_render_quality::BlendMode,
    exposure: &ExposureResult,
    motion: Option<&aurastitch_core::deghost::DeghostBias>,
) -> aurastitch_core::final_render_quality::BlendMode {
    use aurastitch_core::final_render_quality::BlendMode;
    let photo = &project.photometric;
    if blend != BlendMode::Multiband
        || photo.deghost != "auto"
        || photo.seam_mode != "graphcut"
        || photo.seam == "off"
        || photo.zero_overlap
        || photo.blend.starts_with("blend:")
        || photo.multiband_levels.is_some()
        || photo.feather_radius != 0
        || photo.exposure_fusion
        || photo.hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None
        || photo.localwarp != "off"
        || project.seam_constraints.is_some()
        || !project.masks.is_empty()
        || project.images.len() < 3
        || project.images.iter().any(|image| {
            image.priority != 0
                || image.exposure_gain_rgb.is_some()
                || !aurastitch_core::raw::RawProcessor::is_raw(&image.image.path)
        })
    {
        return blend;
    }

    // Widen only smooth overlaps above any detected motion, and only if
    // exposure compensation established a material difference across sources.
    let (min, max) = exposure
        .gains
        .iter()
        .filter(|gain| gain.enabled)
        .map(|gain| gain.gain_rgb[1])
        .filter(|gain| gain.is_finite() && *gain > 0.0)
        .fold((f32::INFINITY, 0.0f32), |(lo, hi), gain| {
            (lo.min(gain), hi.max(gain))
        });
    if max > 2.0 * min {
        if motion.is_some_and(|bias| bias.capture_pass.is_some()) {
            // Capture-pass ownership holds the subject together. The
            // automatic blend smooths shared bright overlap and limits
            // ringing around shadows without changing that ownership map.
            return BlendMode::MultibandShadowLimit;
        }
        let first_motion_row = motion
            .and_then(|bias| {
                let probe = bias.ghost.iter().position(|&prob| prob > 0.0)?;
                let row = (probe / bias.w.max(1) as usize).saturating_sub(1);
                Some(
                    (row as u64 * u64::from(u16::MAX) / u64::from(bias.h.saturating_sub(1).max(1)))
                        as u16,
                )
            })
            .unwrap_or(u16::MAX);
        BlendMode::MultibandLowTexture { first_motion_row }
    } else if max > 1.35 * min && motion.is_some_and(|bias| bias.capture_pass.is_none()) {
        // Moderate exposure drift creates low-frequency bands around a
        // motion seam. Keep its source selection at the fine scales.
        BlendMode::MultibandCoarseFeather
    } else {
        blend
    }
}

pub(crate) fn tonemap_from_project(
    photometric: &aurastitch_project::PhotometricSettingsV1,
) -> Option<aurastitch_core::hdr::ToneMapParams> {
    match photometric.hdr_workflow {
        aurastitch_core::hdr::HdrWorkflow::MergeToHdr => Some(photometric.tonemap.sanitized()),
        aurastitch_core::hdr::HdrWorkflow::ExposureFusion
        | aurastitch_core::hdr::HdrWorkflow::None => None,
    }
}

pub(crate) fn tonemap_mode_from_project(
    project: &aurastitch_project::AuraProjectV1,
) -> aurastitch_core::hdr::ToneMapApplicationMode {
    if project.photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::MergeToHdr
        && project.editor_ui.post_process.preview_mode
            == aurastitch_project::EditorPreviewModeV1::TrueHdr
    {
        aurastitch_core::hdr::ToneMapApplicationMode::ExposureOnly
    } else {
        aurastitch_core::hdr::ToneMapApplicationMode::Full
    }
}

pub(crate) fn export_post_process_report(
    photometric: &aurastitch_project::PhotometricSettingsV1,
) -> aurastitch_metrics::PostProcessRunReport {
    aurastitch_metrics::PostProcessRunReport {
        white_balance_kelvin: photometric.wb_kelvin,
        white_balance_tint: photometric.wb_tint,
        hdr_workflow: match photometric.hdr_workflow {
            aurastitch_core::hdr::HdrWorkflow::None => "none",
            aurastitch_core::hdr::HdrWorkflow::MergeToHdr => "merge_to_hdr",
            aurastitch_core::hdr::HdrWorkflow::ExposureFusion => "exposure_fusion",
        }
        .to_string(),
        hdr_exposure_ev: (photometric.hdr_workflow
            == aurastitch_core::hdr::HdrWorkflow::MergeToHdr)
            .then_some(photometric.tonemap.sanitized().exposure),
        tone_curve_strength: (photometric.hdr_workflow
            == aurastitch_core::hdr::HdrWorkflow::MergeToHdr)
            .then_some(photometric.tonemap.sanitized().contrast),
        saturation: (photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::MergeToHdr)
            .then_some(photometric.tonemap.sanitized().saturation),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn view_transform_from_project(
    project_dir: &Path,
    project: &aurastitch_project::AuraProjectV1,
    output_encoding: aurastitch_core::color::OutputEncoding,
    images: &[image::DynamicImage],
    gains: &[aurastitch_core::photometric::exposure::ImageGain],
    sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
    blend: aurastitch_core::final_render_quality::BlendMode,
    exposure_fusion_effective: bool,
) -> aurastitch_core::color::ViewTransform {
    use aurastitch_core::color::{OutputEncoding, ViewTransform};
    use aurastitch_core::final_render_quality::BlendMode;
    let cm = &project.color_management;
    if !cm.enabled {
        if output_encoding == OutputEncoding::SRGB
            && use_developed_exposure_reference(project, images)
            && raised_developed_exposure_reference(project, gains)
        {
            return ViewTransform::SdrHighlightRolloff;
        }
        // Apply the photographic view after the scene-linear composition.
        // Mixed sources can include already developed RGB, and explicit HDR,
        // fusion and external blending already own their display rendering.
        let mut enabled = project
            .images
            .iter()
            .filter(|image| image.enabled)
            .peekable();
        if output_encoding == OutputEncoding::SRGB
            && project.stitch_mode == aurastitch_core::types::StitchMode::Panorama
            && project.stereo.as_ref().is_none_or(|stereo| !stereo.enabled)
            && project.photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::None
            && !project.photometric.exposure_fusion
            && !project.photometric.blend.starts_with("blend:")
            && enabled.peek().is_some()
            && enabled
                .clone()
                .all(|image| aurastitch_core::raw::RawProcessor::is_raw(&image.image.path))
        {
            if let Some(tones) = raw_capture_tone_references(images, gains, sensor_clipping) {
                if !tones.has_bright_reference {
                    if !exposure_fusion_effective
                        && project.photometric.exposure_comp != "off"
                        && matches!(
                            blend,
                            BlendMode::Multiband | BlendMode::MultibandCoarseFeather
                        )
                        && project.photometric.blend == "multiband"
                        && project.masks.is_empty()
                        && project.patches.is_empty()
                    {
                        return ViewTransform::raw_sdr_with_low_exposure(
                            tones.median_luma,
                            tones.highlight_luma,
                        );
                    }
                    return ViewTransform::None;
                }
                if blend == BlendMode::MultibandShadowLimit {
                    return ViewTransform::RawSdrHighlightRolloff;
                }
                // Automatic fusion already changes the local tone curve.
                // Retain the existing RAW view in this case.
                return if exposure_fusion_effective {
                    ViewTransform::RawSdr
                } else if project.photometric.blend == "multiband"
                    && project.masks.is_empty()
                    && project.patches.is_empty()
                {
                    let mut view = ViewTransform::raw_sdr_with_capture_contrast(
                        tones.shadow_luma,
                        tones.median_luma,
                    );
                    // Keep the original shadow anchor when automatic
                    // exposure compensation is disabled.
                    if project.photometric.exposure_comp != "off" {
                        if tones.has_highlight_headroom {
                            view = view.with_highlight_headroom();
                        }
                        if enabled.all(|image| {
                            aurastitch_core::raw::RawProcessor::permits_linear_shadow_rendering(
                                &resolve_project_path(project_dir, &image.image.path),
                            )
                        }) {
                            view = view.with_compressed_shadows();
                        }
                    }
                    view
                } else {
                    ViewTransform::raw_sdr_with_shadow_anchor(tones.shadow_luma)
                };
            }
        }
        return ViewTransform::None;
    }

    // Optional config validation. If present and parseable, ensure selected display/view exist.
    if let Some(cfg) = cm
        .ocio_config
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let p = std::path::PathBuf::from(cfg);
        let abs = if p.is_absolute() {
            p
        } else {
            project_dir.join(p)
        };
        match aurastitch_core::color::load_ocio_config_info(&abs) {
            Ok(info) => {
                if !info.displays.is_empty() {
                    if !info.displays.contains_key(cm.display.as_str()) {
                        tracing::warn!(
                            ocio_config = %abs.display(),
                            display = %cm.display,
                            "OCIO display not found in config; using safe fallback"
                        );
                        return aurastitch_core::color::ViewTransform::None;
                    }
                    if let Some(views) = info.displays.get(cm.display.as_str()) {
                        if !views.iter().any(|v| v == &cm.view) {
                            tracing::warn!(
                                ocio_config = %abs.display(),
                                display = %cm.display,
                                view = %cm.view,
                                "OCIO view not found in config; using safe fallback"
                            );
                            return aurastitch_core::color::ViewTransform::None;
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!(
                    ocio_config = %abs.display(),
                    error = %e,
                    "failed to load OCIO config; using safe fallback"
                );
                return aurastitch_core::color::ViewTransform::None;
            }
        }
    }

    aurastitch_core::color::ViewTransform::from_ocio_display_view(&cm.display, &cm.view)
        .unwrap_or_else(|| {
            tracing::warn!(
                display = %cm.display,
                view = %cm.view,
                "unsupported OCIO display/view in this build; using safe fallback"
            );
            aurastitch_core::color::ViewTransform::None
        })
}

pub(crate) fn stereo_pairs_from_project(
    project: &aurastitch_project::AuraProjectV1,
) -> anyhow::Result<Vec<(u32, u32)>> {
    let Some(st) = project.stereo.as_ref() else {
        anyhow::bail!("project has no stereo settings");
    };
    if !st.enabled {
        anyhow::bail!("stereo is not enabled");
    }
    let Some(rig) = project.rig.as_ref() else {
        anyhow::bail!("stereo enabled but project has no rig");
    };
    rig.validate_basic(project.images.len())?;
    st.validate_basic(project)?;

    let mut pairs = Vec::with_capacity(rig.instances.len());
    for inst in &rig.instances {
        let l = inst.slots.get(&st.left_slot_id).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "rig instance '{}' missing stereo left slot '{}'",
                inst.id,
                st.left_slot_id
            )
        })?;
        let r = inst.slots.get(&st.right_slot_id).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "rig instance '{}' missing stereo right slot '{}'",
                inst.id,
                st.right_slot_id
            )
        })?;
        pairs.push((l, r));
    }
    Ok(pairs)
}

pub(crate) fn stereo_partner_by_image_id(pairs: &[(u32, u32)]) -> BTreeMap<u32, u32> {
    let mut out = BTreeMap::new();
    for &(left, right) in pairs {
        out.insert(left, right);
        out.insert(right, left);
    }
    out
}

pub(crate) fn remap_patch_image_id_for_eye(
    image_id: u32,
    old_to_new: &BTreeMap<u32, u32>,
    stereo_partners: &BTreeMap<u32, u32>,
) -> Option<u32> {
    old_to_new.get(&image_id).copied().or_else(|| {
        stereo_partners
            .get(&image_id)
            .and_then(|partner| old_to_new.get(partner).copied())
    })
}

pub(crate) fn remap_patches_for_eye(
    patches: &[aurastitch_core::patch::Patch],
    old_to_new: &BTreeMap<u32, u32>,
    stereo_partners: &BTreeMap<u32, u32>,
) -> Vec<aurastitch_core::patch::Patch> {
    let mut out = patches.to_vec();
    for patch in &mut out {
        match &mut patch.source {
            aurastitch_core::patch::PatchSource::Image { image_id, .. } => {
                if let Some(new_id) =
                    remap_patch_image_id_for_eye(*image_id, old_to_new, stereo_partners)
                {
                    *image_id = new_id;
                } else {
                    patch.enabled = false;
                }
            }
            aurastitch_core::patch::PatchSource::Clone { clone_image_id, .. } => {
                if let Some(old_id) = *clone_image_id {
                    *clone_image_id =
                        remap_patch_image_id_for_eye(old_id, old_to_new, stereo_partners);
                }
            }
            aurastitch_core::patch::PatchSource::ExternalLayer { .. } => {}
        }
    }
    out
}

impl Pipeline {
    pub fn render_final_to_output(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutput,
    ) -> anyhow::Result<FinalRenderResult> {
        self.render_final_to_output_with_job(project_path, project, ba_backend, output, None, None)
    }

    /// Render a stereoscopic panorama as two per-eye panoramas (left, right).
    ///
    /// This performs a single BA/alignment pass on the full (paired) stereo capture set, then
    /// renders each eye using only its sources. Optionally, seam boundaries can be locked across
    /// eyes by reusing the left-eye seam map.
    pub fn render_final_stereo_to_outputs(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        left_output: &mut dyn TiledOutput,
        right_output: &mut dyn TiledOutput,
    ) -> anyhow::Result<StereoFinalRenderResult> {
        let mut lw = StereoRgba8Writer::new(left_output);
        let mut rw = StereoRgba8Writer::new(right_output);
        self.render_final_stereo_to_writers(project_path, project, ba_backend, &mut lw, &mut rw)
    }

    pub fn render_final_stereo_to_outputs_rgb16(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        left_output: &mut dyn aurastitch_core::render::TiledOutputRgb16,
        right_output: &mut dyn aurastitch_core::render::TiledOutputRgb16,
    ) -> anyhow::Result<StereoFinalRenderResult> {
        let mut lw = StereoRgb16Writer { out: left_output };
        let mut rw = StereoRgb16Writer { out: right_output };
        self.render_final_stereo_to_writers(project_path, project, ba_backend, &mut lw, &mut rw)
    }

    pub fn render_final_stereo_to_outputs_rgb_f32(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        left_output: &mut dyn aurastitch_core::render::TiledOutputRgbF32,
        right_output: &mut dyn aurastitch_core::render::TiledOutputRgbF32,
    ) -> anyhow::Result<StereoFinalRenderResult> {
        let mut lw = StereoRgbF32Writer { out: left_output };
        let mut rw = StereoRgbF32Writer { out: right_output };
        self.render_final_stereo_to_writers(project_path, project, ba_backend, &mut lw, &mut rw)
    }

    pub(crate) fn render_final_stereo_to_writers(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        left_writer: &mut dyn StereoFinalRenderWriter,
        right_writer: &mut dyn StereoFinalRenderWriter,
    ) -> anyhow::Result<StereoFinalRenderResult> {
        let Some(st) = project.stereo.as_ref() else {
            anyhow::bail!("project has no stereo settings (project.stereo)");
        };
        if !st.enabled {
            anyhow::bail!("stereo is not enabled (project.stereo.enabled=false)");
        }

        let mut stats = PipelineRunStats::default();
        let mut timings = aurastitch_metrics::StageTimingsMs::default();
        let cache_before = self.cache.stats().clone();
        let started_at = now_rfc3339_utc();
        let t_total = Instant::now();

        let project_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        // Load images/masks (brackets merged first, as in mono final render).
        let t = Instant::now();
        let (images_all, masks_all, bracket_groups, project_hash_refreshed, sensor_clipping_all) =
            self.load_and_merge_images(&project_dir, project)
                .map_err(|e| wrap_stage_error("load_images", e))?;
        let project_remapped =
            self.remap_project_for_brackets(&project_hash_refreshed, &bracket_groups);
        let project = &project_remapped;
        timings.set("load_images_ms", t.elapsed().as_millis() as u64);

        // Alignment (single shared solve across both eyes).
        let t = Instant::now();
        let obs_schema = self
            .compute_observations_schema(project, &images_all, &mut stats)
            .map_err(|e| wrap_stage_error("observations", e))?;
        timings.set("observations_ms", t.elapsed().as_millis() as u64);

        let t = Instant::now();
        let ba = self
            .compute_bundle_adjust(&obs_schema, ba_backend, &mut stats)
            .map_err(|e| wrap_stage_error("bundle_adjust", e))?;
        let cameras_all = ba.cameras.clone();
        timings.set("ba_ms", t.elapsed().as_millis() as u64);

        // Straightening adjustments (shared across eyes). Failures are
        // surfaced as run-report warnings instead of silently skipping the
        // rotation.
        let mut project_adjusted = project.clone();
        let mut straighten_warning: Option<String> = None;
        if let Some(constraints) = render_time_straighten_constraints(project) {
            match aurastitch_core::ba::compute_straightening_rotation_angles_v2(
                &obs_schema,
                &cameras_all,
                constraints,
            ) {
                Ok((p, r)) => {
                    project_adjusted.editor.global_pitch_deg = p;
                    project_adjusted.editor.global_roll_deg = r;
                }
                Err(e) => {
                    straighten_warning = Some(format!(
                        "straightening failed; rendered without straightening rotation: {e}"
                    ))
                }
            }
        }

        let track_diagnostics =
            aurastitch_core::ba::compute_track_diagnostics_v2(&obs_schema, &cameras_all).ok();

        // Stereo pairing/mapping.
        let pairs = stereo_pairs_from_project(&project_adjusted)
            .map_err(|e| wrap_stage_error("stereo", e))?;
        if pairs.is_empty() {
            anyhow::bail!("stereo: no rig instances found");
        }
        let stereo_partners = stereo_partner_by_image_id(&pairs);

        // Convergence yaw offset.
        let yaw_off_deg: f64 = match st.convergence.mode.as_str() {
            "parallel" => 0.0,
            "toe_in" => {
                if let Some(y) = st.convergence.yaw_offset_deg {
                    (y as f64).max(0.0)
                } else if let Some(d) = st.convergence.distance_m {
                    let b = st.baseline_m as f64;
                    let d = (d as f64).max(1e-9);
                    (0.5 * b / d).atan().to_degrees().max(0.0)
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };

        #[derive(Clone)]
        struct EyeCtx {
            project: aurastitch_project::AuraProjectV1,
            obs_schema: aurastitch_core::observations::schema::ObservationsV2,
            images: Vec<image::DynamicImage>,
            cameras: Vec<aurastitch_core::types::CameraPose>,
            masks: BTreeMap<u32, MaskImage>,
            sensor_clipping: SensorClippingMaps,
        }

        let build_eye = |eye: &'static str,
                         selected_ids: &[u32],
                         yaw_delta_deg: f64|
         -> anyhow::Result<EyeCtx> {
            let mut old_to_new: BTreeMap<u32, u32> = BTreeMap::new();
            for (new_idx, &old_id) in selected_ids.iter().enumerate() {
                old_to_new.insert(old_id, new_idx as u32);
            }

            let mut images = Vec::with_capacity(selected_ids.len());
            let mut cameras = Vec::with_capacity(selected_ids.len());
            for &old_id in selected_ids {
                let i = old_id as usize;
                let img = images_all
                    .get(i)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("{eye}: image id out of range: {old_id}"))?;
                let cam = cameras_all
                    .get(i)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("{eye}: camera id out of range: {old_id}"))?;
                images.push(img);
                cameras.push(cam);
            }

            let mut masks: BTreeMap<u32, MaskImage> = BTreeMap::new();
            for (&old_id, m) in &masks_all {
                if let Some(&new_id) = old_to_new.get(&old_id) {
                    masks.insert(new_id, m.clone());
                }
            }

            // Build per-eye project with reindexed images.
            let mut p = project_adjusted.clone();
            p.rig = None;
            p.stereo = None;
            p.control_points = None;
            p.masks = BTreeMap::new();
            // Seam constraints (ADR-0032) are canvas-space pins
            // authored against the mono image set; the per-eye reindexing
            // would silently mislabel them, so per-eye solves run free.
            p.seam_constraints = None;
            p.patches =
                remap_patches_for_eye(&project_adjusted.patches, &old_to_new, &stereo_partners);

            let mut new_images = Vec::with_capacity(selected_ids.len());
            for (new_idx, &old_id) in selected_ids.iter().enumerate() {
                let mut img = p.images.get(old_id as usize).cloned().ok_or_else(|| {
                    anyhow::anyhow!("{eye}: project image out of range: {old_id}")
                })?;
                img.id = new_idx as u32;
                new_images.push(img);
            }
            p.images = new_images;
            p.image_response_curves = p
                .image_response_curves
                .iter()
                .filter_map(|(id, curve)| Some((*old_to_new.get(id)?, curve.clone())))
                .collect();
            p.editor.global_yaw_deg += yaw_delta_deg;

            // Filter observations schema for CA/vignetting keys.
            let mut obs_eye = obs_schema.clone();
            obs_eye.observations = obs_eye
                .observations
                .into_iter()
                .filter_map(|mut o| {
                    let old = o.image_idx;
                    let new_idx = *old_to_new.get(&old)?;
                    o.image_idx = new_idx;
                    Some(o)
                })
                .collect();
            obs_eye.image_sizes = selected_ids
                .iter()
                .map(|&old_id| obs_schema.image_sizes[old_id as usize])
                .collect();
            obs_eye.initial_cameras = selected_ids
                .iter()
                .map(|&old_id| obs_schema.initial_cameras[old_id as usize].clone())
                .collect();
            obs_eye.image_lens_group_ids = selected_ids
                .iter()
                .map(|&old_id| obs_schema.image_lens_group_ids[old_id as usize].clone())
                .collect();
            obs_eye.viewpoint_images = obs_schema
                .viewpoint_images
                .iter()
                .filter_map(|&old| old_to_new.get(&old).copied())
                .collect();
            obs_eye.rig = None;

            Ok(EyeCtx {
                project: p,
                obs_schema: obs_eye,
                sensor_clipping: selected_ids
                    .iter()
                    .map(|&id| sensor_clipping_all[id as usize].clone())
                    .collect(),
                images,
                cameras,
                masks,
            })
        };

        let left_ids: Vec<u32> = pairs.iter().map(|(l, _)| *l).collect();
        let right_ids: Vec<u32> = pairs.iter().map(|(_, r)| *r).collect();

        let mut left = build_eye("left", &left_ids, yaw_off_deg)?;
        let mut right = build_eye("right", &right_ids, -yaw_off_deg)?;

        // Per-eye photometric stages.
        /// Per-eye photometric stage outputs gathered by the quality pipeline.
        type EyePhotometricOutputs = (
            ExposureResult,
            Option<aurastitch_core::photometric::vignetting::VignettingResult>,
            Option<BTreeMap<String, aurastitch_core::color::ChromaticAberrationParams>>,
            Option<aurastitch_core::localwarp::LocalWarpSet>,
            Option<aurastitch_core::deghost::DeghostBias>,
        );

        let render_eye = |pipe: &mut Pipeline,
                          eye_name: &'static str,
                          ctx: &mut EyeCtx,
                          stats: &mut PipelineRunStats|
         -> anyhow::Result<EyePhotometricOutputs> {
            // Dual-fisheye sources are camera-original rater files (.insp
            // JPEG / raw eye files) — no per-image sensor clip levels are
            // threaded into this flow; the legacy global saturation test
            // applies (empty slice == all None == historical behavior).
            let exposure = pipe
                .compute_exposure(
                    &ctx.project,
                    &ctx.images,
                    &ctx.cameras,
                    &ctx.masks,
                    &ctx.sensor_clipping,
                    stats,
                )
                .map_err(|e| wrap_stage_error("exposure", anyhow::anyhow!("{eye_name}: {e}")))?;

            let vignetting = pipe
                .compute_vignetting(
                    &ctx.project,
                    &ctx.images,
                    &ctx.cameras,
                    &ctx.masks,
                    &ctx.sensor_clipping,
                    &exposure,
                    &ctx.obs_schema,
                    stats,
                )
                .map_err(|e| wrap_stage_error("vignetting", anyhow::anyhow!("{eye_name}: {e}")))?;

            let ca_by = pipe
                .compute_chromatic_aberration(
                    &ctx.project,
                    &ctx.images,
                    &ctx.cameras,
                    &ctx.obs_schema,
                    stats,
                )
                .map_err(|e| {
                    wrap_stage_error("chromatic_aberration", anyhow::anyhow!("{eye_name}: {e}"))
                })?;
            if let Some(by) = ca_by.as_ref() {
                let input_decode = match ctx.project.output.input_assume.as_str() {
                    "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
                    _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
                };
                ctx.images = apply_ca_to_images(
                    &ctx.images,
                    &ctx.cameras,
                    &ctx.obs_schema,
                    by,
                    input_decode,
                );
                mark_images_changed(&mut ctx.project, "ca", &stable_json_sha256_hex(by)?);
            }

            let localwarp = pipe
                .compute_localwarp_mesh(
                    &ctx.project,
                    &ctx.images,
                    &ctx.cameras,
                    &ctx.masks,
                    &exposure,
                    stats,
                )
                .map_err(|e| wrap_stage_error("localwarp", anyhow::anyhow!("{eye_name}: {e}")))?;

            let deghost = pipe
                .compute_deghost_bias(
                    &ctx.project,
                    &ctx.images,
                    &ctx.cameras,
                    &ctx.masks,
                    &exposure,
                    localwarp.as_ref(),
                    stats,
                )
                .map_err(|e| wrap_stage_error("deghost", anyhow::anyhow!("{eye_name}: {e}")))?;

            Ok((exposure, vignetting, ca_by, localwarp, deghost))
        };

        let t = Instant::now();
        let (exposure_l, vignetting_l, _ca_l, localwarp_l, deghost_l) =
            render_eye(self, "left", &mut left, &mut stats)?;
        timings.set("exposure_left_ms", t.elapsed().as_millis() as u64);

        let t = Instant::now();
        let (exposure_r, vignetting_r, _ca_r, localwarp_r, deghost_r) =
            render_eye(self, "right", &mut right, &mut stats)?;
        timings.set("exposure_right_ms", t.elapsed().as_millis() as u64);

        // Seam stage.
        let t = Instant::now();
        let mut seam_warnings: Vec<String> = Vec::new();
        let seam_left = self
            .compute_seam(
                &project_dir,
                &left.project,
                &left.images,
                &left.cameras,
                &left.masks,
                &exposure_l,
                localwarp_l.as_ref(),
                deghost_l.as_ref(),
                &mut stats,
                &mut seam_warnings,
            )
            .map_err(|e| wrap_stage_error("seam", anyhow::anyhow!("left: {e}")))?;
        timings.set("seam_left_ms", t.elapsed().as_millis() as u64);

        let seam_right = if st.lock_seams_across_eyes {
            seam_left.clone()
        } else {
            let t = Instant::now();
            let seam = self
                .compute_seam(
                    &project_dir,
                    &right.project,
                    &right.images,
                    &right.cameras,
                    &right.masks,
                    &exposure_r,
                    localwarp_r.as_ref(),
                    deghost_r.as_ref(),
                    &mut stats,
                    &mut seam_warnings,
                )
                .map_err(|e| wrap_stage_error("seam", anyhow::anyhow!("right: {e}")))?;
            timings.set("seam_right_ms", t.elapsed().as_millis() as u64);
            seam
        };

        // Final render params (same builder as mono final render).
        let build_params = |p: &aurastitch_project::AuraProjectV1,
                            masks: &BTreeMap<u32, MaskImage>,
                            eye_images: &[image::DynamicImage],
                            localwarp: Option<&aurastitch_core::localwarp::LocalWarpSet>,
                            vignetting: Option<
            &aurastitch_core::photometric::vignetting::VignettingResult,
        >|
         -> aurastitch_core::final_render_quality::QualityRenderParams {
            let (blend, multiband_levels) = match p.photometric.blend.as_str() {
                "feather" | "linear" => (
                    aurastitch_core::final_render_quality::BlendMode::Feather,
                    None,
                ),
                "gradient" => (
                    aurastitch_core::final_render_quality::BlendMode::GradientSeam,
                    None,
                ),
                _ => (
                    aurastitch_core::final_render_quality::BlendMode::Multiband,
                    p.photometric.multiband_levels,
                ),
            };
            let ldr_req = p.output.requested_ldr_profile();
            let ldr_resolved = aurastitch_core::color::resolve_output_profile(
                &ldr_req,
                p.output.format.as_str(),
                aurastitch_core::color::OutputPixelKind::Ldr,
            )
            .resolved;
            let color_policy = aurastitch_core::color::ColorPolicy::with_strings(
                "linear-srgb",
                ldr_resolved.as_str(),
                p.output.input_assume.as_str(),
            );
            // Keep one color treatment across both eyes. The eye-specific
            // exposure solutions must not trigger different automatic views.
            let view_transform = view_transform_from_project(
                &project_dir,
                &project_adjusted,
                color_policy.output,
                &[],
                &[],
                &[],
                blend,
                false,
            );
            let seam_enable = aurastitch_core::final_render_quality::seam_enabled_from_str(
                p.photometric.zero_overlap,
                blend,
                &p.photometric.seam,
            );
            let seam_mode = match p.photometric.seam_mode.as_str() {
                "graphcut" => aurastitch_core::final_render_quality::SeamMode::GraphCut,
                _ => aurastitch_core::final_render_quality::SeamMode::Simple,
            };
            let mask_behavior = match p.photometric.mask_behavior.as_str() {
                "seam_only" => aurastitch_core::final_render_quality::MaskBehavior::SeamOnly,
                _ => aurastitch_core::final_render_quality::MaskBehavior::Transparent,
            };
            let mut patches = p.patches.clone();
            resolve_external_patch_assets(&project_dir, &mut patches);
            aurastitch_core::final_render_quality::QualityRenderParams {
                render_threads: aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
                ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
                editor: p.editor.clone(),
                masks: masks.clone(),
                mask_behavior,
                tile_size: {
                    let (out_w, out_h) = p.editor.output_size();
                    self.final_render_env().tile_size_for(out_w, out_h)
                },
                gpu: self.gpu_enabled,
                gpu_device_id: self.resolved_gpu_device_id(),
                vram_cap_bytes: self.gpu_vram_budget_bytes,
                seam: seam_enable,
                seam_mode,
                seam_align: p.photometric.seam_align,
                seam_level: p.photometric.seam_level,
                seam_params: aurastitch_core::seam::SeamParams {
                    priority_weight: p.photometric.seam_priority_weight,
                    smoothness_weight: p.photometric.seam_smoothness_weight,
                    levels: p.photometric.seam_levels,
                    mincut_band: p.photometric.seam_mincut_band,
                    precision_log2: p.photometric.seam_precision,
                    init: p.photometric.seam_init,
                    mask_seam_only: p.photometric.mask_behavior == "seam_only",
                },
                priorities: Some(p.images.iter().map(|i| i.priority).collect()),
                // per-image Blend Priority: only the crossfade
                // (seam finding off) consults it.
                blend_priorities: Some(
                    p.images
                        .iter()
                        .map(|i| i.blend_priority)
                        .collect::<Vec<_>>(),
                ),
                blend,
                multiband_levels,
                feather_radius: p.photometric.feather_radius,
                // ADR-0012: exposure fusion auto-enables on high-DR inputs.
                exposure_fusion: aurastitch_core::photometric::high_dr::exposure_fusion_effective(
                    p.photometric.exposure_fusion,
                    p.photometric.exposure_fusion_auto,
                    eye_images,
                ),
                exposure_fusion_sigma: p.photometric.exposure_fusion_sigma,
                exposure_fusion_algorithm: p.photometric.exposure_fusion_algorithm,
                exposure_fusion_single: p.fusion_single_effective(),
                zero_overlap: p.photometric.zero_overlap,
                color_policy,
                view_transform,
                localwarp: localwarp.cloned(),
                hole_fill: hole_fill_from_project(&p.photometric),
                vignetting: vignetting.cloned(),
                viewpoint_plane_axis: p
                    .optimize
                    .as_ref()
                    .map(|o| o.viewpoint_plane_axis.clone())
                    .unwrap_or_else(|| "z".to_string()),
                parallax: p.parallax.clone(),
                patches,
                tonemap: tonemap_from_project(&p.photometric),
                tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
                dither: p.output.dither,
            }
        };

        let params_left = build_params(
            &left.project,
            &left.masks,
            &left.images,
            localwarp_l.as_ref(),
            vignetting_l.as_ref(),
        );
        let params_right = build_params(
            &right.project,
            &right.masks,
            &right.images,
            localwarp_r.as_ref(),
            vignetting_r.as_ref(),
        );

        // Render left.
        let t = Instant::now();
        left_writer
            .render(
                &left.images,
                &left.cameras,
                &params_left.editor,
                &left.masks,
                &params_left,
                Some(&exposure_l),
                seam_left.as_ref(),
                vignetting_l.as_ref(),
            )
            .map_err(|e| wrap_stage_error("render_final", e.into()))?;
        timings.set("render_left_ms", t.elapsed().as_millis() as u64);

        // Render right.
        let t = Instant::now();
        right_writer
            .render(
                &right.images,
                &right.cameras,
                &params_right.editor,
                &right.masks,
                &params_right,
                Some(&exposure_r),
                seam_right.as_ref(),
                vignetting_r.as_ref(),
            )
            .map_err(|e| wrap_stage_error("render_final", e.into()))?;
        timings.set("render_right_ms", t.elapsed().as_millis() as u64);

        let diag_left = left_writer.take_diagnostics();
        let diag_right = right_writer.take_diagnostics();

        // Metrics + run report.
        timings.set("total_ms", t_total.elapsed().as_millis() as u64);
        let finished_at = now_rfc3339_utc();
        let cache_after = self.cache.stats().clone();
        let memory_estimate_left =
            estimate_memory_bytes(&left.images, left.project.editor.output_size());
        let memory_estimate_right =
            estimate_memory_bytes(&right.images, right.project.editor.output_size());

        let mut run_report_left = build_run_report(
            &cache_before,
            &cache_after,
            &stats,
            timings.clone(),
            started_at.clone(),
            finished_at.clone(),
            self.metrics_enabled,
            memory_estimate_left,
        );
        run_report_left.post_process = Some(export_post_process_report(&left.project.photometric));
        let mut run_report_right = build_run_report(
            &cache_before,
            &cache_after,
            &stats,
            timings,
            started_at,
            finished_at,
            self.metrics_enabled,
            memory_estimate_right,
        );
        run_report_right.post_process =
            Some(export_post_process_report(&right.project.photometric));
        if let Some(w) = straighten_warning.clone() {
            run_report_left.warnings.push(w.clone());
            run_report_right.warnings.push(w);
        }
        // The seam stage's channel warnings (seam-off pins) ride both eyes'
        // run reports, same contract as the straightening warning above.
        for w in &seam_warnings {
            run_report_left.warnings.push(w.clone());
            run_report_right.warnings.push(w.clone());
        }

        // Attach GPU diagnostics when available (RGBA path).
        for (diag, rr) in [
            (diag_left, &mut run_report_left),
            (diag_right, &mut run_report_right),
        ] {
            if let Some(diag) = diag.as_ref() {
                render_pipeline::attach_gpu_reports(rr, diag);
            }
        }

        let observation_count: u32 = obs_schema.observations.len() as u32;
        let build_metrics = |backend: &str, input_images: usize| {
            let metrics = aurastitch_core::metrics::StitchMetrics {
                backend: backend.to_string(),
                detector: project_adjusted
                    .stitch_params
                    .as_ref()
                    .map(|p| {
                        aurastitch_core::alignment::features::detector_metrics_label(
                            p.feature_detector.as_str(),
                        )
                    })
                    .unwrap_or_else(|| "akaze".to_string()),
                projection: project_adjusted.editor.projection.as_str().to_string(),
                input_images,
                warnings: Vec::new(),
                lens: Vec::new(),
                exif: Vec::new(),
                reprojection: aurastitch_core::metrics::ReprojectionStats {
                    mean_px: track_diagnostics
                        .as_ref()
                        .map(|t| {
                            if t.is_empty() {
                                0.0
                            } else {
                                t.iter().map(|d| d.mean_error_px).sum::<f64>() / (t.len() as f64)
                            }
                        })
                        .unwrap_or(0.0),
                    median_px: 0.0,
                    points: observation_count,
                },
                tracks: track_diagnostics.clone(),
                optimizer_report: None,
                timings: aurastitch_core::metrics::StitchTimings {
                    exif_ms: 0,
                    decode_ms: 0,
                    stitch_ms: 0,
                    total_ms: 0,
                },
            };
            metrics
        };

        let metrics_left = build_metrics("phase-f-stereo-left", left.project.images.len());
        let metrics_right = build_metrics("phase-f-stereo-right", right.project.images.len());

        Ok((
            (
                metrics_left,
                left.cameras.clone(),
                Some(exposure_l),
                seam_left,
                stats.clone(),
                run_report_left,
            ),
            (
                metrics_right,
                right.cameras.clone(),
                Some(exposure_r),
                seam_right,
                stats,
                run_report_right,
            ),
        ))
    }

    /// Like [`Pipeline::render_final_to_output`], but emits coarse stage progress updates and
    /// supports best-effort cancellation between pipeline stages.
    pub fn render_final_to_output_with_job(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutput,
        cancel: Option<&AtomicBool>,
        on_progress: Option<&mut dyn FnMut(&'static str, f32)>,
    ) -> anyhow::Result<FinalRenderResult> {
        self.render_final_to_output_with_job_inner(
            project_path,
            project,
            ba_backend,
            output,
            cancel,
            on_progress,
            None,
        )
    }

    pub fn render_final_to_output_filtered<F>(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutput,
        tile_filter: F,
    ) -> anyhow::Result<FinalRenderResult>
    where
        F: Fn(u32, u32, u32, u32) -> bool,
    {
        self.render_final_to_output_with_job_inner(
            project_path,
            project,
            ba_backend,
            output,
            None,
            None,
            Some(&tile_filter),
        )
    }

    /// Render the final output but only for tiles passing `tile_filter`, while also emitting
    /// coarse per-stage progress updates.
    ///
    /// This is the public entrypoint needed by headless/engine resume mode, which must be able
    /// to skip already-rendered tiles and still report stage progress.
    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    pub fn render_final_to_output_filtered_with_job<F>(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutput,
        tile_filter: F,
        cancel: Option<&AtomicBool>,
        on_progress: Option<&mut dyn FnMut(&'static str, f32)>,
    ) -> anyhow::Result<FinalRenderResult>
    where
        F: Fn(u32, u32, u32, u32) -> bool,
    {
        self.render_final_to_output_with_job_inner(
            project_path,
            project,
            ba_backend,
            output,
            cancel,
            on_progress,
            Some(&tile_filter),
        )
    }

    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_final_to_output_with_job_inner(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutput,
        cancel: Option<&AtomicBool>,
        on_progress: Option<&mut dyn FnMut(&'static str, f32)>,
        tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
    ) -> anyhow::Result<FinalRenderResult> {
        let mut hooks = render_pipeline::Rgba8FinalRenderHooks::new(output);
        render_pipeline::run_final_render_stages(
            self,
            &mut hooks,
            project_path,
            project,
            ba_backend,
            cancel,
            on_progress,
            tile_filter,
        )
    }

    pub fn render_final_to_output_rgb_f32(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutputRgbF32,
    ) -> anyhow::Result<FinalRenderResult> {
        self.render_final_to_output_rgb_f32_with_job(
            project_path,
            project,
            ba_backend,
            output,
            None,
            None,
        )
    }

    /// Final render into an RGB f32 output, with cancel/progress support.
    #[allow(clippy::too_many_arguments)]
    pub fn render_final_to_output_rgb_f32_with_job(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutputRgbF32,
        cancel: Option<&AtomicBool>,
        on_progress: Option<&mut dyn FnMut(&'static str, f32)>,
    ) -> anyhow::Result<FinalRenderResult> {
        let mut hooks = render_pipeline::RgbF32FinalRenderHooks::new(output);
        render_pipeline::run_final_render_stages(
            self,
            &mut hooks,
            project_path,
            project,
            ba_backend,
            cancel,
            on_progress,
            None,
        )
    }

    pub fn render_final_to_output_rgb_f32_filtered<F>(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutputRgbF32,
        tile_filter: F,
    ) -> anyhow::Result<FinalRenderResult>
    where
        F: Fn(u32, u32, u32, u32) -> bool,
    {
        self.render_final_to_output_rgb_f32_filtered_with_job(
            project_path,
            project,
            ba_backend,
            output,
            tile_filter,
            None,
            None,
        )
    }

    /// Tile-filtered final render into an RGB f32 output, with cancel/progress
    /// support. This is the public entrypoint needed by headless/engine resume
    /// mode for HDR float renders.
    #[allow(clippy::too_many_arguments)]
    pub fn render_final_to_output_rgb_f32_filtered_with_job<F>(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutputRgbF32,
        tile_filter: F,
        cancel: Option<&AtomicBool>,
        on_progress: Option<&mut dyn FnMut(&'static str, f32)>,
    ) -> anyhow::Result<FinalRenderResult>
    where
        F: Fn(u32, u32, u32, u32) -> bool,
    {
        let mut hooks = render_pipeline::RgbF32FinalRenderHooks::new(output);
        render_pipeline::run_final_render_stages(
            self,
            &mut hooks,
            project_path,
            project,
            ba_backend,
            cancel,
            on_progress,
            Some(&tile_filter),
        )
    }

    pub fn render_final_to_output_rgb16(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutputRgb16,
    ) -> anyhow::Result<FinalRenderResult> {
        self.render_final_to_output_rgb16_with_job(
            project_path,
            project,
            ba_backend,
            output,
            None,
            None,
        )
    }

    /// Final render into a 16-bit output, with cancel/progress support.
    #[allow(clippy::too_many_arguments)]
    pub fn render_final_to_output_rgb16_with_job(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutputRgb16,
        cancel: Option<&AtomicBool>,
        on_progress: Option<&mut dyn FnMut(&'static str, f32)>,
    ) -> anyhow::Result<FinalRenderResult> {
        let mut hooks = render_pipeline::Rgb16FinalRenderHooks::new(output);
        render_pipeline::run_final_render_stages(
            self,
            &mut hooks,
            project_path,
            project,
            ba_backend,
            cancel,
            on_progress,
            None,
        )
    }

    pub fn render_final_to_output_rgb16_filtered<F>(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutputRgb16,
        tile_filter: F,
    ) -> anyhow::Result<FinalRenderResult>
    where
        F: Fn(u32, u32, u32, u32) -> bool,
    {
        self.render_final_to_output_rgb16_filtered_with_job(
            project_path,
            project,
            ba_backend,
            output,
            tile_filter,
            None,
            None,
        )
    }

    /// Tile-filtered final render into a 16-bit output, with cancel/progress
    /// support.
    #[allow(clippy::too_many_arguments)]
    pub fn render_final_to_output_rgb16_filtered_with_job<F>(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        output: &mut dyn TiledOutputRgb16,
        tile_filter: F,
        cancel: Option<&AtomicBool>,
        on_progress: Option<&mut dyn FnMut(&'static str, f32)>,
    ) -> anyhow::Result<FinalRenderResult>
    where
        F: Fn(u32, u32, u32, u32) -> bool,
    {
        let mut hooks = render_pipeline::Rgb16FinalRenderHooks::new(output);
        render_pipeline::run_final_render_stages(
            self,
            &mut hooks,
            project_path,
            project,
            ba_backend,
            cancel,
            on_progress,
            Some(&tile_filter),
        )
    }

    pub fn compute_final_artifacts(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
    ) -> anyhow::Result<FinalArtifacts> {
        let project_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let (mut images, masks, bracket_groups, project_hash_refreshed, sensor_clipping) =
            self.load_and_merge_images(&project_dir, project)?;
        let project_remapped =
            self.remap_project_for_brackets(&project_hash_refreshed, &bracket_groups);
        let project = &project_remapped;

        let obs_schema =
            self.compute_observations_schema(project, &images, &mut PipelineRunStats::default())?;
        let obs_schema = self.seed_obs_initial_cameras_for_fixed_prefix(
            project_path,
            project,
            ba_backend.clone(),
            obs_schema,
        )?;
        let (ba, _placement) = self.compute_bundle_adjust_with_images(
            project,
            &obs_schema,
            ba_backend,
            &mut PipelineRunStats::default(),
            Some(&images),
        )?;
        let cameras = ba.cameras.clone();

        let mut project_adjusted = project.clone();
        if let Some(constraints) = render_time_straighten_constraints(project) {
            // Match the preview/stereo/shared-final paths: a failing
            // straightening solve must be reported, never silently dropped.
            match aurastitch_core::ba::compute_straightening_rotation_angles_v2(
                &obs_schema,
                &cameras,
                constraints,
            ) {
                Ok((p, r)) => {
                    project_adjusted.editor.global_pitch_deg = p;
                    project_adjusted.editor.global_roll_deg = r;
                }
                Err(e) => tracing::warn!(
                    "straightening failed; rendering without straightening rotation: {e}"
                ),
            }
        }

        // Resolve any project-relative ExternalLayer patch assets to absolute paths.
        // This is required for renders/exports that preload external layers.
        resolve_external_patch_assets(&project_dir, &mut project_adjusted.patches);

        let exposure = self.compute_exposure(
            &project_adjusted,
            &images,
            &cameras,
            &masks,
            &sensor_clipping,
            &mut PipelineRunStats::default(),
        )?;
        // Opt-in EMoR response fit: linearizes the
        // inputs and replaces the exposure/vignetting results when the
        // project sets photometric.response="emor"; a no-op otherwise.
        let mut stats = PipelineRunStats::default();
        let (exposure, vignetting_from_fit, bake_sig) = self.apply_response_fit_stage(
            &project_adjusted,
            &mut images,
            &cameras,
            &masks,
            &sensor_clipping,
            &obs_schema,
            exposure,
            // compute_final_artifacts has no cancellation surface (the
            // batch/export artifact computation runs to completion).
            None,
            &mut stats,
        )?;
        // Later stages are keyed on the pixels they receive, not on the file.
        let mut stage_project = project_adjusted.clone();
        if let Some(sig) = &bake_sig {
            mark_images_changed(&mut stage_project, "response", sig);
        }
        let vignetting = match vignetting_from_fit {
            Some(v) => Some(v),
            None => self.compute_vignetting(
                &stage_project,
                &images,
                &cameras,
                &masks,
                &sensor_clipping,
                &exposure,
                &obs_schema,
                &mut PipelineRunStats::default(),
            )?,
        };
        // Vignetting is intentionally NOT pre-applied to the images here: the
        // render paths receive it via `QualityRenderParams` and apply it
        // per-sample. Baking it into the sources made the detail viewer (and
        // any consumer passing `vignetting` as a param) apply it twice.

        let chromatic_aberration = self.compute_chromatic_aberration(
            &stage_project,
            &images,
            &cameras,
            &obs_schema,
            &mut PipelineRunStats::default(),
        )?;
        if let Some(by) = chromatic_aberration.as_ref() {
            let input_decode = match project_adjusted.output.input_assume.as_str() {
                "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
                _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            };
            images = apply_ca_to_images(&images, &cameras, &obs_schema, by, input_decode);
            mark_images_changed(&mut stage_project, "ca", &stable_json_sha256_hex(by)?);
        }

        let mut localwarp_stats = PipelineRunStats::default();
        let localwarp = self.compute_localwarp_mesh(
            &stage_project,
            &images,
            &cameras,
            &masks,
            &exposure,
            &mut localwarp_stats,
        )?;
        let deghost = self.compute_deghost_bias(
            &stage_project,
            &images,
            &cameras,
            &masks,
            &exposure,
            localwarp.as_ref(),
            &mut PipelineRunStats::default(),
        )?;
        let seam = self.compute_seam(
            &project_dir,
            &stage_project,
            &images,
            &cameras,
            &masks,
            &exposure,
            localwarp.as_ref(),
            deghost.as_ref(),
            &mut PipelineRunStats::default(),
            // FinalArtifacts carries no run-report channel; the artifact-level
            // callers (export/CLI/desktop flows) surface the seam-off pins
            // warning through the full run paths above instead.
            &mut Vec::new(),
        )?;

        Ok(FinalArtifacts {
            project: project_adjusted,
            images,
            sensor_clipping,
            masks,
            obs_schema,
            ba,
            cameras,
            exposure,
            vignetting,
            chromatic_aberration,
            localwarp,
            localwarp_retained: localwarp_stats.localwarp_retained,
            deghost,
            seam,
        })
    }

    /// Compute alignment-only artifacts (observations + BA) without rendering or photometric stages.
    pub fn compute_alignment_artifacts(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
    ) -> anyhow::Result<AlignmentArtifacts> {
        let project_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let (images, _masks, bracket_groups, project_hash_refreshed, _sensor_clipping) =
            self.load_and_merge_images(&project_dir, project)?;
        let project_remapped =
            self.remap_project_for_brackets(&project_hash_refreshed, &bracket_groups);
        let project = project_remapped;

        let obs_schema =
            self.compute_observations_schema(&project, &images, &mut PipelineRunStats::default())?;
        let obs_schema = self.seed_obs_initial_cameras_for_fixed_prefix(
            project_path,
            &project,
            ba_backend.clone(),
            obs_schema,
        )?;
        let (ba, _placement) = self.compute_bundle_adjust_with_images(
            &project,
            &obs_schema,
            ba_backend,
            &mut PipelineRunStats::default(),
            Some(&images),
        )?;
        let cameras = ba.cameras.clone();

        Ok(AlignmentArtifacts {
            project,
            obs_schema,
            ba,
            cameras,
        })
    }
}
