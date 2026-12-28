//! Observations, bundle adjustment, levelling and the persisted camera
//! solution (ADR-0001..0005).

use super::*;

pub(crate) fn image_id_map_from_project(
    project: &aurastitch_project::AuraProjectV1,
) -> BTreeMap<String, u32> {
    let mut out = BTreeMap::new();
    for img in &project.images {
        out.insert(img.image.path.display().to_string(), img.id);
        if let Some(name) = img.image.path.file_name().and_then(|s| s.to_str()) {
            out.insert(name.to_string(), img.id);
        }
    }
    out
}

/// Per-image optimize exclusions hold those images'
/// poses fixed in the solve by joining them into the BA fixed set.
/// Unset (`None`) optimizes every image — the historical behavior, so
/// projects that never touch the Optimizer panel solve identically.
pub(crate) fn apply_excluded_images_to_optimize(
    optimize: &mut aurastitch_project::ProjectOptimizeV1,
) {
    if let Some(excluded) = optimize.excluded_images.as_ref() {
        optimize.fixed_images.extend(excluded.iter().copied());
        optimize.fixed_images.sort_unstable();
        optimize.fixed_images.dedup();
    }
}

pub(crate) fn rig_constraints_from_project(
    project: &aurastitch_project::AuraProjectV1,
) -> anyhow::Result<Option<aurastitch_core::observations::schema::RigConstraintsV1>> {
    let Some(r) = project.rig.as_ref() else {
        return Ok(None);
    };
    r.validate_basic(project.images.len())?;

    let mut slot_index_by_id: BTreeMap<String, u32> = BTreeMap::new();
    let mut slots = Vec::with_capacity(r.slots.len());
    for (i, s) in r.slots.iter().enumerate() {
        slot_index_by_id.insert(s.id.clone(), i as u32);
        slots.push(aurastitch_core::observations::schema::RigSlotConstraintV1 {
            id: s.id.clone(),
            rotation_rig_from_cam: s.rotation_rig_from_cam,
            translation_rig: s.translation_rig,
            lock_rotation: s.lock_rotation,
            lock_translation: s.lock_translation,
        });
    }

    // Stereo workflow: override the left/right slot translation to match the configured
    // baseline, so BA + render use a consistent eye separation.
    if let Some(st) = project.stereo.as_ref().filter(|s| s.enabled) {
        let b = st.baseline_m as f64;
        if b.is_finite() && b > 0.0 {
            for slot in &mut slots {
                if slot.id == st.left_slot_id {
                    slot.translation_rig = Some([-0.5 * b, 0.0, 0.0]);
                    slot.lock_rotation = true;
                    slot.lock_translation = true;
                } else if slot.id == st.right_slot_id {
                    slot.translation_rig = Some([0.5 * b, 0.0, 0.0]);
                    slot.lock_rotation = true;
                    slot.lock_translation = true;
                }
            }
        }
    }

    let mut instances = Vec::with_capacity(r.instances.len());
    for inst in &r.instances {
        instances.push(inst.id.clone());
    }

    let n_images = project.images.len();
    let mut image_instance: Vec<Option<u32>> = vec![None; n_images];
    let mut image_slot: Vec<Option<u32>> = vec![None; n_images];
    let mut used = std::collections::BTreeMap::<u32, (String, String)>::new();

    for (inst_idx, inst) in r.instances.iter().enumerate() {
        for (slot_id, &img_id) in &inst.slots {
            let Some(&slot_idx) = slot_index_by_id.get(slot_id) else {
                anyhow::bail!(
                    "rig instance '{}' references unknown slot_id '{}'",
                    inst.id,
                    slot_id
                );
            };
            if (img_id as usize) >= n_images {
                anyhow::bail!(
                    "rig instance '{}' slot '{}' references out-of-range image id {}",
                    inst.id,
                    slot_id,
                    img_id
                );
            }
            if let Some((prev_inst, prev_slot)) = used.get(&img_id).cloned() {
                anyhow::bail!(
                    "rig assigns image id {} more than once ({}:{}, {}:{})",
                    img_id,
                    prev_inst,
                    prev_slot,
                    inst.id,
                    slot_id
                );
            }
            used.insert(img_id, (inst.id.clone(), slot_id.clone()));
            image_instance[img_id as usize] = Some(inst_idx as u32);
            image_slot[img_id as usize] = Some(slot_idx);
        }
    }

    Ok(Some(
        aurastitch_core::observations::schema::RigConstraintsV1 {
            version: 1,
            slots,
            instances,
            image_instance,
            image_slot,
        },
    ))
}

/// Mosaic RANSAC config for [`collect_planar_correspondences`] output.
pub(crate) fn planar_mosaic_ransac_config(
    model: aurastitch_core::types::PlanarTransformModel,
    used_manual: bool,
) -> aurastitch_core::mosaic::PlanarRansacConfigV1 {
    let mut ransac = aurastitch_core::mosaic::PlanarRansacConfigV1::default();
    if used_manual {
        // Manual points are trusted and may be as few as the model minimum;
        // auto-detected points use the shared auto floor.
        ransac.min_inliers = match model {
            aurastitch_core::types::PlanarTransformModel::Affine => 3,
            aurastitch_core::types::PlanarTransformModel::Homography => 4,
        };
    } else {
        ransac.min_inliers = PLANAR_AUTO_MATCH_MIN_INLIERS;
    }
    ransac
}

/// Control points keyed by `(image_i, image_j)` with pixel-space point pairs.
pub(crate) type ControlPointsByPair = BTreeMap<(u32, u32), Vec<([f64; 2], [f64; 2])>>;

pub(crate) fn collect_planar_correspondences(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    masks: &BTreeMap<u32, MaskImage>,
) -> anyhow::Result<(Vec<aurastitch_core::mosaic::PairCorrespondencesV1>, bool)> {
    // Prefer manual control points if present.
    if let Some(cps) = project.control_points.as_ref() {
        if cps.validate_basic().is_ok() {
            let id_map = image_id_map_from_project(project);
            let mut by_pair = ControlPointsByPair::new();
            match cps {
                aurastitch_core::control_points::ControlPoints::V1(v1) => {
                    for cp in &v1.points {
                        if cp.enabled.unwrap_or(true) {
                            by_pair
                                .entry((cp.image_i, cp.image_j))
                                .or_default()
                                .push((cp.point_i, cp.point_j));
                        }
                    }
                }
                aurastitch_core::control_points::ControlPoints::V2(v2) => {
                    let mut idx_by_id: BTreeMap<&str, usize> = BTreeMap::new();
                    for (idx, p) in v2.points.iter().enumerate() {
                        idx_by_id.insert(p.id.as_str(), idx);
                    }
                    for p in &v2.points {
                        let Some(linked) = p.linked_to.as_deref() else {
                            continue;
                        };
                        let Some(&jdx) = idx_by_id.get(linked) else {
                            continue;
                        };
                        if !p.enabled.unwrap_or(true) {
                            continue;
                        }
                        let q = &v2.points[jdx];
                        if !q.enabled.unwrap_or(true) {
                            continue;
                        }
                        let Some(i_id) = p.image.resolve_index(Some(&id_map)) else {
                            continue;
                        };
                        let Some(j_id) = q.image.resolve_index(Some(&id_map)) else {
                            continue;
                        };
                        // Dedup: only accept one direction (id ordering) to avoid double-counting.
                        if p.id.as_str() > q.id.as_str() {
                            continue;
                        }
                        by_pair
                            .entry((i_id, j_id))
                            .or_default()
                            .push(([p.x, p.y], [q.x, q.y]));
                    }
                }
            }
            let pairs: Vec<aurastitch_core::mosaic::PairCorrespondencesV1> = by_pair
                .into_iter()
                .filter(|(_k, pts)| !pts.is_empty())
                .map(
                    |((i, j), pts)| aurastitch_core::mosaic::PairCorrespondencesV1 {
                        i,
                        j,
                        points: pts,
                    },
                )
                .collect();
            if !pairs.is_empty() {
                return Ok((pairs, true));
            }
        }
    }

    fn sensitivity_from_project(
        p: &aurastitch_project::AuraProjectV1,
    ) -> aurastitch_core::alignment::MatchingSensitivityPreset {
        match p
            .control_point_assistant
            .sensitivity_preset
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "dark_low_texture" | "dark" | "night" => {
                aurastitch_core::alignment::MatchingSensitivityPreset::DarkLowTexture
            }
            _ => aurastitch_core::alignment::MatchingSensitivityPreset::Default,
        }
    }
    // Auto-detect correspondences using the deterministic alignment pipeline.
    // The default/accurate presets pin FeatureDetector::Akaze, which is a
    // deterministic grid fixture — so use the same pure-Rust ORB override as
    // the panorama alignment path.
    let mut cfg = aurastitch_core::alignment::AlignmentPipelineConfig::default();
    cfg.feature_config.detector = aurastitch_core::alignment::FeatureDetector::OrbRust;
    cfg.ransac_config.model_type = match project.planar.transform_model {
        aurastitch_core::types::PlanarTransformModel::Affine => {
            aurastitch_core::alignment::matching::GeometricModel::Affine
        }
        aurastitch_core::types::PlanarTransformModel::Homography => {
            aurastitch_core::alignment::matching::GeometricModel::Homography
        }
    };
    // The planar solver re-verifies geometry with its own RANSAC under the
    // SAME model (see PLANAR_AUTO_MATCH_MIN_INLIERS below), so the matcher's
    // "accurate" floor (15 inliers at a 0.4 ratio) over-filters: pairs with
    // 8-14 inliers are rejected outright and the solver starves on
    // "insufficient correspondences". 8 geometrically verified inliers is a
    // sound floor here; the mosaic RANSAC below applies the same floor to
    // the emitted control points. The 0.4 inlier RATIO is likewise wrong for
    // cropped/scan pairs whose borders cannot match — the solver's RANSAC
    // does the final filtering.
    cfg.ransac_config.min_inliers = PLANAR_AUTO_MATCH_MIN_INLIERS;
    cfg.ransac_config.min_inlier_ratio = 0.1;
    cfg.sensitivity_preset = sensitivity_from_project(project);
    cfg.assistant.missing_pairs_cap = project.control_point_assistant.missing_pairs_cap.max(1);
    cfg.cp_exclusion.exclude_from_mask_red = project.control_point_assistant.exclude_from_mask_red;
    cfg.cp_exclusion.mask_red_threshold = project.control_point_assistant.mask_red_threshold;
    cfg.metadata_placement = aurastitch_project::build_alignment_metadata_placement_config(project);
    cfg.generate_debug_artifacts = false;

    let mut rects: BTreeMap<u32, Vec<aurastitch_core::alignment::features::ExclusionRect>> =
        BTreeMap::new();
    for (&id, rs) in &project.control_point_assistant.exclusion_rects {
        rects.insert(
            id,
            rs.iter()
                .map(|r| aurastitch_core::alignment::features::ExclusionRect {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                })
                .collect(),
        );
    }
    let pipe = aurastitch_core::alignment::AlignmentPipeline::new(cfg);
    let res = pipe.align_images_with_masks(images, None, Some(masks), Some(&rects))?;
    let mut by_pair = ControlPointsByPair::new();
    for cp in &res.control_points {
        by_pair.entry((cp.image_i, cp.image_j)).or_default().push((
            [cp.x_i as f64, cp.y_i as f64],
            [cp.x_j as f64, cp.y_j as f64],
        ));
    }
    let pairs: Vec<aurastitch_core::mosaic::PairCorrespondencesV1> = by_pair
        .into_iter()
        .filter(|(_k, pts)| !pts.is_empty())
        .map(|((i, j), pts)| aurastitch_core::mosaic::PairCorrespondencesV1 { i, j, points: pts })
        .collect();
    Ok((pairs, false))
}

