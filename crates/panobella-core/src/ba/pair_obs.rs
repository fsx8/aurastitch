//! The observation forms the solvers read: tracks as pairwise correspondences,
//! and the V2 schema as V1.

use crate::observations::schema as obs_schema;
use crate::types::Observation;

/// Project a schema V2 observations struct onto the V1 shape used by the
/// rotation/focal solvers (clones the observation payload once).
pub(super) fn observations_v2_to_v1(
    obs: &obs_schema::ObservationsV2,
) -> obs_schema::ObservationsV1 {
    obs_schema::ObservationsV1 {
        version: 1,
        observations: obs.observations.clone(),
        image_sizes: obs.image_sizes.clone(),
        initial_cameras: obs.initial_cameras.clone(),
    }
}

#[derive(Debug, Clone)]
pub(super) struct PairObs {
    pub(super) image_i: usize,
    pub(super) image_j: usize,
    pub(super) point_i: [f64; 2],
    pub(super) point_j: [f64; 2],
    pub(super) weight: f64,
}

/// Every enabled track's observations as pairwise correspondences, in the
/// order the V1 track solver reads them (`alignment::refine::refine_solution`
/// on the project pipeline's re-solve, ADR-0049).
pub fn pair_observations_from_tracks_v1(
    obs: &obs_schema::ObservationsV1,
) -> Result<Vec<Observation>, crate::Error> {
    Ok(build_pair_obs_from_tracks_v1(obs)?
        .into_iter()
        .map(|p| Observation {
            image_i: p.image_i as u32,
            image_j: p.image_j as u32,
            point_i: p.point_i,
            point_j: p.point_j,
        })
        .collect())
}

pub(super) fn build_pair_obs_from_tracks_v1(
    obs: &obs_schema::ObservationsV1,
) -> Result<Vec<PairObs>, crate::Error> {
    obs.validate_basic()?;
    let by_track = obs.group_by_track();
    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());

    let mut pairs = Vec::new();
    for (_track_id, v) in by_track {
        // Only enabled observations participate.
        let enabled: Vec<_> = v.into_iter().filter(|o| o.enabled).collect();
        for a in 0..enabled.len() {
            for b in (a + 1)..enabled.len() {
                let oa = enabled[a];
                let ob = enabled[b];
                let i = oa.image_idx as usize;
                let j = ob.image_idx as usize;
                if i >= n_images || j >= n_images || i == j {
                    continue;
                }
                let w = (oa.weight * ob.weight).sqrt();
                pairs.push(PairObs {
                    image_i: i,
                    image_j: j,
                    point_i: [oa.x_px, oa.y_px],
                    point_j: [ob.x_px, ob.y_px],
                    weight: w,
                });
            }
        }
    }
    Ok(pairs)
}

/// Pair observations for a V2 schema: pure function of `obs`, so callers in
/// a hot loop (the lens-group coordinate descent) build this ONCE per solve
/// step and lend it to `objective_tracks_v2_with_pairs` instead of re-cloning
/// the whole observation vec on every candidate evaluation.
pub(super) fn build_pair_obs_from_tracks_v2(
    obs: &obs_schema::ObservationsV2,
) -> Result<Vec<PairObs>, crate::Error> {
    build_pair_obs_from_tracks_v1(&observations_v2_to_v1(obs))
}
