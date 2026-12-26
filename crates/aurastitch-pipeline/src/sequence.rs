use std::collections::{BTreeMap, BTreeSet};

use aurastitch_core::{observations::schema::ObservationsV2, types::BundleResultV2};

fn normalize_pair(a: u32, b: u32) -> (u32, u32) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

/// Build a deterministic set of connected image pairs from observation tracks.
///
/// A pair (i, j) is considered connected if at least one track has observations in both images.
pub fn connected_pairs_from_observations(obs: &ObservationsV2) -> BTreeSet<(u32, u32)> {
    let mut by_track: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for o in &obs.observations {
        if !o.enabled {
            continue;
        }
        by_track.entry(o.point_idx).or_default().push(o.image_idx);
    }

    let mut pairs: BTreeSet<(u32, u32)> = BTreeSet::new();
    for (_tid, mut imgs) in by_track {
        imgs.sort();
        imgs.dedup();
        if imgs.len() < 2 {
            continue;
        }
        for i in 0..imgs.len() {
            for j in (i + 1)..imgs.len() {
                let (a, b) = normalize_pair(imgs[i], imgs[j]);
                if a != b {
                    pairs.insert((a, b));
                }
            }
        }
    }
    pairs
}

fn rotation_delta_deg(r_ref: &[[f64; 3]; 3], r_cur: &[[f64; 3]; 3]) -> f64 {
    // Angle of relative rotation: R = R_ref^T * R_cur
    let mut trace = 0.0;
    for i in 0..3 {
        for k in 0..3 {
            trace += r_ref[k][i] * r_cur[k][i];
        }
    }
    let cos = ((trace - 1.0) * 0.5).clamp(-1.0, 1.0);
    let ang = cos.acos();
    ang * (180.0 / std::f64::consts::PI)
}

fn translation_delta(a: Option<[f64; 3]>, b: Option<[f64; 3]>) -> Option<f64> {
    let (a, b) = (a?, b?);
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    Some((dx * dx + dy * dy + dz * dz).sqrt())
}

