//! Optimizer presets and parameter toggles
//!
//! Provides:
//! - Presets (fast/accurate/manual) that map to deterministic parameter sets
//! - Toggles for major parameter groups (poses, lens intrinsics, shift)
//! - "Optimize only selected images/groups" functionality

use crate::observations::schema::{LensRegularizationV1, OptimizeV1};
use crate::types::CameraPose;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Optimizer preset types
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum OptimizerPreset {
    /// Fast optimization - fewer iterations, less precise
    Fast,
    /// Accurate optimization - more iterations, higher precision
    #[default]
    Accurate,
    /// Manual - user controls all parameters
    Manual,
}

impl OptimizerPreset {
    /// Get display name for the preset
    pub fn display_name(&self) -> &'static str {
        match self {
            OptimizerPreset::Fast => "Fast",
            OptimizerPreset::Accurate => "Accurate",
            OptimizerPreset::Manual => "Manual",
        }
    }

    /// Get description for the preset
    pub fn description(&self) -> &'static str {
        match self {
            OptimizerPreset::Fast => {
                "Quick optimization with fewer iterations. Good for previews and initial alignment."
            }
            OptimizerPreset::Accurate => {
                "Thorough optimization with more iterations and tighter convergence. Best for final renders."
            }
            OptimizerPreset::Manual => {
                "Full control over all optimization parameters. For advanced users."
            }
        }
    }
}

/// Parameter groups that can be toggled
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterGroup {
    /// Camera poses (rotation/translation)
    CameraPoses,
    /// Focal length and distortion parameters
    FocalLengthAndDistortion,
    /// Shift parameters (principal point)
    ShiftParameters,
    /// Vignetting correction
    Vignetting,
    /// Chromatic aberration correction
    ChromaticAberration,
}

/// Settings for a specific parameter group
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParameterGroupSettings {
    pub group: ParameterGroup,
    pub enabled: bool,
    pub description: String,
}

/// Image/group selection for optimization
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OptimizationSelection {
    /// Specific image indices to optimize (None = all)
    pub image_indices: Option<BTreeSet<u32>>,
    /// Specific lens groups to optimize (None = all)
    pub lens_group_ids: Option<BTreeSet<String>>,
    /// Optimize only tracks involving selected images
    pub tracks_only_selected: bool,
}

/// Complete optimizer settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizerSettings {
    pub preset: OptimizerPreset,
    pub parameter_groups: Vec<ParameterGroupSettings>,
    pub selection: OptimizationSelection,
    pub custom_iterations: Option<u32>,
    pub custom_convergence_threshold: Option<f64>,
}

impl Default for OptimizerSettings {
    fn default() -> Self {
        Self::from_preset(OptimizerPreset::Accurate)
    }
}

impl OptimizerSettings {
    /// Create settings from a preset
    pub fn from_preset(preset: OptimizerPreset) -> Self {
        let parameter_groups = match preset {
            OptimizerPreset::Fast => vec![
                ParameterGroupSettings {
                    group: ParameterGroup::CameraPoses,
                    enabled: true,
                    description: "Camera poses".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::FocalLengthAndDistortion,
                    enabled: false,
                    description: "Focal length & distortion".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::ShiftParameters,
                    enabled: false,
                    description: "Shift parameters".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::Vignetting,
                    enabled: false,
                    description: "Vignetting".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::ChromaticAberration,
                    enabled: false,
                    description: "Chromatic aberration".to_string(),
                },
            ],
            OptimizerPreset::Accurate => vec![
                ParameterGroupSettings {
                    group: ParameterGroup::CameraPoses,
                    enabled: true,
                    description: "Camera poses".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::FocalLengthAndDistortion,
                    enabled: true,
                    description: "Focal length & distortion".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::ShiftParameters,
                    enabled: false,
                    description: "Shift parameters".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::Vignetting,
                    enabled: false,
                    description: "Vignetting".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::ChromaticAberration,
                    enabled: false,
                    description: "Chromatic aberration".to_string(),
                },
            ],
            OptimizerPreset::Manual => vec![
                ParameterGroupSettings {
                    group: ParameterGroup::CameraPoses,
                    enabled: true,
                    description: "Camera poses".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::FocalLengthAndDistortion,
                    enabled: true,
                    description: "Focal length & distortion".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::ShiftParameters,
                    enabled: true,
                    description: "Shift parameters".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::Vignetting,
                    enabled: true,
                    description: "Vignetting".to_string(),
                },
                ParameterGroupSettings {
                    group: ParameterGroup::ChromaticAberration,
                    enabled: true,
                    description: "Chromatic aberration".to_string(),
                },
            ],
        };

        let (iterations, threshold) = match preset {
            OptimizerPreset::Fast => (Some(10), Some(1e-4)),
            OptimizerPreset::Accurate => (Some(50), Some(1e-6)),
            OptimizerPreset::Manual => (None, None),
        };

        OptimizerSettings {
            preset,
            parameter_groups,
            selection: OptimizationSelection::default(),
            custom_iterations: iterations,
            custom_convergence_threshold: threshold,
        }
    }