/// Rotation-only global camera estimate for panorama stitching.
///
/// Converts `ObservationsV2` to the track-based schema-V1 form and runs the
/// closed-form Kabsch rotation-averaging solver (`solve_observations_tracks_v1`)
/// wrapped in a focal sweep. The V2 iterative solver starts from the pipeline's
/// identity initial cameras and fails to recover on real rotation panoramas
/// (243px on the canonical boat benchmark); this init-free approach reaches
/// ~1-4px. Translation-only cases (stereo/viewpoint/rig) are routed to V2 by
/// the caller -- this function must not be used when translations are needed.
/// See DECISIONS.md ADR-0003.
/// Run the closed-form V1 Kabsch rotation-averaging solve at the observations'
/// current focal and return a copy of `obs` whose `initial_cameras` rotations
/// are replaced by the Kabsch solution (focal/translations preserved). Returns
/// `None` when the V1 solve fails (e.g. empty/degenerate observations), in
/// which case callers should fall back to the unmodified observations.
pub(crate) fn seed_rotations_from_kabsch(
    obs: &aurastitch_core::observations::schema::ObservationsV2,
) -> Option<aurastitch_core::observations::schema::ObservationsV2> {
    let schema_v1 = aurastitch_core::observations::schema::ObservationsV1 {
        version: 1,
        observations: obs.observations.clone(),
        image_sizes: obs.image_sizes.clone(),
        initial_cameras: obs.initial_cameras.clone(),
    };
    let solved = aurastitch_core::ba::solve_observations_tracks_v1(
        &schema_v1,
        aurastitch_core::ba::BaOptions { root: 0 },
    )
    .ok()?;
    if solved.cameras.len() != obs.initial_cameras.len() {
        return None;
    }
    // A kept prefix carries solved poses, so it stays and the others are
    // seeded around it. Other pinned images (excluded photos) may never have
    // been solved: they take the seed like the rest.
    let prefix = Pipeline::fixed_images_exact_prefix_len(
        &obs.optimize.fixed_images,
        obs.image_sizes.len().min(obs.initial_cameras.len()),
    );
    let mut cameras = solved.cameras;
    aurastitch_core::ba::anchor_to_fixed_prefix(
        &mut cameras,
        &obs.initial_cameras,
        prefix.unwrap_or(0),
    );
    let mut seeded = obs.clone();
    for (cam, solved_cam) in seeded.initial_cameras.iter_mut().zip(cameras.iter()) {
        cam.rotation = solved_cam.rotation;
    }
    Some(seeded)
}

/// Whether a persisted project camera solution covers the project the same way
/// the observation-graph seeding does: version 2 (solver world is y-up,
/// ADR-0011) with one pose per current image id. When this holds, the graph's
/// initial cameras ARE the persisted poses — explicit, previously-solved
/// geometry — so the render gate lets the project render even with zero
/// observations (the BA stage re-validates staleness/lens consistency via
/// [`project_camera_solution_result`] and re-solves when it vetoes).
///
/// This intentionally covers the one-shot rig prior (`align:oneshot_rig_prior`,
/// ADR-0032) too: every condition of
/// [`persisted_oneshot_rig_prior_reused`] is a subset of this check.
pub(crate) fn persisted_solution_covers_project(
    project: &aurastitch_project::AuraProjectV1,
) -> bool {
    let Some(solution) = project.camera_solution.as_ref() else {
        return false;
    };
    if solution.version != 2 || solution.poses.len() != project.images.len() {
        return false;
    }
    project
        .images
        .iter()
        .all(|img| solution.poses.contains_key(&img.id))
}

/// Whether the sequence alignment lock stamps an explicit camera pose
/// onto every image being solved. Mirrors
/// [`Pipeline::apply_sequence_alignment_lock_to_initial_cameras`]: version 1
/// and exactly one seed per image (an empty seed list provides nothing).
pub(crate) fn sequence_lock_covers_all_images(
    project: &aurastitch_project::AuraProjectV1,
    n_images: usize,
) -> bool {
    let Some(seq) = project.sequence.as_ref() else {
        return false;
    };
    if !seq.enabled {
        return false;
    }
    let Some(lock) = seq.alignment_lock.as_ref() else {
        return false;
    };
    lock.version == 1 && !lock.cameras.is_empty() && lock.cameras.len() == n_images
}

/// Whether metadata placement ("roughly positioned") supplies a
/// usable per-image pose prior for EVERY enabled image: deliberate per-image
/// camera geometry from capture metadata (drone/gimbal yaw/pitch/roll), not a
/// failed feature solve. A prior without any usable axis yields an identity
/// rotation and does not count. Partial coverage does not count: mixing prior
/// poses with identity-pinned images is exactly the broken render this gate
/// exists to prevent.
pub(crate) fn metadata_priors_cover_all_enabled_images(
    project: &aurastitch_project::AuraProjectV1,
) -> bool {
    if !project.metadata_placement.enabled {
        return false;
    }
    let enabled: Vec<&aurastitch_project::ProjectImageV1> =
        project.images.iter().filter(|img| img.enabled).collect();
    if enabled.is_empty() {
        return false;
    }
    enabled.iter().all(|img| {
        project
            .metadata_placement
            .images
            .get(&img.id)
            .filter(|entry| entry.enabled)
            .and_then(|entry| entry.prior.as_ref())
            .is_some_and(|prior| {
                prior.yaw_deg.is_some() || prior.pitch_deg.is_some() || prior.roll_deg.is_some()
            })
    })
}

/// Explicit cross-component geometry from a multi-camera rig: within one rig
/// instance, every slot whose rotation is LOCKED shares the instance's anchor
/// rotation through the slot's fixed `rotation_rig_from_cam` (the same
/// grouping the Kabsch rotation solver applies, `ba/v2_pose.rs` rig rotation groups).
/// Those images are therefore explicitly related even when no control point
/// links their components — a stereo rig with only per-eye control points is
/// the canonical case.
pub(crate) fn rig_locked_instance_edges(
    project: &aurastitch_project::AuraProjectV1,
) -> Vec<Vec<usize>> {
    let Some(rig) = project.rig.as_ref() else {
        return Vec::new();
    };
    let locked_slot_ids: std::collections::BTreeSet<&str> = rig
        .slots
        .iter()
        .filter(|s| s.lock_rotation)
        .map(|s| s.id.as_str())
        .collect();
    rig.instances
        .iter()
        .map(|inst| {
            let mut imgs: Vec<usize> = inst
                .slots
                .iter()
                .filter(|(slot_id, _)| locked_slot_ids.contains(slot_id.as_str()))
                .map(|(_slot_id, &img)| img as usize)
                .filter(|&i| i < project.images.len())
                .collect();
            imgs.sort_unstable();
            imgs.dedup();
            imgs
        })
        .filter(|imgs| imgs.len() >= 2)
        .collect()
}

/// Connected components over the ENABLED observations of `tracks`, restricted
/// to image indices `0..n_images`, plus the rig's locked-instance edges
/// (explicit relative geometry). Tracks that would be dropped by
/// [`aurastitch_core::observations::build_observations_graph`]'s validation do
/// not contribute (mirroring what the solver will actually see). Returns the
/// component id per image (`images_with_no_observations` are singletons) so
/// the gate can name the stranded images.
pub(crate) fn track_connectivity_components(
    tracks: &[Vec<aurastitch_core::observations::Observation2D>],
    n_images: usize,
    extra_edges: &[Vec<usize>],
) -> Vec<usize> {
    let mut parent: Vec<usize> = (0..n_images).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let mut union_pair = |a: usize, b: usize| {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        if ra != rb {
            parent[ra] = rb;
        }
    };
    for track in tracks {
        if aurastitch_core::observations::validate_track_candidate(track).is_err() {
            continue;
        }
        let mut images: Vec<usize> = track
            .iter()
            .filter(|o| o.enabled)
            .map(|o| o.image_idx as usize)
            .filter(|&i| i < n_images)
            .collect();
        images.sort_unstable();
        images.dedup();
        for pair in images.windows(2) {
            union_pair(pair[0], pair[1]);
        }
    }
    for group in extra_edges {
        for pair in group.windows(2) {
            union_pair(pair[0], pair[1]);
        }
    }
    (0..n_images).map(|i| find(&mut parent, i)).collect()
}

/// The render gate: distinguish EXPLICIT intentional geometry from a
/// FAILED automatic alignment attempt. Rendering a multi-image panorama with
/// no usable correspondence geometry would stack every image at the identity
/// rotation — rejected with an actionable diagnostic covering preview, final
/// render and export (all entry points funnel through
/// [`Pipeline::compute_observations_graph`]).
///
/// Rendering proceeds when ANY explicit geometry source is present:
/// - a persisted camera solution covering every image (version 2), which
///   includes the one-shot rig prior (`persisted_oneshot_rig_prior_reused`);
/// - a sequence alignment lock seeding every image;
/// - metadata-placement pose priors covering every enabled image;
/// - connected control points / alignment tracks linking every ENABLED image
///   (manual or auto-aligned) — the normal solved path;
/// - or the degenerate-but-legitimate cases: fewer than two ENABLED images, or
///   a planar-mosaic project (its geometry does not come from rotation BA).
///
/// Images disabled in the project are exempt: callers normalize projects to
/// enabled-only before rendering (`project_enabled_only`), and a disabled
/// image must not be able to fail an otherwise-solvable render.
///
/// The final-quality fixture contracts render through explicit cameras passed
/// directly to `final_render_quality` and never enter this gate (ADR-0004).
pub(crate) fn check_failed_auto_align_render(
    project: &aurastitch_project::AuraProjectV1,
    n_images: usize,
    tracks: &[Vec<aurastitch_core::observations::Observation2D>],
    auto_align_failure_detail: Option<&str>,
) -> anyhow::Result<()> {
    // Degenerate-but-legitimate renders.
    if n_images < 2 || project.stitch_mode != aurastitch_core::types::StitchMode::Panorama {
        return Ok(());
    }
    // Disabled images are exempt from the connectivity requirement (callers
    // normalize to enabled-only before rendering).
    let required: Vec<usize> = (0..n_images)
        .filter(|&i| project.images.get(i).map(|img| img.enabled).unwrap_or(true))
        .collect();
    if required.len() < 2 {
        return Ok(());
    }
    // Explicit geometry sources can carry the render without a connected
    // correspondence graph.
    if persisted_solution_covers_project(project)
        || sequence_lock_covers_all_images(project, n_images)
        || metadata_priors_cover_all_enabled_images(project)
    {
        return Ok(());
    }

    // Connected correspondence geometry links every required image? Rig
    // instances with locked slot rotations contribute explicit cross-component
    // edges (the solver groups them onto one anchor rotation).
    let rig_edges = rig_locked_instance_edges(project);
    let components = track_connectivity_components(tracks, n_images, &rig_edges);
    let mut distinct: Vec<usize> = required.iter().map(|&i| components[i]).collect();
    distinct.sort_unstable();
    distinct.dedup();
    if distinct.len() <= 1 {
        return Ok(());
    }

    // Rejected: name the stranded images and every viable remedy. The anchor
    // group is the largest; ties anchor on the lowest image indices (a
    // two-image failure names image 1 as the unlinked one).
    let largest = distinct
        .iter()
        .copied()
        .max_by_key(|c| {
            (
                required.iter().filter(|&&i| components[i] == *c).count(),
                std::cmp::Reverse(*c),
            )
        })
        .expect("distinct is non-empty here");
    let stranded: Vec<u32> = required
        .iter()
        .filter(|&&i| components[i] != largest)
        .map(|&i| i as u32)
        .collect();
    let attempted = auto_align_failure_detail
        .map(|d| format!("Automatic alignment was attempted and failed: {d}."))
        .unwrap_or_else(|| {
            "The project's control points do not link every image into one connected \
             graph (no automatic alignment ran because control points were present)."
                .to_string()
        });
    anyhow::bail!(
        "render refused: failed automatic alignment would produce an identity panorama.\n\
         {attempted}\n\
         The verified correspondence graph has {} disconnected group(s) over {} image(s); \
         image index(es) [{stranded_comma}] have no geometry linking them to the rest, so bundle \
         adjustment would pin them at the identity rotation and the output would NOT be a true \
         panorama.\n\
         To proceed, any one of:\n\
           - re-run automatic alignment on images with real overlap (e.g. `aurastitch align`) so \
         a connected solve and a reusable camera solution are persisted;\n\
           - add manual control points connecting every image;\n\
           - provide per-image placement priors (metadata placement) covering every image;\n\
           - render a project that already carries an explicit camera solution (including a \
         dual-fisheye one-shot rig prior) or a sequence alignment lock;\n\
           - remove or disable the unrelated image(s) [{stranded_comma}].",
        distinct.len(),
        required.len(),
        stranded_comma = stranded
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(", "),
    )
}

