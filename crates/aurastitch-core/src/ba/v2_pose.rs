//! Pose steps of the V2 solver: rotations, viewpoint translations, rigs and pinned
//! images.

use nalgebra::{Matrix3, Vector3};

use crate::lens::bearing_from_pixel_yup;
use crate::observations::schema as obs_schema;

use super::geometry::rotation_array_to_matrix;
use super::pair_obs::build_pair_obs_from_tracks_v2;
use super::rotation_init::{
    kabsch_rotation_weighted, max_spanning_tree, rotation_between_frames, PairAccum,
};
use super::v1_solver::BaOptions;
use super::v2_camera::{
    lens_params_for_image_v2, rolling_shutter_for_image_v2, rs_correct_bearing_from_pixel_v2,
};

pub(super) fn translations_from_tracks_v2(
    obs: &obs_schema::ObservationsV2,
    rotations: &[Matrix3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
) -> Result<Vec<Vector3<f64>>, crate::Error> {
    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    let mut translations = vec![Vector3::zeros(); n_images];

    if obs.viewpoint_images.is_empty() {
        return Ok(translations);
    }

    let by_track = obs.group_by_track();
    let mut track_world_pos: std::collections::BTreeMap<u32, Vector3<f64>> =
        std::collections::BTreeMap::new();

    for (track_id, track_obs) in &by_track {
        let mut sum_pos = Vector3::zeros();
        let mut count = 0.0;

        for o in track_obs {
            if !o.enabled {
                continue;
            }
            let idx = o.image_idx as usize;
            if idx >= n_images {
                continue;
            }
            // Skip viewpoint images when estimating the floor plane points.
            if obs.viewpoint_images.contains(&o.image_idx) {
                continue;
            }

            let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
            if let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) {
                let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                let b = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);
                let w = rotations[idx] * b;

                // Project to configured plane.
                // We assume the plane is at +1 along the selected axis; observations whose
                // bearing points away from the plane are ignored.
                let denom = match obs.optimize.viewpoint_plane_axis.as_str() {
                    "x" => w.x,
                    "y" => w.y,
                    _ => w.z,
                };

                if denom > 1e-3 {
                    let pos = w / denom;
                    sum_pos += pos * o.weight;
                    count += o.weight;
                }
            }
        }

        if count > 0.0 {
            let pos = sum_pos / count;
            track_world_pos.insert(*track_id, pos);
        }
    }

    // Now for each viewpoint image, estimate its translation.
    for &img_idx in &obs.viewpoint_images {
        let idx = img_idx as usize;
        if idx >= n_images {
            continue;
        }

        let mut a_mat = nalgebra::Matrix3::<f64>::zeros();
        let mut b_vec = nalgebra::Vector3::<f64>::zeros();

        for o in obs
            .observations
            .iter()
            .filter(|o| o.image_idx == img_idx && o.enabled)
        {
            if let Some(&world_pos) = track_world_pos.get(&o.point_idx) {
                let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
                if let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) {
                    let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                    let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                    let b = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);
                    let w = rotations[idx] * b;
                    let wx = nalgebra::Matrix3::new(0.0, -w.z, w.y, w.z, 0.0, -w.x, -w.y, w.x, 0.0);
                    let rhs = w.cross(&world_pos);

                    let weight = o.weight.max(1e-6);
                    a_mat += (wx.transpose() * wx) * weight;
                    b_vec += (wx.transpose() * rhs) * weight;
                }
            }
        }

        // Add a small regularization to keep t near zero if underdetermined.
        a_mat += nalgebra::Matrix3::identity() * 1e-9;

        if let Some(t) = a_mat.qr().solve(&b_vec) {
            translations[idx] = t;
        }
    }

    Ok(translations)
}

