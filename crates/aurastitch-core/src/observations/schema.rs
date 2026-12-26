use serde::{Deserialize, Serialize};

use crate::types::CameraPose;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObservationV1 {
    pub image_idx: u32,
    pub point_idx: u32,
    pub x_px: f64,
    pub y_px: f64,
    #[serde(default = "default_weight")]
    pub weight: f64,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub source: String, // "auto" | "manual"
    #[serde(default)]
    pub user_id: Option<String>,
}

fn default_weight() -> f64 {
    1.0
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObservationsV1 {
    pub version: u32, // = 1
    pub observations: Vec<ObservationV1>,
    pub image_sizes: Vec<(u32, u32)>,
    pub initial_cameras: Vec<CameraPose>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensRegularizationV1 {
    #[serde(default = "default_k_sigma")]
    pub k_sigma: f64,
    #[serde(default = "default_pp_sigma_px")]
    pub pp_sigma_px: f64,
    #[serde(default = "default_f_sigma")]
    pub f_sigma: f64,
}

fn default_k_sigma() -> f64 {
    0.2
}
fn default_pp_sigma_px() -> f64 {
    100.0
}
fn default_f_sigma() -> f64 {
    0.2
}

impl Default for LensRegularizationV1 {
    fn default() -> Self {
        Self {
            k_sigma: default_k_sigma(),
            pp_sigma_px: default_pp_sigma_px(),
            f_sigma: default_f_sigma(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ImageViewpointMode {
    /// "Reset": exclude the image's
    /// viewpoint parameters from optimization AND zero them on the next solve.
    Reset,
    /// "Keep": exclude the image's viewpoint parameters from optimization but
    /// keep their current values.
    Keep,
    /// "Optimize": include the image's viewpoint parameters in the solve
    /// (the historical global behavior, hence the default).
    #[default]
    Optimize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OptimizeV1 {
    #[serde(default = "default_true")]
    pub optimize_poses: bool,
    #[serde(default)]
    pub fixed_images: Vec<u32>,
    #[serde(default = "default_true")]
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
    pub viewpoint_plane_axis: String, // x|y|z
    #[serde(default = "default_robust_loss")]
    pub robust_loss: String,
    #[serde(default)]
    pub lens_regularization: LensRegularizationV1,
    #[serde(default = "default_self_calib")]
    pub self_calib: String, // off|focal|focal+dist|full
    #[serde(default = "default_self_calib_iters")]
    pub self_calib_iters: u32,

    /// If true, allow the optimizer to adjust rolling shutter parameters on lens groups.
    #[serde(default)]
    pub optimize_rolling_shutter: bool,

    /// Per-image viewpoint participation (Reset / Keep / Optimize): image index →
    /// mode. Empty (older payloads, default) = every image `optimize` — the
    /// historical global behavior, byte-identical. Only meaningful for images
    /// with viewpoint parameters (in `viewpoint_images`); consumed by the V2
    /// translation solve's update masking. V1 (rotation-only) ignores it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub viewpoint_modes: std::collections::BTreeMap<u32, ImageViewpointMode>,
}

impl OptimizeV1 {
    /// Effective per-image viewpoint mode (`Optimize` when unset).
    pub fn viewpoint_mode(&self, image: u32) -> ImageViewpointMode {
        self.viewpoint_modes
            .get(&image)
            .copied()
            .unwrap_or(ImageViewpointMode::Optimize)
    }
}

impl OptimizeV1 {
    pub fn fast() -> Self {
        Self {
            optimize_poses: true,
            fixed_images: vec![],
            optimize_lens: true,
            optimize_distortion: false,
            optimize_principal_point: false,
            optimize_shift: false,
            optimize_viewpoint: false,
            viewpoint_plane_axis: "z".to_string(),
            robust_loss: "none".to_string(),
            lens_regularization: LensRegularizationV1::default(),
            self_calib: "off".to_string(),
            self_calib_iters: 1,
            optimize_rolling_shutter: false,
            viewpoint_modes: std::collections::BTreeMap::new(),
        }
    }

    pub fn accurate() -> Self {
        Self {
            optimize_poses: true,
            fixed_images: vec![],
            optimize_lens: true,
            optimize_distortion: true,
            optimize_principal_point: true,
            optimize_shift: true,
            optimize_viewpoint: true,
            viewpoint_plane_axis: "z".to_string(),
            robust_loss: "huber".to_string(),
            lens_regularization: LensRegularizationV1::default(),
            self_calib: "full".to_string(),
            self_calib_iters: 20,
            optimize_rolling_shutter: false,
            viewpoint_modes: std::collections::BTreeMap::new(),
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_viewpoint_plane_axis() -> String {
    "z".to_string()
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

impl Default for OptimizeV1 {
    fn default() -> Self {
        Self {
            optimize_poses: true,
            fixed_images: vec![],
            optimize_lens: true,
            optimize_distortion: false,
            optimize_principal_point: false,
            optimize_shift: false,
            optimize_viewpoint: false,
            viewpoint_plane_axis: default_viewpoint_plane_axis(),
            robust_loss: default_robust_loss(),
            lens_regularization: LensRegularizationV1::default(),
            self_calib: default_self_calib(),
            self_calib_iters: default_self_calib_iters(),
            optimize_rolling_shutter: false,
            viewpoint_modes: std::collections::BTreeMap::new(),
        }
    }
}

// ---
// Rig constraints

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigSlotConstraintV1 {
    pub id: String,
    /// Fixed rotation that maps a bearing in the camera frame into the rig frame.
    pub rotation_rig_from_cam: [[f64; 3]; 3],
    #[serde(default)]
    pub translation_rig: Option<[f64; 3]>,
    #[serde(default = "default_true")]
    pub lock_rotation: bool,
    #[serde(default = "default_true")]
    pub lock_translation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigConstraintsV1 {
    pub version: u32, // = 1
    pub slots: Vec<RigSlotConstraintV1>,
    /// Instance IDs; indices are referenced by `image_instance`.
    #[serde(default)]
    pub instances: Vec<String>,
    /// Per-image rig instance index.
    #[serde(default)]
    pub image_instance: Vec<Option<u32>>, // len == n_images
    /// Per-image slot index into `slots`.
    #[serde(default)]
    pub image_slot: Vec<Option<u32>>, // len == n_images
}

impl RigConstraintsV1 {
    pub fn validate_basic(&self, n_images: usize) -> Result<(), crate::Error> {
        if self.version != 1 {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("unsupported rig constraints version {}", self.version),
            });
        }
        if self.slots.is_empty() {
            return Err(crate::Error::InvalidControlPoints {
                message: "rig.slots must be non-empty".to_string(),
            });
        }
        if self.image_instance.len() != n_images || self.image_slot.len() != n_images {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "rig image mapping length mismatch: image_instance={} image_slot={} n_images={}",
                    self.image_instance.len(),
                    self.image_slot.len(),
                    n_images
                ),
            });
        }

        let mut slot_ids = std::collections::BTreeSet::new();
        for s in &self.slots {
            if s.id.trim().is_empty() {
                return Err(crate::Error::InvalidControlPoints {
                    message: "rig slot id must be non-empty".to_string(),
                });
            }
            if !slot_ids.insert(s.id.clone()) {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("duplicate rig slot id {}", s.id),
                });
            }
            for v in s.rotation_rig_from_cam.iter().flatten() {
                if !v.is_finite() {
                    return Err(crate::Error::InvalidControlPoints {
                        message: format!("rig slot '{}' has non-finite rotation", s.id),
                    });
                }
            }
            if let Some(t) = s.translation_rig {
                for v in t {
                    if !v.is_finite() {
                        return Err(crate::Error::InvalidControlPoints {
                            message: format!("rig slot '{}' has non-finite translation", s.id),
                        });
                    }
                }
            }
        }

        // Validate mappings and ensure each (instance, slot) pair is assigned at most once.
        let mut used_pairs = std::collections::BTreeSet::<(u32, u32)>::new();
        for i in 0..n_images {
            let inst = self.image_instance[i];
            let slot = self.image_slot[i];
            match (inst, slot) {
                (None, None) => continue,
                (Some(_), None) | (None, Some(_)) => {
                    return Err(crate::Error::InvalidControlPoints {
                        message: format!("image {i} has incomplete rig assignment"),
                    });
                }
                (Some(inst), Some(slot)) => {
                    if self.instances.is_empty() {
                        return Err(crate::Error::InvalidControlPoints {
                            message: "rig.instances must be non-empty when image_instance is set"
                                .to_string(),
                        });
                    }
                    if (inst as usize) >= self.instances.len() {
                        return Err(crate::Error::InvalidControlPoints {
                            message: format!(
                                "image {i} references out-of-range rig instance index {inst}"
                            ),
                        });
                    }
                    if (slot as usize) >= self.slots.len() {
                        return Err(crate::Error::InvalidControlPoints {
                            message: format!(
                                "image {i} references out-of-range rig slot index {slot}"
                            ),
                        });
                    }
                    if !used_pairs.insert((inst, slot)) {
                        return Err(crate::Error::InvalidControlPoints {
                            message: format!(
                                "rig assigns multiple images to the same (instance, slot) pair: inst={inst} slot={slot}"
                            ),
                        });
                    }
                }
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObservationsV2 {
    pub version: u32, // = 2
    pub observations: Vec<ObservationV1>,
    pub image_sizes: Vec<(u32, u32)>,
    pub initial_cameras: Vec<CameraPose>,
    pub lens_groups: Vec<crate::lens::LensGroup>,
    pub image_lens_group_ids: Vec<String>,
    #[serde(default)]
    pub optimize: OptimizeV1,
    /// Indices of images that have viewpoint correction enabled.
    #[serde(default)]
    pub viewpoint_images: Vec<u32>,

    /// Optional multi-camera rig constraints.
    #[serde(default)]
    pub rig: Option<RigConstraintsV1>,
}

/// Persisted alignment solution: the solved camera poses for a project's
/// images, written by `align`/`stitch` so render/export can reuse the
/// alignment instead of re-solving. Guarded by [`Self::inputs_hash`], a
/// fingerprint of the control points and per-image content hashes the solve
/// was derived from; consumers must ignore (and re-solve) when it does not
/// match the current project.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectCameraSolutionV1 {
    pub version: u32, // Newly solved poses use v2 (y-up world frame).
    /// Solved pose per image id (keys match `project.images[].id`).
    pub poses: std::collections::BTreeMap<u32, CameraPose>,
    /// Fingerprint of the alignment inputs (canonical control points JSON +
    /// per-image content hashes + image ids/order).
    pub inputs_hash: String,
    /// Mean reprojection error reported by the solver that produced it.
    pub mean_reprojection_error_px: f64,
    /// Provenance label (detector + solver), informational only.
    pub solver: String,
    /// Deterministic provenance of metadata-seeded initial placement and
    /// gravity-consistent auto-leveling (ADR-0006 semantics: the leveled
    /// poses ARE the solution poses; this records what was applied). Absent
    /// in solutions written before this field existed and in solves without
    /// metadata placement priors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<crate::alignment::metadata_placement::MetadataPlacementSummary>,
}

impl ObservationsV1 {
    pub fn validate_basic(&self) -> Result<(), crate::Error> {
        if self.version != 1 {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("unsupported observations version {}", self.version),
            });
        }
        if self.image_sizes.len() != self.initial_cameras.len() {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "image_sizes/initial_cameras length mismatch: {} vs {}",
                    self.image_sizes.len(),
                    self.initial_cameras.len()
                ),
            });
        }
        let n_images = self.image_sizes.len();
        if n_images < 2 {
            return Err(crate::Error::InvalidControlPoints {
                message: "need at least 2 images".to_string(),
            });
        }
        for (idx, o) in self.observations.iter().enumerate() {
            if (o.image_idx as usize) >= n_images {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!(
                        "observation {idx} references out-of-range image {}",
                        o.image_idx
                    ),
                });
            }
            if !(o.x_px.is_finite() && o.y_px.is_finite()) {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("observation {idx} has non-finite coordinates"),
                });
            }
            if !(o.weight.is_finite() && o.weight > 0.0) {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("observation {idx} has invalid weight {}", o.weight),
                });
            }
        }

        Ok(())
    }

    pub fn group_by_track(&self) -> std::collections::BTreeMap<u32, Vec<&ObservationV1>> {
        let mut by: std::collections::BTreeMap<u32, Vec<&ObservationV1>> =
            std::collections::BTreeMap::new();
        for o in &self.observations {
            by.entry(o.point_idx).or_default().push(o);
        }
        for v in by.values_mut() {
            v.sort_by(|a, b| {
                (a.image_idx)
                    .cmp(&b.image_idx)
                    .then_with(|| a.x_px.total_cmp(&b.x_px))
                    .then_with(|| a.y_px.total_cmp(&b.y_px))
            });
        }
        by
    }
}