/// The generic in-pipeline auto-align fallback is consulted whenever this
/// returns `false`, so every condition here must be a strict subset of the
/// BA-stage reuse check's vetoes. The reuse check's lens-model-consistency
/// condition (non-pinhole lens group + non-fisheye pose) cannot reject a rig
/// solve — every rig-solve pose carries its fisheye lens by construction —
/// and is asserted here rather than assumed. Conditions the reuse check can
/// only LOOSEN (the sequence lock clearing `fixed_images`) are treated as
/// vetoes here: the short-circuit must be conservative, never optimistic.
///
/// Scope rationale (ADR-0032): the dual-fisheye `align` persists zero control
/// points, so oneshot projects are the only projects that routinely reach the
/// empty-tracks branch with a fresh persisted solution; for every other
/// provenance (or any workflow that explicitly re-solves) the auto-align
/// fallback keeps running exactly as before.
pub(crate) fn persisted_oneshot_rig_prior_reused(
    project: &aurastitch_project::AuraProjectV1,
) -> bool {
    let Some(solution) = project.camera_solution.as_ref() else {
        return false;
    };
    // Provenance scope: only the one-shot rig solve.
    if solution.solver != "align:oneshot_rig_prior" {
        return false;
    }
    // Version 2 = solver world is y-up (ADR-0011); v1 solutions are stale.
    if solution.version != 2 {
        return false;
    }
    // Coverage: one pose per current image id.
    if solution.poses.len() != project.images.len()
        || !project
            .images
            .iter()
            .all(|img| solution.poses.contains_key(&img.id))
    {
        return false;
    }
    // Staleness: control points or image content changed since the solve.
    if aurastitch_project::camera_solution_inputs_hash(project) != solution.inputs_hash {
        return false;
    }
    let optimize = project.optimize.clone().unwrap_or_default();
    // Explicit re-solve workflows veto the reuse at the BA stage.
    if matches!(
        optimize.self_calib.as_str(),
        "focal" | "focal+dist" | "full"
    ) {
        return false;
    }
    // `apply_excluded_images_to_optimize` folds these into `fixed_images`, and
    // any fixed image vetoes the reuse.
    if !optimize.fixed_images.is_empty()
        || optimize
            .excluded_images
            .as_ref()
            .is_some_and(|excluded| !excluded.is_empty())
    {
        return false;
    }
    // Workflows that need camera translations veto the reuse (obs.rig /
    // obs.viewpoint_images).
    if project.rig.is_some()
        || project.images.iter().any(|img| img.viewpoint_correction)
        || project.stereo.as_ref().is_some_and(|s| s.enabled)
    {
        return false;
    }
    solution.poses.values().all(|pose| {
        pose.lens
            .as_ref()
            .is_some_and(|p| p.kind == aurastitch_core::lens::LensModelKind::FisheyeEquidistant)
    })
}

/// Pose-preservation holds shared by the metadata auto-level pass and the
/// level-second-pass: (needs_translations, keep_existing_prefix). Translation
/// workflows (rigs / viewpoint correction / stereo) and a fixed-image
/// keep-existing prefix pin their poses intentionally, so shared world-level
/// rotations must not be applied on top of them.
pub(crate) fn ba_pose_preservation_holds(
    obs: &aurastitch_core::observations::schema::ObservationsV2,
) -> (bool, bool) {
    let needs_translations =
        obs.rig.is_some() || !obs.viewpoint_images.is_empty() || obs.optimize.optimize_viewpoint;
    let keep_existing_prefix = Pipeline::fixed_images_exact_prefix_len(
        &obs.optimize.fixed_images,
        obs.image_sizes.len().min(obs.initial_cameras.len()),
    )
    .is_some();
    (needs_translations, keep_existing_prefix)
}

/// Level-in-second-pass (horizon from line constraints): when
/// `optimize.level_second_pass` is set, solve a single shared world rotation —
/// the horizon — from the horizontal/vertical line constraints
/// (`straighten_constraints`) only and bake it into the freshly solved poses.
///
/// Geometry-level post-pass on the solved poses: it applies to whichever
/// solver ran (V1 sweep or the V2 translation-capable path) and leaves the
/// solver's own reprojection metric untouched (all poses move together).
/// Skipped — with a run-report warning — when the constraints cannot
/// determine a horizon (none present, or degenerate/underdetermined),
/// mirroring the metadata auto-level policy (`level_fresh_solve`) for the
/// pose-preservation contracts: translation workflows (rigs / viewpoint
/// correction / stereo) and fixed-image keep-existing prefixes hold their
/// poses intentionally and a second leveling pass would double-rotate.
/// Fresh solves only: a persisted camera solution is echoed untouched
/// because enabling the flag changes the inputs hash, forcing the re-solve
/// that produced an already-leveled solution. Shared by the pipeline's own
/// fresh-solve path and the CLI `align` oneshot persist path (see
/// [`apply_level_second_pass_to_alignment`]).
pub fn apply_level_second_pass_stage(
    project: &aurastitch_project::AuraProjectV1,
    obs: &aurastitch_core::observations::schema::ObservationsV2,
    ba: &mut aurastitch_core::types::BundleResultV2,
) {
    if !project
        .optimize
        .as_ref()
        .is_some_and(|o| o.level_second_pass)
    {
        return;
    }
    let Some(constraints) = project.straighten_constraints.as_ref() else {
        ba.warnings.push(
            "level_second_pass is enabled but the project has no horizontal/vertical line constraints; nothing to level".to_string(),
        );
        return;
    };
    let (needs_translations, keep_existing_prefix) = ba_pose_preservation_holds(obs);
    if needs_translations || keep_existing_prefix {
        ba.warnings.push(
            "level_second_pass skipped for this solve: the translation workflow (viewpoint/rig/stereo) or a keep-existing prefix holds the poses intentionally; poses left as solved".to_string(),
        );
        return;
    }
    match aurastitch_core::ba::level_second_pass_plan_v2(obs, &ba.cameras, constraints) {
        Ok(plan) => {
            if plan.applied {
                aurastitch_core::ba::apply_level_second_pass(&mut ba.cameras, &plan);
                tracing::info!(
                    "level second pass: rotated world by {:.3}deg ({} horizontal + {} vertical line constraint(s))",
                    plan.mean_tilt_before_deg,
                    plan.horizontal_lines,
                    plan.vertical_lines
                );
            } else if plan.skipped_reason == Some("insufficient_constraints") {
                ba.warnings.push(format!(
                    "level_second_pass could not determine the horizon from {} horizontal + {} vertical line constraint(s) (insufficient or degenerate); poses left as solved",
                    plan.horizontal_lines, plan.vertical_lines
                ));
            }
            // "already_level" (and any future silent skip reasons) are
            // informational: the poses are already where the pass would
            // put them, so no warning is warranted.
        }
        Err(e) => ba.warnings.push(format!(
            "level_second_pass failed; poses left as solved: {e}"
        )),
    }
}

/// Apply the level-in-second-pass stage ([`apply_level_second_pass_stage`])
/// to a standalone CLI alignment solve (`align`/`stitch` oneshot persist
/// path). The CLI flow does not retain the pipeline observations schema, so
/// this builds the minimal stage input from the project plus the solve's own
/// outputs: the solved cameras are the bearing inputs (`image_sizes` /
/// `initial_cameras` — the constraint pixels were observed through them),
/// and the pose-preservation flags (`rig` / viewpoint / fixed-images) read
/// the same project fields the pipeline's own observations build uses.
///
/// Returns the (possibly leveled) cameras plus the stage's warnings — empty
/// when the flag is off (byte-identical default) or the pass was silent.
/// Errors propagate (an invalid rig must not silently lose its
/// pose-preservation contract).
pub fn apply_level_second_pass_to_alignment(
    project: &aurastitch_project::AuraProjectV1,
    image_sizes: Vec<(u32, u32)>,
    cameras: Vec<aurastitch_core::types::CameraPose>,
) -> anyhow::Result<(Vec<aurastitch_core::types::CameraPose>, Vec<String>)> {
    if !project
        .optimize
        .as_ref()
        .is_some_and(|o| o.level_second_pass)
    {
        return Ok((cameras, Vec::new()));
    }
    // Optimize configuration exactly as the pipeline's own observations build
    // derives it: per-image exclusions fold into fixed_images, then sequence
    // pose locks override (lock_poses clears fixed_images again) — both feed
    // the keep-existing pose-preservation check below.
    let mut optimize = project.optimize.clone().unwrap_or_default();
    apply_excluded_images_to_optimize(&mut optimize);
    Pipeline::apply_sequence_overrides_to_optimize(project, &mut optimize);

    let mut viewpoint_images: Vec<u32> = project
        .images
        .iter()
        .filter(|i| i.viewpoint_correction)
        .map(|i| i.id)
        .collect();
    // Stereo workflow: stereo sources participate in viewpoint
    // correction (same parity rule as `compute_observations_schema`) so the
    // pass cannot rotate stereo rig poses.
    if project.stereo.as_ref().is_some_and(|s| s.enabled) {
        if let Ok(pairs) = stereo_pairs_from_project(project) {
            for (l, r) in pairs {
                viewpoint_images.push(l);
                viewpoint_images.push(r);
            }
            viewpoint_images.sort_unstable();
            viewpoint_images.dedup();
        }
    }

    let obs = aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        // The stage reads no tracks; only the constraint bearing inputs and
        // the pose-preservation flags below.
        observations: Vec::new(),
        image_sizes,
        initial_cameras: cameras.clone(),
        lens_groups: project.lens_groups.clone(),
        image_lens_group_ids: project
            .images
            .iter()
            .map(|img| {
                img.lens_group_id
                    .clone()
                    .or_else(|| project.lens_groups.first().map(|g| g.id.clone()))
                    .unwrap_or_else(|| "lg0".to_string())
            })
            .collect(),
        optimize: optimize.to_observations_optimize(),
        viewpoint_images,
        rig: rig_constraints_from_project(project)?,
    };
    let mut ba = aurastitch_core::types::BundleResultV2 {
        version: 2,
        cameras,
        lens_groups: project.lens_groups.clone(),
        image_lens_group_ids: Vec::new(),
        mean_reprojection_error: 0.0,
        median_reprojection_error: 0.0,
        iterations: 0,
        converged: true,
        warnings: Vec::new(),
    };
    apply_level_second_pass_stage(project, &obs, &mut ba);
    Ok((ba.cameras, ba.warnings))
}

/// The second pass already bakes the authored lines into the camera poses.
/// Applying the render-only solver again would overwrite the editor's pitch
/// and roll after framing, including any subsequent manual adjustments.
pub(crate) fn render_time_straighten_constraints(
    project: &aurastitch_project::AuraProjectV1,
) -> Option<&[aurastitch_core::types::StraightenConstraint]> {
    if project
        .optimize
        .as_ref()
        .is_some_and(|o| o.level_second_pass)
    {
        None
    } else {
        project.straighten_constraints.as_deref()
    }
}

