//! Solver settings: self-calibration, robust loss, lens grouping, vignetting and
//! chromatic aberration fits.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::default_true;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectOptimizeV1 {
    #[serde(default = "default_lens_grouping")]
    pub lens_grouping: String, // exif|dimensions|single
    #[serde(default = "default_focal_bin_mm")]
    pub focal_bin_mm: f64,

    #[serde(default = "default_true")]
    pub optimize_poses: bool,
    #[serde(default)]
    pub fixed_images: Vec<u32>,

    #[serde(default)]
    pub optimize_lens: bool,
    #[serde(default)]
    pub optimize_distortion: bool,
    #[serde(default)]
    pub optimize_principal_point: bool,
    #[serde(default)]
    pub optimize_shift: bool,
    #[serde(default)]
    pub optimize_viewpoint: bool,
    #[serde(default = "default_viewpoint_plane_axis")]
    pub viewpoint_plane_axis: String,
    #[serde(default = "default_robust_loss")]
    pub robust_loss: String,
    #[serde(default)]
    pub lens_regularization: aurastitch_core::observations::schema::LensRegularizationV1,
    #[serde(default = "default_self_calib")]
    pub self_calib: String,
    #[serde(default = "default_self_calib_iters")]
    pub self_calib_iters: u32,

    /// Allow optimizing rolling shutter parameters on lens groups.
    #[serde(default)]
    pub optimize_rolling_shutter: bool,

    /// Optional project-level rolling shutter defaults applied to inferred lens groups.
    ///
    /// When set, this is applied to any lens group that does not already define rolling shutter
    /// parameters.
    #[serde(default)]
    pub rolling_shutter_default: Option<aurastitch_core::lens::RollingShutterParamsV1>,

    #[serde(default = "default_vignetting_mode")]
    pub vignetting: String, // auto|off|estimate|on
    #[serde(default = "default_vignetting_terms")]
    pub vignetting_terms: u8,
    #[serde(default = "default_vignetting_lambda")]
    pub vignetting_lambda: f64,
    /// Vignetting shape-regularizer weights (see
    /// `aurastitch_core::photometric::vignetting::VignettingRegularization`
    /// for the semantics and the default-weight rationale).
    #[serde(default = "default_vignetting_anchor_weight")]
    pub vignetting_anchor_weight: f64,
    #[serde(default = "default_vignetting_smoothness_weight")]
    pub vignetting_smoothness_weight: f64,
    #[serde(default = "default_vignetting_monotone_weight")]
    pub vignetting_monotone_weight: f64,
    /// Outer transmission floor `T(1) >= endlimit` (`<= 0` disables).
    #[serde(default = "default_vignetting_endlimit")]
    pub vignetting_endlimit: f64,
    #[serde(default = "default_vignetting_endlimit_weight")]
    pub vignetting_endlimit_weight: f64,

    #[serde(default = "default_ca_mode")]
    pub ca: String, // off|estimate|on
    #[serde(default = "default_ca_model")]
    pub ca_model: String, // scale

    /// Per-image optimize exclusions: image ids whose
    /// pose parameters are held fixed during the solve (the Optimizer
    /// panel's "Optimize per image" matrix / "Use control points of"
    /// checklist). `None` (older projects, migration default) = every image
    /// is optimized — historical behavior, no change. Their control points
    /// still constrain the other images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded_images: Option<Vec<u32>>,

    /// Level in a second pass: after the main solve, a second pass solves a
    /// single shared world-level rotation (the horizon) from the
    /// horizontal/vertical line constraints (`straighten_constraints`) only and
    /// bakes it into the solved poses. Default false — projects that never set
    /// it solve exactly as before; skipped at serialization so legacy JSON
    /// round-trips byte-identically.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub level_second_pass: bool,

    /// Per-image viewpoint participation (Reset / Keep / Optimize): image id →
    /// mode. `None` (older projects, migration default) = every image
    /// `optimize` — the historical global behavior, byte-identical. Consumed by
    /// the V2 viewpoint solve: `keep` freezes that image's viewpoint
    /// translation at its current value, `reset` zeroes it and excludes it from
    /// the solve; V1 (rotation-only) ignores viewpoint entirely. Meaningful for
    /// images with `viewpoint_correction` enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewpoint_modes:
        Option<BTreeMap<u32, aurastitch_core::observations::schema::ImageViewpointMode>>,
}

