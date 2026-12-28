//! Preview renders (one-shot, progressive, detail views) and mask/control
//! point assistance.

use super::*;

pub(crate) fn pick_selected_source_id(visible: &[u32], preferred: Option<u32>) -> Option<u32> {
    if let Some(p) = preferred {
        if visible.contains(&p) {
            return Some(p);
        }
    }
    visible.first().copied()
}

pub(crate) fn visible_sources_for_world_dir(
    artifacts: &FinalArtifacts,
    world_dir: [f64; 3],
    preferred_source_id: Option<u32>,
    plane_axis: &str,
) -> Vec<u32> {
    let mut out = Vec::new();
    for (idx, img) in artifacts.images.iter().enumerate() {
        let (w, h) = img.dimensions();
        let Some((sx, sy)) = aurastitch_core::render::source_pixel_for_world_dir(
            &artifacts.cameras[idx],
            w,
            h,
            world_dir,
            plane_axis,
        ) else {
            continue;
        };
        if let Some(mask) = artifacts.masks.get(&(idx as u32)) {
            if mask.sample_nearest(sx, sy) <= 0.0 {
                continue;
            }
        }
        out.push(idx as u32);
    }
    if let Some(p) = preferred_source_id {
        if let Some(pos) = out.iter().position(|x| *x == p) {
            out.swap(0, pos);
        }
    }
    out
}

pub(crate) fn center_crop_rect(
    cx: u32,
    cy: u32,
    w: u32,
    h: u32,
    base_w: u32,
    base_h: u32,
) -> aurastitch_core::panorama::CropRect {
    let base_w = base_w.max(1);
    let base_h = base_h.max(1);
    let w = w.max(1).min(base_w);
    let h = h.max(1).min(base_h);
    let half_w = w / 2;
    let half_h = h / 2;
    let mut x0 = cx.saturating_sub(half_w);
    let mut y0 = cy.saturating_sub(half_h);
    if x0.saturating_add(w) > base_w {
        x0 = base_w.saturating_sub(w);
    }
    if y0.saturating_add(h) > base_h {
        y0 = base_h.saturating_sub(h);
    }
    aurastitch_core::panorama::CropRect {
        x: x0,
        y: y0,
        width: w,
        height: h,
    }
}

pub(crate) fn ghost_prob_overlay_rgba8_remap(
    bias: &aurastitch_core::deghost::DeghostBias,
    base_editor: &aurastitch_core::panorama::EditorState,
    patch_editor: &aurastitch_core::panorama::EditorState,
) -> Vec<u8> {
    let (pw, ph) = patch_editor.output_size();
    if pw == 0 || ph == 0 {
        return Vec::new();
    }

    let (off_x, off_y) = base_editor.crop_offset();
    let (out_w, out_h) = base_editor.output_size();
    let out_w = out_w.max(1);
    let out_h = out_h.max(1);

    let r_patch = aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        patch_editor.global_yaw_deg,
        patch_editor.global_pitch_deg,
        patch_editor.global_roll_deg,
    );
    let rot_inv_patch = r_patch.transpose();

    let r_base = aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        base_editor.global_yaw_deg,
        base_editor.global_pitch_deg,
        base_editor.global_roll_deg,
    );
    let rect_hfov = base_editor.rectilinear_hfov_deg_or_default();

    let mut out = vec![0u8; (pw as usize) * (ph as usize) * 4];
    for y in 0..ph {
        for x in 0..pw {
            let wdir_world = aurastitch_core::render::world_direction_for_output_with_editor(
                patch_editor,
                &rot_inv_patch,
                x,
                y,
            );

            // Convert world direction back to the base editor's view space.
            let wdir_view = r_base * wdir_world;
            let _ = rect_hfov;
            let Some((x_base, y_base)) =
                aurastitch_core::render::bearing_from_pixel_for_editor_base(base_editor, wdir_view)
            else {
                continue;
            };

            let x_out = x_base - (off_x as f64);
            let y_out = y_base - (off_y as f64);
            if x_out < 0.0
                || y_out < 0.0
                || x_out > (out_w as f64 - 1.0)
                || y_out > (out_h as f64 - 1.0)
            {
                continue;
            }

            let xi = x_out.round().clamp(0.0, (out_w - 1) as f64) as u32;
            let yi = y_out.round().clamp(0.0, (out_h - 1) as f64) as u32;
            let g = bias.ghost_prob_at(xi, yi).clamp(0.0, 1.0);
            if g <= 0.0 {
                continue;
            }

            let a = (g * 220.0).round().clamp(0.0, 255.0) as u8;
            let r = 255u8;
            let gg = ((1.0 - g) * 255.0).round().clamp(0.0, 255.0) as u8;
            let i = ((y as usize) * (pw as usize) + (x as usize)) * 4;
            out[i] = r;
            out[i + 1] = gg;
            out[i + 2] = 0;
            out[i + 3] = a;
        }
    }
    out
}

pub(crate) fn encode_png_rgba8(img: &image::RgbaImage) -> anyhow::Result<Vec<u8>> {
    let dyn_img = image::DynamicImage::ImageRgba8(img.clone());
    let mut bytes = Vec::new();
    dyn_img
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .context("encode png")?;
    Ok(bytes)
}

impl Pipeline {
    pub fn stitch_preview(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
    ) -> anyhow::Result<PreviewResult> {
        self.stitch_preview_with_job(project_path, project, ba_backend, None, None, None, None)
    }

    /// Explain which preview pipeline nodes should recompute for a project change.
    ///
    /// This is intended for debug tooling ("why did this recompute?") and for UI layers that want
    /// deterministic invalidation semantics without hard-coding the dependency rules.
    pub fn explain_preview_invalidation_for_change(
        before: &aurastitch_project::AuraProjectV1,
        after: &aurastitch_project::AuraProjectV1,
        dirty_tiles: Vec<aurastitch_preview::TileId>,
    ) -> aurastitch_preview::InvalidationPlan {
        fn normalize_patches(
            patches: &[aurastitch_core::patch::Patch],
        ) -> Vec<aurastitch_core::patch::Patch> {
            let mut out = patches.to_vec();
            for p in &mut out {
                if let aurastitch_core::patch::PatchSource::Clone { clone_image_id, .. } =
                    &mut p.source
                {
                    *clone_image_id = None;
                }
            }
            out
        }

        fn editor_crop_only_changed(
            a: &aurastitch_core::panorama::EditorState,
            b: &aurastitch_core::panorama::EditorState,
        ) -> bool {
            a.crop_rect != b.crop_rect
                && a.output_width == b.output_width
                && a.output_height == b.output_height
                && a.projection == b.projection
                && a.global_yaw_deg == b.global_yaw_deg
                && a.global_pitch_deg == b.global_pitch_deg
                && a.global_roll_deg == b.global_roll_deg
                && a.view_offset_u == b.view_offset_u
                && a.view_offset_v == b.view_offset_v
                && a.rectilinear_hfov_deg == b.rectilinear_hfov_deg
                && serde_json::to_vec(&a.projection_settings).ok()
                    == serde_json::to_vec(&b.projection_settings).ok()
        }

        // Widest plan first: a change that touches several inputs has to
        // report every stage any one of them reaches.
        let kind =
            if alignment_inputs_changed(before, after) || decoded_images_changed(before, after) {
                aurastitch_preview::EditKind::ControlPoints
            } else if json_changed(&before.photometric, &after.photometric)
            || json_changed(&before.output, &after.output)
            || images_photometric_changed(&before.images, &after.images)
            // Exposure is solved over the overlaps on the output canvas.
            || before.editor.projection != after.editor.projection
            {
                aurastitch_preview::EditKind::Photometric
            } else if json_changed(&before.masks, &after.masks) {
                aurastitch_preview::EditKind::Masks
            } else if editor_crop_only_changed(&before.editor, &after.editor) {
                aurastitch_preview::EditKind::Crop
            } else if !json_changed(&before.editor, &after.editor)
                && normalize_patches(&before.patches) != normalize_patches(&after.patches)
            {
                aurastitch_preview::EditKind::Patches
            } else {
                // Also the default for any other project metadata change.
                aurastitch_preview::EditKind::ViewTransform
            };

        aurastitch_preview::InvalidationPlan::from_edit(aurastitch_preview::EditEvent {
            kind,
            dirty_tiles,
        })
    }

    /// Progressive preview strategy: render a coarse preview first, then refine to full preview.
    ///
    /// The refined preview uses the same render path as [`Pipeline::stitch_preview`], so final
    /// outputs remain unchanged.
    pub fn stitch_preview_progressive(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        options: ProgressivePreviewOptions,
        cancel: Option<&AtomicBool>,
        on_first_preview: PreviewImageCallback<'_>,
    ) -> anyhow::Result<ProgressivePreviewResult> {
        if let Some(c) = cancel {
            if c.load(Ordering::Relaxed) {
                anyhow::bail!("cancelled");
            }
        }

        let t_first = Instant::now();
        let mut coarse_project = project.clone();
        let den = options.coarse_scale_den.max(1);
        coarse_project.editor.output_width = coarse_project.editor.output_width.div_ceil(den);
        coarse_project.editor.output_height = coarse_project.editor.output_height.div_ceil(den);
        if let Some(rect) = coarse_project.editor.crop_rect.as_mut() {
            rect.x /= den;
            rect.y /= den;
            rect.width = rect.width.div_ceil(den).max(1);
            rect.height = rect.height.div_ceil(den).max(1);
        }

        // Patches are defined in base output coordinates, so we need to scale them for the coarse
        // pass to avoid misleading first-frame previews.
        if !coarse_project.patches.is_empty() {
            for p in &mut coarse_project.patches {
                p.region.x /= den;
                p.region.y /= den;
                p.region.width = p.region.width.div_ceil(den).max(1);
                p.region.height = p.region.height.div_ceil(den).max(1);
                if p.feather.is_finite() && p.feather > 0.0 {
                    p.feather = (p.feather / den as f32).max(0.0);
                }
            }
        }

        let coarse = self.stitch_preview_with_job(
            project_path,
            &coarse_project,
            ba_backend.clone(),
            cancel,
            None,
            None,
            None,
        )?;
        let time_to_first_preview_ms = t_first.elapsed().as_millis() as u64;

        if let Some(cb) = on_first_preview {
            cb(&coarse.preview_png);
        }

        if let Some(c) = cancel {
            if c.load(Ordering::Relaxed) {
                return Ok(ProgressivePreviewResult {
                    first_preview_png: coarse.preview_png,
                    refined: None,
                    time_to_first_preview_ms,
                });
            }
        }

        let mut refined = match self.stitch_preview_with_job(
            project_path,
            project,
            ba_backend,
            cancel,
            None,
            None,
            None,
        ) {
            Ok(v) => v,
            Err(e) => {
                if let Some(c) = cancel {
                    if c.load(Ordering::Relaxed) {
                        return Ok(ProgressivePreviewResult {
                            first_preview_png: coarse.preview_png,
                            refined: None,
                            time_to_first_preview_ms,
                        });
                    }
                }
                return Err(e);
            }
        };
        refined
            .run_report
            .timings_ms
            .set("time_to_first_preview_ms", time_to_first_preview_ms);
        Ok(ProgressivePreviewResult {
            first_preview_png: coarse.preview_png,
            refined: Some(refined),
            time_to_first_preview_ms,
        })
    }