    /// Toggle a parameter group
    pub fn toggle_group(&mut self, group: ParameterGroup, enabled: bool) {
        if let Some(setting) = self.parameter_groups.iter_mut().find(|g| g.group == group) {
            setting.enabled = enabled;
        }
        // Switch to manual preset when user customizes
        if self.preset != OptimizerPreset::Manual {
            self.preset = OptimizerPreset::Manual;
        }
    }

    /// Check if a parameter group is enabled
    pub fn is_group_enabled(&self, group: ParameterGroup) -> bool {
        self.parameter_groups
            .iter()
            .find(|g| g.group == group)
            .map(|g| g.enabled)
            .unwrap_or(false)
    }

    /// Set selection for optimization
    pub fn set_selection(&mut self, selection: OptimizationSelection) {
        self.selection = selection;
        if self.preset != OptimizerPreset::Manual {
            self.preset = OptimizerPreset::Manual;
        }
    }

    /// Convert to OptimizeV1 for observations schema
    pub fn to_optimize_v1(&self) -> OptimizeV1 {
        let self_calib = if self.is_group_enabled(ParameterGroup::FocalLengthAndDistortion) {
            if self.is_group_enabled(ParameterGroup::ShiftParameters) {
                "full".to_string()
            } else {
                "focal+dist".to_string()
            }
        } else if self.is_group_enabled(ParameterGroup::FocalLengthAndDistortion) {
            "focal".to_string()
        } else {
            "off".to_string()
        };

        let regularization = match self.preset {
            OptimizerPreset::Fast => LensRegularizationV1 {
                k_sigma: 0.5,
                pp_sigma_px: 100.0,
                f_sigma: 0.1,
            },
            OptimizerPreset::Accurate => LensRegularizationV1 {
                k_sigma: 0.1,
                pp_sigma_px: 50.0,
                f_sigma: 0.05,
            },
            OptimizerPreset::Manual => LensRegularizationV1 {
                k_sigma: 0.1,
                pp_sigma_px: 50.0,
                f_sigma: 0.05,
            },
        };

        OptimizeV1 {
            optimize_poses: self.is_group_enabled(ParameterGroup::CameraPoses),
            fixed_images: self
                .selection
                .image_indices
                .clone()
                .unwrap_or_default()
                .into_iter()
                .collect(),
            optimize_lens: self.is_group_enabled(ParameterGroup::FocalLengthAndDistortion),
            optimize_distortion: self.is_group_enabled(ParameterGroup::FocalLengthAndDistortion),
            optimize_principal_point: self.is_group_enabled(ParameterGroup::ShiftParameters),
            optimize_shift: self.is_group_enabled(ParameterGroup::ShiftParameters),
            optimize_viewpoint: false,
            viewpoint_plane_axis: "z".to_string(),
            robust_loss: "huber".to_string(),
            lens_regularization: regularization,
            self_calib,
            self_calib_iters: self.custom_iterations.unwrap_or(5),
            optimize_rolling_shutter: false,
            viewpoint_modes: std::collections::BTreeMap::new(),
        }
    }

    /// Get recommended iterations based on preset
    pub fn recommended_iterations(&self) -> u32 {
        self.custom_iterations.unwrap_or(match self.preset {
            OptimizerPreset::Fast => 10,
            OptimizerPreset::Accurate => 50,
            OptimizerPreset::Manual => 50,
        })
    }

    /// Get recommended convergence threshold
    pub fn recommended_convergence_threshold(&self) -> f64 {
        self.custom_convergence_threshold
            .unwrap_or(match self.preset {
                OptimizerPreset::Fast => 1e-4,
                OptimizerPreset::Accurate => 1e-6,
                OptimizerPreset::Manual => 1e-6,
            })
    }
}

/// Builder for optimizer settings
#[derive(Debug, Default)]
pub struct OptimizerSettingsBuilder {
    preset: Option<OptimizerPreset>,
    parameter_groups: Vec<ParameterGroupSettings>,
    selection: OptimizationSelection,
    custom_iterations: Option<u32>,
    custom_convergence_threshold: Option<f64>,
}

