use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectV1 {
    pub version: u32, // = 1
    pub inputs: Vec<PathBuf>,
    pub stitch_params: crate::types::StitchParams,
    #[serde(default)]
    pub hdr_brackets: Option<Vec<crate::hdr::HdrBracket>>,
}

impl ProjectV1 {
    pub fn validate_basic(&self) -> Result<(), crate::Error> {
        if self.version != 1 {
            return Err(crate::Error::InvalidProjectFile {
                message: format!("unsupported project version {}", self.version),
            });
        }
        if self.inputs.len() < 2 {
            return Err(crate::Error::InvalidProjectFile {
                message: "project must include at least 2 inputs".to_string(),
            });
        }
        Ok(())
    }

    pub fn load_json(path: &Path) -> Result<Self, crate::Error> {
        let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES).map_err(|source| {
            crate::Error::ReadFile {
                path: path.to_path_buf(),
                source,
            }
        })?;
        let project: Self =
            serde_json::from_slice(&bytes).map_err(|e| crate::Error::InvalidProjectFile {
                message: format!("failed to parse JSON: {e}"),
            })?;
        project.validate_basic()?;
        Ok(project)
    }

    pub fn save_json(&self, path: &Path) -> Result<(), crate::Error> {
        self.validate_basic()?;
        let bytes =
            serde_json::to_vec_pretty(self).map_err(|e| crate::Error::InvalidProjectFile {
                message: format!("failed to serialize JSON: {e}"),
            })?;
        std::fs::write(path, bytes).map_err(|source| crate::Error::WriteFile {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_project_json() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("project.json");

        let p = ProjectV1 {
            version: 1,
            inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
            stitch_params: crate::types::StitchParams {
                feature_detector: crate::types::FeatureDetector::Akaze,
                confidence_threshold: 0.8,
                projection: crate::types::Projection::Spherical,
                blend_strength: 5.0,
                force: true,
                allow_fisheye: false,
                fisheye_output_fov_deg: None,
                preview_max_dimension: Some(1024),
                control_points: None,
                exposure_comp: Default::default(),
                white_balance: Default::default(),
                per_image_white_balance: Default::default(),
                vignetting: Default::default(),
                exposure_group_ids: Default::default(),
                white_balance_group_ids: Default::default(),
                vignette_group_ids: Default::default(),
                hdr_workflow: Default::default(),
                tonemap: Default::default(),
                raw_preprocess: Default::default(),
                viewpoint_plane_axis: "z".to_string(),
            },
            hdr_brackets: None,
        };

        p.save_json(&path).unwrap();
        let loaded = ProjectV1::load_json(&path).unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.inputs.len(), 2);
        assert_eq!(loaded.stitch_params.preview_max_dimension, Some(1024));
    }

    #[test]
    fn project_validate_rejects_wrong_version() {
        let p = ProjectV1 {
            version: 2,
            inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
            stitch_params: crate::types::StitchParams {
                feature_detector: crate::types::FeatureDetector::Akaze,
                confidence_threshold: 0.8,
                projection: crate::types::Projection::Spherical,
                blend_strength: 5.0,
                force: true,
                allow_fisheye: false,
                fisheye_output_fov_deg: None,
                preview_max_dimension: None,
                control_points: None,
                exposure_comp: Default::default(),
                white_balance: Default::default(),
                per_image_white_balance: Default::default(),
                vignetting: Default::default(),
                exposure_group_ids: Default::default(),
                white_balance_group_ids: Default::default(),
                vignette_group_ids: Default::default(),
                hdr_workflow: Default::default(),
                tonemap: Default::default(),
                raw_preprocess: Default::default(),
                viewpoint_plane_axis: "z".to_string(),
            },
            hdr_brackets: None,
        };
        let err = p.validate_basic().unwrap_err();
        assert!(err.to_string().contains("unsupported project version"));
    }
}