    /// Like [`Pipeline::stitch_preview`], but emits coarse stage progress updates and supports
    /// best-effort cancellation between pipeline stages.
    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    pub fn stitch_preview_with_job(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        cancel: Option<&AtomicBool>,
        on_progress: PreviewProgressCallback<'_>,
        render_viewport: Option<aurastitch_preview::Viewport>,
        on_render_preview_roi: PreviewImageCallback<'_>,
    ) -> anyhow::Result<PreviewResult> {
        self.stitch_preview_of_loaded(
            project_path,
            project,
            None,
            ba_backend,
            cancel,
            on_progress,
            render_viewport,
            on_render_preview_roi,
        )
    }

    /// [`Pipeline::stitch_preview_with_job`] with photos that
    /// [`Pipeline::match_new_photos`] has already decoded.
    #[allow(clippy::too_many_arguments)]
    pub fn stitch_preview_of_loaded(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        loaded: Option<LoadedInputs>,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        cancel: Option<&AtomicBool>,
        mut on_progress: PreviewProgressCallback<'_>,
        render_viewport: Option<aurastitch_preview::Viewport>,
        on_render_preview_roi: PreviewImageCallback<'_>,
    ) -> anyhow::Result<PreviewResult> {
        fn check_cancel(cancel: Option<&AtomicBool>) -> anyhow::Result<()> {
            if let Some(c) = cancel {
                if c.load(Ordering::Relaxed) {
                    return Err(anyhow::Error::new(aurastitch_core::Error::Cancelled));
                }
            }
            Ok(())
        }

        fn progress(
            on_progress: &mut Option<&mut dyn FnMut(&'static str, f32)>,
            stage: &'static str,
            done: u32,
            total: u32,
        ) {
            let Some(cb) = on_progress.as_deref_mut() else {
                return;
            };
            let total = total.max(1);
            let p = (done as f32 / total as f32).clamp(0.0, 1.0);
            cb(stage, p);
        }

        let mut stats = PipelineRunStats::default();
        let mut warnings: Vec<String> = Vec::new();
        let mut timings = aurastitch_metrics::StageTimingsMs::default();
        let cache_before = self.cache.stats().clone();
        let started_at = now_rfc3339_utc();
        let t_total = Instant::now();
        let project_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let total_stages = 10;
        let mut stage_done = 0u32;

        check_cancel(cancel)?;
        progress(&mut on_progress, "load_images", stage_done, total_stages);
        let t = Instant::now();
        let (mut images, masks, bracket_groups, project_hash_refreshed, sensor_clipping) =
            match loaded {
                Some(loaded) => loaded.for_project(self, &project_dir, project),
                None if cancel.is_some()
                    && project.photometric.hdr_workflow
                        == aurastitch_core::hdr::HdrWorkflow::None =>
                {
                    self.load_images_until_cancelled(
                        &project_dir,
                        project,
                        &|| check_cancel(cancel).is_err(),
                        &mut |_, _| {},
                    )
                }
                None => self.load_and_merge_images(&project_dir, project),
            }
            .map_err(|e| wrap_stage_error("load_images", e))?;
        let project_remapped =
            self.remap_project_for_brackets(&project_hash_refreshed, &bracket_groups);
        let project = &project_remapped;
        timings.set("load_images_ms", t.elapsed().as_millis() as u64);
        stage_done += 1;

        // Planar/mosaic mode uses a dedicated alignment + render path.
        if project.stitch_mode == aurastitch_core::types::StitchMode::PlanarMosaic {
            check_cancel(cancel)?;
            progress(&mut on_progress, "planar_align", stage_done, total_stages);
            let t_align = Instant::now();

            let image_sizes: Vec<(u32, u32)> =
                images.iter().map(|i| (i.width(), i.height())).collect();

            let model = project.planar.transform_model;
            let (pairs, used_manual) = collect_planar_correspondences(project, &images, &masks)
                .map_err(|e| wrap_stage_error("planar_align", anyhow::anyhow!("{e}")))?;
            let ransac = planar_mosaic_ransac_config(model, used_manual);
            let pair_xforms =
                aurastitch_core::mosaic::estimate_planar_pair_transforms(model, &pairs, ransac);
            let ref_id = project.planar.reference_image_id.unwrap_or(0);
            let sol =
                aurastitch_core::mosaic::solve_planar_mosaic_v1(&image_sizes, ref_id, &pair_xforms)
                    .map_err(|e| wrap_stage_error("planar_align", anyhow::anyhow!("{e}")))?;
            timings.set("planar_align_ms", t_align.elapsed().as_millis() as u64);
            stage_done += 1;

            // Default planar preview sizing: if the user hasn't set an explicit crop, render
            // the tight mosaic bounds for predictable results.
            let mut planar_editor = project.editor.clone();
            if planar_editor.crop_rect.is_none() {
                planar_editor.output_width = sol.bounds.width_ceil().max(1);
                planar_editor.output_height = sol.bounds.height_ceil().max(1);
            }

            check_cancel(cancel)?;
            progress(
                &mut on_progress,
                "planar_render_preview",
                stage_done,
                total_stages,
            );
            let t_render = Instant::now();

            let (out_w, out_h) = planar_editor.output_size();
            let budget_decision = self.memory_budget_bytes.map(|cap| {
                plan_memory_budget(MemoryBudgetRequest {
                    threads: aurastitch_core::final_render_quality::default_render_threads() as u32,
                    width: out_w,
                    height: out_h,
                    pixel_layout: RenderPixelLayout::Rgba8,
                    requested_tile_size: self.preview_render_tile_size.max(1),
                    min_tile_size: 16,
                    scratch_tiles: 6,
                    prefer_spill_to_disk: false,
                    cap_bytes: Some(cap),
                })
            });
            if let Some(d) = budget_decision.as_ref() {
                if !d.within_budget {
                    anyhow::bail!(
                        "preview memory cap too low: cap={} estimated_peak={} min_tile={}",
                        d.cap_bytes.unwrap_or(0),
                        d.estimated_peak_bytes,
                        d.effective_tile_size
                    );
                }
            }
            let effective_tile_size = budget_decision
                .as_ref()
                .map(|d| d.effective_tile_size)
                .unwrap_or(self.preview_render_tile_size.max(1));

            let mut out = InMemoryTiledOutput::default();
            let ldr_req = project.output.requested_ldr_profile();
            let ldr_decision = aurastitch_core::color::resolve_output_profile(
                &ldr_req,
                "png",
                aurastitch_core::color::OutputPixelKind::Ldr,
            );
            let color_policy = aurastitch_core::color::ColorPolicy::with_strings(
                "linear-srgb",
                ldr_decision.resolved.as_str(),
                project.output.input_assume.as_str(),
            );
            aurastitch_core::mosaic::render_planar_mosaic_to_output(
                &images,
                &image_sizes,
                &sol.canvas_from_image,
                &planar_editor,
                &masks,
                project.photometric.mask_behavior.as_str(),
                project.photometric.blend.as_str(),
                project.photometric.multiband_levels,
                u32::from(project.photometric.feather_radius),
                effective_tile_size,
                color_policy,
                None,
                &mut out,
            )
            .map_err(|e| wrap_stage_error("planar_render_preview", anyhow::anyhow!("{e}")))?;
            let rgba = out
                .into_image_rgba8()
                .map_err(|e| wrap_stage_error("planar_render_preview", anyhow::anyhow!("{e}")))?;
            let preview_png = encode_png_rgba8(&rgba)?;
            timings.set("render_preview_ms", t_render.elapsed().as_millis() as u64);
            stage_done += 1;
            progress(&mut on_progress, "done", stage_done, total_stages);

            timings.set("total_ms", t_total.elapsed().as_millis() as u64);
            let finished_at = now_rfc3339_utc();
            let cache_after = self.cache.stats().clone();
            let memory_estimate = estimate_memory_bytes(&images, project.editor.output_size());
            let run_report = build_run_report(
                &cache_before,
                &cache_after,
                &stats,
                timings,
                started_at,
                finished_at,
                self.metrics_enabled,
                memory_estimate,
            );

            // Fill placeholders for the shared PreviewResult shape.
            let cameras: Vec<aurastitch_core::types::CameraPose> = image_sizes
                .iter()
                .map(|(w, h)| aurastitch_core::types::CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: ((*w).max(*h) as f64).max(1.0) * 0.8,
                    lens: None,
                    ca: None,
                    translation: None,
                })
                .collect();
            let exposure = ExposureResult {
                gains: vec![
                    aurastitch_core::photometric::exposure::ImageGain::default();
                    images.len()
                ],
                warnings: vec![
                    "planar/mosaic mode: exposure compensation not implemented".to_string()
                ],
                edges_used: Vec::new(),
            };

            return Ok(PreviewResult {
                preview_png,
                cameras,
                mean_reprojection_error_px: None,
                exposure,
                deghost: None,
                seam: None,
                stats,
                run_report,
                placement: None,
            });
        }

        check_cancel(cancel)?;
        progress(&mut on_progress, "observations", stage_done, total_stages);
        let t = Instant::now();
        let obs_schema = self
            .compute_observations_schema(project, &images, &mut stats)
            .map_err(|e| wrap_stage_error("observations", e))?;
        timings.set("observations_ms", t.elapsed().as_millis() as u64);
        stage_done += 1;

        check_cancel(cancel)?;
        progress(&mut on_progress, "bundle_adjust", stage_done, total_stages);
        let t = Instant::now();
        let (ba, placement) = self
            .compute_bundle_adjust_with_images(
                project,
                &obs_schema,
                ba_backend,
                &mut stats,
                Some(&images),
            )
            .map_err(|e| wrap_stage_error("bundle_adjust", e))?;
        let cameras = ba.cameras.clone();
        timings.set("ba_ms", t.elapsed().as_millis() as u64);
        stage_done += 1;

        // A rotation-only solve that lands this poorly usually means the scene
        // is not a rotation panorama (scanned/planar layouts, dominant
        // parallax). Say so instead of shipping a strained solution silently:
        // PlanarMosaic mode exists for exactly these sets.
        if project.stitch_mode == aurastitch_core::types::StitchMode::Panorama
            && ba.mean_reprojection_error > 5.0
        {
            warnings.push(format!(
                "panorama alignment converged to {:.2}px mean reprojection (rotation-only model). \
                 If this is a scanned document / planar mosaic or the camera translated between \
                 shots, {PLANAR_SUGGESTION_WARNING_MARKER} (or enable viewpoint correction); \
                 the rotation-only model cannot fit it.",
                ba.mean_reprojection_error
            ));
        }

        // F4: Straightening. Failures are surfaced as a run-report warning
        // instead of silently skipping the rotation.
        let mut project_adjusted = project.clone();
        if let Some(constraints) = render_time_straighten_constraints(project) {
            match aurastitch_core::ba::compute_straightening_rotation_angles_v2(
                &obs_schema,
                &cameras,
                constraints,
            ) {
                Ok((p, r)) => {
                    project_adjusted.editor.global_pitch_deg = p;
                    project_adjusted.editor.global_roll_deg = r;
                }
                Err(e) => warnings.push(format!(
                    "straightening failed; rendered without straightening rotation: {e}"
                )),
            }
        }

        check_cancel(cancel)?;
        progress(&mut on_progress, "exposure", stage_done, total_stages);
        let t = Instant::now();
        let exposure = self
            .compute_exposure(
                &project_adjusted,
                &images,
                &cameras,
                &masks,
                &sensor_clipping,
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("exposure", e))?;
        // Opt-in EMoR response fit: linearizes the
        // inputs and replaces the exposure/vignetting results when the
        // project sets photometric.response="emor"; a no-op otherwise.
        let (exposure, vignetting_from_fit, bake_sig) = self
            .apply_response_fit_stage(
                &project_adjusted,
                &mut images,
                &cameras,
                &masks,
                &sensor_clipping,
                &obs_schema,
                exposure,
                cancel,
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("response_fit", e))?;
        // Later stages are keyed on the pixels they receive, not on the file.
        let mut stage_project = project_adjusted.clone();
        if let Some(sig) = &bake_sig {
            mark_images_changed(&mut stage_project, "response", sig);
        }
        timings.set("exposure_ms", t.elapsed().as_millis() as u64);
        stage_done += 1;

        check_cancel(cancel)?;
        progress(&mut on_progress, "vignetting", stage_done, total_stages);
        let vignetting = match vignetting_from_fit {
            Some(v) => Some(v),
            None => self
                .compute_vignetting(
                    &stage_project,
                    &images,
                    &cameras,
                    &masks,
                    &sensor_clipping,
                    &exposure,
                    &obs_schema,
                    &mut stats,
                )
                .map_err(|e| wrap_stage_error("vignetting", e))?,
        };
        stage_done += 1;

        check_cancel(cancel)?;
        progress(
            &mut on_progress,
            "chromatic_aberration",
            stage_done,
            total_stages,
        );
        let mut ca_sig: Option<String> = None;
        if let Some(by) = self
            .compute_chromatic_aberration(
                &stage_project,
                &images,
                &cameras,
                &obs_schema,
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("chromatic_aberration", e))?
        {
            let sig = stable_json_sha256_hex(&by)?;
            mark_images_changed(&mut stage_project, "ca", &sig);
            ca_sig = Some(sig);
            let input_decode = match project_adjusted.output.input_assume.as_str() {
                "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
                _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            };
            images = apply_ca_to_images(&images, &cameras, &obs_schema, &by, input_decode);
        }
        stage_done += 1;

        check_cancel(cancel)?;
        progress(&mut on_progress, "localwarp", stage_done, total_stages);
        let t = Instant::now();
        let localwarp = self
            .compute_localwarp_mesh(
                &stage_project,
                &images,
                &cameras,
                &masks,
                &exposure,
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("localwarp", e))?;
        timings.set("localwarp_ms", t.elapsed().as_millis() as u64);
        stage_done += 1;

        check_cancel(cancel)?;
        progress(&mut on_progress, "deghost", stage_done, total_stages);
        let t = Instant::now();
        let deghost = self
            .compute_deghost_bias(
                &stage_project,
                &images,
                &cameras,
                &masks,
                &exposure,
                localwarp.as_ref(),
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("deghost", e))?;
        timings.set("deghost_ms", t.elapsed().as_millis() as u64);
        stage_done += 1;

        check_cancel(cancel)?;
        progress(&mut on_progress, "seam", stage_done, total_stages);
        let t = Instant::now();
        let seam = self
            .compute_seam(
                &project_dir,
                &stage_project,
                &images,
                &cameras,
                &masks,
                &exposure,
                localwarp.as_ref(),
                deghost.as_ref(),
                &mut stats,
                &mut warnings,
            )
            .map_err(|e| wrap_stage_error("seam", e))?;
        timings.set("seam_ms", t.elapsed().as_millis() as u64);
        stage_done += 1;

        check_cancel(cancel)?;
        progress(&mut on_progress, "render_preview", stage_done, total_stages);
        let t = Instant::now();
        // Sub-stage progress (ux-review follow-up): map preview tile
        // completion onto the render_preview stage's fraction of the overall
        // bar. Stage id and boundaries unchanged (see DECISIONS.md ADR-0035).
        let total_stages_f = total_stages.max(1) as f32;
        let stage_base = stage_done;
        let mut on_render_tiles = on_progress.as_mut().map(|cb| {
            move |done: usize, total: usize| {
                let frac = if total > 0 {
                    (done as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                cb(
                    "render_preview",
                    (stage_base as f32 + frac) / total_stages_f,
                );
            }
        });
        let (preview, budget_decision, preview_diag) = self
            .compute_preview_render(
                &project_dir,
                &stage_project,
                &images,
                &cameras,
                &masks,
                &sensor_clipping,
                &exposure,
                seam.as_ref(),
                vignetting.as_ref(),
                ca_sig.as_deref(),
                deghost.as_ref(),
                localwarp.as_ref(),
                cancel,
                render_viewport,
                on_render_preview_roi,
                on_render_tiles
                    .as_mut()
                    .map(|f| f as &mut dyn FnMut(usize, usize)),
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("render_preview", e))?;
        timings.set("render_preview_ms", t.elapsed().as_millis() as u64);
        stage_done += 1;
        progress(&mut on_progress, "done", stage_done, total_stages);
        timings.set("total_ms", t_total.elapsed().as_millis() as u64);
        let finished_at = now_rfc3339_utc();
        let cache_after = self.cache.stats().clone();
        let memory_estimate = estimate_memory_bytes(&images, project_adjusted.editor.output_size());
        let mut run_report = build_run_report(
            &cache_before,
            &cache_after,
            &stats,
            timings,
            started_at,
            finished_at,
            self.metrics_enabled,
            memory_estimate,
        );
        if !warnings.is_empty() {
            run_report.warnings = warnings;
        }
        // Attach the preview render's GPU/CPU path telemetry (same contract
        // as the final-render path): requested/used/fallback_reason plus the
        // selected device for warp, and the blend/fill/tonemap/dither stage
        // entries when the render recorded them, so CPU fallbacks stay
        // observable everywhere.
        render_pipeline::attach_gpu_reports(&mut run_report, &preview_diag);
        if let Some(d) = budget_decision {
            run_report.pipeline.insert(
                "budget:preview_tile_size".to_string(),
                d.effective_tile_size as u64,
            );
            run_report.pipeline.insert(
                "budget:preview_spill_to_disk".to_string(),
                if d.spill_to_disk { 1 } else { 0 },
            );
            run_report.pipeline.insert(
                "budget:preview_estimated_peak_bytes".to_string(),
                d.estimated_peak_bytes,
            );
            if let Some(cap) = d.cap_bytes {
                run_report
                    .pipeline
                    .insert("budget:preview_cap_bytes".to_string(), cap);
            }
        }

        Ok(PreviewResult {
            preview_png: preview,
            cameras,
            mean_reprojection_error_px: Some(ba.mean_reprojection_error),
            exposure,
            deghost,
            seam,
            stats,
            run_report,
            placement,
        })
    }

    /// Compute conservative *exclude* mask suggestions from the deghost analysis.
    ///
    /// Historical note: introduced during Phase H.
    ///
    /// This does not modify the project; callers can write the returned masks as assets and let users
    /// accept/merge them manually.
    pub fn suggest_exclude_masks(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        ghost_threshold: f32,
        dev_threshold_ratio: f32,
    ) -> anyhow::Result<BTreeMap<u32, MaskImage>> {
        let mut stats = PipelineRunStats::default();
        let project_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let (mut images, masks, bracket_groups, project_hash_refreshed, sensor_clipping) = self
            .load_and_merge_images(&project_dir, project)
            .map_err(|e| wrap_stage_error("load_images", e))?;
        let project_remapped =
            self.remap_project_for_brackets(&project_hash_refreshed, &bracket_groups);
        let project = &project_remapped;
        let obs_schema = self
            .compute_observations_schema(project, &images, &mut stats)
            .map_err(|e| wrap_stage_error("observations", e))?;
        let (ba, _placement) = self
            .compute_bundle_adjust_with_images(
                project,
                &obs_schema,
                ba_backend,
                &mut stats,
                Some(&images),
            )
            .map_err(|e| wrap_stage_error("bundle_adjust", e))?;
        let cameras = ba.cameras.clone();

        // F4: Straightening. Failures are logged, never silently dropped.
        let mut project_adjusted = project.clone();
        if let Some(constraints) = render_time_straighten_constraints(project) {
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

        let exposure = self
            .compute_exposure(
                &project_adjusted,
                &images,
                &cameras,
                &masks,
                &sensor_clipping,
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("exposure", e))?;
        let _vignetting = self
            .compute_vignetting(
                &project_adjusted,
                &images,
                &cameras,
                &masks,
                &sensor_clipping,
                &exposure,
                &obs_schema,
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("vignetting", e))?;

        let mut stage_project = project_adjusted.clone();
        if let Some(by) = self
            .compute_chromatic_aberration(
                &project_adjusted,
                &images,
                &cameras,
                &obs_schema,
                &mut stats,
            )
            .map_err(|e| wrap_stage_error("chromatic_aberration", e))?
        {
            let input_decode = match project_adjusted.output.input_assume.as_str() {
                "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
                _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            };
            images = apply_ca_to_images(&images, &cameras, &obs_schema, &by, input_decode);
            mark_images_changed(&mut stage_project, "ca", &stable_json_sha256_hex(&by)?);
        }
        let localwarp = self.compute_localwarp_mesh(
            &stage_project,
            &images,
            &cameras,
            &masks,
            &exposure,
            &mut stats,
        )?;
        let deghost = self
            .compute_deghost_bias(
                &stage_project,
                &images,
                &cameras,
                &masks,
                &exposure,
                localwarp.as_ref(),
                &mut stats,
            )?
            .ok_or_else(|| anyhow::anyhow!("deghost is disabled; set photometric.deghost=on"))?;

        Ok(aurastitch_core::deghost::suggest_exclude_masks_from_bias(
            &images,
            &cameras,
            &project_adjusted.editor,
            localwarp.as_ref(),
            &deghost,
            ghost_threshold,
            dev_threshold_ratio,
        )?)
    }

    /// Compute semantic mask suggestions via an optional offline plugin.
    ///
    /// The plugin is expected to be deterministic for a given model+input.
    ///
    /// This does not modify the project; callers can write the returned masks as assets and let
    /// users accept/merge them manually.
    pub fn suggest_semantic_masks(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        plugin_id: &str,
    ) -> anyhow::Result<BTreeMap<u32, MaskImage>> {
        let project_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let (images, _masks, bracket_groups, project_hash_refreshed, _sensor_clipping) = self
            .load_and_merge_images(&project_dir, project)
            .map_err(|e| wrap_stage_error("load_images", e))?;
        let project_remapped =
            self.remap_project_for_brackets(&project_hash_refreshed, &bracket_groups);
        let project = &project_remapped;

        let resolved = self
            .plugins
            .semantic_by_id_with_api(plugin_id, aurastitch_plugins::SEMANTIC_MASK_API_MAJOR)?;
        let plugin_sig = resolved
            .descriptor
            .cache_signature(resolved.negotiated_api_major);

        let key = key_for_semantic_masks(project, &images, plugin_sig.as_str())?;

        // Prefer compact binary cache format (JSON is extremely large for Vec<u8> payloads).
        if let Some(bytes) = self.cache.get_bytes("semantic_masks", &key, "bin")? {
            if let Ok(v) = decode_mask_map(&bytes) {
                return Ok(v);
            }
            // Corrupt entries are treated as cache-miss by CacheStore; decode failures are rare,
            // but keep behavior consistent.
        }
        // Back-compat: accept legacy JSON cache entries and migrate forward.
        if let Some(v) = self
            .cache
            .get_json::<BTreeMap<u32, MaskImage>>("semantic_masks", &key)?
        {
            let _ = self
                .cache
                .put_bytes("semantic_masks", &key, "bin", &encode_mask_map(&v)?)?;
            return Ok(v);
        }

        let image_ids: Vec<u32> = project.images.iter().map(|i| i.id).collect();
        let mut id_to_index: BTreeMap<u32, usize> = BTreeMap::new();
        for (idx, img) in project.images.iter().enumerate() {
            let _ = id_to_index.insert(img.id, idx);
        }
        let ctx = aurastitch_plugins::SemanticMaskContext {
            images: &images,
            image_ids: &image_ids,
        };

        let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            resolved.plugin.compute_masks(&ctx)
        })) {
            Ok(r) => r.map_err(|e| anyhow::anyhow!("{e}"))?,
            Err(_) => {
                anyhow::bail!("semantic plugin panicked (id={})", resolved.descriptor.id)
            }
        };

        // Validate shapes (must match image space).
        for (id, mask) in &out {
            let Some(&idx) = id_to_index.get(id) else {
                anyhow::bail!("semantic plugin returned mask for unknown image_id={id}");
            };
            let Some(img) = images.get(idx) else {
                anyhow::bail!("semantic plugin returned mask for unknown image_id={id}");
            };
            let expected = (mask.width as usize)
                .saturating_mul(mask.height as usize)
                .saturating_mul(3);
            if mask.values.len() != expected {
                anyhow::bail!(
                    "semantic plugin returned invalid mask values length for image_id={id}: got {} expected {}",
                    mask.values.len(),
                    expected
                );
            }
            if mask.width != img.width() || mask.height != img.height() {
                anyhow::bail!(
                    "semantic plugin returned wrong mask dimensions for image_id={id}: got {}x{} expected {}x{}",
                    mask.width,
                    mask.height,
                    img.width(),
                    img.height()
                );
            }
        }

        let _ = self
            .cache
            .put_bytes("semantic_masks", &key, "bin", &encode_mask_map(&out)?)?;
        Ok(out)
    }