pub(super) fn rotations_from_tracks_v2(
    obs: &obs_schema::ObservationsV2,
    translations: &[Vector3<f64>],
    current_rotations: &[Matrix3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    opts: BaOptions,
) -> Result<Vec<Matrix3<f64>>, crate::Error> {
    obs.validate_basic()?;

    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    let by_track = obs.group_by_track();

    // Estimate world positions for each track assuming flat floor.
    let mut track_world_pos: std::collections::BTreeMap<u32, Vector3<f64>> =
        std::collections::BTreeMap::new();

    for (track_id, track_obs) in &by_track {
        let mut sum_pos = Vector3::zeros();
        let mut count = 0.0;

        for o in track_obs {
            if !o.enabled {
                continue;
            }
            let idx = o.image_idx as usize;
            if idx >= n_images {
                continue;
            }

            let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
            if let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) {
                // Approximate world direction using the CURRENT camera
                // rotation: the alternating fit only converges when the world
                // positions improve with the rotations. Using the initial
                // (often identity) rotations here froze the world estimate at
                // garbage for non-identity scenes and made every derived
                // rotation land ~one frame-step off.
                let fallback_r = obs.initial_cameras.get(idx).map(|c| {
                    let r0 = &c.rotation;
                    rotation_array_to_matrix(r0)
                });
                let identity = Matrix3::identity();
                let source_r: &Matrix3<f64> = match current_rotations.get(idx) {
                    Some(r) => r,
                    None => fallback_r.as_ref().unwrap_or(&identity),
                };
                let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                let b = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);
                let w = source_r * b;
                let t = translations
                    .get(idx)
                    .copied()
                    .unwrap_or_else(Vector3::zeros);

                if obs.viewpoint_images.is_empty() {
                    // Rotation-only scene (no viewpoint correction): the plane
                    // at +1 on the axis is meaningless with t = 0, and the
                    // intersection discards every direction at/below the plane
                    // (w.z <= 1e-3) — i.e. the entire rear hemisphere. A
                    // rear-facing image whose observations all fall there would
                    // keep zero tracks and fall back to its stale pose every
                    // iteration. The final metric already special-cases this
                    // scene (normalized mean world direction); mirror it here.
                    let weight = o.weight;
                    sum_pos += w * weight;
                    count += weight;
                } else {
                    let (axis_val, t_val) = match obs.optimize.viewpoint_plane_axis.as_str() {
                        "x" => (w.x, t.x),
                        "y" => (w.y, t.y),
                        _ => (w.z, t.z),
                    };

                    if axis_val.abs() > 1e-3 {
                        let d = (1.0 - t_val) / axis_val;
                        if d > 0.0 {
                            let pos = t + w * d;
                            let weight = if obs.viewpoint_images.contains(&o.image_idx) {
                                0.1
                            } else {
                                1.0
                            } * o.weight;
                            sum_pos += pos * weight;
                            count += weight;
                        }
                    }
                }
            }
        }

        if count > 0.0 {
            let pos = sum_pos / count;
            let pos = if obs.viewpoint_images.is_empty() {
                // Equal-weight mirrored bearings can cancel the weighted sum
                // to exactly zero; normalize() on the zero vector returns NaN,
                // which used to flow through the Kabsch refit into the output
                // poses with no finite check. Skip the degenerate track like
                // any other unusable track (a count <= 0 track is likewise
                // never inserted).
                pos.normalize()
            } else {
                pos
            };
            if !pos.iter().all(|v| v.is_finite()) {
                continue;
            }
            track_world_pos.insert(*track_id, pos);
        }
    }

    let mut rotations = vec![Matrix3::<f64>::identity(); n_images];
    // The world positions above are in the frame of the current rotations,
    // and so is every rotation fitted to them. Pinned images define that
    // frame, and the viewpoint plane belongs to it, so it is kept; otherwise
    // the root image holds still and the result is turned to put it at the
    // identity.
    let has_pinned = pinned_images_with_points(obs).contains(&true);

    // For each image, find rotation that aligns bearings with world directions.
    for (idx, rotations_idx) in rotations.iter_mut().enumerate().take(n_images) {
        let is_root = idx == opts.root;
        if is_root && !has_pinned {
            if let Some(r) = current_rotations.get(idx) {
                *rotations_idx = *r;
            }
            continue;
        }

        let mut from = Vec::new();
        let mut to = Vec::new();
        let mut w_list = Vec::new();

        let t = translations
            .get(idx)
            .copied()
            .unwrap_or_else(Vector3::zeros);
        let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);

        for o in obs
            .observations
            .iter()
            .filter(|o| o.image_idx == idx as u32 && o.enabled)
        {
            if let (Some(b), Some(&world_pos)) = (
                {
                    let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                    let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                    bearing_from_pixel_yup(&p, o.x_px, o.y_px)
                        .map(|b_row| rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row))
                },
                track_world_pos.get(&o.point_idx),
            ) {
                // A track whose world position coincides with this camera's
                // center (or went non-finite) has no well-defined direction;
                // normalizing the zero difference returns NaN, so skip the
                // observation instead of feeding NaN into the Kabsch fit.
                let delta = world_pos - t;
                let delta_norm = delta.norm();
                if !delta_norm.is_finite() || delta_norm <= f64::EPSILON {
                    continue;
                }
                let world_dir = delta.normalize();
                from.push(b);
                to.push(world_dir);
                w_list.push(o.weight.max(1e-6));
            }
        }

        if let Ok(fitted) = kabsch_rotation_weighted(&from, &to, &w_list) {
            *rotations_idx = fitted;
        } else {
            // Fallback when this image's tracks cannot fix a rotation (fewer
            // than 2, or all in one spot): keep the SOLVE-ENTRY pose rather
            // than the initial camera — resetting to the pre-solve rotation
            // discarded every iteration's progress
            // for images the track pass could not refit (e.g. rear-facing
            // images in a viewpoint-enabled scene).
            match current_rotations.get(idx) {
                Some(r) => *rotations_idx = *r,
                None => {
                    let r = &obs.initial_cameras[idx].rotation;
                    *rotations_idx = rotation_array_to_matrix(r);
                }
            }
        }
    }

    if has_pinned || !obs.viewpoint_images.is_empty() {
        return Ok(rotations);
    }

    // Ensure root is identity. Clamp like every other opts.root consumer:
    // BaOptions.root is a public field and an out-of-range value must not panic.
    let root = opts.root.min(rotations.len().saturating_sub(1));
    let r_root_inv = rotations[root].transpose();
    for r in &mut rotations {
        *r = r_root_inv * *r;
    }

    Ok(rotations)
}

