mod common;

use tempfile::tempdir;

fn read_json_stdout(output: &std::process::Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "status={:?} stderr={} stdout={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn review_export_writes_bundle_and_manifest_is_deterministic() {
    let tmp = tempdir().unwrap();
    let proj_dir = tmp.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let cache_dir = tmp.path().join("cache");
    let zip_path = tmp.path().join("review.zip");

    let written = panobella_project::samples::write_sample_project(
        panobella_project::samples::SampleProjectKind::TutorialTiny,
        &proj_dir,
    )
    .unwrap();
    let project_path = written.project_path;

    // Add an annotation so the bundle contains non-empty annotations.json.
    let mut p = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    p.editor_ui.annotations = panobella_project::annotations::AnnotationDocumentV1 {
        version: 1,
        layers: vec![panobella_project::annotations::AnnotationLayerV1 {
            id: "layer0".to_string(),
            name: "Review".to_string(),
            visible: true,
            locked: false,
            annotations: vec![panobella_project::annotations::AnnotationV1 {
                id: "ann0".to_string(),
                label: "".to_string(),
                geometry: panobella_project::annotations::AnnotationGeometryV1::Note {
                    space: panobella_project::annotations::AnnotationSpaceV1::OutputUv,
                    anchor: [0.5, 0.5],
                    text: "check seam".to_string(),
                },
                style: Default::default(),
            }],
        }],
        deleted_annotation_ids: vec![],
        deleted_layer_ids: vec![],
    };
    p.save_json(&project_path).unwrap();

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("review")
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&zip_path)
        .arg("--cache-dir")
        .arg(&cache_dir)
        .arg("--created-at")
        .arg("2026-01-01T00:00:00Z")
        .output()
        .unwrap();
    let v = read_json_stdout(&out);
    assert_eq!(v.get("version").and_then(|x| x.as_u64()), Some(1));
    assert!(zip_path.is_file());

    // Re-export to a second zip and compare manifest output exactly.
    let zip_path2 = tmp.path().join("review2.zip");
    let out2 = common::command(bin)
        .arg("review")
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&zip_path2)
        .arg("--cache-dir")
        .arg(&cache_dir)
        .arg("--created-at")
        .arg("2026-01-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert_eq!(out.stdout, out2.stdout);
}

#[test]
fn review_import_merges_annotations_and_conflicts_are_explicit() {
    let tmp = tempdir().unwrap();
    let proj_a = tmp.path().join("a");
    let proj_b = tmp.path().join("b");
    std::fs::create_dir_all(&proj_a).unwrap();
    std::fs::create_dir_all(&proj_b).unwrap();

    let written_a = panobella_project::samples::write_sample_project(
        panobella_project::samples::SampleProjectKind::TutorialTiny,
        &proj_a,
    )
    .unwrap();
    let written_b = panobella_project::samples::write_sample_project(
        panobella_project::samples::SampleProjectKind::TutorialTiny,
        &proj_b,
    )
    .unwrap();

    let zip_path = tmp.path().join("review.zip");
    let cache_dir = tmp.path().join("cache");

    // Project A has an annotation with a stable id.
    let mut p_a =
        panobella_project::PanobellaProjectV1::load_json(&written_a.project_path).unwrap();
    p_a.editor_ui.annotations = panobella_project::annotations::AnnotationDocumentV1 {
        version: 1,
        layers: vec![panobella_project::annotations::AnnotationLayerV1 {
            id: "layer0".to_string(),
            name: "Review".to_string(),
            visible: true,
            locked: false,
            annotations: vec![panobella_project::annotations::AnnotationV1 {
                id: "ann0".to_string(),
                label: "".to_string(),
                geometry: panobella_project::annotations::AnnotationGeometryV1::Note {
                    space: panobella_project::annotations::AnnotationSpaceV1::OutputUv,
                    anchor: [0.25, 0.25],
                    text: "incoming".to_string(),
                },
                style: Default::default(),
            }],
        }],
        deleted_annotation_ids: vec![],
        deleted_layer_ids: vec![],
    };
    p_a.save_json(&written_a.project_path).unwrap();

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out_export = common::command(bin)
        .arg("review")
        .arg("export")
        .arg("--project")
        .arg(&written_a.project_path)
        .arg("--out")
        .arg(&zip_path)
        .arg("--cache-dir")
        .arg(&cache_dir)
        .arg("--created-at")
        .arg("2026-01-01T00:00:00Z")
        .output()
        .unwrap();
    let _ = read_json_stdout(&out_export);
    assert!(zip_path.is_file());

    // Import into project B; should succeed (no conflicts) and add annotation.
    let out_import = common::command(bin)
        .arg("review")
        .arg("import")
        .arg("--project")
        .arg(&written_b.project_path)
        .arg("--bundle")
        .arg(&zip_path)
        .output()
        .unwrap();
    let _v = read_json_stdout(&out_import);
    let p_b = panobella_project::PanobellaProjectV1::load_json(&written_b.project_path).unwrap();
    assert_eq!(p_b.editor_ui.annotations.layers.len(), 1);
    assert_eq!(p_b.editor_ui.annotations.layers[0].annotations.len(), 1);

    // Create a conflicting local annotation in B.
    let mut p_b2 = p_b.clone();
    p_b2.editor_ui.annotations.layers[0].annotations[0].geometry =
        panobella_project::annotations::AnnotationGeometryV1::Note {
            space: panobella_project::annotations::AnnotationSpaceV1::OutputUv,
            anchor: [0.25, 0.25],
            text: "local".to_string(),
        };
    p_b2.save_json(&written_b.project_path).unwrap();

    let out_conflict = common::command(bin)
        .arg("review")
        .arg("import")
        .arg("--project")
        .arg(&written_b.project_path)
        .arg("--bundle")
        .arg(&zip_path)
        .output()
        .unwrap();
    assert!(!out_conflict.status.success());
    let stderr = String::from_utf8_lossy(&out_conflict.stderr);
    assert!(
        stderr.contains("annotation merge conflicts"),
        "stderr={stderr}"
    );

    // Resolve by taking incoming.
    let out_resolve = common::command(bin)
        .arg("review")
        .arg("import")
        .arg("--project")
        .arg(&written_b.project_path)
        .arg("--bundle")
        .arg(&zip_path)
        .arg("--annotation-on-conflict")
        .arg("take-incoming")
        .output()
        .unwrap();
    let _ = read_json_stdout(&out_resolve);
    let p_b3 = panobella_project::PanobellaProjectV1::load_json(&written_b.project_path).unwrap();
    let got_text = match &p_b3.editor_ui.annotations.layers[0].annotations[0].geometry {
        panobella_project::annotations::AnnotationGeometryV1::Note { text, .. } => text.clone(),
        _ => "".to_string(),
    };
    assert_eq!(got_text, "incoming");
}
