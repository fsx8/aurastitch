//! The V2 solver: alternates the pose and lens steps, polishes both jointly and
//! reports the result.

use nalgebra::Vector3;
use std::collections::BTreeMap;

use crate::lens::bearing_from_pixel_yup;
use crate::observations::schema as obs_schema;
use crate::types::BundleResultV2;

use super::geometry::rotation_array_to_matrix;
use super::lm::joint_lm_polish;
use super::pair_obs::{build_pair_obs_from_tracks_v1, observations_v2_to_v1};
use super::reprojection::{INVALID_REPROJECTION_ERROR_PX, INVALID_REPROJECTION_THRESHOLD_PX};
use super::v1_solver::{solve_observations_tracks_v1, BaOptions};
use super::v2_camera::{
    apply_groups_to_cameras, lens_params_for_image_v2, rolling_shutter_for_image_v2,
    rs_correct_bearing_from_pixel_v2,
};
use super::v2_lens::{optimize_lens_groups_v2, v1_refit_rotations};
use super::v2_objective::{
    direction_via_plane_v2, reprojection_error_px_for_schema_v2, viewpoint_plane_axis_v2,
};
use super::v2_pose::{
    adopt_rotations_around_pinned, rig_grouping_for_obs_v2, rotations_from_tracks_v2,
    rotations_from_tracks_v2_with_rig, translations_from_tracks_v2,
};