pub(crate) fn project_camera_solution_result(
    project: &aurastitch_project::AuraProjectV1,
    obs: &aurastitch_core::observations::schema::ObservationsV2,
) -> Option<aurastitch_core::types::BundleResultV2> {
    let solution = project.camera_solution.as_ref()?;
    // Version 2 = solver world is y-up (ADR-0011). Version 1 solutions carry
    // rotations in the pre-fix y-down solver frame and render vertically
    // flipped; treating them as stale forces a clean re-solve.
    if solution.version != 2 {
        return None;
    }
    // Workflows that explicitly re-solve.
    if matches!(
        obs.optimize.self_calib.as_str(),
        "focal" | "focal+dist" | "full"
    ) {
        return None;
    }
    if !obs.optimize.fixed_images.is_empty() {
        return None;
    }
    // Workflows that need camera translations the rotation-only solution
    // cannot provide.
    if obs.rig.is_some() || !obs.viewpoint_images.is_empty() {
        return None;
    }
    if project.stereo.as_ref().is_some_and(|s| s.enabled) {
        return None;
    }
    // Coverage: one pose per current image id.
    if solution.poses.len() != project.images.len() {
        return None;
    }
    if !project
        .images
        .iter()
        .all(|img| solution.poses.contains_key(&img.id))
    {
        return None;
    }
    // Staleness: control points or image content changed since the solve.
    if aurastitch_project::camera_solution_inputs_hash(project) != solution.inputs_hash {
        return None;
    }
    // A solution written by the old focal sweep could have ignored the
    // calibration locks despite having a current input fingerprint.
    if rotation_focals_locked(obs) {
        for (image, initial) in project.images.iter().zip(&obs.initial_cameras) {
            let locked = initial.lens.as_ref()?;
            let saved = solution.poses[&image.id].lens.as_ref()?;
            if saved.fx != locked.fx || saved.fy != locked.fy {
                return None;
            }
        }
    }
    // Lens-model consistency: the standalone alignment solve (CLI `align`)
    // computes its poses through the pinhole+radtan mapping only. When the
    // project's lens groups specify a different input lens model (e.g.
    // `--lens-kind fisheye-equidistant`), the stored poses were solved under
    // the wrong model even though the inputs hash still matches — it covers
    // the group values, not the model the solve actually used. Treat such a
    // solution as stale so the fresh BA runs through the current model.
    // Pinhole projects are unaffected (the legacy reuse stays byte-identical;
    // exact fisheye parameter edits already invalidate via the inputs hash).
    let group_kind_by_id: std::collections::BTreeMap<&str, aurastitch_core::lens::LensModelKind> =
        obs.lens_groups
            .iter()
            .map(|g| (g.id.as_str(), g.kind))
            .collect();
    for (idx, img) in project.images.iter().enumerate() {
        let gid = obs
            .image_lens_group_ids
            .get(idx)
            .map(|s| s.as_str())
            .unwrap_or("lg0");
        if group_kind_by_id
            .get(gid)
            .copied()
            .unwrap_or(aurastitch_core::lens::LensModelKind::PinholeRadtan)
            == aurastitch_core::lens::LensModelKind::PinholeRadtan
        {
            continue;
        }
        let pose_fisheye = solution
            .poses
            .get(&img.id)
            .and_then(|pose| pose.lens.as_ref())
            .is_some_and(|p| p.kind == aurastitch_core::lens::LensModelKind::FisheyeEquidistant);
        if !pose_fisheye {
            return None;
        }
    }
    let cameras = project
        .images
        .iter()
        .map(|img| solution.poses[&img.id].clone())
        .collect();
    Some(aurastitch_core::types::BundleResultV2 {
        version: 2,
        cameras,
        lens_groups: obs.lens_groups.clone(),
        image_lens_group_ids: obs.image_lens_group_ids.clone(),
        mean_reprojection_error: solution.mean_reprojection_error_px,
        median_reprojection_error: solution.mean_reprojection_error_px,
        iterations: 0,
        converged: true,
        warnings: Vec::new(),
    })
}

/// Solve the rotation-only V1 track model at one fixed effective focal.
///
/// Sets both focal representations on every camera clone (the bearing solvers
/// read `lens.fx/fy` when a lens is attached, which
/// `compute_observations_schema` always provides) and stamps the solved
/// cameras with the same focal so framing/rendering never read a stale value.
pub(crate) fn solve_rotation_panorama_v1_tracks_at_focal(
    schema_v1: &aurastitch_core::observations::schema::ObservationsV1,
    focal: f64,
) -> anyhow::Result<aurastitch_core::types::BundleResultV1> {
    let mut o = schema_v1.clone();
    for cam in &mut o.initial_cameras {
        if let Some(lens) = cam.lens.as_mut() {
            lens.fx = focal;
            lens.fy = focal;
        }
        cam.focal_length_px = focal;
    }
    let mut res = aurastitch_core::ba::solve_observations_tracks_v1(
        &o,
        aurastitch_core::ba::BaOptions { root: 0 },
    )?;
    for cam in &mut res.cameras {
        if let Some(lens) = cam.lens.as_mut() {
            lens.fx = focal;
            lens.fy = focal;
        }
        cam.focal_length_px = focal;
    }
    Ok(res)
}

pub(crate) fn rotation_focals_locked(
    obs: &aurastitch_core::observations::schema::ObservationsV2,
) -> bool {
    !obs.image_lens_group_ids.is_empty()
        && obs.image_lens_group_ids.len() == obs.initial_cameras.len()
        && obs.image_lens_group_ids.iter().all(|id| {
            obs.lens_groups
                .iter()
                .any(|group| group.id == *id && group.locks.fx && group.locks.fy)
        })
}

/// Solve with the supplied per-image calibration, or pin the legacy shared
/// focal for the keep-existing workflow.
pub(crate) fn solve_rotation_panorama_v1_with_seeded_lenses(
    obs: &aurastitch_core::observations::schema::ObservationsV2,
    shared_focal: Option<f64>,
) -> anyhow::Result<aurastitch_core::types::BundleResultV2> {
    let schema_v1 = aurastitch_core::observations::schema::ObservationsV1 {
        version: 1,
        observations: obs.observations.clone(),
        image_sizes: obs.image_sizes.clone(),
        initial_cameras: obs.initial_cameras.clone(),
    };
    let res = match shared_focal {
        Some(focal) => solve_rotation_panorama_v1_tracks_at_focal(&schema_v1, focal)?,
        None => aurastitch_core::ba::solve_observations_tracks_v1(
            &schema_v1,
            aurastitch_core::ba::BaOptions { root: 0 },
        )?,
    };
    Ok(aurastitch_core::types::BundleResultV2 {
        version: res.version,
        cameras: res.cameras,
        lens_groups: Vec::new(),
        image_lens_group_ids: Vec::new(),
        mean_reprojection_error: res.mean_reprojection_error,
        median_reprojection_error: res.mean_reprojection_error,
        iterations: res.iterations,
        converged: res.converged,
        warnings: Vec::new(),
    })
}

/// Whether dropping observations left an image without its last connection. The
/// solve would put it at the identity, outside the error it reports.
pub(crate) fn strands_an_image(
    before: &aurastitch_core::observations::schema::ObservationsV1,
    after: &aurastitch_core::observations::schema::ObservationsV1,
) -> bool {
    let components = |schema| {
        let pairs =
            aurastitch_core::ba::pair_observations_from_tracks_v1(schema).unwrap_or_default();
        let edges: Vec<_> = pairs.iter().map(|p| (p.image_i, p.image_j)).collect();
        crate::preflight::components(before.image_sizes.len(), &edges)
    };
    components(after) > components(before)
}

