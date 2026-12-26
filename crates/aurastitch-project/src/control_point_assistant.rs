//! Control point assistant settings and exclusion regions.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExclusionRectV1 {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

fn default_cp_assistant_missing_pairs_cap() -> u32 {
    // The "overlapping pairs lacking control points" report lists up to 200
    // pairs.
    200
}

fn default_cp_assistant_mask_red_threshold() -> u8 {
    128
}

fn default_cp_assistant_sensitivity_preset() -> String {
    "default".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlPointAssistantSettingsV1 {
    /// If true, do not generate automatic control points on pixels where the Red channel of
    /// a mask is above `mask_red_threshold`.
    ///
    /// This is distinct from seam/blend semantics: it affects only *control point placement*.
    #[serde(default)]
    pub exclude_from_mask_red: bool,
    #[serde(default = "default_cp_assistant_mask_red_threshold")]
    pub mask_red_threshold: u8,

    /// Optional additional exclusion rectangles in image space.
    #[serde(default)]
    pub exclusion_rects: BTreeMap<u32, Vec<ExclusionRectV1>>,

    /// Control point assistant list cap (missing pairs).
    #[serde(default = "default_cp_assistant_missing_pairs_cap")]
    pub missing_pairs_cap: u32,

    /// Matching sensitivity preset: "default"|"dark_low_texture".
    #[serde(default = "default_cp_assistant_sensitivity_preset")]
    pub sensitivity_preset: String,

    /// Optional explicit control-point generator adapter plugin id (for example
    /// `cpgen:external-json-v1`). When unset, the built-in deterministic pipeline is used.
    #[serde(default)]
    pub generator_plugin: Option<String>,
}

impl Default for ControlPointAssistantSettingsV1 {
    fn default() -> Self {
        Self {
            exclude_from_mask_red: false,
            mask_red_threshold: default_cp_assistant_mask_red_threshold(),
            exclusion_rects: BTreeMap::new(),
            missing_pairs_cap: default_cp_assistant_missing_pairs_cap(),
            sensitivity_preset: default_cp_assistant_sensitivity_preset(),
            generator_plugin: None,
        }
    }
}
