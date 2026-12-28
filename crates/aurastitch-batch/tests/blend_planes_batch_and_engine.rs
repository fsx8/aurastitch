//! Blend-planes emission through the batch paths.
//!
//! - The engine (`aurastitch_engine::run_project`, the runner behind
//!   `aurastitch-cli batch run`) emits one full-canvas RGBA 8-bit LZW TIFF
//!   per exposure group next to the main output when the project enables
//!   `output.blend_planes`; the field off (default) writes no plane files.
//! - Patches together with more than one blend plane fail the job before any
//!   render time is spent.
//! - The standalone `aurastitch-batch` binary honors the same project field.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Two-image 64x32 project with fabricated distinct EXIF exposure triples
/// (two exposure levels → two blend planes) and an optional patch set.
fn write_two_exposure_project(project_dir: &Path, blend_planes: bool, with_patch: bool) -> PathBuf {
    std::fs::create_dir_all(project_dir).unwrap();
    let img = image::RgbaImage::from_pixel(32, 16, image::Rgba([180, 40, 40, 255]));
    img.save(project_dir.join("a.png")).unwrap();
    img.save(project_dir.join("b.png")).unwrap();

    let exif = |t: f64| aurastitch_core::exif::ExifSummary {
        has_exif: true,
        exposure_time: Some(t),
        f_number: Some(4.0),
        iso: Some(100),
        ..Default::default()
    };
    let make_image = |id: u32, name: &str, t: f64| aurastitch_project::ProjectImageV1 {
        id,
        image: aurastitch_project::ImageRef {
            path: PathBuf::from(name),
            content_hash: None,
            hash_algorithm: "sha256-first-1mb".to_string(),
            hash_mtime: None,
            hash_size: None,
        },
        exif: Some(exif(t)),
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
    };

    let mut project = aurastitch_project::fixture_project(vec![
        make_image(0, "a.png", 1.0 / 60.0),
        make_image(1, "b.png", 1.0 / 500.0),
    ]);
    project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![aurastitch_core::control_points::ControlPoint {
                id: None,
                image_i: 0,
                image_j: 1,
                point_i: [16.0, 8.0],
                point_j: [16.0, 8.0],
                enabled: Some(true),
                weight: Some(1.0),
            }],
        },
    ));
    project.output.format = "tiff16".to_string();
    project.output.blend_planes = blend_planes;
    project.editor.output_width = 64;
    project.editor.output_height = 32;
    if with_patch {
        project.patches.push(aurastitch_core::patch::Patch::new(
            "p0".to_string(),
            "patch".to_string(),
            aurastitch_core::panorama::CropRect {
                x: 0,
                y: 0,
                width: 4,
                height: 4,
            },
            aurastitch_core::patch::PatchSource::Image {
                image_id: 0,
                viewpoint_correction: false,
            },
        ));
    }

    let path = project_dir.join("project.json");
    project.save_json(&path).unwrap();
    path
}

fn engine_config(
    project_path: PathBuf,
    out_dir: PathBuf,
    cache_dir: PathBuf,
) -> aurastitch_engine::EngineRunConfig {
    aurastitch_engine::EngineRunConfig {
        project_path,
        out_dir,
        cache_dir,
        scratch_dir: None,
        shared_cache: false,
        resume: false,
        checkpoint_every_tiles: 1,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::InProcess,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings::default(),
    }
}

fn plane_paths(out_dir: &Path, main_stem: &str) -> Vec<PathBuf> {
    let mut planes: Vec<PathBuf> = std::fs::read_dir(out_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(&format!("{main_stem}_exposure_")))
        })
        .collect();
    planes.sort();
    planes
}

#[test]
fn engine_emits_two_blend_planes_next_to_the_main_output() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"), true, false);

    let out_dir = tmp.path().join("out");
    let rep = aurastitch_engine::run_project(engine_config(
        project,
        out_dir.clone(),
        tmp.path().join("cache"),
    ))
    .unwrap();
    assert!(rep.output_sha256.is_some(), "main render completed");

    // Main output + one full-canvas plane per exposure group. (The engine's
    // main TIFF uses its default deflate compression, which the test's
    // `image` decoder can't read; the planes are LZW and both share the
    // editor canvas by construction — asserted equal between themselves and
    // against the project's editor size.)
    let main = out_dir.join("panorama.tif");
    assert!(main.is_file());
    let planes = plane_paths(&out_dir, "panorama");
    assert_eq!(
        planes,
        vec![
            out_dir.join("panorama_exposure_1.tif"),
            out_dir.join("panorama_exposure_2.tif"),
        ],
        "two exposure groups → two `<stem>_exposure_<n>.tif` planes"
    );
    for plane in &planes {
        let img = image::open(plane).unwrap().to_rgba8();
        assert_eq!(
            img.dimensions(),
            (64, 32),
            "planes share the main render canvas"
        );
        assert!(
            img.pixels().any(|p| p.0[3] == 255),
            "plane {} must carry coverage alpha",
            plane.display()
        );
    }
}

#[test]
fn engine_writes_no_plane_files_when_blend_planes_is_off() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"), false, false);

    let out_dir = tmp.path().join("out");
    aurastitch_engine::run_project(engine_config(
        project,
        out_dir.clone(),
        tmp.path().join("cache"),
    ))
    .unwrap();

    assert!(out_dir.join("panorama.tif").is_file());
    assert!(
        plane_paths(&out_dir, "panorama").is_empty(),
        "default off must not emit any plane files"
    );
}

#[test]
fn engine_fails_fast_when_patches_conflict_with_multiple_planes() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"), true, true);

    let out_dir = tmp.path().join("out");
    let err = aurastitch_engine::run_project(engine_config(
        project,
        out_dir.clone(),
        tmp.path().join("cache"),
    ))
    .expect_err("patches + >1 blend plane must fail the job");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("patches require a single blend plane"),
        "unexpected error: {msg}"
    );
    assert!(
        !out_dir.join("panorama.tif").exists(),
        "the failure must surface before any render time is spent"
    );
}

#[test]
fn standalone_batch_binary_emits_blend_planes_for_the_project_field() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"), true, false);
    let out_dir = tmp.path().join("out");
    let state = tmp.path().join("state").join("batch_state.json");
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();

    let bin = env!("CARGO_BIN_EXE_aurastitch-batch");
    let status = Command::new(bin)
        .arg("run")
        .arg(&project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--state")
        .arg(&state)
        .arg("--cache-dir")
        .arg(tmp.path().join("cache"))
        .status()
        .unwrap();
    assert!(status.success(), "aurastitch-batch run failed");

    // Job format defaults to PNG (historical behavior); planes are TIFFs.
    assert!(out_dir.join("project.png").is_file());
    let planes = plane_paths(&out_dir, "project");
    assert_eq!(
        planes,
        vec![
            out_dir.join("project_exposure_1.tif"),
            out_dir.join("project_exposure_2.tif"),
        ],
        "two exposure groups → two planes next to the main output"
    );
}
