//! Fixture-driven tests for the PTGui `.pts` → project pose bridge
//! (`aurastitch_project::ptgui_pose_bridge`), run against two project files
//! written by PTGui 12.27 (`fixtures/ptgui_projects/`): angles, lens facts and
//! control points only.
//!
//! The convention self-check numbers pin the empirical yaw/pitch/roll
//! mapping: PTGui's own control points must stay at their historical
//! residual under the converted poses (~0.9 px on this handheld dataset),
//! while a wrong convention is orders of magnitude worse.

use aurastitch_core::interop::pts_json::PtsDocument;
use aurastitch_project::ptgui_pose_bridge::{
    apply_ptgui_poses, convert_ptgui_geometry, plan_editor_geometry, read_ptgui_project_facts,
};
use aurastitch_project::{ImageRef, ProjectImageV1};

const FIXTURE_PTS: &str = "fixtures/ptgui_projects/real_boat.pts";
const BOAT_IMAGES: [&str; 6] = [
    "datasets/real-boat/boat1.jpg",
    "datasets/real-boat/boat2.jpg",
    "datasets/real-boat/boat3.jpg",
    "datasets/real-boat/boat4.jpg",
    "datasets/real-boat/boat5.jpg",
    "datasets/real-boat/boat6.jpg",
];

fn fixture_facts() -> aurastitch_project::ptgui_pose_bridge::PtGuiProjectFacts {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let raw = std::fs::read_to_string(manifest_dir.join(FIXTURE_PTS)).expect("fixture .pts");
    let doc = PtsDocument::from_str(&raw).expect("fixture envelope");
    read_ptgui_project_facts(&doc).expect("fixture facts")
}