/// Also returns the observations the solution rests on: the rescue pass may
/// have dropped degenerate tracks, and a later refinement must not see them.
pub(crate) fn solve_rotation_panorama_v1_focal_sweep(
    obs: &aurastitch_core::observations::schema::ObservationsV2,
) -> anyhow::Result<(
    aurastitch_core::types::BundleResultV2,
    aurastitch_core::observations::schema::ObservationsV1,
)> {
    let mut schema_v1 = aurastitch_core::observations::schema::ObservationsV1 {
        version: 1,
        observations: obs.observations.clone(),
        image_sizes: obs.image_sizes.clone(),
        initial_cameras: obs.initial_cameras.clone(),
    };
    let focal_hint = obs
        .initial_cameras
        .first()
        .map(|c| {
            // The effective focal: bearing solvers read the lens model's fx/fy
            // when a lens is attached, and compute_observations_schema always
            // attaches one. Focal sweeps that only touch focal_length_px are
            // silently a no-op in that state.
            c.lens
                .as_ref()
                .map(|l| l.fx)
                .filter(|f| *f > 0.0 && f.is_finite())
                .unwrap_or(c.focal_length_px)
        })
        .filter(|f| *f > 0.0 && f.is_finite())
        .unwrap_or(800.0);
    let lo = (focal_hint * 0.4).max(100.0);
    let hi = focal_hint * 2.5;

    // Coarse pass over [0.4x, 2.5x] of the heuristic focal, then a fine pass
    // around the best coarse focal. Re-runnable so the ADR-0009 rescue can
    // sweep a cleaned observation set.
    let run_sweep = |schema: &aurastitch_core::observations::schema::ObservationsV1| {
        let mut best: Option<aurastitch_core::types::BundleResultV1> = None;
        let mut best_err = f64::INFINITY;
        let mut best_focal = focal_hint;

        // Stateless solver-at-focal: returns (result, focal) so the closure does not
        // capture the min-tracking state (which would block moving `best` later).
        let solve_at = |f: f64| -> Option<(aurastitch_core::types::BundleResultV1, f64)> {
            // Sweeps the EFFECTIVE focal via the shared helper: `solve_at` used to
            // set only focal_length_px, which the bearing solvers ignore when a
            // lens model is attached (always the case for pipeline observations),
            // making the whole sweep a no-op — the full-res boat re-solve was
            // pinned at the lens default (13.7px) while the true landscape
            // minimum (~1.8px) sat one grid step away.
            solve_rotation_panorama_v1_tracks_at_focal(schema, f)
                .ok()
                .map(|r| (r, f))
        };

        for i in 0..14usize {
            let f = lo + (hi - lo) * (i as f64) / 13.0;
            if let Some((r, f)) = solve_at(f) {
                if r.mean_reprojection_error < best_err {
                    best_err = r.mean_reprojection_error;
                    best_focal = f;
                    best = Some(r);
                }
            }
        }
        // Fine pass around the best coarse focal.
        let span = (hi - lo) / 14.0;
        let flo = (best_focal - span).max(lo);
        let fhi = (best_focal + span).min(hi);
        for i in 0..14usize {
            let f = flo + (fhi - flo) * (i as f64) / 13.0;
            if let Some((r, f)) = solve_at(f) {
                if r.mean_reprojection_error < best_err {
                    best_err = r.mean_reprojection_error;
                    best_focal = f;
                    best = Some(r);
                }
            }
        }
        best.map(|r| (r, best_focal))
    };

    // Reference the sweep has to beat, as in `align` (ADR-0012): its grid steps
    // over the hint and can settle in a worse minimum.
    let at_hint = solve_rotation_panorama_v1_tracks_at_focal(&schema_v1, focal_hint).ok();
    let mut best = run_sweep(&schema_v1);
    let mut rescued = None;

    // Robust rescue pass (ADR-0009, pipeline-side): the same boundary-triggered
    // outlier drop the alignment stage performs on its own observation model.
    // The pipeline re-solves from the project's control points without
    // passing back through alignment, so a false far pair that survives
    // per-pair verification poisons THIS solve: the sweep escapes to the
    // search-range boundary chasing an impossible constraint. Engaged ONLY
    // when both degeneracy signals are present — the optimum pinned at a
    // sweep boundary AND a pathological error — so healthy solves are
    // untouched (byte-identical). Dropping happens at TRACK granularity via
    // the public track diagnostics: a track whose mean residual against the
    // boundary solution exceeds 20x the median is a degenerate far pair.
    if let Some((boundary, boundary_focal)) = best.as_ref() {
        let pinned_low = (boundary_focal - lo).abs() <= 1e-6 * lo;
        let pinned_high = (hi - boundary_focal).abs() <= 1e-6 * hi;
        if (pinned_low || pinned_high) && boundary.mean_reprojection_error > 10.0 {
            let mut boundary_cameras = boundary.cameras.clone();
            for cam in &mut boundary_cameras {
                if let Some(lens) = cam.lens.as_mut() {
                    lens.fx = *boundary_focal;
                    lens.fy = *boundary_focal;
                }
                cam.focal_length_px = *boundary_focal;
            }
            let cleaned = (|| {
                // Score tracks against a NON-degenerate reference solve at
                // the hint focal: the boundary solution's rotations absorb
                // the poison globally (most tracks re-project poorly there),
                // so a median-relative test against IT cannot isolate the
                // degenerate tracks. The hint-focal solve stays close to the
                // healthy optimum, where the poison tracks stand out.
                let mut reference_cameras = at_hint.as_ref().unwrap_or(boundary).cameras.clone();
                for cam in &mut reference_cameras {
                    if let Some(lens) = cam.lens.as_mut() {
                        lens.fx = focal_hint;
                        lens.fy = focal_hint;
                    }
                    cam.focal_length_px = focal_hint;
                }
                let diagnostics =
                    aurastitch_core::ba::compute_track_diagnostics_v2(obs, &reference_cameras)
                        .ok()?;
                let mut means: Vec<f64> = diagnostics
                    .iter()
                    .filter(|d| d.points > 0)
                    .map(|d| d.mean_error_px)
                    .collect();
                if means.is_empty() {
                    return None;
                }
                means.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let median = means[means.len() / 2];
                if median <= 1e-9 {
                    return None;
                }
                let threshold = 20.0 * median;
                let bad: std::collections::BTreeSet<u32> = diagnostics
                    .iter()
                    .filter(|d| d.points > 0 && d.mean_error_px > threshold)
                    .map(|d| d.track_id)
                    .collect();
                if bad.is_empty() {
                    return None;
                }
                let mut cleaned = schema_v1.clone();
                cleaned.observations.retain(|o| !bad.contains(&o.point_idx));
                if strands_an_image(&schema_v1, &cleaned) {
                    tracing::info!(
                        "robust BA rescue (pipeline): skipped, dropping outliers would strand an image"
                    );
                    return None;
                }
                tracing::info!(
                    "robust BA rescue (pipeline): dropping {}/{} degenerate tracks \
                     (median {:.2}px, threshold {:.2}px) before sweep re-run",
                    bad.len(),
                    diagnostics.len(),
                    median,
                    threshold
                );
                Some(cleaned)
            })();
            if let Some(cleaned) = cleaned {
                if let Some((clean_best, clean_focal)) = run_sweep(&cleaned) {
                    tracing::info!(
                        "robust BA rescue (pipeline): focal sweep re-run on cleaned observations: \
                         {:.1}px -> {:.3}px",
                        boundary.mean_reprojection_error,
                        clean_best.mean_reprojection_error
                    );
                    best = Some((clean_best, clean_focal));
                    rescued = Some(cleaned);
                }
            }
        }
    }

    if let Some(hinted) = at_hint {
        let swept = best
            .as_ref()
            .map_or(f64::INFINITY, |(r, _)| r.mean_reprojection_error);
        if hinted.mean_reprojection_error < swept {
            tracing::info!(
                "focal sweep rejected: {:.3}px, against {:.3}px at the hinted {:.1}px",
                swept,
                hinted.mean_reprojection_error,
                focal_hint
            );
            best = Some((hinted, focal_hint));
            rescued = None;
        }
    }

    // A panic here would take down host processes (CLI/daemon/Tauri app);
    // surface it as an error instead.
    let (best, best_focal) = best.ok_or_else(|| {
        anyhow::anyhow!(
            "In-process BA focal sweep produced no solution for observations \
             (focal range {lo:.1}..{hi:.1}px); control-point geometry may be degenerate"
        )
    })?;
    let cameras = best
        .cameras
        .into_iter()
        .map(|mut c| {
            // Keep both focal representations on the winner: the rotations
            // were solved at the effective focal (lens fx/fy), so framing and
            // rendering must not read a stale value from either field.
            if let Some(lens) = c.lens.as_mut() {
                lens.fx = best_focal;
                lens.fy = best_focal;
            }
            c.focal_length_px = best_focal;
            c
        })
        .collect::<Vec<_>>();
    tracing::info!(
        "solve_rotation_panorama_v1_focal_sweep: best focal {:.1}px (hint {:.1}px), reprojection {:.3}px",
        best_focal,
        focal_hint,
        best.mean_reprojection_error
    );
    if let Some(cleaned) = rescued {
        schema_v1 = cleaned;
    }
    Ok((
        aurastitch_core::types::BundleResultV2 {
            version: 2,
            cameras,
            lens_groups: obs.lens_groups.clone(),
            image_lens_group_ids: obs.image_lens_group_ids.clone(),
            mean_reprojection_error: best.mean_reprojection_error,
            median_reprojection_error: best.mean_reprojection_error,
            iterations: best.iterations,
            converged: best.converged,
            warnings: Vec::new(),
        },
        schema_v1,
    ))
}

/// Gives images appended after a fixed prefix the distortion the prefix was
/// refined with, when they share its lens group and size: the pinned solve
/// moves only rotations, so a zero there would bend shared overlaps apart.
/// Lenses with authored distortion or another model are left alone.
pub(crate) fn inherit_prefix_distortion(
    obs: &mut aurastitch_core::observations::schema::ObservationsV2,
    prefix_len: usize,
) {
    use aurastitch_core::lens::{LensModelKind, LensParams};
    let plain = |l: &LensParams| {
        l.kind == LensModelKind::PinholeRadtan
            && [l.k1, l.k2, l.k3, l.p1, l.p2].iter().all(|k| *k == 0.0)
    };
    for i in prefix_len..obs.initial_cameras.len() {
        let donor = (0..prefix_len.min(obs.initial_cameras.len())).find_map(|j| {
            let same_lens = obs.image_lens_group_ids.get(i).is_some()
                && obs.image_lens_group_ids.get(i) == obs.image_lens_group_ids.get(j)
                && obs.image_sizes.get(i) == obs.image_sizes.get(j);
            obs.initial_cameras[j]
                .lens
                .filter(|l| same_lens && l.kind == LensModelKind::PinholeRadtan)
        });
        if let (Some(donor), Some(lens)) = (donor, obs.initial_cameras[i].lens.as_mut()) {
            if plain(lens) {
                (lens.k1, lens.k2, lens.k3) = (donor.k1, donor.k2, donor.k3);
                (lens.p1, lens.p2) = (donor.p1, donor.p2);
            }
        }
    }
}

impl Pipeline {
    pub(crate) fn apply_sequence_overrides_to_optimize(
        project: &aurastitch_project::AuraProjectV1,
        opt: &mut aurastitch_project::ProjectOptimizeV1,
    ) {
        if let Some(seq) = project.sequence.as_ref() {
            if seq.enabled {
                seq.lock.apply_to_optimize(opt);
            }
        }
    }

    pub(crate) fn apply_sequence_alignment_lock_to_initial_cameras(
        project: &aurastitch_project::AuraProjectV1,
        cams: &mut [aurastitch_core::types::CameraPose],
    ) -> anyhow::Result<()> {
        let Some(seq) = project.sequence.as_ref() else {
            return Ok(());
        };
        if !seq.enabled {
            return Ok(());
        }
        let Some(lock) = seq.alignment_lock.as_ref() else {
            return Ok(());
        };
        if lock.version != 1 {
            anyhow::bail!(
                "unsupported sequence alignment lock version {}",
                lock.version
            );
        }
        if !lock.cameras.is_empty() && lock.cameras.len() != cams.len() {
            anyhow::bail!(
                "sequence alignment lock camera count mismatch: lock={} project={}",
                lock.cameras.len(),
                cams.len()
            );
        }
        for (i, cam) in cams.iter_mut().enumerate() {
            if let Some(seed) = lock.cameras.get(i) {
                cam.rotation = seed.rotation;
                // Apply the lock seed exactly. When the seed has `None`, it must clear any
                // previously-derived value to avoid silently carrying stale state across frames.
                cam.translation = seed.translation;
                if let Some(f) = seed.focal_length_px {
                    cam.focal_length_px = f;
                }
                cam.lens = seed.lens;
                cam.ca = seed.ca;
            }
        }
        Ok(())
    }

    pub(crate) fn fixed_images_exact_prefix_len(
        fixed_images: &[u32],
        n_images: usize,
    ) -> Option<usize> {
        if fixed_images.is_empty() {
            return None;
        }
        let mut set: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
        let mut max = 0u32;
        for &v in fixed_images {
            set.insert(v);
            max = max.max(v);
        }
        let k = (max as usize).saturating_add(1);
        if k == 0 || k > n_images {
            return None;
        }
        if set.len() != k {
            return None;
        }
        for i in 0..(k as u32) {
            if !set.contains(&i) {
                return None;
            }
        }
        if k >= n_images {
            return None;
        }
        Some(k)
    }

    /// Seed `obs.initial_cameras[0..k]` with a BA solution for the fixed prefix.
    ///
    /// This enables the "keep existing" workflow: when `project.optimize.fixed_images`
    /// locks a contiguous prefix (0..k-1) and the project has additional images appended, we
    /// compute (or reuse cached) BA for the prefix-only project and use those camera poses as the
    /// initial state for the full BA. With `fixed_images` active, the existing cameras remain
    /// stable while new images are aligned.
    pub(crate) fn seed_obs_initial_cameras_for_fixed_prefix(
        &mut self,
        project_path: &Path,
        project: &aurastitch_project::AuraProjectV1,
        ba_backend: aurastitch_core::ba_backend::BaBackend,
        obs_schema: aurastitch_core::observations::schema::ObservationsV2,
    ) -> anyhow::Result<aurastitch_core::observations::schema::ObservationsV2> {
        let n_images = obs_schema.image_sizes.len();
        let fixed = project
            .optimize
            .as_ref()
            .map(|o| o.fixed_images.as_slice())
            .unwrap_or(&[]);
        let Some(k) = Self::fixed_images_exact_prefix_len(fixed, n_images) else {
            return Ok(obs_schema);
        };

        // A single fixed camera already has its authored observation seed.
        // Solving a one-image prefix cannot infer relative pose, and BA requires
        // at least two images. Preserve this seed for the full solve.
        if k == 1 {
            return Ok(obs_schema);
        }

        // Build a prefix-only project for seeding.
        let mut seed_project = project.clone();
        seed_project.images.truncate(k);
        let mut map: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
        for i in 0..k {
            map.insert(i as u32, i as u32);
        }
        aurastitch_project::remap_project_image_indices_inplace(&mut seed_project, &map);
        if let Some(opt) = seed_project.optimize.as_mut() {
            opt.fixed_images.clear();
        }

        let seed = self.compute_alignment_artifacts(project_path, &seed_project, ba_backend)?;
        if seed.ba.cameras.len() < k {
            anyhow::bail!(
                "seed BA produced {} cameras but expected {}",
                seed.ba.cameras.len(),
                k
            );
        }

        let mut seeded = obs_schema;
        for i in 0..k {
            if let Some(cam) = seed.ba.cameras.get(i).cloned() {
                if let Some(dst) = seeded.initial_cameras.get_mut(i) {
                    *dst = cam;
                }
            }
        }
        inherit_prefix_distortion(&mut seeded, k);
        Ok(seeded)
    }

