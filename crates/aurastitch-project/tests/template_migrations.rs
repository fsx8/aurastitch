use std::path::Path;

#[test]
fn template_v0_fixture_migrates_to_v1() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("template_v0.json");
    std::fs::write(
        &p,
        include_str!("fixtures/templates/template_v0.json").as_bytes(),
    )
    .unwrap();

    let t = aurastitch_project::TemplateV1::load_json(Path::new(&p)).unwrap();
    assert_eq!(t.version, 1);
    assert_eq!(t.app_version_min, "0.0.0");
    assert_eq!(t.name, "legacy-template");
    assert!(t.settings.optimize.is_none());
    assert!(t.settings.lens_groups.is_empty());
    assert_eq!(t.settings.output.format, "jpg");
    assert_eq!(t.settings.editor.output_width, 1024);
    assert_eq!(t.settings.editor.output_height, 512);

    // Deterministic serialize roundtrip.
    let a = serde_json::to_string_pretty(&t).unwrap();
    let b = serde_json::to_string_pretty(&t).unwrap();
    assert_eq!(a, b);
}
