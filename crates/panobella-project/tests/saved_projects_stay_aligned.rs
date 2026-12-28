//! Projects as version 0.1 saved them in December 2026, before a solution
//! could cover only the included photos. Opening one must never solve it again
//! or move its framing.
//!
//! All were made from the photos of the `real-boat` dataset: `cli_aligned` with
//! `align`, the `desktop_*` ones with the desktop app's align job, and the
//! `edited_points_*` ones by editing the first in the desktop app.

use panobella_project::{
    camera_solution_inputs_hash, camera_solution_is_current, project_enabled_only,
    PanobellaProjectV1,
};

fn fixture(name: &str) -> (PanobellaProjectV1, serde_json::Value) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/projects/saved_2026_12")
        .join(format!("{name}.json"));
    let raw = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    (PanobellaProjectV1::load_json(&path).unwrap(), raw)
}

const ALIGNED: [&str; 5] = [
    "cli_aligned",
    "desktop_aligned",
    "desktop_excluded_photo",
    "desktop_lens_groups_excluded_photo",
    "edited_points_aligned_excluded_photo",
];

#[test]
fn saved_solutions_open_fresh_with_the_same_poses_and_framing() {
    for name in ALIGNED {
        let (project, raw) = fixture(name);
        let solution = project.camera_solution.as_ref().expect(name);
        assert_eq!(
            camera_solution_inputs_hash(&project),
            raw["camera_solution"]["inputs_hash"].as_str().unwrap(),
            "{name}: the fingerprint must stay what it was"
        );
        assert_eq!(
            serde_json::to_value(solution).unwrap(),
            raw["camera_solution"],
            "{name}"
        );
        assert_eq!(
            serde_json::to_value(&project.editor).unwrap(),
            raw["editor"],
            "{name}: framing"
        );
    }
}

/// The project a render gets has the poses of the included photos under their
/// new numbers, and its own fingerprint.
#[test]
fn a_render_gets_the_positions_of_the_included_photos() {
    for name in ALIGNED {
        let (project, _) = fixture(name);
        assert!(camera_solution_is_current(&project), "{name}");
        let (included, _) = project_enabled_only(&project);
        assert!(camera_solution_is_current(&included), "{name}");
        let all = &project.camera_solution.as_ref().unwrap().poses;
        let poses = &included.camera_solution.as_ref().unwrap().poses;
        let kept: Vec<_> = project.images.iter().filter(|i| i.enabled).collect();
        assert_eq!(poses.len(), kept.len(), "{name}");
        for (now, image) in kept.iter().enumerate() {
            assert_eq!(
                poses[&(now as u32)].rotation,
                all[&image.id].rotation,
                "{name}"
            );
        }
    }
}

#[test]
fn a_photo_without_a_position_makes_the_solution_old_once_it_is_included() {
    let (mut project, _) = fixture("cli_aligned");
    let solution = project.camera_solution.as_mut().unwrap();
    solution.poses.remove(&3);
    assert!(!camera_solution_is_current(&project));
    project.images[3].enabled = false;
    assert!(camera_solution_is_current(&project));
    assert!(project_enabled_only(&project).0.camera_solution.is_some());

    // An edited input makes it old, whether or not a photo is left out.
    project.images[0].viewpoint_correction = true;
    assert!(!camera_solution_is_current(&project));
    assert!(project_enabled_only(&project).0.camera_solution.is_none());
}

/// Checking the files on disk must not make the positions old because a photo
/// that is left out has gone.
#[test]
fn a_missing_file_only_matters_for_an_included_photo() {
    let boats = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../panobella-tests/datasets/real-boat");
    let (mut project, _) = fixture("desktop_excluded_photo");
    project.images[5].image.path = "gone.jpg".into();
    panobella_project::refresh_image_hash_identities(&boats, &mut project);
    assert!(camera_solution_is_current(&project));
    project.images[5].enabled = true;
    panobella_project::refresh_image_hash_identities(&boats, &mut project);
    assert!(!camera_solution_is_current(&project));
}

/// Painted seams name photos by position, which leaving one out changes.
#[test]
fn painted_seams_follow_the_included_photos() {
    use panobella_project::{
        read_seam_constraint_asset_png, write_seam_constraint_asset_png, SeamConstraintRasterV1,
    };
    let dir = tempfile::tempdir().unwrap();
    let (mut project, _) = fixture("cli_aligned");
    let painted = SeamConstraintRasterV1 {
        canvas_width: 5,
        canvas_height: 1,
        pins: vec![0, 1, 2, 3, 4],
    };
    let layer = write_seam_constraint_asset_png(dir.path(), &painted).unwrap();
    project.seam_constraints = Some(layer);
    let pins = |p: &PanobellaProjectV1| {
        read_seam_constraint_asset_png(dir.path(), p.seam_constraints.as_ref().unwrap())
            .unwrap()
            .pins
    };
    assert_eq!(pins(&project), [0, 1, 2, 3, 4]);
    project.images[1].enabled = false;
    let (mut included, _) = project_enabled_only(&project);
    assert_eq!(pins(&included), [0, 1, 0, 2, 3]);
    included.images[0].enabled = false;
    assert_eq!(pins(&project_enabled_only(&included).0), [0, 0, 0, 1, 2]);
}

/// The user moved points and did not align again: that must stay visible.
#[test]
fn a_solution_older_than_the_points_stays_old() {
    let (project, raw) = fixture("edited_points_not_aligned");
    assert_ne!(
        camera_solution_inputs_hash(&project),
        raw["camera_solution"]["inputs_hash"].as_str().unwrap()
    );
}
