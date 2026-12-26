//! Sequence (time-lapse) workflows: template lock and parameter reuse.

use serde::{Deserialize, Serialize};

use crate::ProjectOptimizeV1;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SequenceLockPolicyV1 {
    /// If true, do not optimize camera rotations/translations; reuse the template seed exactly.
    #[serde(default)]
    pub lock_poses: bool,
    /// If true, do not optimize focal length (lens intrinsics) and related lens parameters.
    #[serde(default)]
    pub lock_lens: bool,
    /// If true, do not optimize distortion parameters.
    #[serde(default)]
    pub lock_distortion: bool,
    /// If true, do not optimize principal point parameters.
    #[serde(default)]
    pub lock_principal_point: bool,
    /// If true, do not optimize lens shift parameters.
    #[serde(default)]
    pub lock_shift: bool,
    /// If true, do not optimize viewpoint correction translations.
    #[serde(default)]
    pub lock_viewpoint: bool,
    /// If true, do not optimize rolling shutter parameters.
    #[serde(default)]
    pub lock_rolling_shutter: bool,
}

impl SequenceLockPolicyV1 {
    /// Apply lock overrides to a project optimize config.
    ///
    /// This is intentionally conservative: only disables optimization when a lock is enabled.
    pub fn apply_to_optimize(&self, opt: &mut ProjectOptimizeV1) {
        if self.lock_poses {
            opt.optimize_poses = false;
            opt.fixed_images.clear();
        }
        if self.lock_lens {
            opt.optimize_lens = false;
        }
        if self.lock_distortion {
            opt.optimize_distortion = false;
        }
        if self.lock_principal_point {
            opt.optimize_principal_point = false;
        }
        if self.lock_shift {
            opt.optimize_shift = false;
        }
        if self.lock_viewpoint {
            opt.optimize_viewpoint = false;
        }
        if self.lock_rolling_shutter {
            opt.optimize_rolling_shutter = false;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SequenceCameraSeedV1 {
    pub rotation: [[f64; 3]; 3],
    #[serde(default)]
    pub translation: Option<[f64; 3]>,

    /// Optional intrinsics seed.
    #[serde(default)]
    pub focal_length_px: Option<f64>,
    #[serde(default)]
    pub lens: Option<aurastitch_core::lens::LensParams>,
    #[serde(default)]
    pub ca: Option<aurastitch_core::color::ChromaticAberrationParams>,
}

fn default_sequence_alignment_lock_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SequenceAlignmentLockV1 {
    #[serde(default = "default_sequence_alignment_lock_version")]
    pub version: u32,
    #[serde(default)]
    pub created_at: Option<String>,
    /// Per-image camera seed (index-based).
    #[serde(default)]
    pub cameras: Vec<SequenceCameraSeedV1>,
    /// Reference connected image pairs (optional; used for drift diagnostics).
    #[serde(default)]
    pub connected_pairs: Vec<(u32, u32)>,
    /// Reference mean reprojection error in pixels (optional; used for drift diagnostics).
    #[serde(default)]
    pub reference_mean_reprojection_error_px: Option<f64>,
}

impl Default for SequenceAlignmentLockV1 {
    fn default() -> Self {
        Self {
            version: 1,
            created_at: None,
            cameras: Vec::new(),
            connected_pairs: Vec::new(),
            reference_mean_reprojection_error_px: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SequenceSettingsV1 {
    /// If enabled, the pipeline will seed alignment from `alignment_lock` and apply `lock`.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub lock: SequenceLockPolicyV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment_lock: Option<SequenceAlignmentLockV1>,
}