    pub fn compute_observations_graph(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        _stats: &mut PipelineRunStats,
    ) -> anyhow::Result<aurastitch_core::observations::ObservationsGraph> {
        self.compute_observations_graph_inner(project, images, _stats, false)
    }

    pub(crate) fn compute_observations_graph_inner(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        _stats: &mut PipelineRunStats,
        skip_auto_align: bool,
    ) -> anyhow::Result<aurastitch_core::observations::ObservationsGraph> {
        let image_sizes: Vec<(u32, u32)> = images.iter().map(|i| (i.width(), i.height())).collect();
        let mut initial_cameras: Vec<aurastitch_core::types::CameraPose> = image_sizes
            .iter()
            .map(|(w, h)| aurastitch_core::types::CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: ((*w).max(*h) as f64).max(1.0) * 0.8,
                lens: None,
                ca: None,
                translation: None,
            })
            .collect();
        // Seed from a persisted project camera solution when it covers every
        // image: a much better initial state than defaults for any re-solve,
        // and the BA stage may honor it outright
        // (`compute_bundle_adjust_with_project_solution`).
        if persisted_solution_covers_project(project) {
            let solution = project
                .camera_solution
                .as_ref()
                .expect("persisted_solution_covers_project implies a solution");
            initial_cameras = project
                .images
                .iter()
                .map(|img| solution.poses[&img.id].clone())
                .collect();
        }
        if let Some(metadata_cfg) =
            aurastitch_project::build_alignment_metadata_placement_config(project)
        {
            let focal_length_px = initial_cameras
                .first()
                .map(|camera| camera.focal_length_px)
                .unwrap_or(800.0);
            aurastitch_core::alignment::apply_priors_to_cameras(
                &mut initial_cameras,
                focal_length_px,
                Some(&metadata_cfg),
            );
        }

        let mut candidates = if let Some(cps) = project.control_points.as_ref() {
            if cps.validate_basic().is_ok() {
                let opts = aurastitch_core::observations::BuildTracksOptions {
                    image_id_map: Some(image_id_map_from_project(project)),
                    ..Default::default()
                };
                aurastitch_core::observations::build_manual_tracks_from_control_points(cps, opts)
            } else {
                aurastitch_core::observations::BuildTracksResult {
                    tracks: Vec::new(),
                    rejected: Vec::new(),
                }
            }
        } else {
            aurastitch_core::observations::BuildTracksResult {
                tracks: Vec::new(),
                rejected: Vec::new(),
            }
        };

        // Outcome of the in-pipeline auto-align attempt, when one was
        // made. A failed attempt (or a manual/control-point graph that does
        // not connect every image) is gated below instead of silently
        // rendering an identity stack.
        let mut auto_align_failure_detail: Option<String> = None;
        let mut isolated_source_recovery = None;
        if candidates.tracks.is_empty() {
            // One-shot rig projects persist ZERO control points (ring CPs are
            // corroboration only, ADR-0032), so their export/preview always
            // lands here. When the persisted rig solution is fresh and will be
            // honored at the bundle-adjustment stage, the in-pipeline
            // auto-align below would only burn seconds matching the
            // self-similar split-eye texture degenerately (hundreds of false
            // CPs, a wildly swept focal) and leave bearing-invalid CPs in the
            // graph — the historical "optimizer report generation failed:
            // invalid lens-bearing" WARN. The persisted poses are already
            // seeded into `initial_cameras` above; reuse them untouched.
            if skip_auto_align || persisted_oneshot_rig_prior_reused(project) {
                tracing::info!(
                    "compute_observations_graph: empty tracks for {} image(s); checking persisted \
                     camera solution for reuse — skipping in-pipeline auto-align",
                    images.len()
                );
            } else {
                tracing::info!(
                    "compute_observations_graph: empty tracks for {} image(s); attempting in-pipeline auto-align",
                    images.len()
                );
                // No manual control points: try to auto-align the images in-pipeline
                // so render/preview work on raw images without a separate `align`
                // step.
                match self.try_auto_align_for_observations(images) {
                    InPipelineAutoAlign::Solved { tracks, cameras } => {
                        candidates = tracks;
                        initial_cameras = cameras;
                    }
                    InPipelineAutoAlign::NotAttempted => {
                        auto_align_failure_detail =
                            Some("fewer than two images; no automatic alignment attempted".into());
                    }
                    InPipelineAutoAlign::Failed { detail, recovery } => {
                        auto_align_failure_detail = Some(detail);
                        isolated_source_recovery = recovery;
                    }
                }
            }
        }

        // Render gate: automatic alignment failed (or the supplied
        // control points do not link every image) and no explicit geometry
        // source can carry the render. Reject before any downstream stage —
        // preview, final render, export, engine/daemon, batch and SDK all
        // funnel through this function — so a failed alignment can no longer
        // silently become an identity panorama (every image stacked at the
        // identity rotation).
        if let Err(error) = check_failed_auto_align_render(
            project,
            images.len(),
            &candidates.tracks,
            auto_align_failure_detail.as_deref(),
        ) {
            if let Some(recovery) = isolated_source_recovery {
                return Err(anyhow::Error::new(IsolatedSourceAlignment {
                    omitted_index: recovery.omitted_index,
                    control_points: recovery.control_points,
                    detail: error.to_string(),
                }));
            }
            return Err(error);
        }
        if let Some(detail) = auto_align_failure_detail {
            tracing::warn!(
                "compute_observations_graph: no usable alignment for {} image(s) ({detail}); \
                 proceeding without alignment (explicit geometry or planar/single-image render).",
                image_sizes.len()
            );
        }