impl ObservationsV2 {
    pub fn validate_basic(&self) -> Result<(), crate::Error> {
        if self.version != 2 {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("unsupported observations version {}", self.version),
            });
        }
        if self.image_sizes.len() != self.initial_cameras.len() {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "image_sizes/initial_cameras length mismatch: {} vs {}",
                    self.image_sizes.len(),
                    self.initial_cameras.len()
                ),
            });
        }
        if self.image_sizes.len() != self.image_lens_group_ids.len() {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "image_sizes/image_lens_group_ids length mismatch: {} vs {}",
                    self.image_sizes.len(),
                    self.image_lens_group_ids.len()
                ),
            });
        }
        let n_images = self.image_sizes.len();
        if n_images < 2 {
            return Err(crate::Error::InvalidControlPoints {
                message: "need at least 2 images".to_string(),
            });
        }
        let mut group_ids = std::collections::BTreeSet::new();
        for g in &self.lens_groups {
            if !group_ids.insert(g.id.clone()) {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("duplicate lens group id {}", g.id),
                });
            }
        }
        if self.lens_groups.is_empty() {
            return Err(crate::Error::InvalidControlPoints {
                message: "need at least 1 lens group".to_string(),
            });
        }
        for (idx, gid) in self.image_lens_group_ids.iter().enumerate() {
            if !group_ids.contains(gid) {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("image {idx} references unknown lens group id {gid}"),
                });
            }
        }
        for (idx, o) in self.observations.iter().enumerate() {
            if (o.image_idx as usize) >= n_images {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!(
                        "observation {idx} references out-of-range image {}",
                        o.image_idx
                    ),
                });
            }
            if !(o.x_px.is_finite() && o.y_px.is_finite()) {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("observation {idx} has non-finite coordinates"),
                });
            }
            if !(o.weight.is_finite() && o.weight > 0.0) {
                return Err(crate::Error::InvalidControlPoints {
                    message: format!("observation {idx} has invalid weight {}", o.weight),
                });
            }
        }

        if let Some(rig) = self.rig.as_ref() {
            rig.validate_basic(n_images)?;
        }
        Ok(())
    }

    pub fn group_by_track(&self) -> std::collections::BTreeMap<u32, Vec<&ObservationV1>> {
        let mut by: std::collections::BTreeMap<u32, Vec<&ObservationV1>> =
            std::collections::BTreeMap::new();
        for o in &self.observations {
            by.entry(o.point_idx).or_default().push(o);
        }
        for v in by.values_mut() {
            v.sort_by(|a, b| {
                (a.image_idx)
                    .cmp(&b.image_idx)
                    .then_with(|| a.x_px.total_cmp(&b.x_px))
                    .then_with(|| a.y_px.total_cmp(&b.y_px))
            });
        }
        by
    }

    /// Rebuild the track-shaped [`crate::observations::ObservationsGraph`]
    /// from the flat schema form (inverse of the graph-to-schema mapping).
    pub fn to_graph(&self) -> crate::observations::ObservationsGraph {
        let mut by_point: std::collections::BTreeMap<u32, Vec<ObservationV1>> =
            std::collections::BTreeMap::new();
        for o in &self.observations {
            by_point.entry(o.point_idx).or_default().push(o.clone());
        }
        let tracks = by_point
            .into_iter()
            .map(|(point_idx, mut obs)| {
                obs.sort_by(|a, b| {
                    (a.image_idx)
                        .cmp(&b.image_idx)
                        .then_with(|| a.x_px.total_cmp(&b.x_px))
                        .then_with(|| a.y_px.total_cmp(&b.y_px))
                });
                crate::observations::Track {
                    id: point_idx,
                    observations: obs
                        .into_iter()
                        .map(|o| crate::observations::Observation2D {
                            image_idx: o.image_idx,
                            x_px: o.x_px,
                            y_px: o.y_px,
                            weight: o.weight,
                            enabled: o.enabled,
                            source: if o.source == "manual" {
                                crate::observations::ObsSource::ManualControlPoint
                            } else {
                                crate::observations::ObsSource::AutoMatch
                            },
                            user_id: o.user_id,
                        })
                        .collect(),
                }
            })
            .collect();
        crate::observations::ObservationsGraph {
            image_sizes: self.image_sizes.clone(),
            initial_cameras: self.initial_cameras.clone(),
            tracks,
        }
    }
}

