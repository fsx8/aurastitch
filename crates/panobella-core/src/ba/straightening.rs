//! Leveling from horizontal and vertical line constraints: the render-time
//! straightening angles and the second pass after a solve.

use nalgebra::{Matrix3, Vector3};

use crate::observations::schema as obs_schema;
use crate::types::{CameraPose, StraightenConstraint};

use super::geometry::{camera_bearing_from_inputs, rotation_array_to_matrix};
use super::pair_obs::observations_v2_to_v1;

pub fn compute_straightening_rotation_angles_v2(
    obs: &obs_schema::ObservationsV2,
    cameras: &[CameraPose],
    constraints: &[StraightenConstraint],
) -> Result<(f64, f64), crate::Error> {
    let v1 = observations_v2_to_v1(obs);
    compute_straightening_rotation_angles(&v1, cameras, constraints)
}

/// World-space direction vectors implied by the horizontal/vertical line
/// constraints at the given solved poses: vertical lines contribute their
/// plane normal (`wa x wb`, horizontal once the line is vertical); horizontal
/// lines contribute both endpoint bearings (on the horizon plane once level).
/// Shared by the render-time straightening descent and the optimizer
/// level-second-pass; the vector order is part of both
/// behaviors' determinism contracts.
fn collect_straightening_vectors(
    obs: &obs_schema::ObservationsV1,
    cameras: &[CameraPose],
    rotations: &[Matrix3<f64>],
    constraints: &[StraightenConstraint],
) -> Result<Vec<Vector3<f64>>, crate::Error> {
    let mut vectors = Vec::new();

    for c in constraints {
        match c {
            StraightenConstraint::VerticalLine {
                image_idx,
                point_a,
                point_b,
            } => {
                let idx = *image_idx as usize;
                if idx >= rotations.len() {
                    continue;
                }
                let ba = camera_bearing_from_inputs(&obs.image_sizes, cameras, idx, *point_a)?;
                let bb = camera_bearing_from_inputs(&obs.image_sizes, cameras, idx, *point_b)?;
                let wa = rotations[idx] * ba;
                let wb = rotations[idx] * bb;
                // The cross product's length is the sine of the angle between
                // the ends: too short a line has no usable direction.
                if let Some(n) = wa.cross(&wb).try_normalize(1e-3) {
                    vectors.push(n);
                }
            }
            StraightenConstraint::HorizontalLine {
                image_idx,
                point_a,
                point_b,
            } => {
                let idx = *image_idx as usize;
                if idx >= rotations.len() {
                    continue;
                }
                let ba = camera_bearing_from_inputs(&obs.image_sizes, cameras, idx, *point_a)?;
                let bb = camera_bearing_from_inputs(&obs.image_sizes, cameras, idx, *point_b)?;
                let wa = rotations[idx] * ba;
                let wb = rotations[idx] * bb;
                vectors.push(wa);
                vectors.push(wb);
            }
        }
    }

    Ok(vectors)
}

pub fn compute_straightening_rotation_angles(
    obs: &obs_schema::ObservationsV1,
    cameras: &[CameraPose],
    constraints: &[StraightenConstraint],
) -> Result<(f64, f64), crate::Error> {
    if constraints.is_empty() {
        return Ok((0.0, 0.0));
    }

    let rotations: Vec<Matrix3<f64>> = cameras
        .iter()
        .map(|c| rotation_array_to_matrix(&c.rotation))
        .collect();

    let vectors = collect_straightening_vectors(obs, cameras, &rotations, constraints)?;

    if vectors.is_empty() {
        return Ok((0.0, 0.0));
    }

    // Minimize sum((Rx(p)*Rz(r)*v).y^2) with damped Gauss-Newton steps, which
    // scale with the curvature: a fixed gradient step ends short of level for
    // a few lines and overshoots, up to upside down, for more than a hundred.
    // Matches rotation order in panorama.rs (Rx * Rz) when Yaw is ignored.
    let cost_at = |pitch: f64, roll: f64| -> f64 {
        let ((sp, cp), (sr, cr)) = (pitch.sin_cos(), roll.sin_cos());
        vectors
            .iter()
            .map(|v| (cp * (sr * v.x + cr * v.y) - sp * v.z).powi(2))
            .sum()
    };
    let (mut pitch, mut roll) = (0.0f64, 0.0f64);
    let mut cost = cost_at(pitch, roll);
    // Relative to the curvature. It never vanishes, so a direction the lines
    // say nothing about (a single vertical line leaves one) stays put.
    let mut damping = 1e-3;
    for _ in 0..100 {
        let ((sp, cp), (sr, cr)) = (pitch.sin_cos(), roll.sin_cos());
        let (mut h_pp, mut h_pr, mut h_rr, mut g_p, mut g_r) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for v in &vectors {
            let tilted = sr * v.x + cr * v.y;
            let y = cp * tilted - sp * v.z;
            let y_dp = -sp * tilted - cp * v.z;
            let y_dr = cp * (cr * v.x - sr * v.y);
            h_pp += y_dp * y_dp;
            h_pr += y_dp * y_dr;
            h_rr += y_dr * y_dr;
            g_p += y * y_dp;
            g_r += y * y_dr;
        }
        let shift = damping * (h_pp + h_rr);
        let (a, d) = (h_pp + shift, h_rr + shift);
        let det = a * d - h_pr * h_pr;
        if det <= 0.0 || !det.is_finite() {
            break;
        }
        let step_p = -(d * g_p - h_pr * g_r) / det;
        let step_r = -(a * g_r - h_pr * g_p) / det;
        let trial = cost_at(pitch + step_p, roll + step_r);
        if trial <= cost {
            pitch += step_p;
            roll += step_r;
            cost = trial;
            damping = (damping * 0.1).max(1e-9);
        } else {
            damping *= 10.0;
        }
        if step_p.hypot(step_r) < 1e-12 {
            break;
        }
    }

    Ok((pitch.to_degrees(), roll.to_degrees()))
}

