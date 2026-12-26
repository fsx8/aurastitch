//! Bundle adjustment: camera rotations, lens groups and viewpoint translations
//! from matched points.
//!
//! The V1 solver is rotation-only and closed-form; the V2 solver adds lens
//! groups, rigs, rolling shutter and viewpoint correction. The modules depend on
//! each other in one direction only: geometry, reprojection and pair
//! observations at the bottom, `v2_solver` at the top.

mod diagnostics;
mod geometry;
mod lm;
mod pair_obs;
mod reprojection;
mod rotation_init;
mod straightening;
mod v1_solver;
mod v2_camera;
mod v2_lens;
mod v2_objective;
mod v2_pose;
mod v2_solver;

#[cfg(test)]
mod tests;

pub use diagnostics::{compute_track_diagnostics, compute_track_diagnostics_v2};
pub use pair_obs::pair_observations_from_tracks_v1;
pub use straightening::{
    apply_level_second_pass, compute_straightening_rotation_angles,
    compute_straightening_rotation_angles_v2, level_second_pass_plan, level_second_pass_plan_v2,
    LevelSecondPassPlan,
};
pub use v1_solver::{
    anchor_to_fixed_prefix, solve_observations_tracks_v1, solve_observations_v1, BaOptions,
};
pub use v2_solver::solve_observations_tracks_v2;

pub(crate) use geometry::{camera_bearing_for_schema_v1, rotation_array_to_matrix};
pub(crate) use reprojection::{
    observation_residuals_v1, reprojected_px_for_schema_v1, reprojection_error_px_for_schema_v1,
    INVALID_REPROJECTION_ERROR_PX,
};
pub(crate) use rotation_init::kabsch_rotation;
