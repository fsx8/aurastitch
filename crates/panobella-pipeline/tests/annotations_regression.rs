use panobella_pipeline::Pipeline;
use sha2::Digest as _;

#[test]
fn annotation_only_project_changes_do_not_affect_final_pixels() {
    let _ = tracing_subscriber::fmt::try_init();

    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    let cache_dir = dir.path().join("cache");
    std::fs::create_dir_all(&proj_dir).unwrap();

    let written = panobella_project::samples::write_sample_project(
        panobella_project::samples::SampleProjectKind::TutorialTiny,
        &proj_dir,
    )
    .unwrap();

    let project_path = written.project_path;
    let mut project = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(false);

    fn render_hash(
        pipeline: &mut Pipeline,
        project_path: &std::path::Path,
        project: &panobella_project::PanobellaProjectV1,
    ) -> String {
        let mut out = panobella_core::render::InMemoryTiledOutput::default();
        pipeline
            .render_final_to_output(
                project_path,
                project,
                panobella_core::ba_backend::BaBackend::Noop,
                &mut out,
            )
            .unwrap();
        let img = out.into_image_rgba8().unwrap();
        let raw = img.into_raw();
        let mut h = sha2::Sha256::new();
        h.update(b"rgba8\0");
        h.update(&raw);
        hex::encode(h.finalize())
    }

    let a = render_hash(&mut pipeline, &project_path, &project);

    // Add a note annotation. This must not affect the render pipeline.
    project.editor_ui.annotations = panobella_project::annotations::AnnotationDocumentV1 {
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
                    anchor: [0.33, 0.44],
                    text: "looks good".to_string(),
                },
                style: Default::default(),
            }],
        }],
        deleted_annotation_ids: vec![],
        deleted_layer_ids: vec![],
    };

    let b = render_hash(&mut pipeline, &project_path, &project);
    assert_eq!(a, b, "annotation-only changes must not affect final pixels");
}