/// Level-in-second-pass outcome: a single shared world rotation computed AFTER the
/// main solve from the horizontal/vertical line constraints only, to be
/// applied to every solved pose (rotations and translations alike, leaving
/// relative geometry and the solver's own metric untouched — the ADR-0017
/// auto-level application shape).
#[derive(Debug, Clone, PartialEq)]
pub struct LevelSecondPassPlan {
    /// Whether the world rotation should be (was) applied.
    pub applied: bool,
    /// Shared world rotation (y-up solver frame, ADR-0011); identity unless
    /// `applied`.
    pub rotation: Matrix3<f64>,
    /// Horizontal line constraints considered (feeding the horizon estimate).
    pub horizontal_lines: u32,
    /// Vertical line constraints considered (feeding the horizon estimate).
    pub vertical_lines: u32,
    /// Angle between the constraint-derived world up and world up before
    /// leveling, in degrees (0.0 when no plan was computed).
    pub mean_tilt_before_deg: f64,
    /// Deterministic reason the pass was skipped (`None` when applied).
    pub skipped_reason: Option<&'static str>,
}

/// Second-smallest scatter eigenvalue below this (relative to the trace)
/// means the constraints do not determine a unique horizon normal (e.g. a
/// single line, or collinear endpoints) and leveling would be a guess.
const LEVEL_SECOND_PASS_MIN_SECOND_EIGENVALUE_RATIO: f64 = 1e-6;

/// Floor for the same degeneracy check so an exact-but-tiny scatter cannot
/// pass on float noise alone.
const LEVEL_SECOND_PASS_MIN_SECOND_EIGENVALUE: f64 = 1e-12;

impl LevelSecondPassPlan {
    fn skipped(reason: &'static str, horizontal_lines: u32, vertical_lines: u32) -> Self {
        Self {
            applied: false,
            rotation: Matrix3::identity(),
            horizontal_lines,
            vertical_lines,
            mean_tilt_before_deg: 0.0,
            skipped_reason: Some(reason),
        }
    }
}

