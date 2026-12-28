use panobella_project::samples::{write_sample_project, SampleProjectKind};

#[test]
fn project_json_roundtrip_preserves_editor_view_params() {
    let dir = tempfile::tempdir().unwrap();
    let written = write_sample_project(SampleProjectKind::TutorialTiny, dir.path()).unwrap();

    let mut proj = panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();

    proj.editor.global_yaw_deg = 12.3;
    proj.editor.global_pitch_deg = -45.6;
    proj.editor.global_roll_deg = 7.0;
    proj.editor.view_offset_u = 0.125;
    proj.editor.view_offset_v = -0.0625;
    proj.editor.rectilinear_hfov_deg = Some(160.0);

    proj.save_json(&written.project_path).unwrap();
    let proj2 = panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();

    assert!((proj2.editor.global_yaw_deg - 12.3).abs() < 1e-12);
    assert!((proj2.editor.global_pitch_deg - (-45.6)).abs() < 1e-12);
    assert!((proj2.editor.global_roll_deg - 7.0).abs() < 1e-12);
    assert!((proj2.editor.view_offset_u - 0.125).abs() < 1e-12);
    assert!((proj2.editor.view_offset_v - (-0.0625)).abs() < 1e-12);
    assert!((proj2.editor.rectilinear_hfov_deg.unwrap() - 160.0).abs() < 1e-12);
}
