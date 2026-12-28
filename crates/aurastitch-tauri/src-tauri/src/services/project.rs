//! Project-shaping helpers shared across domains: enabled-only projections,
//! index remapping, alignment-config derivation, and enum parsers.

use crate::settings;
use std::collections::BTreeMap;

pub(crate) fn remap_project_indices(
    project: &mut aurastitch_project::AuraProjectV1,
    old_to_new: &BTreeMap<u32, u32>,
) {
    aurastitch_project::remap_project_image_indices_inplace(project, old_to_new);
}
pub(crate) fn alignment_cfg_from_project(
    project: &aurastitch_project::AuraProjectV1,
    accurate: bool,
) -> aurastitch_core::alignment::AlignmentPipelineConfig {
    let mut cfg = if accurate {
        aurastitch_core::alignment::AlignmentPipelineConfig::accurate()
    } else {
        aurastitch_core::alignment::AlignmentPipelineConfig::default()
    };
    // The default/accurate presets pin FeatureDetector::Akaze, which is a
    // deterministic grid fixture. Use the same pure-Rust ORB override as the
    // panorama alignment path so assistant/overlay alignment works on real
    // photos.
    cfg.feature_config.detector = aurastitch_core::alignment::FeatureDetector::OrbRust;
    cfg.sensitivity_preset = sensitivity_from_project(project);
    cfg.assistant.missing_pairs_cap = project.control_point_assistant.missing_pairs_cap.max(1);
    cfg.cp_exclusion.exclude_from_mask_red = project.control_point_assistant.exclude_from_mask_red;
    cfg.cp_exclusion.mask_red_threshold = project.control_point_assistant.mask_red_threshold;
    cfg.metadata_placement = aurastitch_project::build_alignment_metadata_placement_config(project);
    cfg.generate_debug_artifacts = false;
    cfg
}
pub(crate) fn parse_projection(s: &str) -> Result<aurastitch_core::types::Projection, String> {
    let raw = s.trim().to_ascii_lowercase();
    let mut key = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        let mapped = match ch {
            '_' | ' ' => '-',
            _ => ch,
        };
        if mapped == '-' {
            if prev_dash {
                continue;
            }
            prev_dash = true;
            key.push('-');
        } else {
            prev_dash = false;
            key.push(mapped);
        }
    }
    let key = key.trim_matches('-');

    match key {
        "spherical" | "equirectangular" => Ok(aurastitch_core::types::Projection::Spherical),
        "cylindrical" => Ok(aurastitch_core::types::Projection::Cylindrical),
        "mercator" => Ok(aurastitch_core::types::Projection::Mercator),
        "transverse-equirectangular" => {
            Ok(aurastitch_core::types::Projection::TransverseEquirectangular)
        }
        "transverse-cylindrical" => Ok(aurastitch_core::types::Projection::TransverseCylindrical),
        "transverse-mercator" => Ok(aurastitch_core::types::Projection::TransverseMercator),
        "rectilinear" => Ok(aurastitch_core::types::Projection::Rectilinear),
        "circular-fisheye" | "circular" => Ok(aurastitch_core::types::Projection::CircularFisheye),
        "fullframe-fisheye" | "fullframe" | "full-frame-fisheye" => {
            Ok(aurastitch_core::types::Projection::FullframeFisheye)
        }
        "vedutismo" => Ok(aurastitch_core::types::Projection::Vedutismo),
        "transverse-vedutismo" => Ok(aurastitch_core::types::Projection::TransverseVedutismo),
        "stereographic" => Ok(aurastitch_core::types::Projection::Stereographic),
        "stereographic-down" | "stereographic-down-facing" | "stereographic-downfacing" => {
            Ok(aurastitch_core::types::Projection::StereographicDown)
        }
        other => Err(format!("unknown projection: {other}")),
    }
}
pub(crate) fn parse_stitch_mode(s: &str) -> Result<aurastitch_core::types::StitchMode, String> {
    let key = s.trim().to_ascii_lowercase();
    match key.as_str() {
        "panorama" | "pano" => Ok(aurastitch_core::types::StitchMode::Panorama),
        "planar_mosaic" | "planar-mosaic" | "mosaic" | "collage" => {
            Ok(aurastitch_core::types::StitchMode::PlanarMosaic)
        }
        other => Err(format!("unknown stitch_mode: {other}")),
    }
}
pub(crate) fn sensitivity_from_project(
    p: &aurastitch_project::AuraProjectV1,
) -> aurastitch_core::alignment::MatchingSensitivityPreset {
    match p
        .control_point_assistant
        .sensitivity_preset
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "dark_low_texture" | "dark" | "night" => {
            aurastitch_core::alignment::MatchingSensitivityPreset::DarkLowTexture
        }
        _ => aurastitch_core::alignment::MatchingSensitivityPreset::Default,
    }
}
pub(crate) fn build_exclusion_rects_map(
    p: &aurastitch_project::AuraProjectV1,
) -> std::collections::BTreeMap<u32, Vec<aurastitch_core::alignment::features::ExclusionRect>> {
    let mut out = std::collections::BTreeMap::new();
    for (&id, rects) in &p.control_point_assistant.exclusion_rects {
        out.insert(
            id,
            rects
                .iter()
                .map(|r| aurastitch_core::alignment::features::ExclusionRect {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                })
                .collect(),
        );
    }
    out
}
pub(crate) fn project_enabled_only(
    project: &aurastitch_project::AuraProjectV1,
) -> aurastitch_project::AuraProjectV1 {
    aurastitch_project::project_enabled_only(project).0
}
pub(crate) fn project_enabled_only_with_mapping(
    project: &aurastitch_project::AuraProjectV1,
) -> (
    aurastitch_project::AuraProjectV1,
    BTreeMap<u32, u32>,
    Vec<u32>,
) {
    let (out, old_to_new) = aurastitch_project::project_enabled_only(project);
    let max_new = old_to_new
        .values()
        .copied()
        .max()
        .map(|v| v + 1)
        .unwrap_or(0);
    let mut new_to_old = vec![0u32; max_new as usize];
    for (&old, &new) in &old_to_new {
        new_to_old[new as usize] = old;
    }
    (out, old_to_new, new_to_old)
}
pub(crate) fn apply_preview_preset(
    project: &mut aurastitch_project::AuraProjectV1,
    preset: &settings::PreviewPreset,
) {
    let max_w = match preset {
        settings::PreviewPreset::Fast => 1024u32,
        settings::PreviewPreset::Balanced => 2048u32,
        settings::PreviewPreset::High => 4096u32,
    };
    let w = project.editor.output_width.max(1);
    let h = project.editor.output_height.max(1);
    let max_dim = w.max(h);
    if max_dim == 0 {
        project.editor.output_width = max_w;
        project.editor.output_height = max_w / 2;
        return;
    }
    let scale = (max_w as f64) / (max_dim as f64);
    let nw = ((w as f64) * scale).round().clamp(1.0, max_w as f64) as u32;
    let nh = ((h as f64) * scale).round().clamp(1.0, max_w as f64) as u32;
    project.editor.output_width = nw;
    project.editor.output_height = nh;
}
pub(crate) fn center_crop_rect(
    cx: u32,
    cy: u32,
    w: u32,
    h: u32,
    base_w: u32,
    base_h: u32,
) -> aurastitch_core::panorama::CropRect {
    let half_w = w / 2;
    let half_h = h / 2;
    let x = cx.saturating_sub(half_w);
    let y = cy.saturating_sub(half_h);
    aurastitch_core::panorama::clamp_crop_rect_to_base(
        aurastitch_core::panorama::CropRect {
            x,
            y,
            width: w,
            height: h,
        },
        base_w,
        base_h,
    )
    .unwrap_or(aurastitch_core::panorama::CropRect {
        x: 0,
        y: 0,
        width: w.min(base_w),
        height: h.min(base_h),
    })
}
pub(crate) fn load_global_camera_sensor_db() -> Result<aurastitch_project::CameraSensorDbV1, String>
{
    aurastitch_project::load_or_create_global_camera_sensor_db(None).map_err(|e| e.to_string())
}