/// Compute the deterministic level-in-second-pass plan: estimate the world up
/// direction from the horizontal/vertical line constraints at the given
/// solved poses and build the shared rotation (ADR-0017 axis-angle shape)
/// that maps it onto world up.
///
/// Constraint geometry (mirrors `compute_straightening_rotation_angles`):
/// horizontal line CPs contribute their endpoint bearings — they must land on
/// the horizon plane (y = 0) after leveling, constraining pitch/roll; vertical
/// line CPs contribute their plane normal — it must become horizontal (the
/// line vertical). Every constraint vector must end up perpendicular to the
/// world up, so the up direction is the least-squares null direction of the
/// scatter `M = sum(v v^T)` (smallest eigenvector, deterministic symmetric
/// eigen decomposition). Yaw is a gauge DOF for levelness (a pure yaw change
/// preserves every y component), so — matching the metadata auto-level — the
/// rotation axis stays horizontal and the average yaw direction is preserved.
pub fn level_second_pass_plan(
    obs: &obs_schema::ObservationsV1,
    cameras: &[CameraPose],
    constraints: &[StraightenConstraint],
) -> Result<LevelSecondPassPlan, crate::Error> {
    let horizontal_lines = constraints
        .iter()
        .filter(|c| matches!(c, StraightenConstraint::HorizontalLine { .. }))
        .count() as u32;
    let vertical_lines = constraints
        .iter()
        .filter(|c| matches!(c, StraightenConstraint::VerticalLine { .. }))
        .count() as u32;

    let rotations: Vec<Matrix3<f64>> = cameras
        .iter()
        .map(|c| rotation_array_to_matrix(&c.rotation))
        .collect();
    let vectors = collect_straightening_vectors(obs, cameras, &rotations, constraints)?;

    if vectors.is_empty() {
        return Ok(LevelSecondPassPlan::skipped(
            "no_horizontal_vertical_constraints",
            horizontal_lines,
            vertical_lines,
        ));
    }

    // The constraint-derived up direction is the smallest eigenvector of the
    // scatter of "must be horizontal after leveling" vectors.
    let mut scatter = Matrix3::<f64>::zeros();
    for v in &vectors {
        scatter += v * v.transpose();
    }
    let eig = nalgebra::linalg::SymmetricEigen::new(scatter);
    // Deterministic ascending pick of the two smallest eigenvalues (total
    // order, index as the tie-break — matching the matching.rs pattern).
    let mut order: Vec<usize> = (0..3).collect();
    order.sort_by(|&a, &b| {
        eig.eigenvalues[a]
            .total_cmp(&eig.eigenvalues[b])
            .then_with(|| a.cmp(&b))
    });
    let (smallest, second) = (order[0], order[1]);
    let trace = scatter[(0, 0)] + scatter[(1, 1)] + scatter[(2, 2)];
    let second_floor = (trace * LEVEL_SECOND_PASS_MIN_SECOND_EIGENVALUE_RATIO)
        .max(LEVEL_SECOND_PASS_MIN_SECOND_EIGENVALUE);
    if !eig.eigenvalues[second].is_finite() || eig.eigenvalues[second] <= second_floor {
        // Rank-deficient scatter: the constraints span fewer than two
        // independent directions, so the horizon normal is underdetermined.
        return Ok(LevelSecondPassPlan::skipped(
            "insufficient_constraints",
            horizontal_lines,
            vertical_lines,
        ));
    }

    let mut up = Vector3::<f64>::new(
        eig.eigenvectors[(0, smallest)],
        eig.eigenvectors[(1, smallest)],
        eig.eigenvectors[(2, smallest)],
    );
    // Eigenvector sign is arbitrary. The solved world is upright (its up is a
    // camera's up), so up is the direction with a positive y; picking by the
    // largest component turned views pitched past 45 degrees upside down.
    // An exactly horizontal one takes its largest component positive (lowest
    // index winning ties), so equal inputs always yield the same rotation.
    let mut pivot = 1usize;
    if up.y.abs() <= 1e-12 {
        pivot = if up.z.abs() > up.x.abs() { 2 } else { 0 };
    }
    if up[pivot] < 0.0 {
        up = -up;
    }
    if !up.iter().all(|v| v.is_finite()) || up.norm() < 1e-9 {
        return Ok(LevelSecondPassPlan::skipped(
            "degenerate_up",
            horizontal_lines,
            vertical_lines,
        ));
    }
    let up = up.normalize();

    let tilt_deg = up.y.clamp(-1.0, 1.0).acos().to_degrees();
    if tilt_deg < crate::alignment::metadata_placement::AUTO_LEVEL_MIN_TILT_DEG {
        return Ok(LevelSecondPassPlan {
            applied: false,
            rotation: Matrix3::identity(),
            horizontal_lines,
            vertical_lines,
            mean_tilt_before_deg: tilt_deg,
            skipped_reason: Some("already_level"),
        });
    }

    let Some(rotation) = crate::alignment::metadata_placement::rotation_leveling_up_to_world_up(up)
    else {
        return Ok(LevelSecondPassPlan::skipped(
            "degenerate_axis",
            horizontal_lines,
            vertical_lines,
        ));
    };
    debug_assert!(
        ((rotation * up) - Vector3::new(0.0, 1.0, 0.0)).norm() < 1e-9,
        "level-second-pass rotation must map the constraint-derived up onto world up"
    );
    Ok(LevelSecondPassPlan {
        applied: true,
        rotation,
        horizontal_lines,
        vertical_lines,
        mean_tilt_before_deg: tilt_deg,
        skipped_reason: None,
    })
}

pub fn level_second_pass_plan_v2(
    obs: &obs_schema::ObservationsV2,
    cameras: &[CameraPose],
    constraints: &[StraightenConstraint],
) -> Result<LevelSecondPassPlan, crate::Error> {
    let v1 = observations_v2_to_v1(obs);
    level_second_pass_plan(&v1, cameras, constraints)
}

/// Apply the level-in-second-pass plan to solved cameras (single shared world
/// rotation over every rotation and translation; see
/// [`crate::alignment::metadata_placement::apply_world_rotation`]).
pub fn apply_level_second_pass(cameras: &mut [CameraPose], plan: &LevelSecondPassPlan) {
    if !plan.applied {
        return;
    }
    crate::alignment::metadata_placement::apply_world_rotation(cameras, &plan.rotation);
}
