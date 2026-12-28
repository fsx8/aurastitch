//! Stereo panorama workflow settings.

use serde::{Deserialize, Serialize};

use crate::PanobellaProjectV1;

fn default_stereo_baseline_m() -> f32 {
    // Typical human IPD is ~64mm.
    0.064
}

fn default_stereo_left_slot_id() -> String {
    "left".to_string()
}

fn default_stereo_right_slot_id() -> String {
    "right".to_string()
}

fn default_stereo_convergence_mode() -> String {
    "parallel".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StereoConvergenceV1 {
    /// Convergence strategy: "parallel" (default) | "toe_in".
    #[serde(default = "default_stereo_convergence_mode")]
    pub mode: String,
    /// When mode is "toe_in", either distance_m or yaw_offset_deg must be provided.
    /// If both are provided, yaw_offset_deg takes precedence.
    #[serde(default)]
    pub distance_m: Option<f32>,
    /// Optional explicit per-eye yaw offset (degrees). Left eye gets +yaw, right gets -yaw.
    #[serde(default)]
    pub yaw_offset_deg: Option<f32>,
}

impl Default for StereoConvergenceV1 {
    fn default() -> Self {
        Self {
            mode: default_stereo_convergence_mode(),
            distance_m: None,
            yaw_offset_deg: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StereoSettingsV1 {
    /// If true, this project is treated as a stereoscopic panorama capture.
    #[serde(default)]
    pub enabled: bool,

    /// Stereo baseline (meters). Typical human IPD is ~0.064.
    #[serde(default = "default_stereo_baseline_m")]
    pub baseline_m: f32,

    /// Rig slot id for the left eye.
    #[serde(default = "default_stereo_left_slot_id")]
    pub left_slot_id: String,

    /// Rig slot id for the right eye.
    #[serde(default = "default_stereo_right_slot_id")]
    pub right_slot_id: String,

    /// Convergence settings (safe default is parallel).
    #[serde(default)]
    pub convergence: StereoConvergenceV1,

    /// If true, seam boundaries are kept consistent across eyes (by remapping labels).
    /// Default false to preserve legacy behavior when stereo is toggled on in older projects.
    #[serde(default)]
    pub lock_seams_across_eyes: bool,
}

impl Default for StereoSettingsV1 {
    fn default() -> Self {
        Self {
            enabled: false,
            baseline_m: default_stereo_baseline_m(),
            left_slot_id: default_stereo_left_slot_id(),
            right_slot_id: default_stereo_right_slot_id(),
            convergence: StereoConvergenceV1::default(),
            lock_seams_across_eyes: false,
        }
    }
}

impl StereoSettingsV1 {
    pub fn validate_basic(&self, project: &PanobellaProjectV1) -> anyhow::Result<()> {
        if !self.enabled {
            return Ok(());
        }
        if project.stitch_mode != panobella_core::types::StitchMode::Panorama {
            anyhow::bail!("stereo.enabled requires stitch_mode='panorama'");
        }
        if !(self.baseline_m.is_finite() && self.baseline_m > 0.0) {
            anyhow::bail!("stereo.baseline_m must be finite and > 0");
        }
        if self.left_slot_id.trim().is_empty() {
            anyhow::bail!("stereo.left_slot_id must be non-empty");
        }
        if self.right_slot_id.trim().is_empty() {
            anyhow::bail!("stereo.right_slot_id must be non-empty");
        }
        if self.left_slot_id == self.right_slot_id {
            anyhow::bail!("stereo.left_slot_id and stereo.right_slot_id must be different");
        }

        match self.convergence.mode.as_str() {
            "parallel" => {}
            "toe_in" => {
                if let Some(y) = self.convergence.yaw_offset_deg {
                    if !(y.is_finite() && y >= 0.0) {
                        anyhow::bail!("stereo.convergence.yaw_offset_deg must be finite and >= 0");
                    }
                } else if let Some(d) = self.convergence.distance_m {
                    if !(d.is_finite() && d > 0.0) {
                        anyhow::bail!("stereo.convergence.distance_m must be finite and > 0");
                    }
                } else {
                    anyhow::bail!("stereo.convergence requires distance_m or yaw_offset_deg when mode='toe_in'");
                }
            }
            other => anyhow::bail!(
                "unsupported stereo.convergence.mode='{other}' (supported: parallel|toe_in)"
            ),
        }

        let Some(rig) = project.rig.as_ref() else {
            anyhow::bail!("stereo.enabled requires a rig definition (project.rig)");
        };
        rig.validate_basic(project.images.len())?;

        let mut has_left = false;
        let mut has_right = false;
        for s in &rig.slots {
            if s.id == self.left_slot_id {
                has_left = true;
            }
            if s.id == self.right_slot_id {
                has_right = true;
            }
        }
        if !has_left {
            anyhow::bail!(
                "stereo.left_slot_id '{}' not found in rig.slots",
                self.left_slot_id
            );
        }
        if !has_right {
            anyhow::bail!(
                "stereo.right_slot_id '{}' not found in rig.slots",
                self.right_slot_id
            );
        }

        // Ensure each rig instance assigns both slots.
        for inst in &rig.instances {
            let l = inst.slots.get(&self.left_slot_id).copied();
            let r = inst.slots.get(&self.right_slot_id).copied();
            if l.is_none() || r.is_none() {
                anyhow::bail!(
                    "rig instance '{}' must assign both stereo slots ('{}' and '{}')",
                    inst.id,
                    self.left_slot_id,
                    self.right_slot_id
                );
            }
        }

        Ok(())
    }
}
