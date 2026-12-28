use std::collections::BTreeMap;

use crate::PanobellaProjectV1;

/// Enabled-only projection of `project`: drops images with
/// `enabled == false`, renumbers the remaining ids contiguously from 0, and
/// remaps every id-keyed structure via
/// [`remap_project_image_indices_inplace`]. A current camera solution comes
/// along with the poses of the remaining images, stamped for the smaller
/// project (ADR-0063); an old one is dropped. Projects with no disabled images
/// come back as a plain clone.
///
/// Every consumer of a project that feeds a render/solve must go through
/// this: the desktop already normalizes before handing projects to the
/// pipeline, and a disabled image (a bad frame, a lens-cap shot) must not
/// silently join the panorama.
pub fn project_enabled_only(
    project: &PanobellaProjectV1,
) -> (PanobellaProjectV1, BTreeMap<u32, u32>) {
    if project.images.iter().all(|img| img.enabled) {
        return (project.clone(), BTreeMap::new());
    }
    let mut old_to_new = BTreeMap::new();
    let mut images = Vec::with_capacity(project.images.len());
    for img in &project.images {
        if !img.enabled {
            continue;
        }
        let new_id = images.len() as u32;
        old_to_new.insert(img.id, new_id);
        let mut cloned = img.clone();
        cloned.id = new_id;
        images.push(cloned);
    }
    let mut out = project.clone();
    out.images = images;
    remap_project_image_indices_inplace(&mut out, &old_to_new);
    if crate::camera_solution_is_current(project) {
        if let Some(mut solution) = project.camera_solution.clone() {
            solution.poses = std::mem::take(&mut solution.poses)
                .into_iter()
                .filter_map(|(id, pose)| Some((*old_to_new.get(&id)?, pose)))
                .collect();
            solution.inputs_hash = crate::camera_solution_inputs_hash(&out);
            out.camera_solution = Some(solution);
        }
    }
    (out, old_to_new)
}

