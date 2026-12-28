use panobella_project::samples::{write_sample_project, SampleProjectKind};

#[test]
fn project_json_roundtrip_preserves_planar_mode_and_canvas_settings() {
    let dir = tempfile::tempdir().unwrap();
    let written = write_sample_project(SampleProjectKind::TutorialTiny, dir.path()).unwrap();

    let mut proj = panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();

    proj.stitch_mode = panobella_core::types::StitchMode::PlanarMosaic;
    proj.planar.transform_model = panobella_core::types::PlanarTransformModel::Homography;
    proj.planar.reference_image_id = Some(0);

    // Treat output dimensions + crop as the planar canvas controls.
    proj.editor.output_width = 1234;
    proj.editor.output_height = 987;
    proj.editor.crop_rect = Some(panobella_core::panorama::CropRect {
        x: 12,
        y: 34,
        width: 56,
        height: 78,
    });

    // Ensure mode switches can be reversible without losing per-mode editor state.
    let mut pano_backup = proj.editor.clone();
    pano_backup.output_width = 2048;
    pano_backup.output_height = 1024;
    pano_backup.crop_rect = None;
    proj.editor_ui.editor_backup_panorama = Some(pano_backup);
    proj.editor_ui.editor_backup_planar = Some(proj.editor.clone());

    proj.save_json(&written.project_path).unwrap();
    let proj2 = panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();

    assert_eq!(
        proj2.stitch_mode,
        panobella_core::types::StitchMode::PlanarMosaic
    );
    assert_eq!(
        proj2.planar.transform_model,
        panobella_core::types::PlanarTransformModel::Homography
    );
    assert_eq!(proj2.planar.reference_image_id, Some(0));

    assert_eq!(proj2.editor.output_width, 1234);
    assert_eq!(proj2.editor.output_height, 987);
    let r = proj2.editor.crop_rect.unwrap();
    assert_eq!(r.x, 12);
    assert_eq!(r.y, 34);

    assert!(proj2.editor_ui.editor_backup_panorama.is_some());
    assert!(proj2.editor_ui.editor_backup_planar.is_some());
}
