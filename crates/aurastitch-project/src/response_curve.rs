//! Response curves: which one an image uses, and estimating one from a bracket.

use std::path::Path;

use anyhow::Context as _;

use crate::AuraProjectV1;

fn normalized_camera_model_key(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(make) = make.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(make.to_ascii_lowercase());
    }
    if let Some(model) = model.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(model.to_ascii_lowercase());
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("::"))
    }
}

impl AuraProjectV1 {
    pub fn response_curve_by_id(
        &self,
        id: &str,
    ) -> Option<&aurastitch_core::hdr::ResponseCurveAssetV1> {
        self.response_curves.iter().find(|curve| curve.id == id)
    }

    pub fn normalized_camera_model_key_for_image(&self, image_id: u32) -> Option<String> {
        let image = self.images.get(image_id as usize)?;
        normalized_camera_model_key(
            image
                .camera_metadata_override
                .as_ref()
                .and_then(|value| value.camera_make.as_deref())
                .or_else(|| {
                    image
                        .exif
                        .as_ref()
                        .and_then(|exif| exif.make_name.as_deref())
                })
                .or_else(|| {
                    image
                        .source_metadata
                        .as_ref()
                        .and_then(|exif| exif.make_name.as_deref())
                }),
            image
                .camera_metadata_override
                .as_ref()
                .and_then(|value| value.camera_model.as_deref())
                .or_else(|| {
                    image
                        .exif
                        .as_ref()
                        .and_then(|exif| exif.model_name.as_deref())
                })
                .or_else(|| {
                    image
                        .source_metadata
                        .as_ref()
                        .and_then(|exif| exif.model_name.as_deref())
                }),
        )
    }

    pub fn effective_response_curve_selection_for_image(
        &self,
        image_id: u32,
    ) -> aurastitch_core::hdr::ResponseCurveSelectionV1 {
        if let Some(selection) = self.image_response_curves.get(&image_id) {
            return selection.clone();
        }
        let lens_group_id = self
            .images
            .get(image_id as usize)
            .and_then(|image| image.lens_group_id.as_ref());
        if let Some(lens_group_id) = lens_group_id {
            if let Some(selection) = self.lens_group_response_curves.get(lens_group_id) {
                return selection.clone();
            }
        }
        aurastitch_core::hdr::ResponseCurveSelectionV1::Auto
    }

    pub fn effective_response_curve_asset_for_image(
        &self,
        image_id: u32,
    ) -> Option<&aurastitch_core::hdr::ResponseCurveAssetV1> {
        match self.effective_response_curve_selection_for_image(image_id) {
            aurastitch_core::hdr::ResponseCurveSelectionV1::Linear => None,
            aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit { asset_id } => {
                self.response_curve_by_id(&asset_id)
            }
            aurastitch_core::hdr::ResponseCurveSelectionV1::Auto => self
                .normalized_camera_model_key_for_image(image_id)
                .and_then(|camera_model_key| {
                    self.response_curves.iter().find(|curve| {
                        curve.camera_model_key.as_deref() == Some(camera_model_key.as_str())
                    })
                }),
        }
    }

    pub fn estimate_response_curve_for_bracket_id(
        &self,
        project_dir: &Path,
        bracket_id: &str,
        source_label: Option<&str>,
        tool_version: &str,
    ) -> anyhow::Result<aurastitch_core::hdr::ResponseCurveEstimateV1> {
        // Lookups are by position, like everywhere else in this file; the id
        // written in the project may be any number.
        let members: Vec<(u32, &crate::ProjectImageV1)> = (0..)
            .zip(&self.images)
            .filter(|(_, image)| image.bracket_id.as_deref() == Some(bracket_id))
            .collect();
        if members.len() < 2 {
            anyhow::bail!(
                "bracket '{}' needs at least 2 images to estimate a response curve",
                bracket_id
            );
        }

        let mut images = Vec::with_capacity(members.len());
        let mut exposure_values = Vec::with_capacity(members.len());
        for (_, image) in &members {
            let path = project_dir.join(&image.image.path);
            images.push(
                aurastitch_core::input_guard::open_image(&path)
                    .with_context(|| format!("open bracket image {}", path.display()))?,
            );
            exposure_values.push(image.exposure_value.unwrap_or(1.0));
        }

        let mut camera_model_key: Option<String> = None;
        for &(index, _) in &members {
            if let Some(key) = self.normalized_camera_model_key_for_image(index) {
                match camera_model_key.as_deref() {
                    None => camera_model_key = Some(key),
                    Some(existing) if existing == key => {}
                    Some(existing) => {
                        anyhow::bail!(
                            "bracket '{}' mixes camera models ('{}' vs '{}'); response-curve estimation requires a single camera model",
                            bracket_id,
                            existing,
                            key
                        );
                    }
                }
            }
        }
        let camera_model_key = camera_model_key.or_else(|| Some("unknown".to_string()));

        aurastitch_core::hdr::estimate_response_curve_from_bracketed_set(
            &images,
            &exposure_values,
            camera_model_key.as_deref(),
            source_label,
            tool_version,
        )
        .map_err(|err| anyhow::anyhow!(err.to_string()))
    }
}