pub fn compute_sequence_drift_report(
    reference_lock: &aurastitch_project::SequenceAlignmentLockV1,
    current_obs: &ObservationsV2,
    current_ba: &BundleResultV2,
    created_at: Option<String>,
) -> anyhow::Result<aurastitch_metrics::SequenceDriftReportV1> {
    if reference_lock.version != 1 {
        anyhow::bail!(
            "unsupported sequence alignment lock version {}",
            reference_lock.version
        );
    }
    if !reference_lock.cameras.is_empty()
        && reference_lock.cameras.len() != current_ba.cameras.len()
    {
        anyhow::bail!(
            "sequence drift: reference camera count mismatch: ref={} cur={}",
            reference_lock.cameras.len(),
            current_ba.cameras.len()
        );
    }

    let current_pairs = connected_pairs_from_observations(current_obs);

    let mut ref_pairs: BTreeSet<(u32, u32)> = BTreeSet::new();
    for &(a, b) in &reference_lock.connected_pairs {
        let (a, b) = normalize_pair(a, b);
        if a != b {
            ref_pairs.insert((a, b));
        }
    }

    let missing: Vec<(u32, u32)> = ref_pairs.difference(&current_pairs).copied().collect();
    let new_pairs: Vec<(u32, u32)> = current_pairs.difference(&ref_pairs).copied().collect();
    const SAMPLE_CAP: usize = 64;

    let mut pose_deltas: Vec<aurastitch_metrics::SequencePoseDeltaV1> = Vec::new();
    let mut max_rot: f64 = 0.0;
    let mut max_trans: Option<f64> = None;
    for (i, cur) in current_ba.cameras.iter().enumerate() {
        let Some(seed) = reference_lock.cameras.get(i) else {
            continue;
        };
        let rot = rotation_delta_deg(&seed.rotation, &cur.rotation);
        max_rot = max_rot.max(rot);
        let trans = translation_delta(seed.translation, cur.translation);
        if let Some(v) = trans {
            max_trans = Some(max_trans.unwrap_or(0.0).max(v));
        }
        pose_deltas.push(aurastitch_metrics::SequencePoseDeltaV1 {
            image_idx: i as u32,
            rotation_angle_deg: rot,
            translation_delta: trans,
        });
    }
    pose_deltas.sort_by_key(|a| a.image_idx);

    let ref_mean = reference_lock.reference_mean_reprojection_error_px;
    let delta_mean = ref_mean.map(|r| current_ba.mean_reprojection_error - r);

    Ok(aurastitch_metrics::SequenceDriftReportV1 {
        version: 1,
        created_at,
        num_images: current_ba.cameras.len() as u32,
        mean_reprojection_error_px: current_ba.mean_reprojection_error,
        reference_mean_reprojection_error_px: ref_mean,
        delta_mean_reprojection_error_px: delta_mean,
        converged: current_ba.converged,
        iterations: current_ba.iterations,
        pose_deltas,
        max_rotation_angle_deg: max_rot,
        max_translation_delta: max_trans,
        pairs: aurastitch_metrics::SequencePairsDeltaV1 {
            reference_pairs: ref_pairs.len() as u32,
            current_pairs: current_pairs.len() as u32,
            missing_pairs: missing.len() as u32,
            new_pairs: new_pairs.len() as u32,
            missing_pairs_sample: missing.into_iter().take(SAMPLE_CAP).collect(),
            new_pairs_sample: new_pairs.into_iter().take(SAMPLE_CAP).collect(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_rot() -> [[f64; 3]; 3] {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    }

    fn rot_z_90() -> [[f64; 3]; 3] {
        // 90deg around Z
        [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]
    }

    fn cam_with_rot(r: [[f64; 3]; 3]) -> aurastitch_core::types::CameraPose {
        aurastitch_core::types::CameraPose {
            rotation: r,
            focal_length_px: 1000.0,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    #[test]
    fn connected_pairs_from_observations_is_deterministic() {
        let obs = ObservationsV2 {
            version: 2,
            observations: vec![
                // track 0: (0,1)
                aurastitch_core::observations::schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 1.0,
                    y_px: 2.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                aurastitch_core::observations::schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 3.0,
                    y_px: 4.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                // track 1: (0,1,2)
                aurastitch_core::observations::schema::ObservationV1 {
                    image_idx: 2,
                    point_idx: 1,
                    x_px: 1.0,
                    y_px: 2.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                aurastitch_core::observations::schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 1,
                    x_px: 3.0,
                    y_px: 4.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                aurastitch_core::observations::schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 1,
                    x_px: 5.0,
                    y_px: 6.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(10, 10), (10, 10), (10, 10)],
            initial_cameras: vec![
                cam_with_rot(identity_rot()),
                cam_with_rot(identity_rot()),
                cam_with_rot(identity_rot()),
            ],
            lens_groups: Vec::new(),
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string(), "lg0".to_string()],
            optimize: Default::default(),
            viewpoint_images: Vec::new(),
            rig: None,
        };

        let pairs = connected_pairs_from_observations(&obs);
        let v: Vec<(u32, u32)> = pairs.into_iter().collect();
        assert_eq!(v, vec![(0, 1), (0, 2), (1, 2)]);
    }

    #[test]
    fn drift_report_computes_pose_and_pair_deltas() {
        let reference = aurastitch_project::SequenceAlignmentLockV1 {
            version: 1,
            created_at: Some("2026-03-01T00:00:00Z".to_string()),
            cameras: vec![
                aurastitch_project::SequenceCameraSeedV1 {
                    rotation: identity_rot(),
                    translation: None,
                    focal_length_px: None,
                    lens: None,
                    ca: None,
                },
                aurastitch_project::SequenceCameraSeedV1 {
                    rotation: identity_rot(),
                    translation: None,
                    focal_length_px: None,
                    lens: None,
                    ca: None,
                },
            ],
            connected_pairs: vec![(0, 1)],
            reference_mean_reprojection_error_px: Some(1.0),
        };

        let obs = ObservationsV2 {
            version: 2,
            observations: vec![
                aurastitch_core::observations::schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 1.0,
                    y_px: 2.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                aurastitch_core::observations::schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 3.0,
                    y_px: 4.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(10, 10), (10, 10)],
            initial_cameras: vec![cam_with_rot(identity_rot()), cam_with_rot(identity_rot())],
            lens_groups: Vec::new(),
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: Default::default(),
            viewpoint_images: Vec::new(),
            rig: None,
        };

        let ba = BundleResultV2 {
            version: 2,
            cameras: vec![cam_with_rot(identity_rot()), cam_with_rot(rot_z_90())],
            lens_groups: Vec::new(),
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            mean_reprojection_error: 1.25,
            median_reprojection_error: 1.25,
            iterations: 10,
            converged: true,
            warnings: Vec::new(),
        };

        let rep = compute_sequence_drift_report(&reference, &obs, &ba, None).unwrap();
        assert_eq!(rep.num_images, 2);
        assert!((rep.max_rotation_angle_deg - 90.0).abs() < 1e-6);
        assert_eq!(rep.reference_mean_reprojection_error_px, Some(1.0));
        assert_eq!(rep.delta_mean_reprojection_error_px, Some(0.25));
        assert_eq!(rep.pairs.reference_pairs, 1);
        assert_eq!(rep.pairs.current_pairs, 1);
        assert_eq!(rep.pairs.missing_pairs, 0);
        assert_eq!(rep.pairs.new_pairs, 0);
    }
}
