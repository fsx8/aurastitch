//! Control point assistant report + regeneration helpers.

use serde::{Deserialize, Serialize};

use crate::alignment::features::DetectionResult;
use crate::alignment::matching::MatchResult;
use crate::alignment::pairs::ImagePair;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum MatchingSensitivityPreset {
    #[default]
    Default,
    DarkLowTexture,
}

impl MatchingSensitivityPreset {
    pub fn apply_to_feature_config(&self, cfg: &mut crate::alignment::features::FeatureConfig) {
        match self {
            MatchingSensitivityPreset::Default => {}
            MatchingSensitivityPreset::DarkLowTexture => {
                // More permissive response threshold to retain keypoints in dark/low-contrast areas.
                cfg.min_response = cfg.min_response.min(1.5);
                // Favor higher density to improve odds of overlap correspondence.
                cfg.target_keypoints = cfg.target_keypoints.max(6000);
                cfg.pyramid_levels = cfg.pyramid_levels.max(4);
                cfg.scale_factor = cfg.scale_factor.min(1.35);
            }
        }
    }

    pub fn apply_to_ransac_config(&self, cfg: &mut crate::alignment::matching::RansacConfig) {
        match self {
            MatchingSensitivityPreset::Default => {}
            MatchingSensitivityPreset::DarkLowTexture => {
                // Permit slightly larger pixel error to keep enough inliers in low SNR cases.
                cfg.inlier_threshold_px = cfg.inlier_threshold_px.max(4.0);
                cfg.min_inliers = cfg.min_inliers.min(8);
                cfg.min_inlier_ratio = cfg.min_inlier_ratio.min(0.25);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ControlPointAssistantConfig {
    /// Maximum number of missing pairs to include in reports.
    pub missing_pairs_cap: u32,
}

impl Default for ControlPointAssistantConfig {
    fn default() -> Self {
        Self {
            // The missing-pairs report caps at 200 (the project schema default
            // in aurastitch-project).
            missing_pairs_cap: 200,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ControlPointAssistantReportV1 {
    pub version: u32,
    pub total_pairs_considered: u32,
    pub missing_pairs_cap: u32,
    pub missing_pairs: Vec<MissingPairV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum AssistantHintV1 {
    LowOverlap,
    LowTextureOrBlur,
    LikelyParallax,
    ExposureOrContentMismatch,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MissingPairV1 {
    pub image_i: u32,
    pub image_j: u32,
    pub hint: AssistantHintV1,
    pub reason: String,
    pub num_keypoints_i: u32,
    pub num_keypoints_j: u32,
    pub num_raw_matches: u32,
    pub num_inliers: u32,
    pub inlier_ratio: f32,
    pub mean_residual_px: f32,
}

fn hint_for(
    det_i: &DetectionResult,
    det_j: &DetectionResult,
    res: &MatchResult,
) -> AssistantHintV1 {
    // Heuristic, deterministic and intentionally conservative.
    if det_i.quality.is_low_quality_for_matching() || det_j.quality.is_low_quality_for_matching() {
        return AssistantHintV1::LowTextureOrBlur;
    }

    if let Some(reason) = res.rejection_reason.as_deref() {
        let r = reason.to_ascii_lowercase();
        if r.contains("blur") || r.contains("low-texture") || r.contains("few") {
            return AssistantHintV1::LowTextureOrBlur;
        }
        if r.contains("inlier") || r.contains("ransac") {
            return AssistantHintV1::LikelyParallax;
        }
        if r.contains("matches") {
            return AssistantHintV1::ExposureOrContentMismatch;
        }
    }

    AssistantHintV1::Unknown
}

/// Build a report that focuses on pairs that were *considered* but rejected by matching.
///
/// The term "overlap" here refers to *candidate pairs* in the match graph.
pub fn build_missing_pair_report(
    detections: &[DetectionResult],
    match_results: &[MatchResult],
    pairs: &[ImagePair],
    cap: u32,
) -> ControlPointAssistantReportV1 {
    let mut by_pair: std::collections::BTreeMap<(u32, u32), &MatchResult> =
        std::collections::BTreeMap::new();
    for r in match_results {
        by_pair.insert((r.pair.i, r.pair.j), r);
    }

    let mut missing = Vec::new();
    for p in pairs {
        let key = (p.i, p.j);
        let Some(r) = by_pair.get(&key) else {
            continue;
        };
        if r.is_valid() {
            continue;
        }
        let det_i = &detections[p.i as usize];
        let det_j = &detections[p.j as usize];
        let hint = hint_for(det_i, det_j, r);
        missing.push(MissingPairV1 {
            image_i: p.i,
            image_j: p.j,
            hint,
            reason: r
                .rejection_reason
                .clone()
                .unwrap_or_else(|| "Rejected".to_string()),
            num_keypoints_i: det_i.count() as u32,
            num_keypoints_j: det_j.count() as u32,
            num_raw_matches: r.num_raw_matches,
            num_inliers: r.num_inliers,
            inlier_ratio: r.inlier_ratio,
            mean_residual_px: r.residuals.mean_px,
        });
    }

    let cap_usize = cap.max(1) as usize;
    if missing.len() > cap_usize {
        missing.truncate(cap_usize);
    }

    ControlPointAssistantReportV1 {
        version: 1,
        total_pairs_considered: pairs.len() as u32,
        missing_pairs_cap: cap,
        missing_pairs: missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default missing-pairs cap is 200 (mirrors the
    /// project schema default; the desktop fallback matches).
    #[test]
    fn assistant_config_default_cap_is_200() {
        assert_eq!(
            ControlPointAssistantConfig::default().missing_pairs_cap,
            200
        );
    }

    #[test]
    fn assistant_report_is_deterministic_and_capped() {
        // Minimal fake data: use empty detections and match_results but stable pair list.
        // This asserts capping behavior and schema stability, not matching correctness.
        let det = vec![
            DetectionResult {
                image_idx: 0,
                dimensions: (10, 10),
                keypoints: Vec::new(),
                quality: crate::alignment::quality::ImageQualityMetrics::default(),
                pyramid_scales: vec![1.0],
                detection_ms: 0.0,
            },
            DetectionResult {
                image_idx: 1,
                dimensions: (10, 10),
                keypoints: Vec::new(),
                quality: crate::alignment::quality::ImageQualityMetrics::default(),
                pyramid_scales: vec![1.0],
                detection_ms: 0.0,
            },
        ];

        let pair = ImagePair::new(0, 1);
        let mr = MatchResult {
            pair,
            num_raw_matches: 0,
            num_inliers: 0,
            inlier_ratio: 0.0,
            inlier_matches: Vec::new(),
            all_matches: Vec::new(),
            transform: None,
            residuals: crate::alignment::matching::ResidualStats::default(),
            match_ms: 0.0,
            rejection_reason: Some("Too few raw matches".to_string()),
            recovered_by_bridge: false,
        };

        let rep = build_missing_pair_report(&det, std::slice::from_ref(&mr), &[pair], 1);
        assert_eq!(rep.version, 1);
        assert_eq!(rep.missing_pairs.len(), 1);

        let rep2 = build_missing_pair_report(&det, &[mr], &[pair], 1);
        assert_eq!(rep, rep2);
    }

    #[test]
    fn assistant_report_json_schema_snapshot() {
        let rep = ControlPointAssistantReportV1 {
            version: 1,
            total_pairs_considered: 3,
            missing_pairs_cap: 2,
            missing_pairs: vec![MissingPairV1 {
                image_i: 0,
                image_j: 1,
                hint: AssistantHintV1::LowTextureOrBlur,
                reason: "Too few raw matches".to_string(),
                num_keypoints_i: 10,
                num_keypoints_j: 20,
                num_raw_matches: 5,
                num_inliers: 2,
                inlier_ratio: 0.4,
                mean_residual_px: 1.25,
            }],
        };

        let v = serde_json::to_value(&rep).unwrap();
        let obj = v.as_object().unwrap();
        assert_eq!(obj.get("version").unwrap(), &serde_json::json!(1));
        assert_eq!(
            obj.get("total_pairs_considered").unwrap(),
            &serde_json::json!(3)
        );
        assert_eq!(obj.get("missing_pairs_cap").unwrap(), &serde_json::json!(2));

        let missing = obj.get("missing_pairs").unwrap().as_array().unwrap();
        assert_eq!(missing.len(), 1);
        let mp = missing[0].as_object().unwrap();
        assert_eq!(mp.get("image_i").unwrap(), &serde_json::json!(0));
        assert_eq!(mp.get("image_j").unwrap(), &serde_json::json!(1));
        assert_eq!(
            mp.get("hint").unwrap(),
            &serde_json::json!("low_texture_or_blur")
        );
        assert_eq!(
            mp.get("reason").unwrap(),
            &serde_json::json!("Too few raw matches")
        );
        assert_eq!(mp.get("num_keypoints_i").unwrap(), &serde_json::json!(10));
        assert_eq!(mp.get("num_keypoints_j").unwrap(), &serde_json::json!(20));
        assert_eq!(mp.get("num_raw_matches").unwrap(), &serde_json::json!(5));
        assert_eq!(mp.get("num_inliers").unwrap(), &serde_json::json!(2));

        // Floats roundtrip through JSON as f64; allow small f32->f64 representation noise.
        let inlier_ratio = mp.get("inlier_ratio").unwrap().as_f64().unwrap();
        assert!((inlier_ratio - 0.4).abs() < 1e-6);
        let mean_residual_px = mp.get("mean_residual_px").unwrap().as_f64().unwrap();
        assert!((mean_residual_px - 1.25).abs() < 1e-6);
    }

    #[test]
    fn dark_low_texture_preset_applies_deterministic_overrides() {
        let mut f = crate::alignment::features::FeatureConfig::fast();
        let mut r = crate::alignment::matching::RansacConfig::default();

        MatchingSensitivityPreset::DarkLowTexture.apply_to_feature_config(&mut f);
        MatchingSensitivityPreset::DarkLowTexture.apply_to_ransac_config(&mut r);

        assert!(f.min_response <= 1.5);
        assert!(f.target_keypoints >= 6000);
        assert!(f.pyramid_levels >= 4);
        assert!(f.scale_factor <= 1.35);

        assert!(r.inlier_threshold_px >= 4.0);
        assert!(r.min_inliers <= 8);
        assert!(r.min_inlier_ratio <= 0.25);
    }
}