/// (group_for_image, group_members, camera_for_group, group_is_rig) partitions.
type RigGroupingV2 = (Vec<usize>, Vec<Vec<usize>>, Vec<Option<usize>>, Vec<bool>);

pub(super) fn rig_grouping_for_obs_v2(obs: &obs_schema::ObservationsV2) -> RigGroupingV2 {
    // Returns:
    // - group_for_image: len=n_images, maps image -> group index
    // - images_in_group: groups -> images
    // - slot_index_for_image: Some(slot_idx) if image is part of rig, else None
    // - group_is_fixed: group -> bool (true if any member image is fixed)
    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    let mut group_for_image = vec![0usize; n_images];
    let mut slot_index_for_image = vec![None; n_images];
    let mut images_in_group: Vec<Vec<usize>> = Vec::new();

    let mut key_to_group: std::collections::BTreeMap<(u32, u32), usize> =
        std::collections::BTreeMap::new();
    // Key: (kind, id). kind=0 => singleton image (id=image idx), kind=1 => rig instance (id=inst idx)

    let rig = obs.rig.as_ref();
    for img_idx in 0..n_images {
        let (kind, id) = if let Some(rig) = rig {
            let inst = rig.image_instance.get(img_idx).and_then(|x| *x);
            let slot = rig.image_slot.get(img_idx).and_then(|x| *x);
            if let (Some(inst), Some(slot)) = (inst, slot) {
                let slot_idx = slot as usize;
                let lock_rot = rig
                    .slots
                    .get(slot_idx)
                    .map(|s| s.lock_rotation)
                    .unwrap_or(false);
                if lock_rot {
                    slot_index_for_image[img_idx] = Some(slot_idx);
                    (1u32, inst)
                } else {
                    // Unlocked rotation slots do not participate in rig rotation grouping.
                    (0u32, img_idx as u32)
                }
            } else {
                (0u32, img_idx as u32)
            }
        } else {
            (0u32, img_idx as u32)
        };

        let key = (kind, id);
        let gidx = if let Some(&g) = key_to_group.get(&key) {
            g
        } else {
            let g = images_in_group.len();
            images_in_group.push(Vec::new());
            key_to_group.insert(key, g);
            g
        };
        group_for_image[img_idx] = gidx;
        images_in_group[gidx].push(img_idx);
    }

    // Fixed groups: if any member image is fixed, lock the whole group.
    let mut group_is_fixed = vec![false; images_in_group.len()];
    for &fixed in &obs.optimize.fixed_images {
        let i = fixed as usize;
        if i < n_images {
            let g = group_for_image[i];
            if g < group_is_fixed.len() {
                group_is_fixed[g] = true;
            }
        }
    }

    (
        group_for_image,
        images_in_group,
        slot_index_for_image,
        group_is_fixed,
    )
}

