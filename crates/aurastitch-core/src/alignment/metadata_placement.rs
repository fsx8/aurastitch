use std::collections::{BTreeMap, BTreeSet};

use nalgebra::Vector3;
use serde::{Deserialize, Serialize};

use crate::alignment::pairs::ImagePair;
use crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg;
use crate::types::CameraPose;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct MetadataPlacementPrior {
    pub image_idx: u32,
    #[serde(default)]
    pub yaw_deg: Option<f64>,
    #[serde(default)]
    pub pitch_deg: Option<f64>,
    #[serde(default)]
    pub roll_deg: Option<f64>,
    #[serde(default)]
    pub confidence: f32,
    #[serde(default)]
    pub source_kind: crate::exif::CapturePoseSourceKind,
    #[serde(default)]
    pub tags_used: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MetadataPlacementConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub already_positioned: bool,
    #[serde(default)]
    pub priors: Vec<MetadataPlacementPrior>,
    #[serde(default = "default_min_confidence")]
    pub min_confidence: f32,
    #[serde(default = "default_max_pair_angle_deg")]
    pub max_pair_angle_deg: f32,
    #[serde(default = "default_neighbor_budget")]
    pub neighbor_budget: u32,
    /// Gravity-consistent auto-level ("level horizon"): when
    /// roll/pitch priors exist for every image of the solve, rotate the world
    /// after the solve so the average prior-derived horizon is level. Opt out
    /// per project (`metadata_placement.auto_level=false`) or per invocation
    /// (CLI `--no-auto-level`).
    #[serde(default = "default_true")]
    pub auto_level: bool,
}

impl Default for MetadataPlacementConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            already_positioned: false,
            priors: Vec::new(),
            min_confidence: default_min_confidence(),
            max_pair_angle_deg: default_max_pair_angle_deg(),
            neighbor_budget: default_neighbor_budget(),
            auto_level: default_true(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct MetadataPlacementSummary {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub already_positioned: bool,
    #[serde(default)]
    pub pair_search_restricted: bool,
    #[serde(default)]
    pub images_with_priors: u32,
    #[serde(default)]
    pub images_used_for_initialization: u32,
    #[serde(default)]
    pub candidate_pairs: u32,
    #[serde(default)]
    pub sources: BTreeMap<String, u32>,
    #[serde(default)]
    pub tags_used: Vec<String>,
    /// Gravity-consistent auto-level outcome: `true` when the world was
    /// rotated so the average prior-derived horizon is level (requires
    /// roll/pitch priors for every image of the solve).
    #[serde(default)]
    pub auto_level_applied: bool,
    /// Source of the leveling rotation, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_level_source: Option<String>,
    /// Mean tilt of the prior-derived camera-up directions from world up
    /// before leveling, in degrees (0.0 when no plan was computed).
    #[serde(default)]
    pub auto_level_mean_tilt_before_deg: f64,
}

fn default_true() -> bool {
    true
}

fn default_min_confidence() -> f32 {
    0.45
}

fn default_max_pair_angle_deg() -> f32 {
    55.0
}

fn default_neighbor_budget() -> u32 {
    3
}

/// Deterministic gravity-consistent auto-level plan computed from pose priors
/// ("roughly positioned + level horizon").
///
/// The plan is a pure function of the priors: the average of the
/// prior-derived camera-up directions defines the world's gravity estimate,
/// and the leveling rotation maps that estimate back onto world up. It is
/// applied to the SOLVED poses after bundle adjustment, so it never changes
/// relative camera geometry (all rotations move by the same world rotation)
/// and the solver's own reprojection metric stays valid.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoLevelPlan {
    /// Whether the leveling rotation should be (was) applied.
    pub applied: bool,
    /// World rotation (y-up solver frame, ADR-0011) applied to every camera
    /// rotation (and translation) when `applied`; identity otherwise.
    pub rotation: nalgebra::Matrix3<f64>,
    /// Images whose usable prior carried a pitch or roll value.
    pub images_with_pitch_roll_priors: u32,
    /// Mean tilt of the prior-derived camera-up directions from world up,
    /// before leveling (degrees).
    pub mean_up_tilt_before_deg: f64,
    /// Deterministic reason leveling was not applied (also set when the mean
    /// tilt is already below the activation threshold).
    pub skipped_reason: Option<&'static str>,
}

/// Mean-up tilt below this is treated as already level (no rotation applied).
pub(crate) const AUTO_LEVEL_MIN_TILT_DEG: f64 = 0.05;
/// A camera-up direction deviating more than this from the mean up means the
/// priors do not agree on gravity (mixed orientations); leveling is skipped.
const AUTO_LEVEL_MAX_UP_DEVIATION_DEG: f64 = 45.0;
/// The mean camera-up must keep at least this vertical component (mean tilt
/// at most ~87deg) for a level horizon to exist in view; near-nadir sets
/// (whose horizon is out of frame, up to float noise) are left untouched.
const AUTO_LEVEL_MIN_MEAN_UP_VERTICAL: f64 = 0.05;
/// Means with a vanishing sum of up-directions carry no usable gravity
/// reference (perfectly opposing tilts); leveling is skipped.
const AUTO_LEVEL_MIN_MEAN_UP_NORM: f64 = 1e-9;

impl AutoLevelPlan {
    fn skipped(
        reason: &'static str,
        images_with_pitch_roll_priors: u32,
        mean_up_tilt_before_deg: f64,
    ) -> Self {
        Self {
            applied: false,
            rotation: nalgebra::Matrix3::identity(),
            images_with_pitch_roll_priors,
            mean_up_tilt_before_deg,
            skipped_reason: Some(reason),
        }
    }
}