fn default_robust_loss() -> String {
    "huber".to_string()
}

fn default_self_calib() -> String {
    "off".to_string()
}

fn default_self_calib_iters() -> u32 {
    5
}

fn default_viewpoint_plane_axis() -> String {
    "z".to_string()
}

fn default_lens_grouping() -> String {
    "exif".to_string()
}

fn default_focal_bin_mm() -> f64 {
    0.5
}

fn default_vignetting_mode() -> String {
    "off".to_string()
}

fn default_vignetting_terms() -> u8 {
    3
}

fn default_vignetting_lambda() -> f64 {
    0.1
}

fn default_vignetting_anchor_weight() -> f64 {
    64.0
}

fn default_vignetting_smoothness_weight() -> f64 {
    0.01
}

fn default_vignetting_monotone_weight() -> f64 {
    64.0
}

fn default_vignetting_endlimit() -> f64 {
    0.25
}

fn default_vignetting_endlimit_weight() -> f64 {
    64.0
}

fn default_ca_mode() -> String {
    "off".to_string()
}

fn default_ca_model() -> String {
    "scale".to_string()
}

impl Default for ProjectOptimizeV1 {
    fn default() -> Self {
        Self {
            lens_grouping: default_lens_grouping(),
            focal_bin_mm: default_focal_bin_mm(),
            optimize_poses: true,
            fixed_images: vec![],
            optimize_lens: false,
            optimize_distortion: false,
            optimize_principal_point: false,
            optimize_shift: false,
            optimize_viewpoint: false,
            viewpoint_plane_axis: default_viewpoint_plane_axis(),
            robust_loss: default_robust_loss(),
            lens_regularization: Default::default(),
            self_calib: default_self_calib(),
            self_calib_iters: default_self_calib_iters(),
            optimize_rolling_shutter: false,
            rolling_shutter_default: None,
            vignetting: default_vignetting_mode(),
            vignetting_terms: default_vignetting_terms(),
            vignetting_lambda: default_vignetting_lambda(),
            vignetting_anchor_weight: default_vignetting_anchor_weight(),
            vignetting_smoothness_weight: default_vignetting_smoothness_weight(),
            vignetting_monotone_weight: default_vignetting_monotone_weight(),
            vignetting_endlimit: default_vignetting_endlimit(),
            vignetting_endlimit_weight: default_vignetting_endlimit_weight(),
            ca: default_ca_mode(),
            ca_model: default_ca_model(),
            excluded_images: None,
            level_second_pass: false,
            viewpoint_modes: None,
        }
    }
}

impl ProjectOptimizeV1 {
    pub fn to_observations_optimize(&self) -> aurastitch_core::observations::schema::OptimizeV1 {
        aurastitch_core::observations::schema::OptimizeV1 {
            optimize_poses: self.optimize_poses,
            fixed_images: self.fixed_images.clone(),
            optimize_lens: self.optimize_lens,
            optimize_distortion: self.optimize_distortion,
            optimize_principal_point: self.optimize_principal_point,
            optimize_shift: self.optimize_shift,
            optimize_viewpoint: self.optimize_viewpoint,
            viewpoint_plane_axis: self.viewpoint_plane_axis.clone(),
            robust_loss: self.robust_loss.clone(),
            lens_regularization: self.lens_regularization.clone(),
            self_calib: self.self_calib.clone(),
            self_calib_iters: self.self_calib_iters,
            optimize_rolling_shutter: self.optimize_rolling_shutter,
            viewpoint_modes: self.viewpoint_modes.clone().unwrap_or_default(),
        }
    }
}