/// (per-image rotations, optional per-image translations) for a rig solve.
type RigRotationsV2 = (Vec<Matrix3<f64>>, Vec<Option<Vector3<f64>>>);

pub(super) fn rotations_from_tracks_v2_with_rig(
    obs: &obs_schema::ObservationsV2,
    translations: &[Vector3<f64>],
    current_rotations: &[Matrix3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    opts: BaOptions,
) -> Result<RigRotationsV2, crate::Error> {
    obs.validate_basic()?;
    let Some(rig) = obs.rig.as_ref() else {
        return Err(crate::Error::InvalidControlPoints {
            message: "internal: rotations_from_tracks_v2_with_rig called without rig".to_string(),
        });
    };

    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    // Fixed groups are solved like the others: the caller turns the result
    // onto their pinned poses.
    let (group_for_image, images_in_group, slot_index_for_image, _) = rig_grouping_for_obs_v2(obs);

    // Slot transforms.
    let mut slot_rot: Vec<Matrix3<f64>> = Vec::with_capacity(rig.slots.len());
    let mut slot_trans: Vec<Option<Vector3<f64>>> = Vec::with_capacity(rig.slots.len());
    let mut slot_lock_rot: Vec<bool> = Vec::with_capacity(rig.slots.len());
    let mut slot_lock_trans: Vec<bool> = Vec::with_capacity(rig.slots.len());
    for s in &rig.slots {
        let r = s.rotation_rig_from_cam;
        slot_rot.push(rotation_array_to_matrix(&r));
        slot_trans.push(s.translation_rig.map(|t| Vector3::new(t[0], t[1], t[2])));
        slot_lock_rot.push(s.lock_rotation);
        slot_lock_trans.push(s.lock_translation);
    }

    // Iterative alternating solve: estimate track positions then group rotations.
    // Averaging moves a station only as far as its neighbours let it, so a long
    // row needs a start near the solution and more than a few rounds.
    const MAX_ITERS: usize = 50;
    const CONVERGED: f64 = 1e-9;

    let slot_rotation = |img: usize| {
        slot_index_for_image[img].map_or_else(Matrix3::identity, |slot| slot_rot[slot])
    };
    let root = opts.root.min(n_images.saturating_sub(1));
    // Turns the world so that the root image has the identity rotation.
    let root_at_identity = |group_rot: &mut [Matrix3<f64>]| {
        let inv = (group_rot[group_for_image[root]] * slot_rotation(root)).transpose();
        for r in group_rot {
            *r = inv * *r;
        }
    };
    let mut group_rot: Vec<Matrix3<f64>> = images_in_group
        .iter()
        .map(|imgs| current_rotations[imgs[0]] * slot_rotation(imgs[0]).transpose())
        .collect();
    root_at_identity(&mut group_rot);
    if obs.viewpoint_images.is_empty() {
        chain_group_rotations(
            obs,
            groups,
            group_index_by_id,
            &group_for_image,
            slot_rotation,
            group_for_image[root],
            &mut group_rot,
        )?;
        root_at_identity(&mut group_rot);
    }

    // Precompute by_track once (stable order).
    let by_track = obs.group_by_track();

    for _ in 0..MAX_ITERS {
        let previous = group_rot.clone();
        // Effective rotations/translations per image.
        let mut eff_rot = vec![Matrix3::<f64>::identity(); n_images];
        let mut eff_trans = vec![Vector3::<f64>::zeros(); n_images];

        for i in 0..n_images {
            let g = group_for_image[i];
            let mut r = group_rot[g];
            if let Some(slot_idx) = slot_index_for_image[i] {
                if slot_lock_rot.get(slot_idx).copied().unwrap_or(true) {
                    r *= slot_rot[slot_idx];
                }
                let vp_enabled = obs.viewpoint_images.contains(&(i as u32));
                let lock_trans = vp_enabled
                    && slot_lock_trans.get(slot_idx).copied().unwrap_or(true)
                    && slot_lock_rot.get(slot_idx).copied().unwrap_or(true);
                eff_trans[i] = if lock_trans {
                    slot_trans[slot_idx]
                        .map(|t_rig| group_rot[g] * t_rig)
                        .unwrap_or_else(|| {
                            translations.get(i).copied().unwrap_or_else(Vector3::zeros)
                        })
                } else {
                    translations.get(i).copied().unwrap_or_else(Vector3::zeros)
                };
            } else {
                eff_trans[i] = translations.get(i).copied().unwrap_or_else(Vector3::zeros);
            }
            eff_rot[i] = r;
        }

        // Estimate world positions for each track assuming the configured plane.
        let mut track_world_pos: std::collections::BTreeMap<u32, Vector3<f64>> =
            std::collections::BTreeMap::new();
        for (track_id, track_obs) in &by_track {
            let mut sum_pos = Vector3::zeros();
            let mut count = 0.0;
            for o in track_obs {
                if !o.enabled {
                    continue;
                }
                let idx = o.image_idx as usize;
                if idx >= n_images {
                    continue;
                }
                let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
                if let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) {
                    let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                    let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                    let b = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);
                    let w = eff_rot[idx] * b;
                    let t = eff_trans[idx];
                    if obs.viewpoint_images.is_empty() {
                        // Rotation-only scene: the plane intersection would
                        // discard the rear hemisphere (see the matching
                        // comment in rotations_from_tracks_v2). Use the
                        // normalized mean world direction, as the final
                        // metric does.
                        sum_pos += w * o.weight;
                        count += o.weight;
                    } else {
                        let (axis_val, t_val) = match obs.optimize.viewpoint_plane_axis.as_str() {
                            "x" => (w.x, t.x),
                            "y" => (w.y, t.y),
                            _ => (w.z, t.z),
                        };
                        if axis_val.abs() > 1e-3 {
                            let d = (1.0 - t_val) / axis_val;
                            if d > 0.0 {
                                let pos = t + w * d;
                                sum_pos += pos * o.weight;
                                count += o.weight;
                            }
                        }
                    }
                }
            }
            if count > 0.0 {
                let pos = sum_pos / count;
                let pos = if obs.viewpoint_images.is_empty() {
                    // Equal-weight mirrored bearings can cancel the weighted
                    // sum to exactly zero; normalize() on the zero vector
                    // returns NaN, which used to flow through the Kabsch refit
                    // into the output poses with no finite check. Skip the
                    // degenerate track like any other unusable track.
                    pos.normalize()
                } else {
                    pos
                };
                if !pos.iter().all(|v| v.is_finite()) {
                    continue;
                }
                track_world_pos.insert(*track_id, pos);
            }
        }

        // Update group rotations via weighted Kabsch.
        for (gidx, imgs) in images_in_group.iter().enumerate() {
            let mut from = Vec::new();
            let mut to = Vec::new();
            let mut w_list = Vec::new();

            for &img_idx in imgs {
                let p = lens_params_for_image_v2(obs, img_idx, groups, group_index_by_id);
                let t = eff_trans[img_idx];

                for o in obs
                    .observations
                    .iter()
                    .filter(|o| o.enabled && o.image_idx == img_idx as u32)
                {
                    let Some(&world_pos) = track_world_pos.get(&o.point_idx) else {
                        continue;
                    };
                    let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) else {
                        continue;
                    };
                    let (_w, h) = obs.image_sizes.get(img_idx).copied().unwrap_or((1, 1));
                    let rs = rolling_shutter_for_image_v2(obs, img_idx, groups, group_index_by_id);
                    let b_cam = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);

                    // Map bearing into rig/group frame using slot transform when locked.
                    let b_from = if let Some(slot_idx) = slot_index_for_image[img_idx] {
                        if slot_lock_rot.get(slot_idx).copied().unwrap_or(true) {
                            slot_rot[slot_idx] * b_cam
                        } else {
                            b_cam
                        }
                    } else {
                        b_cam
                    };
                    // A track whose world position coincides with this
                    // camera's center (or went non-finite) has no
                    // well-defined direction; normalizing the zero difference
                    // returns NaN, so skip the observation instead of feeding
                    // NaN into the Kabsch fit.
                    let delta = world_pos - t;
                    let delta_norm = delta.norm();
                    if !delta_norm.is_finite() || delta_norm <= f64::EPSILON {
                        continue;
                    }
                    let world_dir = delta.normalize();
                    from.push(b_from);
                    to.push(world_dir);
                    w_list.push(o.weight.max(1e-6));
                }
            }

            if let Ok(fitted) = kabsch_rotation_weighted(&from, &to, &w_list) {
                group_rot[gidx] = fitted;
            }
        }

        root_at_identity(&mut group_rot);
        let moved = group_rot
            .iter()
            .zip(&previous)
            .map(|(new, old)| (new - old).norm())
            .fold(0.0, f64::max);
        if moved < CONVERGED {
            // The last round only added rounding.
            group_rot = previous;
            break;
        }
    }

    // Expand per-image rotations and derived translations.
    let mut rotations = vec![Matrix3::<f64>::identity(); n_images];
    let mut derived_translations: Vec<Option<Vector3<f64>>> = vec![None; n_images];

    for i in 0..n_images {
        let g = group_for_image[i];
        let mut r = group_rot[g];
        if let Some(slot_idx) = slot_index_for_image[i] {
            if slot_lock_rot.get(slot_idx).copied().unwrap_or(true) {
                r *= slot_rot[slot_idx];
            }
            let vp_enabled = obs.viewpoint_images.contains(&(i as u32));
            let lock_trans = vp_enabled
                && slot_lock_trans.get(slot_idx).copied().unwrap_or(true)
                && slot_lock_rot.get(slot_idx).copied().unwrap_or(true);
            if lock_trans {
                if let Some(t_rig) = slot_trans[slot_idx] {
                    derived_translations[i] = Some(group_rot[g] * t_rig);
                }
            }
        }
        rotations[i] = r;
    }

    Ok((rotations, derived_translations))
}