/// Compute the deterministic auto-level plan from usable priors.
///
/// Leveling activates only when every image `0..num_images` has a usable
/// prior carrying a pitch or roll value; otherwise the plan is a no-op and
/// projects without (complete) metadata keep solving exactly as before.
pub fn auto_level_plan(num_images: u32, config: Option<&MetadataPlacementConfig>) -> AutoLevelPlan {
    let Some(config) = config else {
        return AutoLevelPlan::skipped("no_metadata_placement_config", 0, 0.0);
    };
    if !config.enabled || !config.auto_level {
        return AutoLevelPlan::skipped("disabled", 0, 0.0);
    }
    let priors = usable_priors(Some(config));
    if num_images == 0 {
        return AutoLevelPlan::skipped("no_images", 0, 0.0);
    }

    // Prior rotation per image (identity rows for missing images), following
    // `apply_priors_to_cameras`: missing axes default to 0 and the rotation
    // goes through `rotation_matrix_from_yaw_pitch_roll_deg` (y-up) so the
    // plan lives in the same frame as the solver.
    let mut ups = Vec::with_capacity(num_images as usize);
    let mut images_with_pitch_roll = 0u32;
    for idx in 0..num_images {
        let Some(prior) = priors.get(&idx) else {
            return AutoLevelPlan::skipped(
                "incomplete_prior_coverage",
                images_with_pitch_roll,
                0.0,
            );
        };
        if prior.pitch_deg.is_none() && prior.roll_deg.is_none() {
            return AutoLevelPlan::skipped(
                "incomplete_pitch_roll_coverage",
                images_with_pitch_roll,
                0.0,
            );
        }
        images_with_pitch_roll += 1;
        let rotation = rotation_matrix_from_yaw_pitch_roll_deg(
            prior.yaw_deg.unwrap_or(0.0),
            prior.pitch_deg.unwrap_or(0.0),
            prior.roll_deg.unwrap_or(0.0),
        );
        ups.push(rotation * Vector3::new(0.0, 1.0, 0.0));
    }

    let sum = ups.iter().fold(Vector3::zeros(), |acc, up| acc + up);
    let norm = sum.norm();
    if !norm.is_finite() || norm <= AUTO_LEVEL_MIN_MEAN_UP_NORM {
        return AutoLevelPlan::skipped("degenerate_mean_up", images_with_pitch_roll, 0.0);
    }
    let mean_up = sum / norm;

    // Coherence: every camera-up must roughly agree with the mean, otherwise
    // the set has no single gravity reference (e.g. mixed horizon + nadir
    // shots) and "leveling" would be meaningless.
    for up in &ups {
        let deviation = up.dot(&mean_up).clamp(-1.0, 1.0).acos().to_degrees();
        if deviation > AUTO_LEVEL_MAX_UP_DEVIATION_DEG {
            return AutoLevelPlan::skipped(
                "inconsistent_up_directions",
                images_with_pitch_roll,
                0.0,
            );
        }
    }

    // A mean up with (near-)zero or negative vertical component has no level
    // horizon in view (pure nadir / overhead sets); leveling those would
    // swing the content band, so it is skipped.
    if mean_up.y < AUTO_LEVEL_MIN_MEAN_UP_VERTICAL {
        return AutoLevelPlan::skipped("no_level_horizon", images_with_pitch_roll, 0.0);
    }

    let tilt_rad = (mean_up.y).clamp(-1.0, 1.0).acos();
    let tilt_deg = tilt_rad.to_degrees();
    if tilt_deg < AUTO_LEVEL_MIN_TILT_DEG {
        return AutoLevelPlan::skipped("already_level", images_with_pitch_roll, tilt_deg);
    }

    // Rotation about axis (mean_up x world_up) by the tilt angle maps the
    // mean camera-up onto world up: the horizon becomes level while the
    // average yaw direction is preserved (the axis is horizontal).
    let Some(rotation) = rotation_leveling_up_to_world_up(mean_up) else {
        // tilt >= MIN_TILT guarantees a non-degenerate axis; kept as a guard.
        return AutoLevelPlan::skipped("degenerate_axis", images_with_pitch_roll, tilt_deg);
    };

    // Sanity: the rotation must map mean_up onto world up.
    let world_up = Vector3::new(0.0, 1.0, 0.0);
    let leveled = rotation * mean_up;
    debug_assert!(
        (leveled - world_up).norm() < 1e-9,
        "leveling rotation must map the mean camera-up onto world up"
    );
    AutoLevelPlan {
        applied: true,
        rotation,
        images_with_pitch_roll_priors: images_with_pitch_roll,
        mean_up_tilt_before_deg: tilt_deg,
        skipped_reason: None,
    }
}

/// The single shared leveling rotation (ADR-0017 shape) that maps the unit
/// direction `up` onto world up (y-up solver frame): an axis-angle rotation
/// about the horizontal axis `up x world_up`, which levels the horizon while
/// preserving the average yaw direction (the axis is horizontal, so yaw is a
/// free gauge DOF and stays put). Shared by the metadata auto-level plan and
/// the optimizer level-second-pass. Returns `None` for a
/// degenerate axis (`up` already parallel to world up within float noise).
pub(crate) fn rotation_leveling_up_to_world_up(up: Vector3<f64>) -> Option<nalgebra::Matrix3<f64>> {
    let world_up = Vector3::new(0.0, 1.0, 0.0);
    let tilt_rad = up.y.clamp(-1.0, 1.0).acos();
    let axis = up.cross(&world_up);
    let axis_norm = axis.norm();
    if !axis_norm.is_finite() || axis_norm <= AUTO_LEVEL_MIN_MEAN_UP_NORM {
        return None;
    }
    let axis = axis / axis_norm;
    Some(
        nalgebra::Rotation3::from_axis_angle(&nalgebra::Unit::new_normalize(axis), tilt_rad)
            .into_inner(),
    )
}