/// Remap all image-indexed references in the project.
///
/// This does **not** reorder or renumber `project.images`; callers are
/// expected to update `project.images` separately. References to image IDs
/// missing from `old_to_new` are dropped/disabled where possible — intended
/// for operations like remove/reorder/append where some references may
/// become invalid. The stored camera solution is dropped: its poses are
/// keyed by the old id layout (and its inputs hash covers ids/order).
pub fn remap_project_image_indices_inplace(
    project: &mut PanobellaProjectV1,
    old_to_new: &BTreeMap<u32, u32>,
) {
    // Masks.
    let mut new_masks = BTreeMap::new();
    for (old_id, mr) in std::mem::take(&mut project.masks) {
        if let Some(new_id) = old_to_new.get(&old_id).copied() {
            new_masks.insert(new_id, mr);
        }
    }
    project.masks = new_masks;

    // Control point assistant exclusion rects.
    let mut new_rects = BTreeMap::new();
    for (old_id, rects) in std::mem::take(&mut project.control_point_assistant.exclusion_rects) {
        if let Some(new_id) = old_to_new.get(&old_id).copied() {
            new_rects.insert(new_id, rects);
        }
    }
    project.control_point_assistant.exclusion_rects = new_rects;

    // Metadata placement image map.
    let mut new_metadata_placement = BTreeMap::new();
    for (old_id, mut placement) in std::mem::take(&mut project.metadata_placement.images) {
        if let Some(new_id) = old_to_new.get(&old_id).copied() {
            if let Some(prior) = placement.prior.as_mut() {
                prior.image_idx = new_id;
            }
            new_metadata_placement.insert(new_id, placement);
        }
    }
    project.metadata_placement.images = new_metadata_placement;

    // Per-image response-curve selections (keyed by image id like masks).
    let mut new_curves = BTreeMap::new();
    for (old_id, sel) in std::mem::take(&mut project.image_response_curves) {
        if let Some(new_id) = old_to_new.get(&old_id).copied() {
            new_curves.insert(new_id, sel);
        }
    }
    project.image_response_curves = new_curves;

    // Patches.
    for p in &mut project.patches {
        if let panobella_core::patch::PatchSource::Image { image_id, .. } = &mut p.source {
            if let Some(new_id) = old_to_new.get(image_id).copied() {
                *image_id = new_id;
            } else {
                // If the referenced image no longer exists, disable this patch.
                p.enabled = false;
            }
        }
    }

    // Straighten constraints.
    if let Some(constraints) = &mut project.straighten_constraints {
        constraints.retain_mut(|c| match c {
            panobella_core::types::StraightenConstraint::VerticalLine { image_idx, .. }
            | panobella_core::types::StraightenConstraint::HorizontalLine { image_idx, .. } => {
                if let Some(new) = old_to_new.get(image_idx).copied() {
                    *image_idx = new;
                    true
                } else {
                    false
                }
            }
        });
        if constraints.is_empty() {
            project.straighten_constraints = None;
        }
    }

    fn remap_cps(
        cps: &mut panobella_core::control_points::ControlPoints,
        old_to_new: &BTreeMap<u32, u32>,
    ) {
        match cps {
            panobella_core::control_points::ControlPoints::V1(v) => {
                v.points.retain_mut(|cp| {
                    let Some(ni) = old_to_new.get(&cp.image_i).copied() else {
                        return false;
                    };
                    let Some(nj) = old_to_new.get(&cp.image_j).copied() else {
                        return false;
                    };
                    cp.image_i = ni;
                    cp.image_j = nj;
                    true
                });
            }
            panobella_core::control_points::ControlPoints::V2(v) => {
                v.points.retain_mut(|p| {
                    let panobella_core::control_points::ImageRef::Index(i) = &p.image else {
                        return true;
                    };
                    let Some(n) = old_to_new.get(i).copied() else {
                        return false;
                    };
                    p.image = panobella_core::control_points::ImageRef::Index(n);
                    true
                });
            }
        }
    }

    if let Some(cps) = &mut project.control_points {
        remap_cps(cps, old_to_new);
    }
    if let Some(sp) = &mut project.stitch_params {
        if let Some(cps) = &mut sp.control_points {
            remap_cps(cps, old_to_new);
        }
    }

    // Planar/mosaic reference image id.
    if let Some(ref_id) = project.planar.reference_image_id {
        project.planar.reference_image_id = old_to_new.get(&ref_id).copied();
    }

    // Optimize.fixed_images.
    if let Some(opt) = project.optimize.as_mut() {
        let mut new_fixed: Vec<u32> = Vec::new();
        for &old in &opt.fixed_images {
            if let Some(new) = old_to_new.get(&old).copied() {
                new_fixed.push(new);
            }
        }
        new_fixed.sort();
        new_fixed.dedup();
        opt.fixed_images = new_fixed;

        // Optimizer excluded images hold original-session image ids
        // like fixed_images does; without remapping, an exclusion would pin
        // the WRONG image's pose after enabled-only renumbering.
        if let Some(excluded) = &mut opt.excluded_images {
            let mut new_excluded: Vec<u32> = Vec::new();
            for &old in excluded.iter() {
                if let Some(new) = old_to_new.get(&old).copied() {
                    new_excluded.push(new);
                }
            }
            new_excluded.sort();
            new_excluded.dedup();
            *excluded = new_excluded;
        }

        // Per-image viewpoint modes hold
        // original-session image ids like excluded_images does; without
        // remapping, a Reset/Keep mode would pin the WRONG image after
        // enabled-only renumbering. BTreeMap iteration is ordered, so the
        // remap stays deterministic; an emptied map collapses back to `None`
        // (= every image Optimize).
        if let Some(modes) = opt.viewpoint_modes.take() {
            let mut new_modes = BTreeMap::new();
            for (old, mode) in modes {
                if let Some(&new) = old_to_new.get(&old) {
                    new_modes.insert(new, mode);
                }
            }
            opt.viewpoint_modes = if new_modes.is_empty() {
                None
            } else {
                Some(new_modes)
            };
        }
    }

    // Photometric exposure reference.
    if let Some(old) = project.photometric.exposure_reference_id {
        project.photometric.exposure_reference_id = old_to_new.get(&old).copied();
    }

    // Photometric exclusions (08b per-image checklist) hold original-session
    // image ids like optimize.excluded_images does; without remapping, an
    // exclusion would hold out the WRONG image after enabled-only
    // renumbering.
    if let Some(excluded) = &mut project.photometric.excluded_images {
        let mut new_excluded: Vec<u32> = Vec::new();
        for &old in excluded.iter() {
            if let Some(new) = old_to_new.get(&old).copied() {
                new_excluded.push(new);
            }
        }
        new_excluded.sort();
        new_excluded.dedup();
        *excluded = new_excluded;
    }

    // Rigs.
    if let Some(rig) = project.rig.as_mut() {
        for inst in &mut rig.instances {
            let mut new_slots = BTreeMap::new();
            for (slot_id, old_img) in std::mem::take(&mut inst.slots) {
                if let Some(new_img) = old_to_new.get(&old_img).copied() {
                    new_slots.insert(slot_id, new_img);
                }
            }
            inst.slots = new_slots;
        }
        // Best-effort cleanup: drop empty instances.
        rig.instances.retain(|i| !i.slots.is_empty());
        if rig.instances.is_empty() {
            // Keep the rig definition even if instances are empty.
        }
    }

    // Painted seam pins name images by position. The sidecar stays as it is;
    // reading it translates the pins.
    if let Some(sc) = project.seam_constraints.as_mut() {
        sc.remap_images(old_to_new);
    }

    // A stored camera solution is keyed and posed for the OLD id layout.
    // Its inputs hash would reject it anyway (ids/order feed the hash), but
    // dropping it here keeps the stale blob from lingering in saved projects
    // or briefly misleading consumers that consult it before the staleness
    // check.
    project.camera_solution = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn minimal_panobella_project() -> crate::PanobellaProjectV1 {
        crate::PanobellaProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: Default::default(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: Default::default(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: Default::default(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: Default::default(),
            output: Default::default(),
            color_management: Default::default(),
            metadata: Default::default(),
            metadata_placement: Default::default(),
            editor: Default::default(),
            parallax: Default::default(),
            editor_ui: Default::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        }
    }

    #[test]
    fn excluded_images_remap_with_enabled_only_renumbering() {
        // Images 0,2,4 enabled of 0..5 → old ids {0,2,4} map to new {0,1,2};
        // an exclusion of old 4 must follow its image to new 1, and an
        // exclusion of old 1 (disabled) must be dropped — never silently
        // shift onto a different image.
        let mut project = minimal_panobella_project();
        project.optimize = Some(crate::ProjectOptimizeV1 {
            fixed_images: vec![0],
            excluded_images: Some(vec![1, 4]),
            ..Default::default()
        });

        let mut old_to_new = BTreeMap::new();
        old_to_new.insert(0u32, 0u32);
        old_to_new.insert(2u32, 1u32);
        old_to_new.insert(4u32, 2u32);

        remap_project_image_indices_inplace(&mut project, &old_to_new);

        let opt = project.optimize.as_ref().unwrap();
        assert_eq!(opt.fixed_images, vec![0]);
        assert_eq!(opt.excluded_images, Some(vec![2]));
    }

    #[test]
    fn viewpoint_modes_remap_with_enabled_only_renumbering() {
        // Same renumbering as the exclusions test: a Reset on old 4 must
        // follow its image to new 2, a Keep on old 1 (disabled) is dropped,
        // and an emptied map collapses back to None (= every image Optimize).
        use panobella_core::observations::schema::ImageViewpointMode;
        let mut project = minimal_panobella_project();
        project.optimize = Some(crate::ProjectOptimizeV1 {
            viewpoint_modes: Some(BTreeMap::from([
                (1, ImageViewpointMode::Keep),
                (4, ImageViewpointMode::Reset),
            ])),
            ..Default::default()
        });

        let mut old_to_new = BTreeMap::new();
        old_to_new.insert(0u32, 0u32);
        old_to_new.insert(2u32, 1u32);
        old_to_new.insert(4u32, 2u32);

        remap_project_image_indices_inplace(&mut project, &old_to_new);

        let opt = project.optimize.as_ref().unwrap();
        assert_eq!(
            opt.viewpoint_modes,
            Some(BTreeMap::from([(2, ImageViewpointMode::Reset)]))
        );
    }

    #[test]
    fn photometric_excluded_images_remap_with_enabled_only_renumbering() {
        // Same renumbering as the optimize exclusions test: old 4 → new 2 is
        // kept (old 4 = new 2), old 1 (disabled) is dropped, old 0 stays.
        let mut project = minimal_panobella_project();
        project.photometric.excluded_images = Some(vec![0, 1, 4]);

        let mut old_to_new = BTreeMap::new();
        old_to_new.insert(0u32, 0u32);
        old_to_new.insert(2u32, 1u32);
        old_to_new.insert(4u32, 2u32);

        remap_project_image_indices_inplace(&mut project, &old_to_new);

        assert_eq!(project.photometric.excluded_images, Some(vec![0, 2]));
    }
}
