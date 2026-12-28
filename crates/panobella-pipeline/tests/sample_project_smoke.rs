use panobella_core::ba_backend::BaBackend;
use panobella_core::render::InMemoryTiledOutput;
use panobella_project::samples::{write_sample_project, SampleProjectKind};
use sha2::Digest as _;

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = sha2::Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn render_final_hash(
    project_path: &std::path::Path,
    project: &panobella_project::PanobellaProjectV1,
) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join(".panobella-cache");
    let mut pipeline = panobella_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(false);

    let mut out = InMemoryTiledOutput::default();
    pipeline
        .render_final_to_output(project_path, project, BaBackend::InProcess, &mut out)
        .unwrap();
    let rgba = out.into_image_rgba8().unwrap();
    sha256_hex(&rgba)
}

fn render_preview_hash(
    project_path: &std::path::Path,
    project: &panobella_project::PanobellaProjectV1,
) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join(".panobella-cache");
    let mut pipeline = panobella_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(false);

    let preview = pipeline
        .stitch_preview(project_path, project, BaBackend::InProcess)
        .unwrap();
    let img = image::load_from_memory(&preview.preview_png)
        .unwrap()
        .to_rgba8();
    sha256_hex(&img)
}

#[test]
fn tutorial_tiny_preview_and_final_match_golden_hashes() {
    let tmp = tempfile::tempdir().unwrap();
    let written = write_sample_project(SampleProjectKind::TutorialTiny, tmp.path()).unwrap();
    let project = panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();

    let preview_h = render_preview_hash(&written.project_path, &project);
    let final_h = render_final_hash(&written.project_path, &project);

    // Golden hashes: enforce a stable tutorial smoke output.
    // If these change, update alongside a release note + tutorial QA.
    // Updated 2026-10-08: solver world frame is now y-up (ADR-0011) —
    // renders are no longer vertically flipped — and the quality render
    // writes real alpha (transparent outside coverage). Both changed every
    // rendered pixel buffer, hence the new goldens.
    const EXPECTED_PREVIEW: &str =
        "94c4dafdb0ae1cb3c62a3adf404cc5d66637602fd8bc0219664a9f27c5b6bfd2";
    const EXPECTED_FINAL_HASHES: &[&str] = &[
        "94c4dafdb0ae1cb3c62a3adf404cc5d66637602fd8bc0219664a9f27c5b6bfd2",
        "2b619ab5ffd72da744c62c6f4bd6aaed587520a0abaccd2b86c59a3d6f2a1cd8",
        "81ce1ede61ea3b98fc87f84821308aaeae1f0f3a3821af50c1e04cc6a85eafbc",
        "655b13fb887e4656ac2c1da912faec42406eaaf5bb68ce1517154c5628afe99c",
    ];
    assert_eq!(preview_h, EXPECTED_PREVIEW, "preview hash changed");
    assert!(
        EXPECTED_FINAL_HASHES.contains(&final_h.as_str()),
        "final hash changed: {final_h}"
    );
}

#[test]
fn smoke_mask_tiny_is_deterministic_across_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let written =
        write_sample_project(SampleProjectKind::SmokeMaskTiny, &tmp.path().join("mask")).unwrap();
    let project = panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();

    let h1 = render_final_hash(&written.project_path, &project);
    let h2 = render_final_hash(&written.project_path, &project);
    assert_eq!(h1, h2, "mask smoke final render not deterministic");
}

#[test]
fn smoke_patch_tiny_is_deterministic_across_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let written =
        write_sample_project(SampleProjectKind::SmokePatchTiny, &tmp.path().join("patch")).unwrap();
    let project = panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();

    let h1 = render_final_hash(&written.project_path, &project);
    let h2 = render_final_hash(&written.project_path, &project);
    assert_eq!(h1, h2, "patch smoke final render not deterministic");
}