/// Largest correction the solved-pose camera-up fallback applies. A larger
/// mean tilt means the set has no shared "held level" convention (e.g. mixed
/// sensor orientations) and the first-camera gauge is kept.
const CAMERA_UP_FALLBACK_MAX_TILT_DEG: f64 = 45.0;

/// Fallback auto-level from the SOLVED poses alone, for sets with neither
/// complete gravity metadata nor an image-line estimate: it
/// assumes the camera was held level on average instead of inheriting the
/// first frame's roll.
///
/// The gravity estimate is the mean of the solved camera-up directions
/// (`R * y`, the same quantity the metadata plan averages from priors), after
/// dropping cameras whose up deviates more than 45 degrees from the first mean
/// (zenith/nadir or rotated frames carry no horizon convention). Measured on
/// 12 capture sets against reference renders: median 1.4 degrees from
/// the reference horizon versus 4.0 degrees for the first-camera gauge
/// (Slovenia 13.2 -> 3.7, VV-012 10.7 -> 1.4, VV-006 7.0 -> 0.1).
///
/// Deterministic, pure function of the poses; never changes relative
/// geometry (the caller applies `plan.rotation` to every pose).
pub fn camera_up_fallback_plan(cameras: &[crate::types::CameraPose]) -> AutoLevelPlan {
    if cameras.len() < 2 {
        return AutoLevelPlan::skipped("too_few_cameras", 0, 0.0);
    }
    let ups: Vec<Vector3<f64>> = cameras
        .iter()
        .map(|c| {
            // Column 1 of the world-from-camera rotation: the camera's up.
            Vector3::new(c.rotation[0][1], c.rotation[1][1], c.rotation[2][1])
        })
        .filter(|u| u.iter().all(|v| v.is_finite()))
        .collect();
    let mean = |ups: &[&Vector3<f64>]| -> Option<Vector3<f64>> {
        let sum = ups.iter().fold(Vector3::zeros(), |acc, u| acc + **u);
        let norm = sum.norm();
        (norm.is_finite() && norm > AUTO_LEVEL_MIN_MEAN_UP_NORM).then(|| sum / norm)
    };
    let all: Vec<&Vector3<f64>> = ups.iter().collect();
    let Some(first) = mean(&all) else {
        return AutoLevelPlan::skipped("degenerate_mean_up", 0, 0.0);
    };
    let min_cos = AUTO_LEVEL_MAX_UP_DEVIATION_DEG.to_radians().cos();
    let coherent: Vec<&Vector3<f64>> = ups.iter().filter(|u| u.dot(&first) >= min_cos).collect();
    let used = coherent.len() as u32;
    if coherent.len() < 2 || coherent.len() * 2 < ups.len() {
        return AutoLevelPlan::skipped("inconsistent_up_directions", used, 0.0);
    }
    let Some(mean_up) = mean(&coherent) else {
        return AutoLevelPlan::skipped("degenerate_mean_up", used, 0.0);
    };
    if mean_up.y < AUTO_LEVEL_MIN_MEAN_UP_VERTICAL {
        return AutoLevelPlan::skipped("no_level_horizon", used, 0.0);
    }
    let tilt_deg = mean_up.y.clamp(-1.0, 1.0).acos().to_degrees();
    if tilt_deg < AUTO_LEVEL_MIN_TILT_DEG {
        return AutoLevelPlan::skipped("already_level", used, tilt_deg);
    }
    if tilt_deg > CAMERA_UP_FALLBACK_MAX_TILT_DEG {
        return AutoLevelPlan::skipped("implausible_tilt", used, tilt_deg);
    }
    let Some(rotation) = rotation_leveling_up_to_world_up(mean_up) else {
        return AutoLevelPlan::skipped("degenerate_axis", used, tilt_deg);
    };
    AutoLevelPlan {
        applied: true,
        rotation,
        images_with_pitch_roll_priors: used,
        mean_up_tilt_before_deg: tilt_deg,
        skipped_reason: None,
    }
}

pub fn usable_priors(
    config: Option<&MetadataPlacementConfig>,
) -> BTreeMap<u32, &MetadataPlacementPrior> {
    let Some(config) = config else {
        return BTreeMap::new();
    };
    if !config.enabled {
        return BTreeMap::new();
    }
    config
        .priors
        .iter()
        .filter(|prior| prior.confidence >= config.min_confidence)
        .map(|prior| (prior.image_idx, prior))
        .collect()
}

pub fn apply_priors_to_cameras(
    cameras: &mut [CameraPose],
    focal_length_px: f64,
    config: Option<&MetadataPlacementConfig>,
) -> u32 {
    let priors = usable_priors(config);
    let mut applied = 0u32;
    for (idx, prior) in priors {
        let Some(camera) = cameras.get_mut(idx as usize) else {
            continue;
        };
        let yaw_deg = prior.yaw_deg.unwrap_or(0.0);
        let pitch_deg = prior.pitch_deg.unwrap_or(0.0);
        let roll_deg = prior.roll_deg.unwrap_or(0.0);
        let rotation = rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg, pitch_deg, roll_deg);
        camera.rotation = [
            [rotation[(0, 0)], rotation[(0, 1)], rotation[(0, 2)]],
            [rotation[(1, 0)], rotation[(1, 1)], rotation[(1, 2)]],
            [rotation[(2, 0)], rotation[(2, 1)], rotation[(2, 2)]],
        ];
        camera.focal_length_px = focal_length_px.max(1.0);
        applied += 1;
    }
    applied
}

