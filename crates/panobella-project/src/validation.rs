//! Checks a project must pass before it is used or saved.

use anyhow::Context as _;

use crate::PanobellaProjectV1;

impl PanobellaProjectV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!(
                "unsupported project version {} (this build supports v1; downgrades are not supported)",
                self.version
            );
        }
        for (idx, img) in self.images.iter().enumerate() {
            let expected = idx as u32;
            if img.id != expected {
                anyhow::bail!(
                    "project images must be ordered with id == index; at index {idx} found id={} expected {expected}",
                    img.id
                );
            }
            if let Some(override_value) = img.camera_metadata_override.as_ref() {
                override_value
                    .validate_basic(&format!("images[{idx}].camera_metadata_override"))?;
            }
            // Blend Priority (`blendpriority`): the IPC/UI edit
            // surface accepts 0..=10000 (neutral 100; keeps the crossfade
            // share factor blend_priority/100 finite and bounded), so a
            // hand-edited project outside that range is rejected here for the
            // same contract. The field is schema-new, so no legacy project can
            // carry a value.
            if img.blend_priority > 10000 {
                anyhow::bail!(
                    "images[{idx}].blend_priority must be within 0..=10000 (neutral 100), got {}",
                    img.blend_priority
                );
            }
        }

        for (group_id, override_value) in &self.lens_group_camera_overrides {
            if group_id.trim().is_empty() {
                anyhow::bail!("lens_group_camera_overrides contains an empty lens group id key");
            }
            override_value.validate_basic(&format!("lens_group_camera_overrides[{group_id}]"))?;
        }

        if let Some(ref_id) = self.planar.reference_image_id {
            if (ref_id as usize) >= self.images.len() {
                anyhow::bail!(
                    "planar.reference_image_id references unknown image id {ref_id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
        }
        for id in self.masks.keys() {
            if (*id as usize) >= self.images.len() {
                if self.images.is_empty() {
                    anyhow::bail!("mask references unknown image id {id}; project has no images");
                }
                anyhow::bail!(
                    "mask references unknown image id {id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
        }

        // Sequence settings.
        if let Some(seq) = self.sequence.as_ref() {
            if seq.enabled {
                if let Some(lock) = seq.alignment_lock.as_ref() {
                    if lock.version != 1 {
                        anyhow::bail!(
                            "unsupported sequence alignment lock version {}",
                            lock.version
                        );
                    }
                    if !lock.cameras.is_empty() && lock.cameras.len() != self.images.len() {
                        anyhow::bail!(
                            "sequence alignment lock camera count mismatch: lock={} project={}",
                            lock.cameras.len(),
                            self.images.len()
                        );
                    }
                    for &(a, b) in &lock.connected_pairs {
                        if (a as usize) >= self.images.len() || (b as usize) >= self.images.len() {
                            anyhow::bail!(
                                "sequence alignment lock connected_pairs references out-of-range image indices ({a}, {b}); valid range is 0..{}",
                                self.images.len().saturating_sub(1)
                            );
                        }
                    }
                }
            }
        }

        // Control point assistant settings.
        for (&id, rects) in &self.control_point_assistant.exclusion_rects {
            if (id as usize) >= self.images.len() {
                anyhow::bail!(
                    "control_point_assistant.exclusion_rects references unknown image id {id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
            for (idx, r) in rects.iter().enumerate() {
                if r.w == 0 || r.h == 0 {
                    anyhow::bail!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] has zero w/h"
                    );
                }
                let _ = r.x.checked_add(r.w).ok_or_else(|| {
                    anyhow::anyhow!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] x+w overflows u32"
                    )
                })?;
                let _ = r.y.checked_add(r.h).ok_or_else(|| {
                    anyhow::anyhow!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] y+h overflows u32"
                    )
                })?;
            }
        }
        match self
            .control_point_assistant
            .sensitivity_preset
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "default" | "dark_low_texture" => {}
            other => anyhow::bail!(
                "unsupported control_point_assistant.sensitivity_preset='{other}' (expected default|dark_low_texture)"
            ),
        }
        if let Some(plugin_id) = self.control_point_assistant.generator_plugin.as_deref() {
            let plugin_id = plugin_id.trim();
            if plugin_id.is_empty() {
                anyhow::bail!(
                    "control_point_assistant.generator_plugin must not be empty when set"
                );
            }
            if !plugin_id.starts_with("cpgen:") {
                anyhow::bail!(
                    "unsupported control_point_assistant.generator_plugin='{plugin_id}' (expected cpgen:* plugin id)"
                );
            }
        }
        for (&id, placement) in &self.metadata_placement.images {
            if (id as usize) >= self.images.len() {
                anyhow::bail!(
                    "metadata_placement.images references unknown image id {id}; valid range is 0..{}",
                    self.images.len()
                );
            }
            if let Some(prior) = placement.prior.as_ref() {
                if prior.image_idx != id {
                    anyhow::bail!(
                        "metadata_placement.images[{id}].prior.image_idx={} must match the map key",
                        prior.image_idx
                    );
                }
            }
        }

        // Per-image viewpoint modes: keys are
        // image ids, same contract as masks/metadata_placement.images.
        if let Some(modes) = self
            .optimize
            .as_ref()
            .and_then(|o| o.viewpoint_modes.as_ref())
        {
            for &id in modes.keys() {
                if (id as usize) >= self.images.len() {
                    anyhow::bail!(
                        "optimize.viewpoint_modes references unknown image id {id}; valid range is 0..{}",
                        self.images.len()
                    );
                }
            }
        }

        for patch in &self.patches {
            match &patch.source {
                panobella_core::patch::PatchSource::Image { image_id, .. } => {
                    if (*image_id as usize) >= self.images.len() {
                        anyhow::bail!(
                            "patch '{}' references unknown image id {}; valid range is 0..{}",
                            patch.id,
                            image_id,
                            self.images.len().saturating_sub(1)
                        );
                    }
                }
                panobella_core::patch::PatchSource::Clone { .. } => {}
                panobella_core::patch::PatchSource::ExternalLayer {
                    rgb_path,
                    alpha_path,
                    encoding,
                    scale_num,
                    scale_den,
                    ..
                } => {
                    if rgb_path.as_os_str().is_empty() {
                        anyhow::bail!(
                            "patch '{}' external_layer.rgb_path must be non-empty",
                            patch.id
                        );
                    }
                    if let Some(ap) = alpha_path.as_ref() {
                        if ap.as_os_str().is_empty() {
                            anyhow::bail!(
                                "patch '{}' external_layer.alpha_path must be non-empty when present",
                                patch.id
                            );
                        }
                    }
                    if *scale_num == 0 || *scale_den == 0 {
                        anyhow::bail!(
                            "patch '{}' external_layer.scale_num/scale_den must be non-zero",
                            patch.id
                        );
                    }
                    match encoding.to_ascii_lowercase().as_str() {
                        "srgb" | "linear" => {}
                        other => anyhow::bail!(
                            "patch '{}' external_layer.encoding must be srgb|linear (got '{other}')",
                            patch.id
                        ),
                    }
                }
            }
        }

        if let Some(rig) = self.rig.as_ref() {
            rig.validate_basic(self.images.len())?;
        }

        if let Some(stereo) = self.stereo.as_ref() {
            stereo.validate_basic(self)?;
        }
        if self.editor.output_width == 0 {
            anyhow::bail!("editor output_width must be non-zero");
        }
        if self.editor.output_height == 0 {
            anyhow::bail!("editor output_height must be non-zero");
        }
        // Keep hand-edited / UI-written projects inside the range the CLI
        // advertises and the solvers support.
        if let Some(levels) = self.photometric.multiband_levels {
            if levels == 0 || levels > 8 {
                anyhow::bail!("photometric.multiband_levels must be within 1..=8, got {levels}");
            }
        }
        if self.photometric.seam_levels > 16 {
            anyhow::bail!(
                "photometric.seam_levels must be within 0..=16, got {}",
                self.photometric.seam_levels
            );
        }
        if self.photometric.seam_mincut_band > 256 {
            anyhow::bail!(
                "photometric.seam_mincut_band must be within 0..=256, got {}",
                self.photometric.seam_mincut_band
            );
        }
        // The value is a
        // NEGATIVE log2 downscale of the seam solve. Positive values are
        // meaningless here and rejected.
        if self.photometric.seam_precision > 0 {
            anyhow::bail!(
                "photometric.seam_precision must be <= 0 (negative log2 downscale of the seam solve, 0 = full resolution), got {}",
                self.photometric.seam_precision
            );
        }
        // Exposure-fusion sigma (slider 0..=1): zero would degenerate the
        // well-exposedness Gaussian (divide by zero), negatives are
        // meaningless, >1 leaves the slider range.
        if self.photometric.exposure_fusion_sigma <= 0.0
            || self.photometric.exposure_fusion_sigma > 1.0
        {
            anyhow::bail!(
                "photometric.exposure_fusion_sigma must be within 0 < sigma <= 1, got {}",
                self.photometric.exposure_fusion_sigma
            );
        }
        // Seam weights feed multiplicative cost factors: the min-cut edge
        // capacities (`base.lambda * smoothness_weight`, `(delta+0.01) *
        // smoothness_weight`) and the ICM cost mix are proportional to
        // them, so a negative value turns every capacity negative (the
        // graph cut silently degenerates in release and debug_assert!s in
        // debug) and rewards boundaries instead of penalizing them. Zero is
        // meaningful (disables the respective term); negatives are not.
        if self.photometric.seam_smoothness_weight < 0.0 {
            anyhow::bail!(
                "photometric.seam_smoothness_weight must be >= 0, got {}",
                self.photometric.seam_smoothness_weight
            );
        }
        if self.photometric.seam_priority_weight < 0.0 {
            anyhow::bail!(
                "photometric.seam_priority_weight must be >= 0, got {}",
                self.photometric.seam_priority_weight
            );
        }
        // Fusion-single is a fusion MODIFIER, not an independent blend mode:
        // without explicit exposure fusion it has nothing to modify. Explicit
        // `exposure_fusion = true` is required; auto-fusion
        // (`exposure_fusion_auto`, ADR-0012) alone does not activate it.
        if self.photometric.exposure_fusion_single && !self.photometric.exposure_fusion {
            anyhow::bail!(
                "photometric.exposure_fusion_single requires photometric.exposure_fusion = true \
                 (it modifies exposure fusion, it does not enable it)"
            );
        }
        if self.editor_ui.overlays.grid_density == 0 {
            anyhow::bail!("editor_ui.overlays.grid_density must be non-zero");
        }
        if !self.editor_ui.detail_viewer.zoom.is_finite()
            || self.editor_ui.detail_viewer.zoom <= 0.0
        {
            anyhow::bail!("editor_ui.detail_viewer.zoom must be finite and > 0");
        }

        self.editor_ui
            .annotations
            .validate_basic()
            .with_context(|| "invalid editor_ui.annotations".to_string())?;

        self.parallax
            .validate_basic()
            .map_err(|e| anyhow::anyhow!("invalid parallax settings: {e}"))?;

        match self.output.format.as_str() {
            "png" | "png16" | "jpg" | "jpeg" | "tiff16" | "tiff16f" | "tiff32f" | "exr" | "dng"
            | "jxl" | "jxl16" | "jp2" | "psd" | "psd16" | "psb" | "psb16" => {}
            other => anyhow::bail!("unsupported output.format={other}"),
        }

        // Blend planes are not available for DNG output. Rejected here so
        // project load/save, `validate`, batch, and the desktop flows all
        // surface the same clear error before any render starts.
        if self.output.blend_planes && self.output.format.eq_ignore_ascii_case("dng") {
            anyhow::bail!(
                "output.blend_planes is not available for DNG output; \
                 use a TIFF-family output format instead"
            );
        }

        // HDR planes + merge-using: the HDR flag selects the float format of
        // the SAME `<stem>_exposure_<n>.tif` files, so the two flags are mutually
        // exclusive; the DNG gate is shared with the LDR flag; and the
        // merge-using selector is only meaningful when the HDR planes it
        // consumes are enabled and no bracket pre-merge is configured (the two
        // HDR arms are opposites: merge-then-blend collapses brackets into one
        // image per level before planes could ever form).
        if self.output.hdr_blend_planes && self.output.format.eq_ignore_ascii_case("dng") {
            anyhow::bail!(
                "output.hdr_blend_planes is not available for DNG output; \
                 use a TIFF-family output format instead"
            );
        }
        if self.output.blend_planes && self.output.hdr_blend_planes {
            anyhow::bail!(
                "output.blend_planes and output.hdr_blend_planes are mutually exclusive: \
                 they name the same <stem>_exposure_<n>.tif files in two formats; pick one"
            );
        }
        if self.photometric.hdr_merge_using.is_some() {
            if !self.output.hdr_blend_planes {
                anyhow::bail!(
                    "photometric.hdr_merge_using requires output.hdr_blend_planes: \
                     there are no HDR blend planes to merge"
                );
            }
            if self.photometric.hdr_workflow != panobella_core::hdr::HdrWorkflow::None {
                anyhow::bail!(
                    "photometric.hdr_merge_using (blend-then-merge) conflicts with \
                     photometric.hdr_workflow={:?} (merge-then-blend): the brackets would be \
                     merged into single images before blend planes could form",
                    self.photometric.hdr_workflow
                );
            }
        }

        // Output color settings. These fields are optional for migration/backwards-compat.
        if let Some(p) = self.output.ldr_profile.as_deref() {
            let p = p.trim().to_ascii_lowercase().replace('-', "_");
            if !panobella_core::color::supported_output_profiles()
                .iter()
                .any(|&x| x == p)
            {
                anyhow::bail!("unsupported output.ldr_profile={}", p);
            }
        }
        if let Some(p) = self.output.hdr_profile.as_deref() {
            let p = p.trim().to_ascii_lowercase().replace('-', "_");
            if !panobella_core::color::supported_output_profiles()
                .iter()
                .any(|&x| x == p)
            {
                anyhow::bail!("unsupported output.hdr_profile={}", p);
            }
            if p != "auto"
                && p != "linear"
                && p != "linear_display_p3"
                && p != "linear_rec2020"
                && p != "aces_cg"
                && p != "aces2065_1"
            {
                anyhow::bail!(
                    "output.hdr_profile={} must be auto or a linear profile (linear|linear_display_p3|linear_rec2020|aces_cg|aces2065_1)",
                    p
                );
            }
        }

        match self.output.colorspace.as_str() {
            "srgb" | "linear" => {}
            other => anyhow::bail!("unsupported output.colorspace={other}"),
        }
        match self.output.input_assume.as_str() {
            "srgb" | "linear" => {}
            other => anyhow::bail!("unsupported output.input_assume={other}"),
        }

        if let Some(gps) = self.metadata.gps.as_ref() {
            if !gps.lat_deg.is_finite() || gps.lat_deg < -90.0 || gps.lat_deg > 90.0 {
                anyhow::bail!("metadata.gps.lat_deg must be finite and within [-90,90]");
            }
            if !gps.lon_deg.is_finite() || gps.lon_deg < -180.0 || gps.lon_deg > 180.0 {
                anyhow::bail!("metadata.gps.lon_deg must be finite and within [-180,180]");
            }
            if let Some(alt) = gps.alt_m {
                if !alt.is_finite() {
                    anyhow::bail!("metadata.gps.alt_m must be finite");
                }
            }
        }
        for (name, v) in [
            ("heading_deg", self.metadata.heading_deg),
            ("pitch_deg", self.metadata.pitch_deg),
            ("roll_deg", self.metadata.roll_deg),
        ] {
            if let Some(x) = v {
                if !x.is_finite() {
                    anyhow::bail!("metadata.{name} must be finite");
                }
            }
        }
        match self.photometric.seam_mode.as_str() {
            // Built-in/UX aliases.
            "simple" | "graphcut" => {}
            // Plugin IDs: allow explicit seam plugin identifiers.
            other if other.trim().starts_with("seam:") => {}
            other => anyhow::bail!("unsupported photometric.seam_mode={other}"),
        }
        match self.photometric.blend.as_str() {
            // "linear" is a legacy alias for feather blending.
            "feather" | "linear" | "multiband" => {}
            // Opt-in gradient-domain seam corrector (in-memory RGBA8 render
            // path only).
            "gradient" => {}
            // Plugin blend adapters.
            other if other.trim().starts_with("blend:") => {}
            other => anyhow::bail!("unsupported photometric.blend={other}"),
        }
        match self.photometric.mask_behavior.as_str() {
            "transparent" | "seam_only" => {}
            other => anyhow::bail!("unsupported photometric.mask_behavior={other}"),
        }
        match self.photometric.localwarp.as_str() {
            "off" | "mesh" => {}
            other => anyhow::bail!("unsupported photometric.localwarp={other}"),
        }
        match self.photometric.flow_algo.as_str() {
            "block" | "block-v1" => {}
            other => anyhow::bail!("unsupported photometric.flow_algo={other}"),
        }
        match self.photometric.deghost.as_str() {
            "off" | "on" | "auto" => {}
            other => anyhow::bail!("unsupported photometric.deghost={other}"),
        }
        match self.photometric.deghost_preset.as_str() {
            "custom" | "crowds" | "foliage" | "waves" => {}
            other => anyhow::bail!("unsupported photometric.deghost_preset={other}"),
        }
        match self.photometric.deghost_mode.as_str() {
            "soft" | "hard" => {}
            other => anyhow::bail!("unsupported photometric.deghost_mode={other}"),
        }
        match self.photometric.hole_fill.as_str() {
            "off" | "diffuse" => {}
            other => anyhow::bail!("unsupported photometric.hole_fill={other}"),
        }

        crate::lens_profiles::validate_profile_set(&self.lens_profiles)?;
        for (gid, b) in &self.lens_profile_bindings {
            if gid.trim().is_empty() {
                anyhow::bail!("lens_profile_bindings contains empty lens group id key");
            }
            if b.profile_id.trim().is_empty() {
                anyhow::bail!("lens_profile_bindings[{gid}] profile_id must be non-empty");
            }
        }
        for (gid, decision) in &self.lens_db_decisions {
            if gid.trim().is_empty() {
                anyhow::bail!("lens_db_decisions contains empty lens group id key");
            }
            decision.validate_basic(&format!("lens_db_decisions[{gid}]"))?;
        }

        let mut seen_curve_ids = std::collections::BTreeSet::new();
        let mut seen_camera_model_keys = std::collections::BTreeSet::new();
        for curve in &self.response_curves {
            curve.validate_basic()?;
            if !seen_curve_ids.insert(curve.id.clone()) {
                anyhow::bail!("duplicate response curve id '{}'", curve.id);
            }
            if let Some(camera_model_key) = curve.camera_model_key.as_ref() {
                if !seen_camera_model_keys.insert(camera_model_key.clone()) {
                    anyhow::bail!(
                        "duplicate response curve camera_model_key '{}' (v1 supports one curve per camera model)",
                        camera_model_key
                    );
                }
            }
        }
        for (lens_group_id, selection) in &self.lens_group_response_curves {
            if lens_group_id.trim().is_empty() {
                anyhow::bail!("lens_group_response_curves contains an empty lens group id key");
            }
            if let Some(asset_id) = selection.explicit_asset_id() {
                if self.response_curve_by_id(asset_id).is_none() {
                    anyhow::bail!(
                        "lens_group_response_curves[{lens_group_id}] references unknown response curve '{asset_id}'"
                    );
                }
            }
        }
        for (&image_id, selection) in &self.image_response_curves {
            if (image_id as usize) >= self.images.len() {
                anyhow::bail!(
                    "image_response_curves references unknown image id {image_id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
            if let Some(asset_id) = selection.explicit_asset_id() {
                if self.response_curve_by_id(asset_id).is_none() {
                    anyhow::bail!(
                        "image_response_curves[{image_id}] references unknown response curve '{asset_id}'"
                    );
                }
            }
        }

        // Lens group rolling shutter guardrails.
        for g in &self.lens_groups {
            if g.id.trim().is_empty() {
                anyhow::bail!("lens group id must be non-empty");
            }
            if let Some(rs) = g.rolling_shutter {
                if !(rs.yaw_rad.is_finite() && rs.pitch_rad.is_finite() && rs.roll_rad.is_finite())
                {
                    anyhow::bail!(
                        "lens_groups[{}].rolling_shutter parameters must be finite",
                        g.id
                    );
                }
                let max = 0.5f64;
                if rs.yaw_rad.abs() > max || rs.pitch_rad.abs() > max || rs.roll_rad.abs() > max {
                    anyhow::bail!(
                        "lens_groups[{}].rolling_shutter parameters must be within +/-{max} rad",
                        g.id
                    );
                }
            }
        }

        if let Some(opt) = self.optimize.as_ref() {
            if let Some(rs) = opt.rolling_shutter_default {
                if !(rs.yaw_rad.is_finite() && rs.pitch_rad.is_finite() && rs.roll_rad.is_finite())
                {
                    anyhow::bail!("optimize.rolling_shutter_default parameters must be finite");
                }
                let max = 0.5f64;
                if rs.yaw_rad.abs() > max || rs.pitch_rad.abs() > max || rs.roll_rad.abs() > max {
                    anyhow::bail!(
                        "optimize.rolling_shutter_default parameters must be within +/-{max} rad"
                    );
                }
            }
        }
        Ok(())
    }
}