fn boat_project(project_dir: &std::path::Path) -> aurastitch_project::AuraProjectV1 {
    let images: Vec<ProjectImageV1> = BOAT_IMAGES
        .iter()
        .enumerate()
        .map(|(id, rel)| ProjectImageV1 {
            id: id as u32,
            image: ImageRef {
                path: project_dir.join(rel),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: None,
            exposure_group_id: None,
            wb_group_id: None,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0.0,
            enabled: true,
            viewpoint_correction: false,
            priority: 0,
            blend_priority: 100,
            exposure_gain_rgb: None,
            bracket_id: None,
            exposure_value: None,
            embedded_lens_profile: None,
            unplaced: None,
        })
        .collect();
    aurastitch_project::fixture_project(images)
}

#[test]
fn fixture_converts_with_expected_numbers() {
    let facts = fixture_facts();
    assert_eq!(facts.images.len(), 6);
    assert_eq!(facts.control_points.len(), 153, "the fixture CP count");
    assert_eq!(facts.skipped_control_points, 0);
    assert_eq!(facts.panorama.projection, "cylindrical");
    assert!(
        (facts.panorama.hfov_deg - 136.0561825609434).abs() < 1e-9,
        "hfov {}",
        facts.panorama.hfov_deg
    );

    let conv = convert_ptgui_geometry(&facts).expect("converts");
    // Derived focal: 26.0496 mm on a 26.681 mm diagonal at 768×512.
    assert!(
        (conv.focal_length_px - 901.174).abs() < 0.05,
        "focal {} px",
        conv.focal_length_px
    );
    // Convention self-check: the converted poses must reproduce the .pts CP
    // geometry at PTGui's own misfit level (~0.9 px on this handheld set;
    // the reverse composition order leaves ~6 px, a wrong sign 400-600 px).
    assert!(
        conv.mean_control_point_residual_px < 2.0,
        "self-check residual {} px",
        conv.mean_control_point_residual_px
    );
    assert!(
        conv.mean_control_point_residual_px > 0.1,
        "self-check residual {} px unexpectedly perfect — the fixture CPs carry real misfit",
        conv.mean_control_point_residual_px
    );
}

/// The real fixture's stored angles must be the empirically derived mapping:
/// negating the yaw (the closest wrong candidate) must be
/// catastrophically worse than the accepted mapping.
#[test]
fn fixture_rejects_wrong_yaw_sign() {
    let mut facts = fixture_facts();
    for img in &mut facts.images {
        img.yaw_deg = -img.yaw_deg;
    }
    let conv = convert_ptgui_geometry(&facts).expect("converts");
    assert!(
        conv.mean_control_point_residual_px > 100.0,
        "wrong-sign convention must fail loudly, got {} px",
        conv.mean_control_point_residual_px
    );
}

#[test]
fn fixture_applies_to_project_and_editor_plan_matches_recipe() {
    let facts = fixture_facts();
    let conv = convert_ptgui_geometry(&facts).expect("converts");
    let plan = plan_editor_geometry(&facts, 2140, 716).expect("plan");
    // PTGui raster 2140×716 across 136.056° → f_out 901.19 px → full
    // cylinder ceil-to-even 5664 px wide, crop centered on yaw 0 / pitch 0.
    assert_eq!(plan.canvas_width, 5664);
    assert_eq!(plan.canvas_height, 716);
    assert_eq!(plan.crop.width, 2140);
    assert_eq!(plan.crop.height, 716);
    assert_eq!(plan.crop.x, 1762);
    assert_eq!(plan.crop.y, 0);

    let tmp = tempfile::tempdir().expect("tempdir");
    let mut project = boat_project(tmp.path());
    let report =
        apply_ptgui_poses(&mut project, tmp.path(), &facts, &conv, &plan).expect("bridge applies");
    assert_eq!(report.image_count, 6);
    assert_eq!(report.control_point_count, 153);
    assert_eq!(report.solver, "import-ptgui-poses");
    assert!(
        !report.lens_notes.is_empty(),
        "fixture carries a/b/c + shift notes"
    );

    // The persisted solution must be internally consistent: the inputs hash
    // recomputes to the stored value (matching => render skips BA), and the
    // poses cover every image.
    let solution = project.camera_solution.as_ref().expect("solution");
    assert_eq!(solution.version, 2);
    assert_eq!(solution.poses.len(), 6);
    assert_eq!(
        aurastitch_project::camera_solution_inputs_hash(&project),
        solution.inputs_hash,
        "stored inputs hash must match the bridged project state"
    );
    // Poses carry the PTGui focal and the derived rotation (identity check
    // via the known first-image yaw).
    let pose0 = &solution.poses[&0];
    assert!((pose0.focal_length_px - conv.focal_length_px).abs() < 1e-9);
    assert!(pose0.lens.is_none(), "pinhole poses");

    // Control points carry the converted PTGui geometry in project indices.
    let cps = match project.control_points.as_ref().expect("cps") {
        aurastitch_core::control_points::ControlPoints::V1(v) => &v.points,
        other => panic!("expected V1 control points, got {other:?}"),
    };
    assert_eq!(cps.len(), 153);
    assert!(cps.iter().all(|cp| cp.image_i < 6 && cp.image_j < 6));

    // Editor state carries the bridged output geometry.
    assert_eq!(
        project.editor.projection,
        aurastitch_core::Projection::Cylindrical
    );
    assert_eq!(project.editor.output_width, 5664);
    assert_eq!(project.editor.crop_rect, Some(plan.crop));

    // The bridged project must survive save/load round-trip with the same
    // inputs hash (the render pipeline reloads the JSON).
    let path = tmp.path().join("bridged.json");
    project.save_json(&path).expect("save");
    let reloaded = aurastitch_project::AuraProjectV1::load_json(&path).expect("reload");
    assert_eq!(
        aurastitch_project::camera_solution_inputs_hash(&reloaded),
        reloaded
            .camera_solution
            .as_ref()
            .expect("solution survives")
            .inputs_hash,
        "reloaded project must still honor the bridged solution"
    );
}

#[test]
fn fixture_filename_mismatch_is_an_error() {
    let facts = fixture_facts();
    let conv = convert_ptgui_geometry(&facts).expect("converts");
    let plan = plan_editor_geometry(&facts, 2140, 716).expect("plan");
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut project = boat_project(tmp.path());
    // Rename one image so the .pts filename match fails.
    project.images[2].image.path = tmp.path().join("datasets/real-boat/not-boat3.jpg");
    let err = apply_ptgui_poses(&mut project, tmp.path(), &facts, &conv, &plan);
    assert!(err.is_err(), "unmatched filenames must error");
    assert!(err.unwrap_err().to_string().contains("boat3.jpg"));
}

// ---------------------------------------------------------------------------
// Pitched cameras: the composition order
// ---------------------------------------------------------------------------

/// Geometry of a PTGui 12.27 alignment with cameras pitched up to 12.5° (7
/// frames, 353 control points; angles, lens facts and points only). The boat
/// fixture is nearly unpitched, where the composition orders are hard to tell
/// apart.
const PITCHED_PTS: &str = "fixtures/ptgui_projects/pitched.pts";

type Mat3 = [[f64; 3]; 3];

fn matmul(a: &Mat3, b: &Mat3) -> Mat3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

/// Rotation about axis 0 (x), 1 (y) or 2 (z).
fn axis_rotation(axis: usize, angle_deg: f64) -> Mat3 {
    let (s, c) = angle_deg.to_radians().sin_cos();
    let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut m = [[0.0; 3]; 3];
    m[axis][axis] = 1.0;
    m[i][i] = c;
    m[j][j] = c;
    m[i][j] = -s;
    m[j][i] = s;
    m
}

/// All 6 composition orders × 8 sign choices, scored on PTGui's own control
/// points: `Ry(yaw)·Rx(−pitch)·Rz(−roll)` must win clearly and be what the
/// bridge ships.
#[test]
fn pitched_fixture_fits_one_composition_order() {
    use aurastitch_project::ptgui_pose_bridge::ptgui_ypr_to_rotation;

    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let raw = std::fs::read_to_string(manifest_dir.join(PITCHED_PTS)).expect("fixture .pts");
    let facts = read_ptgui_project_facts(&PtsDocument::from_str(&raw).expect("envelope"))
        .expect("fixture facts");
    assert_eq!((facts.images.len(), facts.control_points.len()), (7, 353));
    let conv = convert_ptgui_geometry(&facts).expect("converts");

    // Median angular residual in pixels (pinhole; the lens a/b/c and shift
    // stay unconverted, so about 7 px remain).
    let median = |poses: &[Mat3]| -> f64 {
        let ray = |image: u32, p: [f64; 2]| -> [f64; 3] {
            let img = &facts.images[image as usize];
            let v = [
                p[0] - (f64::from(img.width) - 1.0) * 0.5,
                (f64::from(img.height) - 1.0) * 0.5 - p[1],
                conv.focal_length_px,
            ];
            let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
            let r = &poses[image as usize];
            std::array::from_fn(|i| (0..3).map(|k| r[i][k] * v[k]).sum::<f64>() / n)
        };
        let mut all: Vec<f64> = facts
            .control_points
            .iter()
            .map(|cp| {
                let (a, b) = (ray(cp.image_i, cp.point_i), ray(cp.image_j, cp.point_j));
                let dot: f64 = (0..3).map(|k| a[k] * b[k]).sum();
                dot.clamp(-1.0, 1.0).acos() * conv.focal_length_px
            })
            .collect();
        all.sort_by(f64::total_cmp);
        all[all.len() / 2]
    };

    let mut scored = Vec::new();
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        for signs in 0..8u32 {
            let sign = |axis: usize| if signs & (1 << axis) == 0 { 1.0 } else { -1.0 };
            let poses: Vec<Mat3> = facts
                .images
                .iter()
                .map(|img| {
                    // x takes pitch, y yaw, z roll.
                    let angle = [img.pitch_deg, img.yaw_deg, img.roll_deg];
                    let [a, b, c] = order.map(|axis| axis_rotation(axis, sign(axis) * angle[axis]));
                    matmul(&a, &matmul(&b, &c))
                })
                .collect();
            let signs = [sign(0), sign(1), sign(2)];
            scored.push((median(&poses), order, signs));
        }
    }
    scored.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (best, order, signs) = scored[0];
    assert_eq!((order, signs), ([1, 0, 2], [-1.0, 1.0, -1.0]));
    assert!(
        best < 10.0 && scored[1].0 > 4.0 * best,
        "best {best} px, runner-up {} px",
        scored[1].0
    );

    let shipped: Vec<Mat3> = conv.poses.iter().map(|p| p.rotation).collect();
    assert!((median(&shipped) - best).abs() < 1e-9);
    for (img, pose) in facts.images.iter().zip(&shipped) {
        assert_eq!(
            *pose,
            ptgui_ypr_to_rotation(img.yaw_deg, img.pitch_deg, img.roll_deg)
        );
    }
}