pub fn guided_pairs(
    num_images: u32,
    max_pairs_per_image: u32,
    sequential_window: u32,
    config: Option<&MetadataPlacementConfig>,
) -> Option<Vec<ImagePair>> {
    let config = config?;
    if !config.enabled || !config.already_positioned {
        return None;
    }

    let priors = usable_priors(Some(config));
    if priors.len() < 2 {
        return None;
    }

    let mut pairs = BTreeSet::new();
    let fallback_window = sequential_window.max(1).min(max_pairs_per_image.max(1));
    let neighbor_budget = config
        .neighbor_budget
        .max(1)
        .min(max_pairs_per_image.max(1));

    for image_idx in 0..num_images {
        if let Some(prior) = priors.get(&image_idx) {
            let mut candidates: Vec<(f64, u32)> = priors
                .iter()
                .filter_map(|(&other_idx, other)| {
                    if other_idx == image_idx {
                        return None;
                    }
                    pair_distance_deg(prior, other).and_then(|distance| {
                        if distance <= config.max_pair_angle_deg as f64 {
                            Some((distance, other_idx))
                        } else {
                            None
                        }
                    })
                })
                .collect();
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, other_idx) in candidates.into_iter().take(neighbor_budget as usize) {
                pairs.insert(ImagePair::new(image_idx, other_idx));
            }
        }

        if pairs.iter().filter(|pair| pair.contains(image_idx)).count() >= fallback_window as usize
        {
            continue;
        }

        for offset in 1..=fallback_window {
            let other_idx = image_idx + offset;
            if other_idx < num_images {
                pairs.insert(ImagePair::new(image_idx, other_idx));
            }
        }
    }

    connect_components(num_images, &priors, &mut pairs);

    let mut out: Vec<ImagePair> = pairs.into_iter().collect();
    out.sort();
    out.dedup();
    Some(out)
}

/// Apply the auto-level plan to solved cameras.
pub fn apply_auto_level(cameras: &mut [crate::types::CameraPose], plan: &AutoLevelPlan) {
    if !plan.applied {
        return;
    }
    apply_world_rotation(cameras, &plan.rotation);
}

/// Apply one shared world rotation to solved cameras: rotate every camera
/// rotation (world-from-camera) and translation by the same world rotation.
/// Relative geometry — and therefore the solver's reprojection metric — is
/// unchanged. Shared by the metadata auto-level plan (ADR-0017) and the
/// optimizer level-second-pass.
pub fn apply_world_rotation(
    cameras: &mut [crate::types::CameraPose],
    rotation: &nalgebra::Matrix3<f64>,
) {
    let rotation = *rotation;
    for camera in cameras.iter_mut() {
        let r = nalgebra::Matrix3::new(
            camera.rotation[0][0],
            camera.rotation[0][1],
            camera.rotation[0][2],
            camera.rotation[1][0],
            camera.rotation[1][1],
            camera.rotation[1][2],
            camera.rotation[2][0],
            camera.rotation[2][1],
            camera.rotation[2][2],
        );
        let leveled = rotation * r;
        camera.rotation = [
            [leveled[(0, 0)], leveled[(0, 1)], leveled[(0, 2)]],
            [leveled[(1, 0)], leveled[(1, 1)], leveled[(1, 2)]],
            [leveled[(2, 0)], leveled[(2, 1)], leveled[(2, 2)]],
        ];
        if let Some(translation) = camera.translation.as_mut() {
            let t = Vector3::new(translation[0], translation[1], translation[2]);
            let leveled_t = rotation * t;
            *translation = [leveled_t.x, leveled_t.y, leveled_t.z];
        }
    }
}

pub fn summarize(
    config: Option<&MetadataPlacementConfig>,
    images_used_for_initialization: u32,
    candidate_pairs: u32,
    auto_level: Option<&AutoLevelPlan>,
) -> Option<MetadataPlacementSummary> {
    let config = config?;
    let priors = usable_priors(Some(config));
    if !config.enabled && priors.is_empty() {
        return None;
    }

    let mut sources = BTreeMap::new();
    let mut tags_used = BTreeSet::new();
    for prior in priors.values() {
        *sources
            .entry(source_kind_label(prior.source_kind).to_string())
            .or_insert(0) += 1;
        for tag in &prior.tags_used {
            tags_used.insert(tag.clone());
        }
    }

    Some(MetadataPlacementSummary {
        enabled: config.enabled,
        already_positioned: config.already_positioned,
        pair_search_restricted: config.enabled && config.already_positioned,
        images_with_priors: priors.len() as u32,
        images_used_for_initialization,
        candidate_pairs,
        sources,
        tags_used: tags_used.into_iter().collect(),
        auto_level_applied: auto_level.is_some_and(|plan| plan.applied),
        auto_level_source: auto_level
            .filter(|plan| plan.applied)
            .map(|_| "metadata".to_string()),
        auto_level_mean_tilt_before_deg: auto_level
            .map(|plan| plan.mean_up_tilt_before_deg)
            .unwrap_or(0.0),
    })
}