impl OptimizerSettingsBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn preset(mut self, preset: OptimizerPreset) -> Self {
        self.preset = Some(preset);
        self
    }

    pub fn enable_group(mut self, group: ParameterGroup) -> Self {
        if let Some(existing) = self.parameter_groups.iter_mut().find(|g| g.group == group) {
            existing.enabled = true;
        } else {
            self.parameter_groups.push(ParameterGroupSettings {
                group,
                enabled: true,
                description: format!("{:?}", group),
            });
        }
        self
    }

    pub fn disable_group(mut self, group: ParameterGroup) -> Self {
        if let Some(existing) = self.parameter_groups.iter_mut().find(|g| g.group == group) {
            existing.enabled = false;
        }
        self
    }

    pub fn select_images(mut self, indices: BTreeSet<u32>) -> Self {
        self.selection.image_indices = Some(indices);
        self
    }

    pub fn select_lens_groups(mut self, ids: BTreeSet<String>) -> Self {
        self.selection.lens_group_ids = Some(ids);
        self
    }

    pub fn iterations(mut self, iterations: u32) -> Self {
        self.custom_iterations = Some(iterations);
        self
    }

    pub fn convergence_threshold(mut self, threshold: f64) -> Self {
        self.custom_convergence_threshold = Some(threshold);
        self
    }

    pub fn build(self) -> OptimizerSettings {
        let preset = self.preset.unwrap_or(OptimizerPreset::Manual);
        let mut settings = if self.parameter_groups.is_empty() {
            let mut s = OptimizerSettings::from_preset(preset);
            s.selection = self.selection;
            s
        } else {
            OptimizerSettings {
                preset: OptimizerPreset::Manual,
                parameter_groups: self.parameter_groups,
                selection: self.selection,
                custom_iterations: self.custom_iterations,
                custom_convergence_threshold: self.custom_convergence_threshold,
            }
        };

        settings.preset = preset;
        if self.custom_iterations.is_some() {
            settings.custom_iterations = self.custom_iterations;
        }
        if self.custom_convergence_threshold.is_some() {
            settings.custom_convergence_threshold = self.custom_convergence_threshold;
        }

        settings
    }
}

/// Optimization state tracking
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizationState {
    pub iteration: u32,
    pub total_iterations: u32,
    pub current_cost: f64,
    pub previous_cost: f64,
    pub converged: bool,
    pub parameter_groups_active: Vec<ParameterGroup>,
}

/// Manager for optimization operations
pub struct OptimizerManager;

impl OptimizerManager {
    /// Filter cameras based on selection
    pub fn filter_cameras_by_selection(
        cameras: &[CameraPose],
        selection: &OptimizationSelection,
    ) -> Vec<CameraPose> {
        if let Some(ref indices) = selection.image_indices {
            cameras
                .iter()
                .enumerate()
                .map(|(idx, cam)| {
                    if indices.contains(&(idx as u32)) {
                        cam.clone()
                    } else {
                        // Return camera with fixed identity rotation for non-selected
                        CameraPose {
                            rotation: cam.rotation,
                            focal_length_px: cam.focal_length_px,
                            lens: cam.lens,
                            ca: cam.ca,
                            translation: None,
                        }
                    }
                })
                .collect()
        } else {
            cameras.to_vec()
        }
    }

    /// Get which images will be optimized
    pub fn get_optimized_image_indices(
        total_images: usize,
        selection: &OptimizationSelection,
    ) -> BTreeSet<u32> {
        if let Some(ref indices) = selection.image_indices {
            indices.clone()
        } else {
            (0..total_images as u32).collect()
        }
    }

    /// Check if an image is in the optimization set
    pub fn is_image_optimized(image_idx: u32, selection: &OptimizationSelection) -> bool {
        if let Some(ref indices) = selection.image_indices {
            indices.contains(&image_idx)
        } else {
            true
        }
    }
}

/// Golden project files for roundtrip testing
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoldenOptimizerSettings {
    pub version: u32,
    pub settings: OptimizerSettings,
}

impl GoldenOptimizerSettings {
    pub fn new(settings: OptimizerSettings) -> Self {
        GoldenOptimizerSettings {
            version: 1,
            settings,
        }
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)
    }

    pub fn load(path: &std::path::Path) -> std::io::Result<Self> {
        let json = std::fs::read_to_string(path)?;
        let settings: GoldenOptimizerSettings = serde_json::from_str(&json)?;
        Ok(settings)
    }
}