pub(crate) fn load_global_lens_db() -> Result<aurastitch_project::LensDatabaseV1, String> {
    aurastitch_project::load_or_create_global_lens_db(None).map_err(|e| e.to_string())
}

pub(crate) fn save_global_lens_db(db: &aurastitch_project::LensDatabaseV1) -> Result<(), String> {
    let path = aurastitch_project::default_lens_db_path().map_err(|e| e.to_string())?;
    db.save_json(&path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;
    use std::path::PathBuf;
    #[test]
    fn alignment_cfg_from_project_carries_metadata_placement() {
        let mut project = blank_project();
        project.images = vec![0.0, 120.0, 240.0]
            .into_iter()
            .enumerate()
            .map(|(id, yaw_deg)| aurastitch_project::ProjectImageV1 {
                id: id as u32,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from(format!("drone-{id}.jpg")),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: Some(aurastitch_core::exif::ExifSummary {
                    has_exif: true,
                    capture_pose: Some(aurastitch_core::exif::CapturePoseSummary {
                        yaw_deg: Some(yaw_deg),
                        pitch_deg: Some(-1.0),
                        roll_deg: Some(0.0),
                        confidence: 0.95,
                        source_kind: aurastitch_core::exif::CapturePoseSourceKind::Drone,
                        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                    }),
                    provenance: aurastitch_core::exif::ExifSummaryProvenance {
                        capture_pose: aurastitch_core::exif::MetadataValueSource::Xmp,
                        ..Default::default()
                    },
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
            })
            .collect();
        aurastitch_project::refresh_project_metadata_placement(&mut project, None, true);
        let cfg = alignment_cfg_from_project(&project, true);
        let metadata = cfg.metadata_placement.expect("metadata placement cfg");
        assert!(metadata.already_positioned);
        assert_eq!(metadata.priors.len(), 3);
    }
}