fn connect_components(
    num_images: u32,
    priors: &BTreeMap<u32, &MetadataPlacementPrior>,
    pairs: &mut BTreeSet<ImagePair>,
) {
    loop {
        let components = connected_components(num_images, pairs);
        if components.len() <= 1 {
            break;
        }
        let mut best_bridge: Option<(f64, ImagePair)> = None;
        for left in 0..components.len() {
            for right in (left + 1)..components.len() {
                for &i in &components[left] {
                    for &j in &components[right] {
                        let pair = ImagePair::new(i, j);
                        let distance = match (priors.get(&i), priors.get(&j)) {
                            (Some(a), Some(b)) => pair_distance_deg(a, b)
                                .unwrap_or((i as i64 - j as i64).abs() as f64),
                            _ => (i as i64 - j as i64).abs() as f64,
                        };
                        let should_replace = match best_bridge {
                            None => true,
                            Some((best_distance, best_pair)) => {
                                distance < best_distance
                                    || (distance == best_distance && pair < best_pair)
                            }
                        };
                        if should_replace {
                            best_bridge = Some((distance, pair));
                        }
                    }
                }
            }
        }
        if let Some((_, pair)) = best_bridge {
            pairs.insert(pair);
        } else {
            break;
        }
    }
}

fn connected_components(num_images: u32, pairs: &BTreeSet<ImagePair>) -> Vec<Vec<u32>> {
    let mut adjacency = vec![Vec::new(); num_images as usize];
    for pair in pairs {
        adjacency[pair.i as usize].push(pair.j);
        adjacency[pair.j as usize].push(pair.i);
    }
    let mut visited = vec![false; num_images as usize];
    let mut components = Vec::new();
    for start in 0..num_images {
        if visited[start as usize] {
            continue;
        }
        let mut queue = vec![start];
        let mut component = Vec::new();
        visited[start as usize] = true;
        while let Some(node) = queue.pop() {
            component.push(node);
            for &next in &adjacency[node as usize] {
                if !visited[next as usize] {
                    visited[next as usize] = true;
                    queue.push(next);
                }
            }
        }
        component.sort();
        components.push(component);
    }
    components
}

fn pair_distance_deg(a: &MetadataPlacementPrior, b: &MetadataPlacementPrior) -> Option<f64> {
    let dir_a = prior_direction(a)?;
    let dir_b = prior_direction(b)?;
    let dot = dir_a.dot(&dir_b).clamp(-1.0, 1.0);
    Some(dot.acos().to_degrees())
}

fn prior_direction(prior: &MetadataPlacementPrior) -> Option<Vector3<f64>> {
    let yaw_deg = prior.yaw_deg?;
    let pitch_deg = prior.pitch_deg.unwrap_or(0.0);
    // camera.rotation is world-from-camera (apply_priors_to_cameras stores this same
    // matrix and ba.rs maps bearings with `w = R * b`), so the camera's forward axis
    // in world space is `R * e_z`. The transposed reading is camera-from-world and
    // flips the yaw sign / mis-couples pitch, which breaks pitched (nadir) priors.
    let rotation = rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg, pitch_deg, 0.0);
    let forward = Vector3::new(0.0, 0.0, 1.0);
    Some((rotation * forward).normalize())
}