/// Places the rig stations (and images outside the rig) by chaining the
/// rotations between them along a maximum spanning tree from `root`. Those
/// without a measured connection keep their pose relative to the root.
fn chain_group_rotations(
    obs: &obs_schema::ObservationsV2,
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    group_for_image: &[usize],
    slot_rotation: impl Fn(usize) -> Matrix3<f64>,
    root: usize,
    group_rot: &mut [Matrix3<f64>],
) -> Result<(), crate::Error> {
    // Bearing in the frame of the image's group.
    let group_bearing = |img: usize, [x, y]: [f64; 2]| {
        let p = lens_params_for_image_v2(obs, img, groups, group_index_by_id);
        let rs = rolling_shutter_for_image_v2(obs, img, groups, group_index_by_id);
        let (_, h) = obs.image_sizes[img];
        bearing_from_pixel_yup(&p, x, y)
            .map(|b| slot_rotation(img) * rs_correct_bearing_from_pixel_v2(rs, y, h, b))
    };
    type Bearings = (Vec<Vector3<f64>>, Vec<Vector3<f64>>, Vec<f64>);
    let mut by_pair: std::collections::BTreeMap<(usize, usize), Bearings> = Default::default();
    for p in build_pair_obs_from_tracks_v2(obs)? {
        let (ga, gb) = (group_for_image[p.image_i], group_for_image[p.image_j]);
        let (Some(a), Some(b)) = (
            group_bearing(p.image_i, p.point_i),
            group_bearing(p.image_j, p.point_j),
        ) else {
            continue;
        };
        let (key, a, b) = match ga.cmp(&gb) {
            std::cmp::Ordering::Less => ((ga, gb), a, b),
            std::cmp::Ordering::Greater => ((gb, ga), b, a),
            std::cmp::Ordering::Equal => continue,
        };
        let (from, to, w) = by_pair.entry(key).or_default();
        from.push(a);
        to.push(b);
        w.push(p.weight.max(1e-6));
    }
    let measured = by_pair.into_iter().filter_map(|((a, b), (from, to, w))| {
        Some(PairAccum {
            a,
            b,
            weight: from.len() as u32,
            rot_a_to_b: kabsch_rotation_weighted(&from, &to, &w).ok()?,
        })
    });
    let unmeasured = (0..group_rot.len())
        .filter(|g| *g != root)
        .map(|g| PairAccum {
            a: root,
            b: g,
            weight: 0,
            rot_a_to_b: group_rot[g].transpose() * group_rot[root],
        });
    let edges: Vec<PairAccum> = measured.chain(unmeasured).collect();
    // Parents come before their children.
    for (parent, child, parent_to_child) in max_spanning_tree(group_rot.len(), root, &edges) {
        group_rot[child] = group_rot[parent] * parent_to_child.transpose();
    }
    Ok(())
}