        Ok(aurastitch_core::observations::build_observations_graph(
            image_sizes,
            initial_cameras,
            candidates,
        ))
    }

    /// Automatically align images when a project has no control points, so the
    /// render/preview path works on raw images without a separate `align` step.
    /// Returns alignment-derived tracks + solved cameras on success. Uses the
    /// pure-Rust ORB (`OrbRust`), the only detector that matches real
    /// photographs. Failure carries the alignment report's connectivity
    /// summary so the render gate can explain WHY the render was refused.
    pub(crate) fn try_auto_align_for_observations(
        &self,
        images: &[image::DynamicImage],
    ) -> InPipelineAutoAlign {
        use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig};
        use aurastitch_core::control_points::{ControlPoint, ControlPoints, ControlPointsV1};
        use aurastitch_core::observations::BuildTracksOptions;

        if images.len() < 2 {
            return InPipelineAutoAlign::NotAttempted;
        }
        let mut align_config = AlignmentPipelineConfig::default();
        {
            use aurastitch_core::alignment::FeatureDetector;
            align_config.feature_config.detector = FeatureDetector::OrbRust;
        }
        let pipeline = AlignmentPipeline::new(align_config);
        let result = match pipeline.align_images(images, None) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("in-pipeline auto-alignment failed: {e}");
                return InPipelineAutoAlign::Failed {
                    detail: format!("alignment pipeline error: {e}"),
                    recovery: None,
                };
            }
        };
        if !result.success || result.control_points.is_empty() {
            let summary = &result.report.summary;
            let mut detail = if summary.num_pairs_matched == 0 {
                format!(
                    "no verified control points between any image pair ({} pair(s) matched)",
                    summary.num_pairs_matched
                )
            } else if !summary.graph_connected {
                format!(
                    "verified match graph is not connected ({} pair(s) matched)",
                    summary.num_pairs_matched
                )
            } else {
                format!(
                    "camera solve did not pass the reprojection gate (mean {:.2} px, {} pair(s) matched)",
                    summary.mean_reprojection_error_px, summary.num_pairs_matched
                )
            };
            let diag_messages: Vec<String> = result
                .report
                .diagnostics
                .iter()
                .filter(|d| {
                    matches!(
                        d.level,
                        aurastitch_core::alignment::report::DiagnosticLevel::Error
                    ) || d.category
                        == aurastitch_core::alignment::report::DiagnosticCategory::Connectivity
                })
                .map(|d| d.message.clone())
                .take(4)
                .collect();
            if !diag_messages.is_empty() {
                detail.push_str(&format!("; diagnostics: {}", diag_messages.join("; ")));
            }
            tracing::warn!("in-pipeline auto-alignment failed: {detail}");
            let recovery = pipeline.verified_isolated_source(&result);
            return InPipelineAutoAlign::Failed { detail, recovery };
        }
        let cps: Vec<ControlPoint> = result
            .control_points
            .iter()
            .enumerate()
            .map(|(i, m)| ControlPoint {
                id: Some(format!("auto_{i}")),
                image_i: m.image_i,
                image_j: m.image_j,
                point_i: [m.x_i as f64, m.y_i as f64],
                point_j: [m.x_j as f64, m.y_j as f64],
                enabled: Some(true),
                weight: Some(1.0),
            })
            .collect();
        let cp_set = ControlPoints::V1(ControlPointsV1 {
            version: 1,
            points: cps,
        });
        let built = aurastitch_core::observations::build_manual_tracks_from_control_points(
            &cp_set,
            BuildTracksOptions::default(),
        );
        tracing::info!(
            "in-pipeline auto-alignment: {} tracks from {} control points, reprojection {:.3}px",
            built.tracks.len(),
            result.control_points.len(),
            result.report.summary.mean_reprojection_error_px
        );
        // Solved rotations + focal from alignment; identity fallback per image.
        let cameras = (0..images.len())
            .map(|i| {
                result.cameras.get(i).cloned().unwrap_or_else(|| {
                    aurastitch_core::types::CameraPose {
                        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                        focal_length_px: (images[i].width().max(images[i].height()) as f64) * 0.8,
                        lens: None,
                        ca: None,
                        translation: None,
                    }
                })
            })
            .collect();
        Some((built, cameras)).map_or(
            InPipelineAutoAlign::Failed {
                detail: "auto-alignment produced no track set".to_string(),
                recovery: None,
            },
            |(tracks, cameras)| InPipelineAutoAlign::Solved { tracks, cameras },
        )
    }

    pub(crate) fn compute_observations_schema(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<aurastitch_core::observations::schema::ObservationsV2> {
        self.compute_observations_schema_inner(project, images, stats, false)
    }

    /// Final export may omit automatically generated tracks when the exact
    /// persisted-solution reuse check succeeds. Authored tracks are preserved.
    pub(crate) fn compute_render_observations_schema(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<aurastitch_core::observations::schema::ObservationsV2> {
        if self.omit_generated_render_tracks
            && persisted_solution_covers_project(project)
            && render_time_straighten_constraints(project).is_none()
        {
            return self.compute_observations_schema_inner(project, images, stats, true);
        }
        self.compute_observations_schema_inner(project, images, stats, false)
    }

    pub(crate) fn compute_observations_schema_inner(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        images: &[image::DynamicImage],
        stats: &mut PipelineRunStats,
        skip_auto_align: bool,
    ) -> anyhow::Result<aurastitch_core::observations::schema::ObservationsV2> {
        let mut key = key_for_observations(project, images)?;
        if skip_auto_align {
            key = key_with_prefix("obs", "render-saved-camera-v1", key.0.as_bytes());
        }
        if let Some(v) = self
            .cache
            .get_json::<aurastitch_core::observations::schema::ObservationsV2>("obs", &key)?
        {
            if !skip_auto_align || project_camera_solution_result(project, &v).is_some() {
                stats.reused(OBS_SCHEMA_V2);
                return Ok(v);
            }
            return self.compute_observations_schema_inner(project, images, stats, false);
        }
        stats.computed(OBS_SCHEMA_V2);

        let graph =
            self.compute_observations_graph_inner(project, images, stats, skip_auto_align)?;
        let schema_v1 = graph.to_schema_v1();

        let mut optimize = project.optimize.clone().unwrap_or_default();
        apply_excluded_images_to_optimize(&mut optimize);
        Self::apply_sequence_overrides_to_optimize(project, &mut optimize);
        let grouping_mode = match optimize.lens_grouping.as_str() {
            "single" => aurastitch_core::lens::grouping::LensGroupingMode::Single,
            "dimensions" => aurastitch_core::lens::grouping::LensGroupingMode::Dimensions,
            _ => aurastitch_core::lens::grouping::LensGroupingMode::Exif,
        };
        let grouping_opts = aurastitch_core::lens::grouping::LensGroupingOptions {
            mode: grouping_mode,
            focal_bin_mm: optimize.focal_bin_mm,
        };

        let exif: Vec<Option<aurastitch_core::exif::ExifSummary>> =
            project.images.iter().map(|i| i.exif.clone()).collect();

        let (mut lens_groups, image_lens_group_ids) = if !project.lens_groups.is_empty() {
            let mut ids = Vec::new();
            for img in &project.images {
                ids.push(
                    img.lens_group_id
                        .clone()
                        .or_else(|| project.lens_groups.first().map(|g| g.id.clone()))
                        .unwrap_or_else(|| "lg0".to_string()),
                );
            }
            (project.lens_groups.clone(), ids)
        } else {
            aurastitch_core::lens::grouping::infer_lens_groups(
                &schema_v1.image_sizes,
                &exif,
                &grouping_opts,
            )
        };

        if let Some(rs) = optimize.rolling_shutter_default {
            for g in &mut lens_groups {
                if g.rolling_shutter.is_none() {
                    g.rolling_shutter = Some(rs);
                }
            }
        }

        let mut group_by_id = BTreeMap::new();
        let mut ca_by_id = BTreeMap::new();
        for g in &lens_groups {
            group_by_id.insert(g.id.clone(), g.params);
            if let Some(ca) = g.chromatic_aberration {
                ca_by_id.insert(g.id.clone(), ca);
            }
        }
        let mut cam_with_lens = schema_v1.initial_cameras.clone();
        for (idx, cam) in cam_with_lens.iter_mut().enumerate() {
            if let Some(gid) = image_lens_group_ids.get(idx) {
                if let Some(p) = group_by_id.get(gid).copied() {
                    cam.focal_length_px = p.fx.max(1.0);
                    cam.lens = Some(p);
                }
                cam.ca = ca_by_id.get(gid).copied();
            }
        }

        Self::apply_sequence_alignment_lock_to_initial_cameras(project, &mut cam_with_lens)?;
        // The focal sweep moves every focal that is not locked, and each frame of
        // a sequence would end up at its own zoom.
        if sequence_lock_covers_all_images(project, cam_with_lens.len())
            && project.sequence.as_ref().is_some_and(|s| s.lock.lock_lens)
        {
            for g in &mut lens_groups {
                g.locks.fx = true;
                g.locks.fy = true;
            }
        }

        let rig = rig_constraints_from_project(project)?;

        let mut viewpoint_images: Vec<u32> = project
            .images
            .iter()
            .filter(|i| i.viewpoint_correction)
            .map(|i| i.id)
            .collect();

        // Stereo workflow: ensure stereo sources participate in viewpoint correction so
        // rig slot translations (baseline) are honored during BA and rendering.
        // Rig extraction failure is an error, not a silent degrade: swallowing
        // it here dropped the stereo baselines and solved rotation-only — a
        // wrong camera solution persisted for the project. (The stereo export
        // stage fails loudly downstream, but the persisted alignment was
        // already wrong.)
        if project.stereo.as_ref().is_some_and(|s| s.enabled) {
            let pairs = stereo_pairs_from_project(project)?;
            for (l, r) in pairs {
                viewpoint_images.push(l);
                viewpoint_images.push(r);
            }
            viewpoint_images.sort();
            viewpoint_images.dedup();
        }

        let schema = aurastitch_core::observations::schema::ObservationsV2 {
            version: 2,
            observations: schema_v1.observations,
            image_sizes: schema_v1.image_sizes,
            initial_cameras: cam_with_lens,
            lens_groups,
            image_lens_group_ids,
            optimize: optimize.to_observations_optimize(),
            viewpoint_images,
            rig,
        };
        // Only omit matching when BA will certainly consume the saved poses.
        // If any lens, freshness, optimization or translation check fails,
        // rebuild the ordinary observation graph before solving.
        if skip_auto_align && project_camera_solution_result(project, &schema).is_none() {
            return self.compute_observations_schema_inner(project, images, stats, false);
        }
        warn_cache_store_error(self.cache.put_json("obs", &key, &schema));
        Ok(schema)
    }

    pub(crate) fn compute_bundle_adjust(
        &mut self,
        obs: &aurastitch_core::observations::schema::ObservationsV2,
        backend: aurastitch_core::ba_backend::BaBackend,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<aurastitch_core::types::BundleResultV2> {
        let key = key_for_ba(obs, &backend)?;
        if let Some(v) = self
            .cache
            .get_json::<aurastitch_core::types::BundleResultV2>("ba", &key)?
        {
            stats.reused(BA_V2);
            return Ok(v);
        }
        stats.computed(BA_V2);

        let res = match backend.clone() {
            aurastitch_core::ba_backend::BaBackend::InProcess => {
                // Cases that need camera TRANSLATIONS (stereo, viewpoint
                // correction, multi-camera rigs) must use the full V2 iterative
                // solver, which optimizes translations. The V1 Kabsch solver
                // below is rotation-only and would drop translations, breaking
                // stereo (see stereo_regression::stereo_tiny_is_pixel_deterministic).
                let needs_translations = obs.rig.is_some()
                    || !obs.viewpoint_images.is_empty()
                    || obs.optimize.optimize_viewpoint;
                if needs_translations {
                    // Non-rig viewpoint cases benefit from seeding V2's
                    // rotations with the closed-form Kabsch solution: V2's
                    // iterative refinement recovers poorly from identity
                    // init (ADR-0003). Rig/stereo cases keep their initial
                    // cameras — the rig translation semantics depend on them.
                    let obs_seeded = if obs.rig.is_none() {
                        seed_rotations_from_kabsch(obs).unwrap_or_else(|| obs.clone())
                    } else {
                        obs.clone()
                    };
                    aurastitch_core::ba::solve_observations_tracks_v2(
                        &obs_seeded,
                        aurastitch_core::ba::BaOptions::default(),
                    )?
                } else {
                    // Rotation-only panorama. The V1 track solver does
                    // closed-form Kabsch rotation averaging over camera
                    // bearings + max-spanning-tree chaining, which is
                    // init-free and robust (ADR-0001/ADR-0003). Bearings are
                    // focal-sensitive, so the V1 solve runs inside a focal
                    // sweep. A Kabsch-seeded V2 refine (joint focal+rotation)
                    // then gets one chance to beat the sweep result; the
                    // sweep wins ties so this is a strict improvement.
                    //
                    // Keep-existing: with a locked contiguous
                    // image prefix, the seeded prefix cameras carry the focal
                    // their rotations were solved at; re-sweeping would pick a
                    // different global argmin and move the locked rotations.
                    // Pin the solve at the seeded focal instead (the V1 model
                    // is one-shared-focal).
                    let fixed_prefix = Self::fixed_images_exact_prefix_len(
                        &obs.optimize.fixed_images,
                        obs.image_sizes.len().min(obs.initial_cameras.len()),
                    );
                    let sweep = match fixed_prefix {
                        _ if rotation_focals_locked(obs) => {
                            tracing::info!("rotation-only BA using locked lens focals");
                            let mut solved =
                                solve_rotation_panorama_v1_with_seeded_lenses(obs, None)?;
                            if let Some(prefix_len) = fixed_prefix {
                                aurastitch_core::ba::anchor_to_fixed_prefix(
                                    &mut solved.cameras,
                                    &obs.initial_cameras,
                                    prefix_len,
                                );
                            }
                            solved
                        }
                        Some(prefix_len) => {
                            let pin_focal = obs
                                .initial_cameras
                                .first()
                                .map(|c| c.lens.as_ref().map(|l| l.fx).unwrap_or(c.focal_length_px))
                                .filter(|f| *f > 0.0 && f.is_finite())
                                .unwrap_or(800.0);
                            tracing::info!(
                                "fixed-image prefix active: pinning rotation-only BA at seeded focal {:.1}px",
                                pin_focal
                            );
                            let mut pinned = solve_rotation_panorama_v1_with_seeded_lenses(
                                obs,
                                Some(pin_focal),
                            )?;
                            aurastitch_core::ba::anchor_to_fixed_prefix(
                                &mut pinned.cameras,
                                &obs.initial_cameras,
                                prefix_len,
                            );
                            pinned
                        }
                        None => {
                            let (mut sweep, solved_on) =
                                solve_rotation_panorama_v1_focal_sweep(obs)?;
                            // The same joint refinement `align` runs after its
                            // sweep (ADR-0049), so a render-time re-solve lands
                            // on `align`'s cameras and framing. Pinned images
                            // and calibrated lenses are left alone.
                            let pairs =
                                aurastitch_core::ba::pair_observations_from_tracks_v1(&solved_on);
                            if let (true, Ok(pairs)) = (obs.optimize.fixed_images.is_empty(), pairs)
                            {
                                // A locked k1 (or k2) keeps that term and the
                                // ones above it at zero.
                                let locked = |k: fn(&aurastitch_core::lens::LensLocks) -> bool| {
                                    obs.lens_groups.iter().any(|g| k(&g.locks))
                                };
                                let max_radial_terms = if locked(|l| l.k1) {
                                    0
                                } else if locked(|l| l.k2) {
                                    1
                                } else {
                                    2
                                };
                                if aurastitch_core::alignment::refine::refine_solution(
                                    &obs.image_sizes,
                                    &pairs,
                                    &mut sweep.cameras,
                                    &mut sweep.mean_reprojection_error,
                                    max_radial_terms,
                                ) {
                                    sweep.median_reprojection_error = sweep.mean_reprojection_error;
                                }
                            }
                            sweep
                        }
                    };
                    // The V2 joint refine costs real time, so only attempt it
                    // where it can plausibly help: the sweep landed poorly, or
                    // the project explicitly requested (per-lens-group) focal
                    // self-calibration the single-global-focal sweep cannot
                    // express. (`optimize_lens` alone is on by default and
                    // would force the expensive path on every render.)
                    let focal_calib_requested = matches!(
                        obs.optimize.self_calib.as_str(),
                        "focal" | "focal+dist" | "full"
                    );
                    let sweep_poor = sweep.mean_reprojection_error > 5.0;
                    match if focal_calib_requested || sweep_poor {
                        seed_rotations_from_kabsch(obs)
                    } else {
                        None
                    } {
                        Some(mut seeded) => {
                            if !focal_calib_requested {
                                seeded.optimize.self_calib = "focal".to_string();
                                seeded.optimize.self_calib_iters = 4;
                            }
                            match aurastitch_core::ba::solve_observations_tracks_v2(
                                &seeded,
                                aurastitch_core::ba::BaOptions::default(),
                            ) {
                                Ok(v2)
                                    // Only switch on a meaningful improvement;
                                    // negligible wins change rendered pixels
                                    // (seam/blend placement shifts) without a
                                    // quality payoff.
                                    if v2.mean_reprojection_error
                                        < sweep.mean_reprojection_error
                                            - (sweep.mean_reprojection_error * 0.02)
                                                .max(0.25) =>
                                {
                                    tracing::info!(
                                        "kabsch-seeded V2 refine beat focal sweep: {:.3}px vs {:.3}px",
                                        v2.mean_reprojection_error,
                                        sweep.mean_reprojection_error
                                    );
                                    v2
                                }
                                Ok(v2) => {
                                    tracing::debug!(
                                        "kabsch-seeded V2 refine did not beat focal sweep:                                          {:.3}px vs {:.3}px; keeping sweep",
                                        v2.mean_reprojection_error,
                                        sweep.mean_reprojection_error
                                    );
                                    sweep
                                }
                                Err(_) => sweep,
                            }
                        }
                        None => sweep,
                    }
                }
            }
            aurastitch_core::ba_backend::BaBackend::ExternalProcess { cmd, timeout_ms } => {
                let ba = aurastitch_core::bundle_adjuster::ExternalProcessBundleAdjuster {
                    cmd,
                    timeout_ms,
                };
                ba.optimize(obs)?
            }
            aurastitch_core::ba_backend::BaBackend::Noop => {
                let ba = aurastitch_core::bundle_adjuster::NoopBundleAdjuster;
                ba.optimize(obs)?
            }
        };

        warn_cache_store_error(self.cache.put_json("ba", &key, &res));
        let backend_s = match &backend {
            aurastitch_core::ba_backend::BaBackend::InProcess => "in-process",
            aurastitch_core::ba_backend::BaBackend::Noop => "noop",
            aurastitch_core::ba_backend::BaBackend::ExternalProcess { .. } => "external",
        };
        tracing::info!(
            "compute_bundle_adjust ({}): mean_reprojection_error_px={:.3} converged={} n_cameras={}",
            backend_s,
            res.mean_reprojection_error,
            res.converged,
            res.cameras.len()
        );
        Ok(res)
    }

    /// Bundle adjustment that honors the project's persisted camera solution
    /// (`align`/`stitch` write one) when it is still valid for the current
    /// alignment inputs: the stored poses are returned as-is and no solve
    /// runs. Anything that explicitly re-optimizes (self-calibration,
    /// fixed-image keep-existing) or needs translations (rigs, viewpoint
    /// correction, stereo) re-solves as before; a stale inputs hash (edited
    /// control points, changed images) also falls through to the solver.
    ///
    /// Fresh rotation-only solves are additionally gravity-leveled when the
    /// project carries usable roll/pitch metadata priors for every image
    /// ("roughly positioned + level horizon"): the same world
    /// rotation is pre-multiplied onto every solved pose, leaving relative
    /// geometry (and the solver's reprojection metric) unchanged. Honored
    /// stored solutions are returned verbatim — they were leveled when they
    /// were persisted. The second tuple element carries the deterministic
    /// metadata-placement provenance summary (seeded priors + auto-level
    /// outcome) for solution persistence; `None` when no placement applied.
    #[cfg(test)]
    pub(crate) fn compute_bundle_adjust_with_project_solution(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        obs: &aurastitch_core::observations::schema::ObservationsV2,
        backend: aurastitch_core::ba_backend::BaBackend,
        stats: &mut PipelineRunStats,
    ) -> anyhow::Result<(
        aurastitch_core::types::BundleResultV2,
        Option<aurastitch_core::alignment::metadata_placement::MetadataPlacementSummary>,
    )> {
        self.compute_bundle_adjust_with_images(project, obs, backend, stats, None)
    }

    pub(crate) fn compute_bundle_adjust_with_images(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        obs: &aurastitch_core::observations::schema::ObservationsV2,
        backend: aurastitch_core::ba_backend::BaBackend,
        stats: &mut PipelineRunStats,
        images: Option<&[image::DynamicImage]>,
    ) -> anyhow::Result<(
        aurastitch_core::types::BundleResultV2,
        Option<aurastitch_core::alignment::metadata_placement::MetadataPlacementSummary>,
    )> {
        if let Some(solution) = project_camera_solution_result(project, obs) {
            let solver = project
                .camera_solution
                .as_ref()
                .map(|s| s.solver.as_str())
                .unwrap_or("");
            tracing::info!(
                "using persisted project camera solution (mean_reprojection_error_px={:.3}, solver='{}'); skipping BA",
                solution.mean_reprojection_error,
                solver
            );
            let placement = project
                .camera_solution
                .as_ref()
                .and_then(|s| s.placement.clone());
            return Ok((solution, placement));
        }

        let mut ba = self.compute_bundle_adjust(obs, backend, stats)?;
        let mut placement = self.level_fresh_solve(project, obs, &mut ba);
        if let Some(tilt) = self.level_from_image_lines(project, obs, &mut ba, images) {
            let summary = placement.get_or_insert_with(Default::default);
            summary.enabled = true;
            summary.auto_level_applied = true;
            summary.auto_level_source = Some("image_lines".to_string());
            summary.auto_level_mean_tilt_before_deg = tilt;
        } else if !placement.as_ref().is_some_and(|p| p.auto_level_applied) {
            if let Some(tilt) = self.level_from_camera_up(project, obs, &mut ba) {
                let summary = placement.get_or_insert_with(Default::default);
                summary.enabled = true;
                summary.auto_level_applied = true;
                summary.auto_level_source = Some("camera_up".to_string());
                summary.auto_level_mean_tilt_before_deg = tilt;
            }
        }
        self.apply_level_second_pass_stage(project, obs, &mut ba);
        Ok((ba, placement))
    }

    /// Experimental, explicitly requested image-line leveling on fresh rotation-only solves.
    pub(crate) fn level_from_image_lines(
        &self,
        project: &aurastitch_project::AuraProjectV1,
        obs: &aurastitch_core::observations::schema::ObservationsV2,
        ba: &mut aurastitch_core::types::BundleResultV2,
        images: Option<&[image::DynamicImage]>,
    ) -> Option<f64> {
        let images = images?;
        if !project.metadata_placement.level_from_lines
            || project.stitch_mode != aurastitch_core::types::StitchMode::Panorama
            || project.rig.is_some()
            || project.stereo.as_ref().is_some_and(|s| s.enabled)
            || ba.cameras.iter().any(|c| {
                c.lens.as_ref().is_some_and(|lens| {
                    lens.kind != aurastitch_core::lens::LensModelKind::PinholeRadtan
                })
            })
            || !project.metadata_placement.enabled
            || !project.metadata_placement.auto_level
            || project
                .straighten_constraints
                .as_ref()
                .is_some_and(|c| !c.is_empty())
            || project
                .optimize
                .as_ref()
                .is_some_and(|o| o.level_second_pass)
            || !ba.mean_reprojection_error.is_finite()
            || ba.mean_reprojection_error >= 10.0
        {
            return None;
        }
        let (translations, fixed) = ba_pose_preservation_holds(obs);
        if translations || fixed {
            return None;
        }
        let config = aurastitch_project::build_alignment_metadata_placement_config(project);
        let plan = aurastitch_core::alignment::metadata_placement::auto_level_plan(
            &ba.cameras,
            config.as_ref(),
        );
        if !matches!(
            plan.skipped_reason,
            Some(
                "no_metadata_placement_config"
                    | "incomplete_prior_coverage"
                    | "incomplete_pitch_roll_coverage"
            )
        ) {
            return None;
        }
        let up = aurastitch_core::alignment::line_level::estimate_world_up(images, &ba.cameras)?;
        if aurastitch_core::alignment::line_level::apply_world_up(&mut ba.cameras, up) {
            let tilt = up.y.clamp(-1.0, 1.0).acos().to_degrees();
            tracing::info!("image-line auto-level: {:.3} degrees", tilt);
            return Some(tilt);
        }
        None
    }

    /// Last-resort leveling of a fresh rotation-only solve from the solved
    /// poses' mean camera-up (`camera_up_fallback_plan`), for sets that
    /// neither gravity metadata nor image lines leveled. Same eligibility as
    /// the image-line pass except that it needs no images or pinhole lenses.
    pub(crate) fn level_from_camera_up(
        &self,
        project: &aurastitch_project::AuraProjectV1,
        obs: &aurastitch_core::observations::schema::ObservationsV2,
        ba: &mut aurastitch_core::types::BundleResultV2,
    ) -> Option<f64> {
        if project.stitch_mode != aurastitch_core::types::StitchMode::Panorama
            || project.rig.is_some()
            || project.stereo.as_ref().is_some_and(|s| s.enabled)
            || !project.metadata_placement.enabled
            || !project.metadata_placement.auto_level
            || project
                .straighten_constraints
                .as_ref()
                .is_some_and(|c| !c.is_empty())
            || project
                .optimize
                .as_ref()
                .is_some_and(|o| o.level_second_pass)
            || !ba.mean_reprojection_error.is_finite()
            || ba.mean_reprojection_error >= 10.0
        {
            return None;
        }
        let (translations, fixed) = ba_pose_preservation_holds(obs);
        if translations || fixed {
            return None;
        }
        let config = aurastitch_project::build_alignment_metadata_placement_config(project);
        let plan = aurastitch_core::alignment::metadata_placement::auto_level_plan(
            &ba.cameras,
            config.as_ref(),
        );
        if !matches!(
            plan.skipped_reason,
            Some(
                "no_metadata_placement_config"
                    | "incomplete_prior_coverage"
                    | "incomplete_pitch_roll_coverage"
            )
        ) {
            return None;
        }
        let plan =
            aurastitch_core::alignment::metadata_placement::camera_up_fallback_plan(&ba.cameras);
        if !plan.applied {
            return None;
        }
        aurastitch_core::alignment::metadata_placement::apply_auto_level(&mut ba.cameras, &plan);
        tracing::info!(
            "camera-up auto-level: {:.3} degrees",
            plan.mean_up_tilt_before_deg
        );
        Some(plan.mean_up_tilt_before_deg)
    }

    /// Apply the metadata-placement auto-level plan to a fresh solve result
    /// and build the placement provenance summary. Returns `None` when the
    /// project carries no metadata placement priors. Leveling is skipped
    /// (but the seeded-priors summary is still reported) when the solve needs
    /// camera translations (rigs / viewpoint correction / stereo) or when a
    /// fixed-image keep-existing prefix pinned the stored poses — those poses
    /// are intentionally kept, and leveling them again would double-rotate.
    pub(crate) fn level_fresh_solve(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        obs: &aurastitch_core::observations::schema::ObservationsV2,
        ba: &mut aurastitch_core::types::BundleResultV2,
    ) -> Option<aurastitch_core::alignment::metadata_placement::MetadataPlacementSummary> {
        let metadata_cfg = aurastitch_project::build_alignment_metadata_placement_config(project)?;
        let num_images = obs
            .initial_cameras
            .len()
            .min(obs.image_sizes.len())
            .min(ba.cameras.len());
        let (needs_translations, keep_existing_prefix) = ba_pose_preservation_holds(obs);
        if needs_translations || keep_existing_prefix {
            return aurastitch_core::alignment::metadata_placement::summarize(
                Some(&metadata_cfg),
                metadata_cfg.priors.len() as u32,
                0,
                None,
            );
        }

        let plan = aurastitch_core::alignment::metadata_placement::auto_level_plan(
            &ba.cameras[..num_images],
            Some(&metadata_cfg),
        );
        aurastitch_core::alignment::metadata_placement::apply_auto_level(&mut ba.cameras, &plan);
        if plan.applied {
            tracing::info!(
                "metadata auto-level: rotated world by {:.3}deg (up measured by {} image(s))",
                plan.mean_up_tilt_before_deg,
                plan.images_with_pitch_roll_priors
            );
        }
        aurastitch_core::alignment::metadata_placement::summarize(
            Some(&metadata_cfg),
            metadata_cfg.priors.len() as u32,
            0,
            Some(&plan),
        )
    }
}