impl ObservationsV1 {
    pub fn from_graph(graph: &crate::observations::ObservationsGraph) -> Self {
        let mut observations = Vec::new();
        for t in &graph.tracks {
            for o in &t.observations {
                observations.push(ObservationV1 {
                    image_idx: o.image_idx,
                    point_idx: t.id,
                    x_px: o.x_px,
                    y_px: o.y_px,
                    weight: o.weight,
                    enabled: o.enabled,
                    source: o.source.as_str().to_string(),
                    user_id: o.user_id.clone(),
                });
            }
        }

        observations.sort_by(|a, b| {
            (a.point_idx)
                .cmp(&b.point_idx)
                .then_with(|| a.image_idx.cmp(&b.image_idx))
                .then_with(|| a.x_px.total_cmp(&b.x_px))
                .then_with(|| a.y_px.total_cmp(&b.y_px))
        });

        ObservationsV1 {
            version: 1,
            observations,
            image_sizes: graph.image_sizes.clone(),
            initial_cameras: graph.initial_cameras.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_basic_rejects_wrong_version() {
        let obs = ObservationsV1 {
            version: 2,
            observations: vec![],
            image_sizes: vec![(10, 10), (10, 10)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ],
        };
        let err = obs.validate_basic().unwrap_err();
        assert!(err.to_string().contains("unsupported observations version"));
    }

    #[test]
    fn observations_v2_validation_checks_lens_group_mapping() {
        let p = crate::lens::LensParams::from_image_size_default(10, 10);
        let obs = ObservationsV2 {
            version: 2,
            observations: vec![],
            image_sizes: vec![(10, 10), (10, 10)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                },
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: OptimizeV1::default(),
            viewpoint_images: vec![],
            rig: None,
        };
        obs.validate_basic().unwrap();
    }

    /// Default `viewpoint_modes` is an empty map that is skipped when
    /// serializing (byte-identical payloads) and reads back as `optimize`
    /// for every image.
    #[test]
    fn optimize_viewpoint_modes_default_is_skipped_and_reads_as_optimize() {
        let optimize: OptimizeV1 = serde_json::from_str("{}").unwrap();
        assert!(optimize.viewpoint_modes.is_empty());
        assert_eq!(
            optimize.viewpoint_mode(3),
            crate::observations::schema::ImageViewpointMode::Optimize
        );

        let json = serde_json::to_string(&optimize).unwrap();
        assert!(!json.contains("viewpoint_modes"));
    }

    /// Explicit modes round-trip, and unknown mode strings are rejected
    /// rather than silently treated as a default.
    #[test]
    fn optimize_viewpoint_modes_roundtrip_and_reject_unknown() {
        let mut optimize = OptimizeV1::default();
        optimize
            .viewpoint_modes
            .insert(1, ImageViewpointMode::Reset);
        optimize.viewpoint_modes.insert(2, ImageViewpointMode::Keep);

        let json = serde_json::to_string(&optimize).unwrap();
        assert!(json.contains("viewpoint_modes"));
        let back: OptimizeV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.viewpoint_mode(1), ImageViewpointMode::Reset);
        assert_eq!(back.viewpoint_mode(2), ImageViewpointMode::Keep);
        assert_eq!(back.viewpoint_mode(0), ImageViewpointMode::Optimize);

        let err =
            serde_json::from_str::<OptimizeV1>(r#"{"viewpoint_modes": {"1": "level_second"}}"#)
                .unwrap_err();
        assert!(err.to_string().contains("unknown variant"));
    }
}