    /// Generate control points via an external plugin adapter.
    ///
    /// This does not modify the project. Callers can choose to persist the returned control points
    /// into `project.control_points`.
    pub fn generate_control_points_with_plugin(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        plugin_id: &str,
        requested_pairs: &[(u32, u32)],
    ) -> anyhow::Result<aurastitch_plugins::ControlPointGeneratorOutput> {
        let project_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let (images, _masks, bracket_groups, project_hash_refreshed, _sensor_clipping) = self
            .load_and_merge_images(&project_dir, project)
            .map_err(|e| wrap_stage_error("load_images", e))?;
        let project_remapped =
            self.remap_project_for_brackets(&project_hash_refreshed, &bracket_groups);
        let project = &project_remapped;

        let resolved = self
            .plugins
            .cpgen_by_id_with_api(plugin_id, aurastitch_plugins::CP_GENERATOR_API_MAJOR)?;
        let plugin_sig = resolved
            .descriptor
            .cache_signature(resolved.negotiated_api_major);

        let adapters_cfg = load_adapters_config(project_path, resolved.descriptor.tool_ids)?;
        let tool_pins = tool_pins_from_adapters_cfg(&adapters_cfg);

        #[derive(serde::Serialize)]
        struct CpGenInputV1 {
            plugin_sig: String,
            image_sigs: Vec<(u32, String)>,
            requested_pairs: Vec<(u32, u32)>,
            pinned_tool_versions: BTreeMap<String, Option<String>>,
        }

        let pinned_tool_versions =
            crate::pinned_tool_versions(&tool_pins, resolved.descriptor.tool_ids);

        let image_sigs = image_sig_for_key(project, &images)?;

        let manifest = CpGenInputV1 {
            plugin_sig: plugin_sig.clone(),
            image_sigs,
            requested_pairs: requested_pairs.to_vec(),
            pinned_tool_versions,
        };
        let input_key = aurastitch_cache::CacheKey::from_bytes(&stable_json_bytes(&manifest)?);

        #[derive(serde::Serialize, serde::Deserialize)]
        struct CachedCpGenV1 {
            control_points: aurastitch_core::control_points::ControlPoints,
            diagnostics: Vec<String>,
            run_record: aurastitch_metrics::PluginRunRecordV1,
        }

        if let Some(cached) = self
            .cache
            .get_json::<CachedCpGenV1>("cpgen", &input_key)
            .ok()
            .flatten()
        {
            let mut out = aurastitch_plugins::ControlPointGeneratorOutput {
                control_points: cached.control_points,
                diagnostics: cached.diagnostics,
                run_record: cached.run_record,
            };
            out.run_record.input_digest_sha256 = Some(input_key.0.clone());
            return Ok(out);
        }

        let scratch_dir = self
            .cache
            .root_dir()
            .join("adapters")
            .join(sanitize_id_for_path(resolved.descriptor.id))
            .join(&input_key.0);

        let image_ids: Vec<u32> = project.images.iter().map(|i| i.id).collect();
        let ctx = aurastitch_plugins::ControlPointGeneratorContext {
            project_dir: &project_dir,
            images: &images,
            image_ids: &image_ids,
            requested_pairs,
            scratch_dir: scratch_dir.as_path(),
            tool_pins: &tool_pins,
            allow_nondeterministic: adapters_cfg.config.allow_nondeterministic,
        };
        // Adapter run-lifetime ownership:
        // exclusive acquisition is REQUIRED — the error fails the adapter
        // call conservatively (contention is retryable; lock/open errors
        // never run unprotected).
        let _adapter_run_lock = acquire_adapter_run_lock(&scratch_dir, ADAPTER_RUN_LOCK_WAIT)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let mut out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            resolved.plugin.generate_control_points(&ctx)
        })) {
            Ok(r) => r?,
            Err(_) => {
                anyhow::bail!(
                    "cp generator plugin panicked (id={})",
                    resolved.descriptor.id
                )
            }
        };

        // Validate control points so failures don't corrupt downstream state.
        out.control_points
            .validate_basic()
            .map_err(|e| anyhow::anyhow!("control points invalid: {e}"))?;

        // Attach deterministic digests.
        out.run_record.input_digest_sha256 = Some(input_key.0.clone());
        let out_bytes = stable_json_bytes(&out.control_points)?;
        out.run_record.output_digest_sha256 = Some(sha256_hex_bytes(&out_bytes));

        let cached = CachedCpGenV1 {
            control_points: out.control_points.clone(),
            diagnostics: out.diagnostics.clone(),
            run_record: out.run_record.clone(),
        };
        warn_cache_store_error(self.cache.put_json("cpgen", &input_key, &cached));

        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_preview_render(
        &mut self,
        project_dir: &Path,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        masks: &BTreeMap<u32, MaskImage>,
        sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
        exposure: &ExposureResult,
        seam: Option<&SeamMap>,
        vignetting: Option<&aurastitch_core::photometric::vignetting::VignettingResult>,
        ca_sig: Option<&str>,
        deghost: Option<&aurastitch_core::deghost::DeghostBias>,
        localwarp: Option<&aurastitch_core::localwarp::LocalWarpSet>,
        cancel: Option<&AtomicBool>,
        viewport: Option<aurastitch_preview::Viewport>,
        mut on_roi_preview: PreviewImageCallback<'_>,
        // Optional (tiles completed, tiles scheduled) reporter from the preview
        // render loop; observation only (ux-review follow-up: sub-stage
        // progress). Each ordered-tiles pass reports against its own count.
        mut on_render_tiles: Option<&mut dyn FnMut(usize, usize)>,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<(
        Vec<u8>,
        Option<MemoryBudgetDecision>,
        aurastitch_core::final_render_quality::QualityRenderDiagnostics,
    )> {
        // NOTE: these sub-keys deliberately reuse the stage-key functions
        // (key_for_exposure/key_for_localwarp/...) so the preview key can never
        // drift from what the stages actually computed. The recomputation cost
        // is bounded serialization work; if it ever matters, thread the stage
        // keys through the stage results instead of duplicating the logic.
        let exposure_key = key_for_exposure(project, images, cameras, masks, sensor_clipping)?;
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
        let seam_key = if seam.is_some() {
            let resolved = self.plugins.seam_by_id_with_api(
                project.photometric.seam_mode.as_str(),
                aurastitch_plugins::SEAM_FINDER_API_MAJOR,
            )?;
            let seam_plugin_sig = resolved
                .descriptor
                .cache_signature(resolved.negotiated_api_major);
            // Same loaded-state keying as compute_seam: the preview's seam
            // map comes from compute_seam (which loads the sidecar and drops
            // it cleanly when missing), so this composite key must describe
            // the same state or a stale pinned preview survives a sidecar
            // deletion.
            let seam_constraints_loaded = aurastitch_project::load_seam_constraints_field(
                project_dir,
                project,
                project.editor.output_size().0,
                project.editor.output_size().1,
            )?;
            Some(key_for_seam(
                project,
                images,
                cameras,
                masks,
                exposure,
                localwarp_key.as_ref(),
                deghost_key.as_ref(),
                seam_plugin_sig.as_str(),
                if seam_constraints_loaded.is_some() {
                    project.seam_constraints.as_ref()
                } else {
                    None
                },
            )?)
        } else {
            None
        };

        let vignetting_sig = if let Some(v) = vignetting {
            Some(stable_json_sha256_hex(v)?)
        } else {
            None
        };
        let key = key_for_preview(
            project,
            cameras,
            masks,
            &exposure_key,
            seam_key.as_ref(),
            localwarp_key.as_ref(),
            vignetting_sig.as_deref(),
            ca_sig,
            self.gpu_enabled,
            &external_file_stamps(project_dir, project),
        )?;
        if let Some(bytes) = self.cache.get_bytes("preview", &key, "png")? {
            stats.reused(RENDER_PREVIEW_V1);
            if let Some(cb) = on_roi_preview.as_deref_mut() {
                cb(&bytes);
            }
            // Cache hit: no render ran, so there is no fresh GPU observation
            // (the diagnostics stay empty and the run report carries none).
            return Ok((
                bytes,
                None,
                aurastitch_core::final_render_quality::QualityRenderDiagnostics::default(),
            ));
        }
        stats.computed(RENDER_PREVIEW_V1);

        let (out_w, out_h) = project.editor.output_size();
        let budget_decision = self.memory_budget_bytes.map(|cap| {
            plan_memory_budget(MemoryBudgetRequest {
                threads: aurastitch_core::final_render_quality::default_render_threads() as u32,
                width: out_w,
                height: out_h,
                pixel_layout: RenderPixelLayout::Rgba8,
                requested_tile_size: self.preview_render_tile_size.max(1),
                min_tile_size: 16,
                scratch_tiles: 10,
                prefer_spill_to_disk: false,
                cap_bytes: Some(cap),
            })
        });
        if let Some(d) = budget_decision.as_ref() {
            if !d.within_budget {
                anyhow::bail!(
                    "preview memory cap too low: cap={} estimated_peak={} min_tile={}",
                    d.cap_bytes.unwrap_or(0),
                    d.estimated_peak_bytes,
                    d.effective_tile_size
                );
            }
            tracing::info!(
                cap_bytes = d.cap_bytes.unwrap_or(0),
                tile_size = d.effective_tile_size,
                spill_to_disk = d.spill_to_disk,
                estimated_peak_bytes = d.estimated_peak_bytes,
                "preview memory budget decision"
            );
        }
        let effective_tile_size = budget_decision
            .as_ref()
            .map(|d| d.effective_tile_size)
            .unwrap_or(self.preview_render_tile_size.max(1));
        let spill_to_disk = budget_decision
            .as_ref()
            .map(|d| d.spill_to_disk)
            .unwrap_or(false);

        let (blend, multiband_levels) = match project.photometric.blend.as_str() {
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
                project.photometric.multiband_levels,
            ),
        };
        let blend = automatic_blend_mode(project, blend, exposure, deghost);
        let color_policy = aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            {
                let ldr_req = project.output.requested_ldr_profile();
                aurastitch_core::color::resolve_output_profile(
                    &ldr_req,
                    "png",
                    aurastitch_core::color::OutputPixelKind::Ldr,
                )
                .resolved
            }
            .as_str(),
            project.output.input_assume.as_str(),
        );
        // ADR-0012: exposure fusion auto-enables on high-DR inputs unless
        // explicitly configured otherwise.
        let exposure_fusion = aurastitch_core::photometric::high_dr::exposure_fusion_effective(
            project.photometric.exposure_fusion,
            project.photometric.exposure_fusion_auto,
            images,
        );
        if exposure_fusion && !project.photometric.exposure_fusion {
            if let Some(profile) =
                aurastitch_core::photometric::high_dr::profile_dynamic_range(images)
            {
                tracing::info!(
                    shadow_fraction = format!("{:.4}", profile.shadow_fraction),
                    median_log2_span = format!("{:.3}", profile.median_log2_span),
                    "exposure fusion auto-enabled on high-dynamic-range inputs (ADR-0012)"
                );
            }
        }
        let view_transform = view_transform_from_project(
            project_dir,
            project,
            color_policy.output,
            images,
            &exposure.gains,
            sensor_clipping,
            blend,
            exposure_fusion,
        );
        let seam_enable = aurastitch_core::final_render_quality::seam_enabled_from_str(
            project.photometric.zero_overlap,
            blend,
            &project.photometric.seam,
        );
        let seam_mode = match project.photometric.seam_mode.as_str() {
            "graphcut" => aurastitch_core::final_render_quality::SeamMode::GraphCut,
            _ => aurastitch_core::final_render_quality::SeamMode::Simple,
        };
        let mask_behavior = match project.photometric.mask_behavior.as_str() {
            "seam_only" => aurastitch_core::final_render_quality::MaskBehavior::SeamOnly,
            _ => aurastitch_core::final_render_quality::MaskBehavior::Transparent,
        };

        let mut patches = project.patches.clone();
        resolve_external_patch_assets(project_dir, &mut patches);

        let params = aurastitch_core::final_render_quality::QualityRenderParams {
            render_threads:
                aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            editor: project.editor.clone(),
            masks: masks.clone(),
            mask_behavior,
            tile_size: effective_tile_size,
            gpu: self.gpu_enabled,
            gpu_device_id: self.resolved_gpu_device_id(),
            vram_cap_bytes: self.gpu_vram_budget_bytes,
            seam: seam_enable,
            seam_mode,
            seam_align: project.photometric.seam_align,
            seam_level: project.photometric.seam_level,
            seam_params: aurastitch_core::seam::SeamParams {
                priority_weight: project.photometric.seam_priority_weight,
                smoothness_weight: project.photometric.seam_smoothness_weight,
                levels: project.photometric.seam_levels,
                mincut_band: project.photometric.seam_mincut_band,
                precision_log2: project.photometric.seam_precision,
                init: project.photometric.seam_init,
                mask_seam_only: project.photometric.mask_behavior == "seam_only",
            },
            priorities: Some(project.images.iter().map(|i| i.priority).collect()),
            // per-image Blend Priority: only the crossfade
            // (seam finding off) consults it.
            blend_priorities: Some(
                project
                    .images
                    .iter()
                    .map(|i| i.blend_priority)
                    .collect::<Vec<_>>(),
            ),
            blend,
            multiband_levels,
            feather_radius: project.photometric.feather_radius,
            exposure_fusion,
            exposure_fusion_sigma: project.photometric.exposure_fusion_sigma,
            exposure_fusion_algorithm: project.photometric.exposure_fusion_algorithm,
            exposure_fusion_single: project.fusion_single_effective(),
            zero_overlap: project.photometric.zero_overlap,
            color_policy,
            view_transform,
            localwarp: localwarp.cloned(),
            hole_fill: hole_fill_from_project(&project.photometric),
            vignetting: vignetting.cloned(),
            viewpoint_plane_axis: project
                .optimize
                .as_ref()
                .map(|o| o.viewpoint_plane_axis.clone())
                .unwrap_or_else(|| "z".to_string()),
            parallax: project.parallax.clone(),
            patches,
            tonemap: tonemap_from_project(&project.photometric),
            tonemap_mode: tonemap_mode_from_project(project),
            // Previews stay undithered regardless of project.output.dither:
            // dithering targets final 8-bit exports only.
            dither: aurastitch_core::dither::DitherMode::Off,
        };

        let cancel_fn = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        let cancel_cb: Option<&(dyn Fn() -> bool + Send + Sync)> = if cancel.is_some() {
            Some(&cancel_fn)
        } else {
            None
        };

        // Hole-area eligibility: previews honor the
        // established area policy — the full-canvas staging is computed here
        // through the SAME analysis the final render's `Auto` path uses
        // (`compute_hole_area_staging_with_cancel`), then consulted by every
        // ordered-tile pass below. The previous reach-only divergence is
        // gone: a component over `hole_fill_max_area` is unfilled in previews
        // exactly as in final output. The staging is a pure function of this
        // render's inputs (coverage convention + `max_area`), all of which
        // are serialized into the preview cache key (`key_for_preview`), so
        // a staged eligibility can never be paired with pixels from a
        // different parameter set: any input change recomputes both pixels
        // and staging. Cancellation threads through the coverage pass AND
        // the classification (`Error::Cancelled`); a cancelled analysis
        // publishes nothing.
        let hole_area_staging =
            match aurastitch_core::final_render_quality::compute_hole_area_staging_with_cancel(
                images,
                cameras,
                &params.editor,
                masks,
                &params,
                Some(exposure),
                seam,
                vignetting,
                cancel_cb,
            ) {
                Ok(aurastitch_core::fill::area::HoleAreaAnalysis::Staged(s)) => Some(s),
                Ok(aurastitch_core::fill::area::HoleAreaAnalysis::GateInactive) => None,
                Err(e) => return Err(e.into()),
            };
        // Per-pass eligibility source: `Staged` when the area gate is active,
        // `ReachOnly` when it is not (fill off / max_area 0 / u32::MAX — the
        // same fallback the final inners use for those settings). A closure
        // so each ordered-tile call consumes a fresh enum value.
        let hole_area_source = || match &hole_area_staging {
            Some(s) => aurastitch_core::fill::area::HoleAreaSource::Staged(s),
            None => aurastitch_core::fill::area::HoleAreaSource::ReachOnly,
        };

        // ROI-first ordering using the shared preview scheduler.
        let ordered_tiles: Vec<aurastitch_core::final_render_quality::RenderTileId> = {
            let pyr = aurastitch_preview::PreviewPyramid {
                levels: vec![aurastitch_preview::PyramidLevel {
                    scale_num: 1,
                    scale_den: 1,
                    tile_size: effective_tile_size,
                }],
            };
            let mut s = aurastitch_preview::PreviewScheduler::new(pyr, out_w, out_h);
            if let Some(vp) = viewport {
                s.set_viewport(vp);
            }
            s.invalidate(aurastitch_preview::Invalidation::from_edit(
                aurastitch_preview::EditKind::ViewTransform,
            ));
            let mut v = Vec::new();
            while let Some(t) = s.next_tile() {
                v.push(aurastitch_core::final_render_quality::RenderTileId { tx: t.x, ty: t.y });
            }
            v
        };

        let mut roi_tiles: Vec<aurastitch_core::final_render_quality::RenderTileId> = Vec::new();
        let mut rest_tiles: Vec<aurastitch_core::final_render_quality::RenderTileId> = Vec::new();
        // The gradient-seam corrector solves one field over the whole canvas,
        // so it cannot render the viewport first: preview renders every tile
        // in one pass (preview canvases are small) and skips the ROI frame.
        let whole_canvas =
            params.blend == aurastitch_core::final_render_quality::BlendMode::GradientSeam;
        if whole_canvas {
            rest_tiles = ordered_tiles.clone();
        } else if let Some(vp) = viewport {
            for t in &ordered_tiles {
                if vp.intersects_tile(t.tx, t.ty, effective_tile_size) {
                    roi_tiles.push(*t);
                } else {
                    rest_tiles.push(*t);
                }
            }
        } else {
            rest_tiles = ordered_tiles.clone();
        }

        let wants_roi_preview = on_roi_preview.is_some();

        let mut maybe_emit_roi_preview = |rgba_bytes: Vec<u8>| -> anyhow::Result<()> {
            let Some(cb) = on_roi_preview.as_deref_mut() else {
                return Ok(());
            };
            let img = image::RgbaImage::from_raw(out_w, out_h, rgba_bytes)
                .ok_or_else(|| anyhow::anyhow!("failed to materialize roi preview image"))?;
            let png = encode_png_rgba8(&img)?;
            cb(&png);
            Ok(())
        };

        let full_rgba: Vec<u8>;
        // GPU/CPU path telemetry for this preview render (requested/used/
        // fallback_reason); attached to the preview run report so the desktop
        // diagnostics readout sees preview renders too.
        let mut preview_diag =
            aurastitch_core::final_render_quality::QualityRenderDiagnostics::default();
        if spill_to_disk {
            // Include the PID so two processes rendering the same preview key
            // never interleave tiles in one shared spill file.
            // Live under `adapters/` so CacheStore's scratch sweeper and the
            // internal-file bookkeeping own this file (crash leftovers get
            // swept instead of hiding in the cache root as unknown blobs).
            let raw_path = self
                .cache
                .root()
                .join("adapters")
                .join("preview")
                .join(format!(
                    "preview_spill_{}.{}.rgba8.raw",
                    key.0,
                    std::process::id()
                ));
            if let Some(parent) = raw_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            // Remove the spill file on every exit path (error, cancellation,
            // PNG-encode failure), not only success — these can be w*h*4 bytes.
            struct SpillCleanupGuard(std::path::PathBuf);
            impl Drop for SpillCleanupGuard {
                fn drop(&mut self) {
                    let _ = aurastitch_paths::safe_remove_file(&aurastitch_paths::app_cache_path(
                        self.0.clone(),
                    ));
                }
            }
            let _spill_guard = SpillCleanupGuard(raw_path.clone());
            let mut out = MemmapTiledOutput::new(raw_path.clone());

            if !roi_tiles.is_empty() && wants_roi_preview {
                aurastitch_core::final_render_quality::render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics(
                    images,
                    cameras,
                    &params.editor,
                    masks,
                    &params,
                    &mut out,
                    Some(exposure),
                    seam,
                    vignetting,
                    &roi_tiles,
                    cancel_cb,
                    true,
                    &mut preview_diag,
                    on_render_tiles.as_mut().map(|f| f as &mut dyn FnMut(usize, usize)),
                    // Full-canvas area eligibility computed once per preview
                    // render above (previews honor the area
                    // policy; fill/area.rs HoleAreaSource).
                    hole_area_source(),
                )?;
                out.flush().map_err(|e| anyhow::anyhow!("{e}"))?;
                let rgba = out
                    .read_to_vec_rgba8()
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                maybe_emit_roi_preview(rgba)?;

                aurastitch_core::final_render_quality::render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics(
                    images,
                    cameras,
                    &params.editor,
                    masks,
                    &params,
                    &mut out,
                    Some(exposure),
                    seam,
                    vignetting,
                    &rest_tiles,
                    cancel_cb,
                    false,
                    &mut preview_diag,
                    on_render_tiles.as_mut().map(|f| f as &mut dyn FnMut(usize, usize)),
                    // Full-canvas area eligibility computed once per preview
                    // render above (previews honor the area
                    // policy; fill/area.rs HoleAreaSource).
                    hole_area_source(),
                )?;
            } else {
                aurastitch_core::final_render_quality::render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics(
                    images,
                    cameras,
                    &params.editor,
                    masks,
                    &params,
                    &mut out,
                    Some(exposure),
                    seam,
                    vignetting,
                    &rest_tiles,
                    cancel_cb,
                    true,
                    &mut preview_diag,
                    on_render_tiles.as_mut().map(|f| f as &mut dyn FnMut(usize, usize)),
                    // Full-canvas area eligibility computed once per preview
                    // render above (previews honor the area
                    // policy; fill/area.rs HoleAreaSource).
                    hole_area_source(),
                )?;
            }

            out.flush().map_err(|e| anyhow::anyhow!("{e}"))?;
            full_rgba = out
                .read_to_vec_rgba8()
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            // Explicit early cleanup on success; the guard covers error paths.
            let _ = aurastitch_paths::safe_remove_file(&aurastitch_paths::app_cache_path(raw_path));
        } else {
            let mut out = InMemoryTiledOutput::default();

            if !roi_tiles.is_empty() && wants_roi_preview {
                aurastitch_core::final_render_quality::render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics(
                    images,
                    cameras,
                    &params.editor,
                    masks,
                    &params,
                    &mut out,
                    Some(exposure),
                    seam,
                    vignetting,
                    &roi_tiles,
                    cancel_cb,
                    true,
                    &mut preview_diag,
                    on_render_tiles.as_mut().map(|f| f as &mut dyn FnMut(usize, usize)),
                    // Full-canvas area eligibility computed once per preview
                    // render above (previews honor the area
                    // policy; fill/area.rs HoleAreaSource).
                    hole_area_source(),
                )?;
                let rgba = out
                    .read_to_vec_rgba8()
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                maybe_emit_roi_preview(rgba)?;

                aurastitch_core::final_render_quality::render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics(
                    images,
                    cameras,
                    &params.editor,
                    masks,
                    &params,
                    &mut out,
                    Some(exposure),
                    seam,
                    vignetting,
                    &rest_tiles,
                    cancel_cb,
                    false,
                    &mut preview_diag,
                    on_render_tiles.as_mut().map(|f| f as &mut dyn FnMut(usize, usize)),
                    // Full-canvas area eligibility computed once per preview
                    // render above (previews honor the area
                    // policy; fill/area.rs HoleAreaSource).
                    hole_area_source(),
                )?;
            } else {
                aurastitch_core::final_render_quality::render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics(
                    images,
                    cameras,
                    &params.editor,
                    masks,
                    &params,
                    &mut out,
                    Some(exposure),
                    seam,
                    vignetting,
                    &rest_tiles,
                    cancel_cb,
                    true,
                    &mut preview_diag,
                    on_render_tiles.as_mut().map(|f| f as &mut dyn FnMut(usize, usize)),
                    // Full-canvas area eligibility computed once per preview
                    // render above (previews honor the area
                    // policy; fill/area.rs HoleAreaSource).
                    hole_area_source(),
                )?;
            }

            full_rgba = out
                .read_to_vec_rgba8()
                .map_err(|e| anyhow::anyhow!("{e}"))?;
        }

        let img = image::RgbaImage::from_raw(out_w, out_h, full_rgba)
            .ok_or_else(|| anyhow::anyhow!("failed to materialize preview image"))?;
        let bytes = encode_png_rgba8(&img).context("encode preview png")?;

        warn_cache_store_error(self.cache.put_bytes("preview", &key, "png", &bytes));
        Ok((bytes, budget_decision, preview_diag))
    }

    /// Render a high-resolution Detail Viewer patch as a single-source (per-image) debug view.
    ///
    /// This renders only one source image projected into the panorama output, with alpha=0 where
    /// the source does not see the direction (or is masked out).
    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    pub fn render_detail_view_single_source_png(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        u: f64,
        v: f64,
        mode: aurastitch_project::DetailViewerModeV1,
        zoom: f32,
        patch_w: u32,
        patch_h: u32,
        preferred_source_id: Option<u32>,
    ) -> anyhow::Result<DetailViewResult> {
        let artifacts = self.compute_final_artifacts(project_path, project, ba_backend)?;
        let (out_w, out_h) = artifacts.project.editor.output_size();
        let out_w = out_w.max(1);
        let out_h = out_h.max(1);
        let u = u.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        let x_out = if out_w <= 1 {
            0.0
        } else {
            u * ((out_w - 1) as f64)
        };
        let y_out = if out_h <= 1 {
            0.0
        } else {
            v * ((out_h - 1) as f64)
        };

        let focus_dir = aurastitch_core::render::world_direction_for_editor_output_f64(
            &artifacts.project.editor,
            x_out,
            y_out,
        );

        let plane_axis = artifacts
            .project
            .optimize
            .as_ref()
            .map(|o| o.viewpoint_plane_axis.as_str())
            .unwrap_or("z");

        let visible_source_ids =
            visible_sources_for_world_dir(&artifacts, focus_dir, preferred_source_id, plane_axis);
        let selected_source_id = pick_selected_source_id(&visible_source_ids, preferred_source_id);

        let patch_w = patch_w.max(1);
        let patch_h = patch_h.max(1);
        let zoom = (zoom as f64).clamp(1.0, 64.0);
        let editor_for_patch = match mode {
            aurastitch_project::DetailViewerModeV1::Perspective => {
                let (yaw, pitch) =
                    aurastitch_core::panorama::yaw_pitch_deg_for_world_dir(focus_dir);
                let hfov = (90.0 / zoom).clamp(5.0, 140.0);
                aurastitch_core::panorama::EditorState {
                    global_yaw_deg: yaw,
                    global_pitch_deg: pitch,
                    global_roll_deg: artifacts.project.editor.global_roll_deg,
                    projection: aurastitch_core::types::Projection::Rectilinear,
                    projection_settings: Default::default(),
                    crop_rect: None,
                    view_offset_u: 0.0,
                    view_offset_v: 0.0,
                    output_width: patch_w,
                    output_height: patch_h,
                    rectilinear_hfov_deg: Some(hfov),
                }
            }
            aurastitch_project::DetailViewerModeV1::Zoom => {
                let mut editor = artifacts.project.editor.clone();
                let (base_w, base_h) = editor.base_size();
                let new_base_w = ((base_w as f64) * zoom).round().clamp(1.0, 16384.0) as u32;
                let new_base_h = ((base_h as f64) * zoom).round().clamp(1.0, 16384.0) as u32;

                let (off_x, off_y) = editor.crop_offset();
                let x_base = x_out + (off_x as f64);
                let y_base = y_out + (off_y as f64);
                let nx = if base_w <= 1 {
                    0.0
                } else {
                    (x_base / ((base_w - 1) as f64)).clamp(0.0, 1.0)
                };
                let ny = if base_h <= 1 {
                    0.0
                } else {
                    (y_base / ((base_h - 1) as f64)).clamp(0.0, 1.0)
                };
                let x_new = if new_base_w <= 1 {
                    0.0
                } else {
                    nx * ((new_base_w - 1) as f64)
                };
                let y_new = if new_base_h <= 1 {
                    0.0
                } else {
                    ny * ((new_base_h - 1) as f64)
                };

                editor.output_width = new_base_w;
                editor.output_height = new_base_h;
                let cx = x_new.round().clamp(0.0, (new_base_w - 1) as f64) as u32;
                let cy = y_new.round().clamp(0.0, (new_base_h - 1) as f64) as u32;
                editor.crop_rect = Some(center_crop_rect(
                    cx, cy, patch_w, patch_h, new_base_w, new_base_h,
                ));
                editor
            }
        };

        let Some(source_id) = selected_source_id else {
            let empty = image::RgbaImage::new(patch_w, patch_h);
            let png = encode_png_rgba8(&empty)?;
            return Ok(DetailViewResult {
                png,
                width: patch_w,
                height: patch_h,
                visible_source_ids,
                selected_source_id: None,
            });
        };

        let selected_idx = source_id as usize;
        // Same photometry application point as the quality render: vignetting
        // and gains are applied per-sample here (not baked into the sources),
        // so the detail view matches the panorama for the same project.
        let img = aurastitch_core::render::render_single_source_rgba8_with_photometry(
            &artifacts.images,
            &artifacts.cameras,
            &editor_for_patch,
            &artifacts.masks,
            selected_idx,
            plane_axis,
            Some(&artifacts.exposure.gains),
            artifacts.vignetting.as_ref(),
        )?;
        let overlays = &artifacts.project.editor_ui.overlays;
        let seam_enable = aurastitch_core::final_render_quality::seam_enabled_from_str(
            artifacts.project.photometric.zero_overlap,
            aurastitch_core::final_render_quality::blend_mode_from_project_str(
                &artifacts.project.photometric.blend,
            ),
            &artifacts.project.photometric.seam,
        );
        let seam_mode = match artifacts.project.photometric.seam_mode.as_str() {
            "graphcut" => aurastitch_core::final_render_quality::SeamMode::GraphCut,
            _ => aurastitch_core::final_render_quality::SeamMode::Simple,
        };

        // Optional seam map (needed for seam/exposure overlays).
        let mut seam_for_patch: Option<SeamMap> = None;
        if seam_enable == aurastitch_core::final_render_quality::SeamEnable::On
            && (overlays.seam_overlay_enabled || overlays.exposure_overlay_enabled)
        {
            let priorities_vec: Vec<i32> = artifacts
                .project
                .images
                .iter()
                .map(|i| i.priority)
                .collect();
            let gains = motion_analysis_gains(
                &artifacts.project,
                &artifacts.exposure.gains,
                artifacts.deghost.is_some(),
            );
            let seam_ctx = SeamContext {
                images: &artifacts.images,
                cameras: &artifacts.cameras,
                editor: &editor_for_patch,
                viewpoint_plane_axis: plane_axis,
                parallax: Some(&artifacts.project.parallax),
                masks: &artifacts.masks,
                gains: &gains,
                priorities: Some(&priorities_vec),
                seam_params: Some(aurastitch_core::seam::SeamParams {
                    priority_weight: artifacts.project.photometric.seam_priority_weight,
                    smoothness_weight: artifacts.project.photometric.seam_smoothness_weight,
                    levels: artifacts.project.photometric.seam_levels,
                    mincut_band: artifacts.project.photometric.seam_mincut_band,
                    precision_log2: artifacts.project.photometric.seam_precision,
                    init: artifacts.project.photometric.seam_init,
                    mask_seam_only: artifacts.project.photometric.mask_behavior == "seam_only",
                }),
                localwarp: artifacts.localwarp.as_ref(),
                deghost: artifacts.deghost.as_ref(),
                input_decode: match artifacts.project.output.input_assume.as_str() {
                    "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
                    _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
                },
                // Detail-patch overlays re-solve seams over a patch-cropped
                // editor window; canvas-space constraints are not remapped to
                // patch coordinates (the main seam stage honors them).
                constraints: None,
            };
            let finder: Box<dyn aurastitch_core::seam::SeamFinder> = match seam_mode {
                aurastitch_core::final_render_quality::SeamMode::GraphCut => {
                    Box::new(aurastitch_core::seam::optimum::OptimumSeamFinder)
                }
                _ => Box::new(aurastitch_core::seam::simple::SimpleSeamFinder),
            };
            seam_for_patch = Some(finder.compute_seam(&seam_ctx)?);
        }

        // Apply overlays on top of the single-source view.
        let mut img = image::DynamicImage::ImageRgba8(img);
        if overlays.seam_overlay_enabled {
            if let Some(seam) = seam_for_patch.as_ref() {
                let mode = match overlays.seam_overlay_mode.as_str() {
                    "regions" => aurastitch_core::seam::utils::SeamOverlayMode::Regions,
                    _ => aurastitch_core::seam::utils::SeamOverlayMode::Lines,
                };
                aurastitch_core::seam::utils::draw_seam_overlay(&mut img, seam, mode);
            }
        }

        let mut rgba = img.to_rgba8();
        if overlays.exposure_overlay_enabled {
            if let Some(seam) = seam_for_patch.as_ref() {
                let mode = overlays.exposure_overlay_mode.trim().to_ascii_lowercase();
                let ov = match mode.as_str() {
                    "rgb" | "gain_rgb" => {
                        aurastitch_core::render::diagnostic_overlays::exposure_gain_rgb_overlay_rgba8(
                            seam,
                            &artifacts.exposure,
                            2.0,
                        )
                    }
                    _ => aurastitch_core::render::diagnostic_overlays::exposure_ev_overlay_rgba8(
                        seam,
                        &artifacts.exposure,
                        2.0,
                    ),
                };
                aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                    rgba.as_mut(),
                    &ov,
                );
            }
        }
        if overlays.ghost_overlay_enabled {
            if let Some(bias) = artifacts.deghost.as_ref() {
                let ov = ghost_prob_overlay_rgba8_remap(
                    bias,
                    &artifacts.project.editor,
                    &editor_for_patch,
                );
                aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                    rgba.as_mut(),
                    &ov,
                );
            }
        }
        if overlays.cost_overlay_enabled {
            let ov = aurastitch_core::render::diagnostic_overlays::sobel_cost_overlay_rgba8(&rgba);
            aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                rgba.as_mut(),
                &ov,
            );
        }

        let png = encode_png_rgba8(&rgba)?;

        Ok(DetailViewResult {
            png,
            width: img.width(),
            height: img.height(),
            visible_source_ids,
            selected_source_id: Some(source_id),
        })
    }

    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    pub fn render_detail_view_stitched_png(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        u: f64,
        v: f64,
        mode: aurastitch_project::DetailViewerModeV1,
        zoom: f32,
        patch_w: u32,
        patch_h: u32,
    ) -> anyhow::Result<DetailViewResult> {
        let artifacts = self.compute_final_artifacts(project_path, project, ba_backend)?;
        let (out_w, out_h) = artifacts.project.editor.output_size();
        let out_w = out_w.max(1);
        let out_h = out_h.max(1);
        let u = u.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        let x_out = if out_w <= 1 {
            0.0
        } else {
            u * ((out_w - 1) as f64)
        };
        let y_out = if out_h <= 1 {
            0.0
        } else {
            v * ((out_h - 1) as f64)
        };

        let focus_dir = aurastitch_core::render::world_direction_for_editor_output_f64(
            &artifacts.project.editor,
            x_out,
            y_out,
        );

        let plane_axis = artifacts
            .project
            .optimize
            .as_ref()
            .map(|o| o.viewpoint_plane_axis.as_str())
            .unwrap_or("z");

        let visible_source_ids =
            visible_sources_for_world_dir(&artifacts, focus_dir, None, plane_axis);

        let patch_w = patch_w.max(1);
        let patch_h = patch_h.max(1);
        let zoom = (zoom as f64).clamp(1.0, 64.0);
        let editor_for_patch = match mode {
            aurastitch_project::DetailViewerModeV1::Perspective => {
                let (yaw, pitch) =
                    aurastitch_core::panorama::yaw_pitch_deg_for_world_dir(focus_dir);
                let hfov = (90.0 / zoom).clamp(5.0, 140.0);
                aurastitch_core::panorama::EditorState {
                    global_yaw_deg: yaw,
                    global_pitch_deg: pitch,
                    global_roll_deg: artifacts.project.editor.global_roll_deg,
                    projection: aurastitch_core::types::Projection::Rectilinear,
                    projection_settings: Default::default(),
                    crop_rect: None,
                    view_offset_u: 0.0,
                    view_offset_v: 0.0,
                    output_width: patch_w,
                    output_height: patch_h,
                    rectilinear_hfov_deg: Some(hfov),
                }
            }
            aurastitch_project::DetailViewerModeV1::Zoom => {
                let mut editor = artifacts.project.editor.clone();
                let (base_w, base_h) = editor.base_size();
                let new_base_w = ((base_w as f64) * zoom).round().clamp(1.0, 16384.0) as u32;
                let new_base_h = ((base_h as f64) * zoom).round().clamp(1.0, 16384.0) as u32;

                let (off_x, off_y) = editor.crop_offset();
                let x_base = x_out + (off_x as f64);
                let y_base = y_out + (off_y as f64);
                let nx = if base_w <= 1 {
                    0.0
                } else {
                    (x_base / ((base_w - 1) as f64)).clamp(0.0, 1.0)
                };
                let ny = if base_h <= 1 {
                    0.0
                } else {
                    (y_base / ((base_h - 1) as f64)).clamp(0.0, 1.0)
                };
                let x_new = if new_base_w <= 1 {
                    0.0
                } else {
                    nx * ((new_base_w - 1) as f64)
                };
                let y_new = if new_base_h <= 1 {
                    0.0
                } else {
                    ny * ((new_base_h - 1) as f64)
                };

                editor.output_width = new_base_w;
                editor.output_height = new_base_h;
                let cx = x_new.round().clamp(0.0, (new_base_w - 1) as f64) as u32;
                let cy = y_new.round().clamp(0.0, (new_base_h - 1) as f64) as u32;
                editor.crop_rect = Some(center_crop_rect(
                    cx, cy, patch_w, patch_h, new_base_w, new_base_h,
                ));
                editor
            }
        };

        let mut out_mem = aurastitch_core::render::InMemoryTiledOutput::default();

        let (blend, multiband_levels) = match artifacts.project.photometric.blend.as_str() {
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
                artifacts.project.photometric.multiband_levels,
            ),
        };
        let blend = automatic_blend_mode(
            &artifacts.project,
            blend,
            &artifacts.exposure,
            artifacts.deghost.as_ref(),
        );
        let color_policy = aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            {
                let ldr_req = artifacts.project.output.requested_ldr_profile();
                aurastitch_core::color::resolve_output_profile(
                    &ldr_req,
                    "png",
                    aurastitch_core::color::OutputPixelKind::Ldr,
                )
                .resolved
            }
            .as_str(),
            artifacts.project.output.input_assume.as_str(),
        );
        let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
        let exposure_fusion = aurastitch_core::photometric::high_dr::exposure_fusion_effective(
            artifacts.project.photometric.exposure_fusion,
            artifacts.project.photometric.exposure_fusion_auto,
            &artifacts.images,
        );
        let view_transform = view_transform_from_project(
            project_dir,
            &artifacts.project,
            color_policy.output,
            &artifacts.images,
            &artifacts.exposure.gains,
            &artifacts.sensor_clipping,
            blend,
            exposure_fusion,
        );
        let seam_enable = aurastitch_core::final_render_quality::seam_enabled_from_str(
            artifacts.project.photometric.zero_overlap,
            blend,
            &artifacts.project.photometric.seam,
        );
        let seam_mode = match artifacts.project.photometric.seam_mode.as_str() {
            "graphcut" => aurastitch_core::final_render_quality::SeamMode::GraphCut,
            _ => aurastitch_core::final_render_quality::SeamMode::Simple,
        };
        let mask_behavior = match artifacts.project.photometric.mask_behavior.as_str() {
            "seam_only" => aurastitch_core::final_render_quality::MaskBehavior::SeamOnly,
            _ => aurastitch_core::final_render_quality::MaskBehavior::Transparent,
        };

        let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
        let mut patches = artifacts.project.patches.clone();
        resolve_external_patch_assets(project_dir, &mut patches);

        let quality_params = aurastitch_core::final_render_quality::QualityRenderParams {
            render_threads:
                aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            editor: editor_for_patch.clone(),
            masks: artifacts.masks.clone(),
            mask_behavior,
            tile_size: self.preview_render_tile_size.max(1),
            gpu: self.gpu_enabled,
            gpu_device_id: self.resolved_gpu_device_id(),
            vram_cap_bytes: self.gpu_vram_budget_bytes,
            seam: seam_enable,
            seam_mode,
            seam_align: artifacts.project.photometric.seam_align,
            seam_level: artifacts.project.photometric.seam_level,
            seam_params: aurastitch_core::seam::SeamParams {
                priority_weight: artifacts.project.photometric.seam_priority_weight,
                smoothness_weight: artifacts.project.photometric.seam_smoothness_weight,
                levels: artifacts.project.photometric.seam_levels,
                mincut_band: artifacts.project.photometric.seam_mincut_band,
                precision_log2: artifacts.project.photometric.seam_precision,
                init: artifacts.project.photometric.seam_init,
                mask_seam_only: artifacts.project.photometric.mask_behavior == "seam_only",
            },
            priorities: Some(
                artifacts
                    .project
                    .images
                    .iter()
                    .map(|i| i.priority)
                    .collect(),
            ),
            // per-image Blend Priority: only the crossfade
            // (seam finding off) consults it.
            blend_priorities: Some(
                artifacts
                    .project
                    .images
                    .iter()
                    .map(|i| i.blend_priority)
                    .collect::<Vec<_>>(),
            ),
            blend,
            multiband_levels,
            feather_radius: artifacts.project.photometric.feather_radius,
            exposure_fusion,
            exposure_fusion_sigma: artifacts.project.photometric.exposure_fusion_sigma,
            exposure_fusion_algorithm: artifacts.project.photometric.exposure_fusion_algorithm,
            exposure_fusion_single: artifacts.project.fusion_single_effective(),
            zero_overlap: artifacts.project.photometric.zero_overlap,
            color_policy,
            view_transform,
            localwarp: artifacts.localwarp.clone(),
            hole_fill: hole_fill_from_project(&artifacts.project.photometric),
            vignetting: None,
            viewpoint_plane_axis: plane_axis.to_string(),
            parallax: artifacts.project.parallax.clone(),
            patches,
            tonemap: tonemap_from_project(&artifacts.project.photometric),
            tonemap_mode: tonemap_mode_from_project(&artifacts.project),
            // Detail-patch previews stay undithered (final-export-only option).
            dither: aurastitch_core::dither::DitherMode::Off,
        };

        // For detail view, we re-compute seams if needed, but optimally we should reuse global seams.
        // HOWEVER, global seams are at a different resolution.
        // For simplicity we re-compute seams for the detail patch if seam is enabled.

        let mut seam_for_patch = None;
        if seam_enable == aurastitch_core::final_render_quality::SeamEnable::On {
            let gains = motion_analysis_gains(
                &artifacts.project,
                &artifacts.exposure.gains,
                artifacts.deghost.is_some(),
            );
            let seam_ctx = SeamContext {
                images: &artifacts.images,
                cameras: &artifacts.cameras,
                editor: &editor_for_patch,
                viewpoint_plane_axis: plane_axis,
                parallax: Some(&artifacts.project.parallax),
                masks: &artifacts.masks,
                gains: &gains,
                priorities: quality_params.priorities.as_deref(),
                seam_params: Some(quality_params.seam_params),
                localwarp: artifacts.localwarp.as_ref(),
                deghost: artifacts.deghost.as_ref(),
                input_decode: quality_params.color_policy.input_decode,
                // Detail-view re-solve over a patch-cropped editor window;
                // constraints are not remapped to patch coordinates.
                constraints: None,
            };
            let finder: Box<dyn aurastitch_core::seam::SeamFinder> = match seam_mode {
                aurastitch_core::final_render_quality::SeamMode::GraphCut => {
                    Box::new(aurastitch_core::seam::optimum::OptimumSeamFinder)
                }
                _ => Box::new(aurastitch_core::seam::simple::SimpleSeamFinder),
            };
            seam_for_patch = Some(finder.compute_seam(&seam_ctx)?);
        }

        aurastitch_core::final_render_quality::render_quality_to_output(
            &artifacts.images,
            &artifacts.cameras,
            &editor_for_patch,
            &artifacts.masks,
            &quality_params,
            &mut out_mem,
            Some(&artifacts.exposure),
            seam_for_patch.as_ref(),
            None,
        )?;

        let rgba = out_mem
            .into_image_rgba8()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut img = image::DynamicImage::ImageRgba8(rgba);

        // Apply seam overlay to the stitched detail view if enabled.
        if artifacts.project.editor_ui.overlays.seam_overlay_enabled {
            if let Some(seam) = &seam_for_patch {
                let mode = match artifacts
                    .project
                    .editor_ui
                    .overlays
                    .seam_overlay_mode
                    .as_str()
                {
                    "regions" => aurastitch_core::seam::utils::SeamOverlayMode::Regions,
                    _ => aurastitch_core::seam::utils::SeamOverlayMode::Lines,
                };
                aurastitch_core::seam::utils::draw_seam_overlay(&mut img, seam, mode);
            }
        }

        // Additional diagnostic overlays (do not affect render outputs).
        let mut rgba = img.to_rgba8();
        if artifacts
            .project
            .editor_ui
            .overlays
            .exposure_overlay_enabled
        {
            if let Some(seam) = &seam_for_patch {
                let mode = artifacts
                    .project
                    .editor_ui
                    .overlays
                    .exposure_overlay_mode
                    .trim()
                    .to_ascii_lowercase();
                let ov = match mode.as_str() {
                    "rgb" | "gain_rgb" => {
                        aurastitch_core::render::diagnostic_overlays::exposure_gain_rgb_overlay_rgba8(
                            seam,
                            &artifacts.exposure,
                            2.0,
                        )
                    }
                    _ => aurastitch_core::render::diagnostic_overlays::exposure_ev_overlay_rgba8(
                        seam,
                        &artifacts.exposure,
                        2.0,
                    ),
                };
                aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                    rgba.as_mut(),
                    &ov,
                );
            }
        }
        if artifacts.project.editor_ui.overlays.ghost_overlay_enabled {
            if let Some(bias) = artifacts.deghost.as_ref() {
                let ov = ghost_prob_overlay_rgba8_remap(
                    bias,
                    &artifacts.project.editor,
                    &editor_for_patch,
                );
                aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                    rgba.as_mut(),
                    &ov,
                );
            }
        }
        if artifacts.project.editor_ui.overlays.cost_overlay_enabled {
            let ov = aurastitch_core::render::diagnostic_overlays::sobel_cost_overlay_rgba8(&rgba);
            aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                rgba.as_mut(),
                &ov,
            );
        }

        if artifacts
            .project
            .editor_ui
            .overlays
            .parallax_overlay_enabled
        {
            let mode = artifacts
                .project
                .editor_ui
                .overlays
                .parallax_overlay_mode
                .trim()
                .to_ascii_lowercase();

            if artifacts.project.parallax.enabled() {
                if mode.as_str() == "stress" {
                    // Stress overlay is derived from localwarp displacement variance.
                    // For the detail viewer we approximate by sampling a low-res stress field in the
                    // *base* output space (spherical only) and remapping via yaw/pitch.
                    if artifacts.project.editor.projection == aurastitch_core::Projection::Spherical
                    {
                        let (base_w, base_h) = artifacts.project.editor.output_size();
                        if let Some((sw, sh, field)) =
                            aurastitch_core::parallax::estimate_parallax_stress_from_localwarp(
                                artifacts.localwarp.as_ref(),
                                base_w,
                                base_h,
                                0.125,
                            )
                        {
                            let (pw, ph) = editor_for_patch.output_size();
                            let mut ov = vec![0u8; (pw as usize) * (ph as usize) * 4];
                            // Find max for normalization.
                            let mut max_s = 1e-6f32;
                            for &v in &field {
                                if v.is_finite() {
                                    max_s = max_s.max(v);
                                }
                            }
                            let inv = 1.0 / max_s.max(1e-6);

                            for y in 0..ph {
                                for x in 0..pw {
                                    let wd = aurastitch_core::render::world_direction_for_editor_output_f64(
                                        &editor_for_patch,
                                        (x as f64) + 0.5,
                                        (y as f64) + 0.5,
                                    );
                                    let (yaw_deg, pitch_deg) =
                                        aurastitch_core::panorama::yaw_pitch_deg_for_world_dir(wd);
                                    let u = (yaw_deg / 360.0 + 0.5).rem_euclid(1.0);
                                    let v = (0.5 - pitch_deg / 180.0).clamp(0.0, 1.0);
                                    let fx = (u * (sw as f64)).clamp(0.0, (sw as f64) - 1e-9);
                                    let fy = (v * (sh as f64)).clamp(0.0, (sh as f64) - 1e-9);
                                    let ix = fx.floor().clamp(0.0, (sw - 1) as f64) as u32;
                                    let iy = fy.floor().clamp(0.0, (sh - 1) as f64) as u32;
                                    let si = (iy as usize) * (sw as usize) + (ix as usize);
                                    let s = field.get(si).copied().unwrap_or(0.0);
                                    if !s.is_finite() || s <= 0.0 {
                                        continue;
                                    }
                                    let t = (s * inv).clamp(0.0, 1.0);
                                    let a = (t * 220.0).round().clamp(0.0, 255.0) as u8;
                                    if a == 0 {
                                        continue;
                                    }
                                    let bi = ((y as usize) * (pw as usize) + (x as usize)) * 4;
                                    ov[bi] = 255;
                                    ov[bi + 1] =
                                        ((1.0 - t) * 255.0).round().clamp(0.0, 255.0) as u8;
                                    ov[bi + 2] = 0;
                                    ov[bi + 3] = a;
                                }
                            }

                            aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                                rgba.as_mut(),
                                &ov,
                            );
                        }
                    }
                } else {
                    // Axis / confidence overlay (requires depth hints only in auto mode).
                    let default_axis =
                        aurastitch_core::parallax::PlaneAxis::from_axis_str(plane_axis);
                    let depth_hints = if artifacts.project.parallax.mode_is_auto()
                        && artifacts.project.parallax.depth_hints.enabled
                    {
                        aurastitch_core::parallax::estimate_depth_hint_axis_map(
                            &artifacts.images,
                            &artifacts.cameras,
                            &editor_for_patch,
                            &artifacts.masks,
                            &artifacts.exposure.gains,
                            &artifacts.project.parallax.depth_hints,
                            quality_params.color_policy.input_decode,
                        )
                    } else {
                        None
                    };

                    let ov = aurastitch_core::render::diagnostic_overlays::parallax_overlay_rgba8(
                        &editor_for_patch,
                        &artifacts.project.parallax,
                        default_axis,
                        depth_hints.as_ref(),
                        mode.as_str(),
                    );
                    aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                        rgba.as_mut(),
                        &ov,
                    );
                }
            }
        }

        let png = encode_png_rgba8(&rgba)?;

        Ok(DetailViewResult {
            png,
            width: img.width(),
            height: img.height(),
            visible_source_ids,
            selected_source_id: None, // It's stitched.
        })
    }
}
