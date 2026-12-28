use panobella_core::ba_backend::BaBackend;
use panobella_project::samples::{write_sample_project, SampleProjectKind};

#[test]
fn preview_stitches_project_from_non_ascii_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let project_root = tmp.path().join("m17-é1_日本_🧵 folder");
    let written = write_sample_project(SampleProjectKind::TutorialTiny, &project_root).unwrap();
    let project = panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();

    let cache_dir = tmp.path().join("cache-é_日本");
    let mut pipeline = panobella_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(false);

    let preview = pipeline
        .stitch_preview(&written.project_path, &project, BaBackend::InProcess)
        .unwrap();
    let img = image::load_from_memory(&preview.preview_png).unwrap();
    assert!(img.width() > 0);
    assert!(img.height() > 0);
}
