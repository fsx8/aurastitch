use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MetadataPlacementModeV1 {
    #[default]
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct MetadataPlacementImageV1 {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub prior: Option<aurastitch_core::alignment::MetadataPlacementPrior>,
    #[serde(default)]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MetadataPlacementSettingsV1 {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub already_positioned_mode: MetadataPlacementModeV1,
    #[serde(default)]
    pub detected_already_positioned: bool,
    #[serde(default)]
    pub detection_reason: Option<String>,
    /// Gravity-consistent auto-level opt-out ("level horizon"):
    /// when roll/pitch metadata priors exist for every image, the solved
    /// world is rotated so the average prior-derived horizon is level.
    /// Default on; set to `false` (or CLI `--no-auto-level`) to disable.
    #[serde(default = "default_true")]
    pub auto_level: bool,
    /// Let a fresh panorama solve estimate gravity from image lines
    /// when there is no usable orientation metadata. Off for older projects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub level_from_lines: bool,
    #[serde(default)]
    pub images: BTreeMap<u32, MetadataPlacementImageV1>,
}

impl Default for MetadataPlacementSettingsV1 {
    fn default() -> Self {
        Self {
            enabled: true,
            already_positioned_mode: MetadataPlacementModeV1::Auto,
            detected_already_positioned: false,
            detection_reason: None,
            auto_level: true,
            level_from_lines: false,
            images: BTreeMap::new(),
        }
    }
}

fn default_true() -> bool {
    true
}

impl MetadataPlacementSettingsV1 {
    pub fn effective_already_positioned(&self) -> bool {
        match self.already_positioned_mode {
            MetadataPlacementModeV1::Auto => self.detected_already_positioned,
            MetadataPlacementModeV1::On => true,
            MetadataPlacementModeV1::Off => false,
        }
    }
}

pub fn refresh_project_metadata_placement(
    project: &mut crate::AuraProjectV1,
    image_ids: Option<&[u32]>,
    force_rederive: bool,
) {
    let targets: Option<BTreeSet<u32>> = image_ids.map(|ids| ids.iter().copied().collect());
    let valid_ids: BTreeSet<u32> = project.images.iter().map(|image| image.id).collect();
    project
        .metadata_placement
        .images
        .retain(|image_id, _| valid_ids.contains(image_id));

    for image in &project.images {
        if targets.as_ref().is_some_and(|ids| !ids.contains(&image.id)) {
            continue;
        }

        let derived_prior = image
            .source_metadata
            .as_ref()
            .or(image.exif.as_ref())
            .and_then(|metadata| metadata.capture_pose.as_ref())
            .map(|pose| aurastitch_core::alignment::MetadataPlacementPrior {
                image_idx: image.id,
                yaw_deg: pose.yaw_deg,
                pitch_deg: pose.pitch_deg,
                roll_deg: pose.roll_deg,
                confidence: pose.confidence,
                source_kind: pose.source_kind,
                tags_used: pose.tags_used.clone(),
            });
        let derived_warning = image
            .source_metadata
            .as_ref()
            .or(image.exif.as_ref())
            .and_then(first_pose_warning);

        if let Some(existing) = project.metadata_placement.images.get_mut(&image.id) {
            if force_rederive || existing.prior.is_none() {
                existing.prior = derived_prior;
            }
            if force_rederive || existing.warning.is_none() {
                existing.warning = derived_warning;
            }
            continue;
        }

        if derived_prior.is_some() || derived_warning.is_some() {
            project.metadata_placement.images.insert(
                image.id,
                MetadataPlacementImageV1 {
                    enabled: true,
                    prior: derived_prior,
                    warning: derived_warning,
                },
            );
        }
    }

    let (detected_already_positioned, detection_reason) =
        detect_already_positioned(&project.metadata_placement.images);
    project.metadata_placement.detected_already_positioned = detected_already_positioned;
    project.metadata_placement.detection_reason = detection_reason;
}

pub fn build_alignment_metadata_placement_config(
    project: &crate::AuraProjectV1,
) -> Option<aurastitch_core::alignment::MetadataPlacementConfig> {
    if !project.metadata_placement.enabled {
        return None;
    }

    let priors: Vec<_> = project
        .metadata_placement
        .images
        .iter()
        .filter(|(_, image)| image.enabled)
        .filter_map(|(_, image)| image.prior.clone())
        .collect();
    if priors.is_empty() {
        return None;
    }

    Some(aurastitch_core::alignment::MetadataPlacementConfig {
        enabled: true,
        already_positioned: project.metadata_placement.effective_already_positioned(),
        priors,
        auto_level: project.metadata_placement.auto_level,
        ..Default::default()
    })
}

fn first_pose_warning(metadata: &aurastitch_core::exif::ExifSummary) -> Option<String> {
    metadata
        .issues
        .iter()
        .find(|issue| issue.field.starts_with("capture_pose"))
        .map(|issue| issue.message.clone())
}

fn detect_already_positioned(
    images: &BTreeMap<u32, MetadataPlacementImageV1>,
) -> (bool, Option<String>) {
    let priors: Vec<_> = images
        .values()
        .filter(|image| image.enabled)
        .filter_map(|image| image.prior.as_ref())
        .collect();
    if priors.len() < 3 {
        return (false, None);
    }

    let drone_count = priors
        .iter()
        .filter(|prior| {
            matches!(
                prior.source_kind,
                aurastitch_core::exif::CapturePoseSourceKind::Drone
            )
        })
        .count();
    let yaw_values: Vec<f64> = priors.iter().filter_map(|prior| prior.yaw_deg).collect();
    if drone_count * 2 < priors.len() || yaw_values.len() < 3 {
        return (false, None);
    }

    let yaw_span = circular_span_deg(&yaw_values);
    if yaw_span < 20.0 {
        return (false, None);
    }

    (
        true,
        Some(format!(
            "Detected already-positioned drone set from {drone_count} metadata-tagged images (yaw span {yaw_span:.1}deg)"
        )),
    )
}

fn circular_span_deg(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let mut normalized: Vec<f64> = values
        .iter()
        .copied()
        .map(|value| (value + 360.0).rem_euclid(360.0))
        .collect();
    normalized.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut max_gap: f64 = 0.0;
    for idx in 0..normalized.len() {
        let current = normalized[idx];
        let next = if idx + 1 < normalized.len() {
            normalized[idx + 1]
        } else {
            normalized[0] + 360.0
        };
        max_gap = max_gap.max(next - current);
    }
    (360.0_f64 - max_gap).clamp(0.0, 360.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_with_pose(
        source_kind: aurastitch_core::exif::CapturePoseSourceKind,
    ) -> crate::AuraProjectV1 {
        let mut project = crate::AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: crate::PhotometricSettingsV1::default(),
            output: crate::OutputSettingsV1::default(),
            color_management: crate::ColorManagementSettingsV1::default(),
            metadata: crate::ProjectMetadataV1::default(),
            metadata_placement: MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: crate::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        project.images = vec![
            crate::ProjectImageV1 {
                id: 0,
                image: crate::ImageRef {
                    path: "a.jpg".into(),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: Some(aurastitch_core::exif::ExifSummary {
                    capture_pose: Some(aurastitch_core::exif::CapturePoseSummary {
                        yaw_deg: Some(0.0),
                        pitch_deg: Some(0.0),
                        roll_deg: Some(0.0),
                        confidence: 0.9,
                        source_kind,
                        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                    }),
                    ..Default::default()
                }),
                source_metadata: Some(aurastitch_core::exif::ExifSummary {
                    capture_pose: Some(aurastitch_core::exif::CapturePoseSummary {
                        yaw_deg: Some(0.0),
                        pitch_deg: Some(0.0),
                        roll_deg: Some(0.0),
                        confidence: 0.9,
                        source_kind,
                        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                    }),
                    ..Default::default()
                }),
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
            },
            crate::ProjectImageV1 {
                id: 1,
                image: crate::ImageRef {
                    path: "b.jpg".into(),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: Some(aurastitch_core::exif::ExifSummary {
                    capture_pose: Some(aurastitch_core::exif::CapturePoseSummary {
                        yaw_deg: Some(35.0),
                        pitch_deg: Some(-2.0),
                        roll_deg: Some(1.0),
                        confidence: 0.9,
                        source_kind,
                        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                    }),
                    ..Default::default()
                }),
                source_metadata: Some(aurastitch_core::exif::ExifSummary {
                    capture_pose: Some(aurastitch_core::exif::CapturePoseSummary {
                        yaw_deg: Some(35.0),
                        pitch_deg: Some(-2.0),
                        roll_deg: Some(1.0),
                        confidence: 0.9,
                        source_kind,
                        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                    }),
                    ..Default::default()
                }),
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
            },
            crate::ProjectImageV1 {
                id: 2,
                image: crate::ImageRef {
                    path: "c.jpg".into(),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: Some(aurastitch_core::exif::ExifSummary {
                    capture_pose: Some(aurastitch_core::exif::CapturePoseSummary {
                        yaw_deg: Some(70.0),
                        pitch_deg: Some(-1.0),
                        roll_deg: Some(1.5),
                        confidence: 0.9,
                        source_kind,
                        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                    }),
                    ..Default::default()
                }),
                source_metadata: Some(aurastitch_core::exif::ExifSummary {
                    capture_pose: Some(aurastitch_core::exif::CapturePoseSummary {
                        yaw_deg: Some(70.0),
                        pitch_deg: Some(-1.0),
                        roll_deg: Some(1.5),
                        confidence: 0.9,
                        source_kind,
                        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                    }),
                    ..Default::default()
                }),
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
            },
        ];
        project
    }

    #[test]
    fn refresh_builds_image_priors_and_detects_drone_sets() {
        let mut project = project_with_pose(aurastitch_core::exif::CapturePoseSourceKind::Drone);
        refresh_project_metadata_placement(&mut project, None, true);
        assert_eq!(project.metadata_placement.images.len(), 3);
        assert!(project.metadata_placement.detected_already_positioned);
        assert!(project
            .metadata_placement
            .detection_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("drone")));
    }

    #[test]
    fn build_alignment_config_respects_project_and_image_disables() {
        let mut project = project_with_pose(aurastitch_core::exif::CapturePoseSourceKind::Drone);
        refresh_project_metadata_placement(&mut project, None, true);
        project
            .metadata_placement
            .images
            .get_mut(&1)
            .unwrap()
            .enabled = false;
        project.metadata_placement.already_positioned_mode = MetadataPlacementModeV1::Off;
        let cfg = build_alignment_metadata_placement_config(&project).unwrap();
        assert_eq!(cfg.priors.len(), 2);
        assert!(!cfg.already_positioned);
    }

    #[test]
    fn non_drone_pose_sets_do_not_enable_already_positioned_by_default() {
        let mut project = project_with_pose(aurastitch_core::exif::CapturePoseSourceKind::PhoneImu);
        refresh_project_metadata_placement(&mut project, None, true);
        assert!(!project.metadata_placement.detected_already_positioned);
    }
}