pub fn solve_observations_tracks_v2(
    obs: &obs_schema::ObservationsV2,
    opts: BaOptions,
) -> Result<BundleResultV2, crate::Error> {
    obs.validate_basic()?;
    let mut group_index_by_id: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    for (idx, g) in obs.lens_groups.iter().enumerate() {
        group_index_by_id.insert(g.id.clone(), idx);
    }

    let mut groups = obs.lens_groups.clone();
    // self_calib requests lens work on its own (documented behavior: the
    // pipeline's opportunistic V2 refine sets only self_calib); without this,
    // optimize_lens_groups_v2 is never called and self_calib is a no-op.
    let self_calib_requests_groups = matches!(
        obs.optimize.self_calib.as_str(),
        "focal" | "focal+dist" | "full"
    );
    let optimize_groups = obs.optimize.optimize_lens
        || obs.optimize.optimize_rolling_shutter
        || self_calib_requests_groups;
    let iters = if optimize_groups {
        obs.optimize.self_calib_iters.max(1)
    } else {
        1
    };
    let mut iter_done = 0u32;

    let mut current_rotations = obs
        .initial_cameras
        .iter()
        .map(|c| rotation_array_to_matrix(&c.rotation))
        .collect::<Vec<_>>();

    let mut current_translations = obs
        .initial_cameras
        .iter()
        .map(|c| {
            if let Some(t) = c.translation {
                Vector3::new(t[0], t[1], t[2])
            } else {
                Vector3::zeros()
            }
        })
        .collect::<Vec<_>>();

    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());

    // The V1-rotation bootstrapping/refit below is only valid for pure-focal,
    // rotation-only scenes: the V1 estimator is pinhole (no distortion, no
    // rolling shutter, no translations). Distortion/RS/viewpoint/rig scenes
    // keep the legacy world-position alternation.
    let pure_focal_scene = obs.rig.is_none()
        && obs.viewpoint_images.is_empty()
        && !obs.optimize.optimize_distortion
        && !matches!(obs.optimize.self_calib.as_str(), "focal+dist" | "full")
        && obs
            .lens_groups
            .iter()
            .all(|g| g.rolling_shutter.is_none() && g.params.k1 == 0.0 && g.params.k2 == 0.0);

    // Bootstrap the alternating pose fit from the closed-form V1 solution for
    // non-rig scenes. The world-position estimate inside the alternation needs
    // approximately-correct rotations to converge; identity or far-off initial
    // rotations put every derived rotation roughly one frame-step off and the
    // focal/lens coordinate descent diverges with it (seen on mixed-focal
    // self-calibration). Rig/stereo scenes keep their initial poses (stereo
    // regression asserts on translations).
    if pure_focal_scene && obs.optimize.optimize_poses && n_images >= 2 {
        let schema_v1 = obs_schema::ObservationsV1 {
            version: 1,
            observations: obs.observations.clone(),
            image_sizes: obs.image_sizes.clone(),
            initial_cameras: obs.initial_cameras.clone(),
        };
        if let Ok(seed) = solve_observations_tracks_v1(&schema_v1, BaOptions { root: opts.root }) {
            for (cur, seeded) in current_rotations.iter_mut().zip(seed.cameras.iter()) {
                *cur = rotation_array_to_matrix(&seeded.rotation);
            }
        }
    }
    let rig_locked_translation: Vec<bool> = if let Some(rig) = obs.rig.as_ref() {
        let mut locked = vec![false; n_images];
        for (i, locked_i) in locked.iter_mut().enumerate().take(n_images) {
            let vp_enabled = obs.viewpoint_images.contains(&(i as u32));
            if !vp_enabled {
                continue;
            }
            let slot_idx = rig.image_slot.get(i).and_then(|x| *x).map(|x| x as usize);
            if let Some(si) = slot_idx {
                let Some(s) = rig.slots.get(si) else {
                    continue;
                };
                if s.lock_translation && s.lock_rotation && s.translation_rig.is_some() {
                    *locked_i = true;
                }
            }
        }
        locked
    } else {
        vec![false; n_images]
    };

    // Respect fixed_images by reverting their rotations/translations to initial.
    for &idx in &obs.optimize.fixed_images {
        let i = idx as usize;
        if i < current_rotations.len() && i < obs.initial_cameras.len() {
            let c = &obs.initial_cameras[i];
            current_rotations[i] = rotation_array_to_matrix(&c.rotation);
            if let Some(t) = c.translation {
                current_translations[i] = Vector3::new(t[0], t[1], t[2]);
            } else {
                current_translations[i] = Vector3::zeros();
            }
        }
    }

    // Per-image viewpoint participation (Reset / Keep /
    // Optimize): "reset" zeroes the
    // image's viewpoint translation at solve entry and keeps it excluded from
    // the translation updates below; "keep" keeps the current value but is
    // likewise excluded from further optimization. Default (unset) is
    // "optimize" — the historical global behavior, byte-identical.
    for (i, translation) in current_translations.iter_mut().enumerate() {
        if obs.optimize.viewpoint_mode(i as u32) == obs_schema::ImageViewpointMode::Reset {
            *translation = Vector3::zeros();
        }
    }
    let vp_update_allowed = |i: usize| {
        obs.optimize.viewpoint_mode(i as u32) == obs_schema::ImageViewpointMode::Optimize
    };

    // Initial pass for viewpoint correction.
    // If viewpoint optimization is enabled, do a translation-only pass first
    // using initial rotations to avoid rotations "soaking up" translation mismatch.
    if obs.optimize.optimize_viewpoint {
        let new_trans =
            translations_from_tracks_v2(obs, &current_rotations, &groups, &group_index_by_id)?;
        for i in 0..current_translations.len() {
            let is_fixed = obs.optimize.fixed_images.contains(&(i as u32));
            if !is_fixed
                && obs.viewpoint_images.contains(&(i as u32))
                && !rig_locked_translation.get(i).copied().unwrap_or(false)
                && vp_update_allowed(i)
            {
                current_translations[i] = new_trans[i];
            }
        }
    }

    for iter in 0..iters {
        // Lens/RS steps evaluate the objective at the CURRENT rotations. On
        // iteration 0 those are still the (often identity) initial cameras,
        // where a larger focal always shrinks residuals — the focal walk
        // diverged upward from any starting point (seen on mixed-focal sets).
        // Fit poses first; optimize lens only afterwards.
        let changed = if optimize_groups && (iter > 0 || !obs.optimize.optimize_poses) {
            optimize_lens_groups_v2(
                obs,
                &current_rotations,
                &current_translations,
                &mut groups,
                &group_index_by_id,
                opts,
                // Refitted rotations say nothing about poses that stay put.
                pure_focal_scene && obs.optimize.optimize_poses,
            )?
        } else {
            false
        };

        if obs.optimize.optimize_poses && (changed || iter == 0) {
            if obs.rig.is_some() {
                let (new_rots, derived_trans) = rotations_from_tracks_v2_with_rig(
                    obs,
                    &current_translations,
                    &current_rotations,
                    &groups,
                    &group_index_by_id,
                    opts,
                )?;
                let (group_for_image, _imgs, _slots, group_is_fixed) = rig_grouping_for_obs_v2(obs);

                // Respect fixed_images at the rig-instance level (fix any instance that contains a fixed image).
                let pinned: Vec<bool> = (0..current_rotations.len())
                    .map(|i| {
                        obs.optimize.fixed_images.contains(&(i as u32))
                            || group_for_image
                                .get(i)
                                .and_then(|g| group_is_fixed.get(*g).copied())
                                .unwrap_or(false)
                    })
                    .collect();
                let onto =
                    adopt_rotations_around_pinned(obs, &mut current_rotations, &new_rots, &pinned);
                for (i, t) in derived_trans.into_iter().enumerate() {
                    if pinned[i] || !obs.viewpoint_images.contains(&(i as u32)) {
                        continue;
                    }
                    if let Some(t) = t {
                        current_translations[i] = onto.map_or(t, |g| g * t);
                    }
                }
            } else if pure_focal_scene {
                // Rotation-only: use the closed-form V1 estimator (see
                // v1_refit_rotations); the world-position alternation plateaus
                // ~0.7 deg short of the solution.
                let new_rots = v1_refit_rotations(obs, &groups, &group_index_by_id, opts.root)?;
                // Again, respect fixed_images.
                let pinned: Vec<bool> = (0..current_rotations.len())
                    .map(|i| obs.optimize.fixed_images.contains(&(i as u32)))
                    .collect();
                adopt_rotations_around_pinned(obs, &mut current_rotations, &new_rots, &pinned);
            } else {
                let new_rots = rotations_from_tracks_v2(
                    obs,
                    &current_translations,
                    &current_rotations,
                    &groups,
                    &group_index_by_id,
                    opts,
                )?;
                // Again, respect fixed_images.
                for i in 0..current_rotations.len() {
                    let is_fixed = obs.optimize.fixed_images.contains(&(i as u32));
                    if !is_fixed {
                        current_rotations[i] = new_rots[i];
                    }
                }
            }
        }

        if obs.optimize.optimize_viewpoint && (iter > 0 || !obs.optimize.optimize_poses) {
            let new_trans =
                translations_from_tracks_v2(obs, &current_rotations, &groups, &group_index_by_id)?;
            for i in 0..current_translations.len() {
                let is_fixed = obs.optimize.fixed_images.contains(&(i as u32));
                if !is_fixed
                    && obs.viewpoint_images.contains(&(i as u32))
                    && !rig_locked_translation.get(i).copied().unwrap_or(false)
                    && vp_update_allowed(i)
                {
                    current_translations[i] = new_trans[i];
                }
            }
        }

        iter_done = iter + 1;
        if optimize_groups && !changed && iter > 0 {
            break;
        }
    }

    // Joint lens+pose LM polish (ADR-0010): for distortion self-calib scenes
    // the coordinate-descent alternation scores against stale rotations
    // (gauge coupling — the documented mixed-focal divergence), and the
    // per-candidate rotation refits that fix the pure-focal case destabilize
    // strong distortion. The LM moves (focal scale, k1..k3, rotations)
    // jointly with the lens regularization folded in as residual rows, and
    // its result is adopted only when it lowers the same objective. Pure
    // -focal scenes keep their exact closed-form path (gated off here).
    let lm_disabled = std::env::var("AURASTITCH_DISABLE_LM_POLISH").is_ok();
    if matches!(obs.optimize.self_calib.as_str(), "focal+dist" | "full")
        && !pure_focal_scene
        && !lm_disabled
    {
        if let Ok(Some((lm_rotations, lm_groups))) = joint_lm_polish(
            obs,
            &current_rotations,
            &current_translations,
            &groups,
            &group_index_by_id,
            opts.root,
            obs.optimize.self_calib_iters.clamp(4, 30),
        ) {
            current_rotations = lm_rotations;
            groups = lm_groups;
        }
    }

    // Final gate: NaN poses (e.g. a zero/norm-less track bearing sum slipping
    // past the per-track guards) must fail the solve with a clear error
    // instead of propagating into cameras/renders.
    for (i, r) in current_rotations.iter().enumerate() {
        if !r.iter().all(|v| v.is_finite()) {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "bundle adjustment produced a non-finite rotation for image {i}; control-point geometry may be degenerate"
                ),
            });
        }
    }
    for (i, t) in current_translations.iter().enumerate() {
        if !t.iter().all(|v| v.is_finite()) {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "bundle adjustment produced a non-finite translation for image {i}; control-point geometry may be degenerate"
                ),
            });
        }
    }

    let cameras = apply_groups_to_cameras(
        obs,
        &current_rotations,
        &current_translations,
        &groups,
        &group_index_by_id,
    );

    let mut sum = 0.0f64;
    let mut n = 0u32;
    let mut plane_fallback_count = 0usize;
    let mut invalid_error_count = 0usize;
    let mut viewpoint_errors = BTreeMap::new(); // image_idx -> (sum_err, count)

    let pairs = build_pair_obs_from_tracks_v1(&observations_v2_to_v1(obs))?;
    let mut pair_errors: Vec<f64> = Vec::with_capacity(pairs.len());
    let plane_axis = viewpoint_plane_axis_v2(obs);
    for p in pairs {
        let i = p.image_i;
        let j = p.image_j;
        let p_i = lens_params_for_image_v2(obs, i, &groups, &group_index_by_id);
        let (_w_i, h_i) = obs.image_sizes.get(i).copied().unwrap_or((1, 1));
        let rs_i = rolling_shutter_for_image_v2(obs, i, &groups, &group_index_by_id);
        // A pixel with no invertible preimage (radtan valid-domain guard)
        // scores the invalid sentinel and counts toward
        // `invalid_error_count`, exactly like a behind-camera / out-of-range
        // pair below — the metric degrades instead of aborting the solve.
        let Some(bi_row) = bearing_from_pixel_yup(&p_i, p.point_i[0], p.point_i[1]) else {
            sum += INVALID_REPROJECTION_ERROR_PX;
            pair_errors.push(INVALID_REPROJECTION_ERROR_PX);
            n += 1;
            invalid_error_count += 1;
            continue;
        };
        let bi = rs_correct_bearing_from_pixel_v2(rs_i, p.point_i[1], h_i, bi_row);

        let r_i = current_rotations[i];

        // Direction from camera j to the point camera i sees along wdir = r_i * bi.
        // The flat-plane world point is only meaningful for viewpoint
        // correction (cameras genuinely displaced). For rotation-only
        // scenes the cameras share a center and the consistent world locus is
        // the unit sphere — projecting a plane point here inflated the error
        // of geometrically-correct solutions and made V2 results
        // incomparable with the V1 sweep metric.
        let wdir = r_i * bi;
        let seen = direction_via_plane_v2(plane_axis, &current_translations, i, j, wdir);
        if seen.is_none() && plane_axis.is_some() {
            plane_fallback_count += 1;
        }
        let seen = seen.unwrap_or_else(|| wdir.normalize());

        let oi = obs_schema::ObservationV1 {
            image_idx: j as u32,
            point_idx: 0,
            x_px: p.point_j[0],
            y_px: p.point_j[1],
            weight: p.weight,
            enabled: true,
            source: "auto".to_string(),
            user_id: None,
        };
        let err = reprojection_error_px_for_schema_v2(
            obs,
            &current_rotations,
            &groups,
            &group_index_by_id,
            i,
            seen,
            &oi,
        )?;
        sum += err;
        pair_errors.push(err);
        n += 1;
        if err >= INVALID_REPROJECTION_THRESHOLD_PX {
            invalid_error_count += 1;
        }

        if obs.viewpoint_images.contains(&(j as u32)) {
            let entry = viewpoint_errors.entry(j as u32).or_insert((0.0, 0));
            entry.0 += err;
            entry.1 += 1;
        }
    }
    let mean = if n > 0 { sum / (n as f64) } else { 0.0 };
    // True median of the same per-pair distribution the mean is computed
    // over; the reports used to label the mean itself as "median".
    let median = if pair_errors.is_empty() {
        0.0
    } else {
        pair_errors.sort_by(|a, b| a.total_cmp(b));
        let mid = pair_errors.len() / 2;
        if pair_errors.len().is_multiple_of(2) {
            (pair_errors[mid - 1] + pair_errors[mid]) / 2.0
        } else {
            pair_errors[mid]
        }
    };

    if plane_fallback_count > 0 {
        tracing::warn!(
            "{} of {} track error-stat entries used the unit-sphere world_pos fallback because the plane intersection failed; their errors are mixed into mean_reprojection_error",
            plane_fallback_count,
            n
        );
    }

    let mut warnings = Vec::new();
    if invalid_error_count > 0 {
        warnings.push(format!(
            "{invalid_error_count} of {n} track error entries could not be projected (behind camera / out of lens range) and scored the {INVALID_REPROJECTION_ERROR_PX:.0}px sentinel; mean_reprojection_error is inflated by degenerate tracks, not necessarily a bad solve"
        ));
        tracing::warn!(
            "{} of {} track error-stat entries hit the invalid-reprojection sentinel; mean_reprojection_error is dominated by degenerate tracks",
            invalid_error_count,
            n
        );
    }
    for (idx, (sum_err, count)) in viewpoint_errors {
        let avg = sum_err / (count as f64);
        // Lower threshold to be more sensitive, especially in small projects.
        if (avg > mean * 1.5 && avg > 5.0) || avg > 20.0 {
            warnings.push(format!(
                "Image {idx} viewpoint correction assumption violated (high error: {:.2}px vs mean {:.2}px). Points might not be on a flat plane.",
                avg, mean
            ));
        }
    }

    for g in &groups {
        if let Some(rs) = g.rolling_shutter {
            if rs.enabled {
                let max_abs = rs
                    .yaw_rad
                    .abs()
                    .max(rs.pitch_rad.abs())
                    .max(rs.roll_rad.abs());
                if max_abs < 1e-9 {
                    warnings.push(format!(
                        "Lens group '{}' rolling shutter is enabled but parameters are zero; disable it or enable optimize_rolling_shutter.",
                        g.id
                    ));
                } else if max_abs > 0.3 {
                    warnings.push(format!(
                        "Lens group '{}' rolling shutter parameters are large ({:.3} rad across frame); model assumptions may not hold.",
                        g.id, max_abs
                    ));
                }
            }
        }
    }

    Ok(BundleResultV2 {
        version: 2,
        cameras,
        lens_groups: groups,
        image_lens_group_ids: obs.image_lens_group_ids.clone(),
        mean_reprojection_error: mean,
        median_reprojection_error: median,
        iterations: iter_done,
        converged: true,
        warnings,
    })
}