/// Which pinned images take part in the solve. One without points (excluded
/// photos are pinned too) comes back wherever it started and says nothing
/// about the frame.
fn pinned_images_with_points(obs: &obs_schema::ObservationsV2) -> Vec<bool> {
    let mut pinned = vec![false; obs.initial_cameras.len()];
    for o in obs.observations.iter().filter(|o| o.enabled) {
        if let Some(pinned) = pinned.get_mut(o.image_idx as usize) {
            *pinned = obs.optimize.fixed_images.contains(&o.image_idx);
        }
    }
    pinned
}

/// Take over a solve's rotations for every image not in `keep`. The solve has
/// its own world frame (root image at the identity), so it is first turned
/// onto the pinned poses; returns that rotation when there are any.
pub(super) fn adopt_rotations_around_pinned(
    obs: &obs_schema::ObservationsV2,
    current: &mut [Matrix3<f64>],
    solved: &[Matrix3<f64>],
    keep: &[bool],
) -> Option<Matrix3<f64>> {
    let onto = rotation_between_frames(
        (solved
            .iter()
            .zip(current.iter())
            .zip(pinned_images_with_points(obs)))
        .filter(|(_, pinned)| *pinned)
        .map(|((solved, current), _)| (*solved, *current)),
    );
    for ((current, solved), keep) in current.iter_mut().zip(solved).zip(keep) {
        if !keep {
            *current = onto.map_or(*solved, |g| g * solved);
        }
    }
    onto
}