fn source_kind_label(kind: crate::exif::CapturePoseSourceKind) -> &'static str {
    match kind {
        crate::exif::CapturePoseSourceKind::Drone => "drone",
        crate::exif::CapturePoseSourceKind::PhoneImu => "phone_imu",
        crate::exif::CapturePoseSourceKind::PanoXmp => "pano_xmp",
        crate::exif::CapturePoseSourceKind::Compass => "compass",
        crate::exif::CapturePoseSourceKind::Generic => "generic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prior(image_idx: u32, yaw_deg: f64) -> MetadataPlacementPrior {
        MetadataPlacementPrior {
            image_idx,
            yaw_deg: Some(yaw_deg),
            pitch_deg: Some(0.0),
            roll_deg: Some(0.0),
            confidence: 0.9,
            source_kind: crate::exif::CapturePoseSourceKind::Drone,
            tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
        }
    }

    #[test]
    fn priors_seed_camera_rotations() {
        let mut cameras = vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 0.0,
                lens: None,
                ca: None,
                translation: None,
            };
            2
        ];
        let config = MetadataPlacementConfig {
            already_positioned: true,
            priors: vec![prior(1, 25.0)],
            ..Default::default()
        };
        let applied = apply_priors_to_cameras(&mut cameras, 900.0, Some(&config));
        assert_eq!(applied, 1);
        assert_eq!(cameras[1].focal_length_px, 900.0);
        assert!(cameras[1].rotation[0][2] > 0.3);
    }

    #[test]
    fn guided_pairs_prefer_close_pose_neighbors() {
        let config = MetadataPlacementConfig {
            already_positioned: true,
            priors: vec![
                prior(0, 0.0),
                prior(1, 15.0),
                prior(2, 120.0),
                prior(3, 135.0),
            ],
            max_pair_angle_deg: 30.0,
            neighbor_budget: 1,
            ..Default::default()
        };
        let pairs = guided_pairs(4, 2, 1, Some(&config)).unwrap();
        assert!(pairs.contains(&ImagePair::new(0, 1)));
        assert!(pairs.contains(&ImagePair::new(2, 3)));
        assert!(!pairs.contains(&ImagePair::new(0, 2)));
    }

    #[test]
    fn guided_pairs_stay_connected_with_sparse_metadata() {
        let config = MetadataPlacementConfig {
            already_positioned: true,
            priors: vec![prior(0, 0.0), prior(3, 140.0)],
            ..Default::default()
        };
        let pairs = guided_pairs(4, 2, 1, Some(&config)).unwrap();
        let components = connected_components(4, &pairs.into_iter().collect());
        assert_eq!(components.len(), 1);
    }

    #[test]
    fn nadir_shots_point_down_regardless_of_yaw() {
        // Two nadir (pitch -90) shots at different yaw both point straight down, so
        // their world forward directions coincide and they must pair up.
        let nadir = |image_idx: u32, yaw_deg: f64| MetadataPlacementPrior {
            pitch_deg: Some(-90.0),
            ..prior(image_idx, yaw_deg)
        };
        let a = prior_direction(&nadir(0, 0.0)).unwrap();
        let b = prior_direction(&nadir(1, 90.0)).unwrap();
        let angle_deg = a.dot(&b).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            angle_deg < 1.0,
            "nadir shots at different yaw should both point down, got {angle_deg} deg apart"
        );
        // Sanity: an unpitched pair keeps using yaw-qualified directions.
        let c = prior_direction(&prior(0, 0.0)).unwrap();
        let d = prior_direction(&prior(1, 90.0)).unwrap();
        let angle_deg = c.dot(&d).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            (angle_deg - 90.0).abs() < 1.0,
            "yaw-only pair should be 90 deg apart, got {angle_deg}"
        );
    }

    #[test]
    fn summarize_collects_sources_and_tags() {
        let config = MetadataPlacementConfig {
            already_positioned: true,
            priors: vec![prior(0, 0.0), prior(1, 10.0)],
            ..Default::default()
        };
        let summary = summarize(Some(&config), 2, 3, None).unwrap();
        assert_eq!(summary.images_with_priors, 2);
        assert_eq!(summary.images_used_for_initialization, 2);
        assert_eq!(summary.candidate_pairs, 3);
        assert_eq!(summary.sources.get("drone"), Some(&2));
        assert_eq!(
            summary.tags_used,
            vec!["drone-dji:GimbalYawDegree".to_string()]
        );
        assert!(!summary.auto_level_applied);
        assert_eq!(summary.auto_level_mean_tilt_before_deg, 0.0);
    }

    #[test]
    fn summarize_records_auto_level_outcome() {
        let config = MetadataPlacementConfig {
            priors: vec![prior(0, 0.0), prior(1, 10.0)],
            ..Default::default()
        };
        // The yaw-only-with-level-pitch priors are already level: the plan
        // computes the (zero) tilt but applies no rotation.
        let plan = auto_level_plan(2, Some(&config));
        assert_eq!(plan.skipped_reason, Some("already_level"));
        assert!(!plan.applied);
        let summary = summarize(Some(&config), 2, 1, Some(&plan)).unwrap();
        assert!(!summary.auto_level_applied);
        assert!(summary.auto_level_mean_tilt_before_deg.abs() < 1e-9);
    }

    #[test]
    fn auto_level_requires_complete_pitch_roll_coverage() {
        // Only image 0 has a prior: no leveling.
        let config = MetadataPlacementConfig {
            priors: vec![prior(0, 0.0)],
            ..Default::default()
        };
        let plan = auto_level_plan(2, Some(&config));
        assert!(!plan.applied);
        assert_eq!(plan.skipped_reason, Some("incomplete_prior_coverage"));

        // Both covered but the second prior carries yaw only (compass-style):
        // pitch/roll coverage is incomplete, so no leveling either.
        let mut yaw_only = prior(1, 90.0);
        yaw_only.pitch_deg = None;
        yaw_only.roll_deg = None;
        let config = MetadataPlacementConfig {
            priors: vec![prior(0, 0.0), yaw_only],
            ..Default::default()
        };
        let plan = auto_level_plan(2, Some(&config));
        assert!(!plan.applied);
        assert_eq!(plan.skipped_reason, Some("incomplete_pitch_roll_coverage"));
    }

    #[test]
    fn auto_level_skips_without_config_or_when_disabled() {
        let plan = auto_level_plan(2, None);
        assert!(!plan.applied);

        let config = MetadataPlacementConfig {
            auto_level: false,
            priors: vec![prior(0, 0.0), prior(1, 10.0)],
            ..Default::default()
        };
        let plan = auto_level_plan(2, Some(&config));
        assert!(!plan.applied);
        assert_eq!(plan.skipped_reason, Some("disabled"));
    }

    #[test]
    fn auto_level_rolls_tilted_horizon_back_to_level() {
        // Images held with a consistent roll of +10 degrees: the mean
        // camera-up tilts by exactly 10 degrees and the plan must rotate the
        // world so the horizon is level again. (Yaw does not affect the
        // camera-up direction, so a shared yaw keeps the mean exact.)
        let tilted = |image_idx: u32| MetadataPlacementPrior {
            roll_deg: Some(10.0),
            ..prior(image_idx, 0.0)
        };
        let config = MetadataPlacementConfig {
            priors: vec![tilted(0), tilted(1)],
            ..Default::default()
        };
        let plan = auto_level_plan(2, Some(&config));
        assert!(plan.applied, "plan: {plan:?}");
        assert!((plan.mean_up_tilt_before_deg - 10.0).abs() < 1e-9);

        // Applying the plan levels every prior-derived camera-up.
        let mut cameras = vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 800.0,
                lens: None,
                ca: None,
                translation: None,
            };
            2
        ];
        apply_auto_level(&mut cameras, &plan);
        let world_up = nalgebra::Vector3::new(0.0, 1.0, 0.0);
        for camera in &cameras {
            let r = nalgebra::Matrix3::new(
                camera.rotation[0][0],
                camera.rotation[0][1],
                camera.rotation[0][2],
                camera.rotation[1][0],
                camera.rotation[1][1],
                camera.rotation[1][2],
                camera.rotation[2][0],
                camera.rotation[2][1],
                camera.rotation[2][2],
            );
            // The prior rotation for these cameras:
            let prior_rotation = rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 10.0);
            let leveled_prior = r * prior_rotation;
            let up_after = leveled_prior * world_up;
            assert!(
                (up_after - world_up).norm() < 1e-9,
                "leveled camera-up must be world up, got {up_after}"
            );
        }
    }

    #[test]
    fn auto_level_handles_yaw_wraparound_deterministically() {
        // A horizon set whose yaws straddle the +/-180 boundary: yaw wrapping
        // must not affect the (yaw-invariant) up directions or the plan.
        let config = MetadataPlacementConfig {
            priors: vec![prior(0, 170.0), prior(1, -170.0)],
            ..Default::default()
        };
        let plan = auto_level_plan(2, Some(&config));
        assert_eq!(plan.skipped_reason, Some("already_level"));

        // The equivalent set with unwrapped yaws produces the same plan.
        let unwrapped = MetadataPlacementConfig {
            priors: vec![prior(0, 170.0), prior(1, 190.0)],
            ..Default::default()
        };
        let plan_unwrapped = auto_level_plan(2, Some(&unwrapped));
        assert_eq!(plan, plan_unwrapped);
    }

    #[test]
    fn auto_level_skips_nadir_sets() {
        // Pure nadir (pitch -90) shots have horizontal camera-ups: no level
        // horizon exists in view, so leveling must not swing the content.
        // (Yaw spread stays under the coherence threshold so the set is not
        // rejected as inconsistent; the mean up is horizontal either way.)
        let nadir = |image_idx: u32, yaw_deg: f64| MetadataPlacementPrior {
            pitch_deg: Some(-90.0),
            ..prior(image_idx, yaw_deg)
        };
        let config = MetadataPlacementConfig {
            priors: vec![nadir(0, 0.0), nadir(1, 30.0), nadir(2, 60.0)],
            ..Default::default()
        };
        let plan = auto_level_plan(3, Some(&config));
        assert!(!plan.applied);
        assert_eq!(plan.skipped_reason, Some("no_level_horizon"));

        // A yaw-spread nadir row is rejected earlier, as inconsistent.
        let config = MetadataPlacementConfig {
            priors: vec![nadir(0, 0.0), nadir(1, 90.0), nadir(2, 180.0)],
            ..Default::default()
        };
        let plan = auto_level_plan(3, Some(&config));
        assert!(!plan.applied);
        assert_eq!(plan.skipped_reason, Some("inconsistent_up_directions"));
    }

    #[test]
    fn auto_level_skips_inconsistent_up_directions() {
        // One level shot + one heavily rolled shot: the priors disagree on
        // gravity (each camera-up is far from the mean up), so leveling is
        // meaningless.
        let mut rolled = prior(1, 90.0);
        rolled.roll_deg = Some(130.0);
        let config = MetadataPlacementConfig {
            priors: vec![prior(0, 0.0), rolled],
            ..Default::default()
        };
        let plan = auto_level_plan(2, Some(&config));
        assert!(!plan.applied);
        assert_eq!(plan.skipped_reason, Some("inconsistent_up_directions"));
    }

    #[test]
    fn auto_level_rotation_composes_after_apply() {
        // The apply step must pre-multiply the SAME world rotation on every
        // camera, leaving relative geometry (R_i^T R_j) untouched.
        let tilted = |image_idx: u32, yaw_deg: f64| MetadataPlacementPrior {
            pitch_deg: Some(-5.0),
            roll_deg: Some(3.0),
            ..prior(image_idx, yaw_deg)
        };
        let config = MetadataPlacementConfig {
            priors: vec![tilted(0, 0.0), tilted(1, 40.0)],
            ..Default::default()
        };
        let plan = auto_level_plan(2, Some(&config));
        assert!(plan.applied, "plan: {plan:?}");

        let mut cameras = vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 800.0,
                lens: None,
                ca: None,
                translation: Some([1.0, 2.0, 3.0]),
            };
            2
        ];
        fn to_arr(m: &nalgebra::Matrix3<f64>) -> [[f64; 3]; 3] {
            [
                [m[(0, 0)], m[(0, 1)], m[(0, 2)]],
                [m[(1, 0)], m[(1, 1)], m[(1, 2)]],
                [m[(2, 0)], m[(2, 1)], m[(2, 2)]],
            ]
        }
        // Different rotation for camera 1 so relative geometry is testable.
        cameras[1].rotation = to_arr(&rotation_matrix_from_yaw_pitch_roll_deg(40.0, 0.0, 0.0));
        let before = cameras.clone();
        apply_auto_level(&mut cameras, &plan);

        let mat = |r: &[[f64; 3]; 3]| {
            nalgebra::Matrix3::new(
                r[0][0], r[0][1], r[0][2], r[1][0], r[1][1], r[1][2], r[2][0], r[2][1], r[2][2],
            )
        };
        let relative_before = mat(&before[0].rotation).transpose() * mat(&before[1].rotation);
        let relative_after = mat(&cameras[0].rotation).transpose() * mat(&cameras[1].rotation);
        assert!(
            (relative_before - relative_after).norm() < 1e-9,
            "relative camera geometry must be invariant under leveling"
        );
        // Translations rotate with the world.
        let l = plan.rotation;
        let expected_t = l * nalgebra::Vector3::new(1.0, 2.0, 3.0);
        assert!(
            (nalgebra::Vector3::from(cameras[0].translation.unwrap()) - expected_t).norm() < 1e-9
        );
    }

    #[test]
    fn apple_acceleration_priors_seed_cameras_and_auto_level() {
        // Apple AccelerationVector priors carry gravity-derived pitch/roll but
        // no yaw (yaw is unobservable from gravity): alignment/pipeline.rs
        // copies the CapturePoseSummary 1:1 into a MetadataPlacementPrior, so
        // seeding and auto-level must work from pitch/roll alone.
        let apple_prior = |image_idx: u32, pitch_deg: f64, roll_deg: f64| MetadataPlacementPrior {
            image_idx,
            yaw_deg: None,
            pitch_deg: Some(pitch_deg),
            roll_deg: Some(roll_deg),
            confidence: 0.75,
            source_kind: crate::exif::CapturePoseSourceKind::PhoneImu,
            tags_used: vec!["apple-mn:AccelerationVector".to_string()],
        };
        let config = MetadataPlacementConfig {
            priors: vec![apple_prior(0, -5.0, 0.0), apple_prior(1, -5.0, 0.0)],
            ..Default::default()
        };

        let mut cameras = vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 0.0,
                lens: None,
                ca: None,
                translation: None,
            };
            2
        ];
        let applied = apply_priors_to_cameras(&mut cameras, 900.0, Some(&config));
        assert_eq!(applied, 2);
        // Pitch -5 (solver convention: negative = above the horizon) lifts
        // the seeded camera forward off the horizon: forward = R * e_z has a
        // positive world-Y component of sin(5 deg).
        assert!(
            cameras[0].rotation[1][2] > 0.05,
            "seeded forward: {:?}",
            cameras[0].rotation
        );
        assert_eq!(cameras[0].focal_length_px, 900.0);

        // Complete pitch/roll coverage (yaw unset on every image): the
        // auto-level plan must activate from the Apple priors alone, and the
        // tilt matches the prior pitch exactly.
        let plan = auto_level_plan(2, Some(&config));
        assert!(plan.applied, "plan: {plan:?}");
        assert_eq!(plan.images_with_pitch_roll_priors, 2);
        assert!((plan.mean_up_tilt_before_deg - 5.0).abs() < 1e-6);

        // Applying the plan levels every prior-derived camera-up.
        apply_auto_level(&mut cameras, &plan);
        let world_up = nalgebra::Vector3::new(0.0, 1.0, 0.0);
        for camera in &cameras {
            let r = nalgebra::Matrix3::new(
                camera.rotation[0][0],
                camera.rotation[0][1],
                camera.rotation[0][2],
                camera.rotation[1][0],
                camera.rotation[1][1],
                camera.rotation[1][2],
                camera.rotation[2][0],
                camera.rotation[2][1],
                camera.rotation[2][2],
            );
            let up_after = r * world_up;
            assert!(
                (up_after - world_up).norm() < 1e-9,
                "leveled camera-up must be world up, got {up_after}"
            );
        }
    }

    fn pose_ypr(yaw: f64, pitch: f64, roll: f64) -> CameraPose {
        let r = rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: 1000.0,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    fn up_of(c: &CameraPose) -> Vector3<f64> {
        Vector3::new(c.rotation[0][1], c.rotation[1][1], c.rotation[2][1])
    }

    #[test]
    fn camera_up_fallback_levels_a_row_rolled_with_its_first_frame() {
        // A level single row seen through a world gauge tilted 12 degrees
        // (what the first-camera gauge produces when frame 0 was rolled).
        let tilt = rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 12.0);
        let mut cameras: Vec<CameraPose> = (0..6)
            .map(|i| {
                let mut c = pose_ypr(-50.0 + 20.0 * i as f64, 0.0, 0.0);
                apply_world_rotation(std::slice::from_mut(&mut c), &tilt);
                c
            })
            .collect();
        let plan = camera_up_fallback_plan(&cameras);
        assert!(plan.applied, "{:?}", plan.skipped_reason);
        assert!((plan.mean_up_tilt_before_deg - 12.0).abs() < 1e-6);
        apply_auto_level(&mut cameras, &plan);
        for c in &cameras {
            assert!((up_of(c) - Vector3::y()).norm() < 1e-9);
        }
    }

    #[test]
    fn camera_up_fallback_averages_handheld_roll_and_drops_outliers() {
        // Handheld rolls of +-4 degrees average out; a nadir frame (up
        // horizontal) is excluded from the estimate.
        let mut cameras = vec![
            pose_ypr(-30.0, 0.0, 4.0),
            pose_ypr(0.0, 0.0, -4.0),
            pose_ypr(30.0, 0.0, 4.0),
            pose_ypr(60.0, 0.0, -4.0),
            pose_ypr(0.0, -90.0, 0.0),
        ];
        let plan = camera_up_fallback_plan(&cameras);
        assert_eq!(plan.images_with_pitch_roll_priors, 4);
        apply_auto_level(&mut cameras, &plan);
        let mean = cameras[..4]
            .iter()
            .map(up_of)
            .sum::<Vector3<f64>>()
            .normalize();
        assert!(mean.y > (0.05f64).to_radians().cos(), "mean up {mean}");
    }

    #[test]
    fn camera_up_fallback_skips_degenerate_sets() {
        assert_eq!(
            camera_up_fallback_plan(&[pose_ypr(0.0, 0.0, 20.0)]).skipped_reason,
            Some("too_few_cameras")
        );
        let level = [pose_ypr(0.0, 0.0, 0.0), pose_ypr(40.0, 0.0, 0.0)];
        assert_eq!(
            camera_up_fallback_plan(&level).skipped_reason,
            Some("already_level")
        );
        // Every frame rolled 60 degrees: no plausible "held level" reading.
        let rolled = [pose_ypr(0.0, 0.0, 60.0), pose_ypr(40.0, 0.0, 60.0)];
        assert_eq!(
            camera_up_fallback_plan(&rolled).skipped_reason,
            Some("implausible_tilt")
        );
    }
}
