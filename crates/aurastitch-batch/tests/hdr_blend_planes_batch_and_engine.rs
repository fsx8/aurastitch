//! HDR blend planes + merge-using through the batch paths: shared DNG/patch
//! prechecks, HDR emission after the main output, merge-using overwrite.
//!
//! - The engine (`aurastitch_engine::run_project`, the runner behind
//!   `aurastitch-cli batch run`) emits one full-canvas 32-bit-float radiance
//!   TIFF per exposure group next to the main output when the project
//!   enables `output.hdr_blend_planes`; with `photometric.hdr_merge_using`
//!   set, the merged panorama REPLACES the main output (the standard render
//!   still runs first). The field off (default) writes no plane files and
//!   never touches the main output.
//! - The schema/preflight gates (DNG, LDR/HDR mutual exclusion,
//!   merge_using needs planes, merge_using vs hdr_workflow, true_hdr float
//!   container) fail the job before any render time is spent.
//! - The standalone `aurastitch-batch` binary honors the same project
//!   fields, with the true_hdr float-container gate keyed on the job's
//!   output format.

use std::path::{Path, PathBuf};
use std::process::Command;

use image::GenericImageView as _;

/// Two-image 64x32 project with fabricated distinct EXIF exposure triples
/// (two exposure levels → two HDR blend planes; both carry full exposure
/// data so the radiance scales are computable).
fn write_two_exposure_project(
    project_dir: &Path,
    hdr_blend_planes: bool,
    merge_using: Option<aurastitch_core::hdr::HdrMergeUsing>,
    format: &str,
) -> PathBuf {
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
    project.output.format = format.to_string();
    project.output.hdr_blend_planes = hdr_blend_planes;
    project.photometric.hdr_merge_using = merge_using;
    project.editor.output_width = 64;
    project.editor.output_height = 32;

    let path = project_dir.join("project.json");
    // Serialized directly (no save-time validation) so the gate cases can
    // write intentionally schema-invalid projects, exactly like a
    // hand-edited file would be; the valid cases are still load-validated
    // by the engine/batch paths themselves.
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&project).expect("serialize project"),
    )
    .unwrap();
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

/// Decode a written HDR blend plane as 32-bit float and return its sample
/// buffer (the HDR writer's IEEEFP f32 contract).
fn decode_hdr_plane_f32(path: &Path) -> Vec<f32> {
    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap())
        .unwrap_or_else(|e| panic!("plane {} must decode as a TIFF: {e}", path.display()));
    match dec.read_image().unwrap() {
        tiff::decoder::DecodingResult::F32(v) => v,
        other => panic!("plane {} must decode as f32, got {other:?}", path.display()),
    }
}

#[test]
fn engine_emits_two_hdr_blend_planes_next_to_the_main_output() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"), true, None, "tiff16");

    let out_dir = tmp.path().join("out");
    let rep = aurastitch_engine::run_project(engine_config(
        project,
        out_dir.clone(),
        tmp.path().join("cache"),
    ))
    .unwrap();
    assert!(rep.output_sha256.is_some(), "main render completed");

    // Main output + one full-canvas float plane per exposure group.
    let main = out_dir.join("panorama.tif");
    assert!(main.is_file());
    let planes = plane_paths(&out_dir, "panorama");
    assert_eq!(
        planes,
        vec![
            out_dir.join("panorama_exposure_1.tif"),
            out_dir.join("panorama_exposure_2.tif"),
        ],
        "two exposure groups → two `<stem>_exposure_<n>.tif` HDR planes"
    );
    for plane in &planes {
        let samples = decode_hdr_plane_f32(plane);
        assert_eq!(
            samples.len(),
            64 * 32 * 3,
            "plane {} shares the main render canvas (64x32 RGB f32)",
            plane.display()
        );
        assert!(
            samples.iter().any(|&v| v != 0.0),
            "plane {} must carry content",
            plane.display()
        );
    }
}

#[test]
fn engine_writes_no_hdr_plane_files_when_hdr_blend_planes_is_off() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"), false, None, "tiff16");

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
fn engine_merge_true_hdr_replaces_the_main_output_with_a_float_radiance_tiff() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(
        &tmp.path().join("proj"),
        true,
        Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr),
        "tiff16",
    );

    let out_dir = tmp.path().join("out");
    aurastitch_engine::run_project(engine_config(
        project,
        out_dir.clone(),
        tmp.path().join("cache"),
    ))
    .unwrap();

    // The merged true-HDR panorama REPLACES the main output: `panorama.tif`
    // must now decode as 32-bit float radiance (the desktop's non-EXR arm;
    // the engine's standard tiff16 render is 16-bit integer). The planes
    // stay next to it.
    let mut dec =
        tiff::decoder::Decoder::new(std::fs::File::open(out_dir.join("panorama.tif")).unwrap())
            .unwrap();
    match dec.read_image().unwrap() {
        tiff::decoder::DecodingResult::F32(v) => {
            assert_eq!(v.len(), 64 * 32 * 3, "merged panorama keeps the canvas");
            assert!(
                v.iter().any(|&s| s > 1.0),
                "true-HDR radiance must survive above 1.0 (the reason the float \
                 container is gated)"
            );
        }
        other => panic!("merged true-HDR output must decode as f32, got {other:?}"),
    }
    assert_eq!(
        plane_paths(&out_dir, "panorama").len(),
        2,
        "the HDR planes stay next to the replaced main output"
    );
}

#[test]
fn engine_merge_exposure_fusion_replaces_the_main_output() {
    let tmp = tempfile::tempdir().unwrap();
    let plain = write_two_exposure_project(&tmp.path().join("proj_plain"), true, None, "tiff16");
    let plain_dir = tmp.path().join("out_plain");
    aurastitch_engine::run_project(engine_config(
        plain,
        plain_dir.clone(),
        tmp.path().join("cache_plain"),
    ))
    .unwrap();

    let project = write_two_exposure_project(
        &tmp.path().join("proj_fused"),
        true,
        Some(aurastitch_core::hdr::HdrMergeUsing::ExposureFusion),
        "tiff16",
    );
    let out_dir = tmp.path().join("out_fused");
    aurastitch_engine::run_project(engine_config(
        project,
        out_dir.clone(),
        tmp.path().join("cache_fused"),
    ))
    .unwrap();

    // The fused LDR panorama REPLACES the main output: same container
    // (16-bit TIFF) but different bytes than the standard render (the
    // per-group feather composite + Mertens fusion differs from the
    // main multiband/seam render).
    let plain_bytes = std::fs::read(plain_dir.join("panorama.tif")).unwrap();
    let fused_bytes = std::fs::read(out_dir.join("panorama.tif")).unwrap();
    assert_ne!(
        plain_bytes, fused_bytes,
        "exposure fusion must replace the main render"
    );
    assert_eq!(
        plane_paths(&out_dir, "panorama").len(),
        2,
        "the HDR planes stay next to the replaced main output"
    );
}

/// Serialize an (intentionally schema-invalid) project to disk without the
/// schema's `validate_basic` — the gate tests need a file the engine's parse
/// accepts and its HDR validation rejects, exactly like a hand-edited
/// project would be.
fn write_project_json_unchecked(project: &aurastitch_project::AuraProjectV1, path: &Path) {
    std::fs::write(
        path,
        serde_json::to_vec_pretty(project).expect("serialize project"),
    )
    .unwrap();
}

#[test]
fn engine_gates_fail_fast_before_any_render() {
    let tmp = tempfile::tempdir().unwrap();

    // merge_using without planes (schema gate, inherited via validate_basic).
    let project = write_two_exposure_project(
        &tmp.path().join("p1"),
        false,
        Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr),
        "tiff16",
    );
    let out_dir = tmp.path().join("out1");
    let err = aurastitch_engine::run_project(engine_config(
        project,
        out_dir.clone(),
        tmp.path().join("cache1"),
    ))
    .expect_err("merge_using without planes must fail the job");
    assert!(
        format!("{err:#}").contains("requires output.hdr_blend_planes"),
        "unexpected error: {err:#}"
    );
    assert!(!out_dir.join("panorama.tif").exists());

    // LDR + HDR plane flags are mutually exclusive (same files).
    let mut project = aurastitch_project::AuraProjectV1::load_json(&write_two_exposure_project(
        &tmp.path().join("p2"),
        true,
        None,
        "tiff16",
    ))
    .unwrap();
    project.output.blend_planes = true;
    let path = tmp.path().join("p2").join("project.json");
    write_project_json_unchecked(&project, &path);
    let out_dir = tmp.path().join("out2");
    let err = aurastitch_engine::run_project(engine_config(
        path,
        out_dir.clone(),
        tmp.path().join("cache2"),
    ))
    .expect_err("blend_planes + hdr_blend_planes must fail the job");
    assert!(
        format!("{err:#}").contains("mutually exclusive"),
        "unexpected error: {err:#}"
    );
    assert!(!out_dir.join("panorama.tif").exists());

    // true_hdr into a low-dynamic-range container (preflight float gate).
    let project = write_two_exposure_project(
        &tmp.path().join("p3"),
        true,
        Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr),
        "png16",
    );
    let out_dir = tmp.path().join("out3");
    let err = aurastitch_engine::run_project(engine_config(
        project,
        out_dir.clone(),
        tmp.path().join("cache3"),
    ))
    .expect_err("true_hdr into png16 must fail the job");
    assert!(
        format!("{err:#}").contains("low-dynamic-range container"),
        "unexpected error: {err:#}"
    );
    assert!(!out_dir.join("panorama.png").exists());

    // merge_using conflicts with the bracket pre-merge arm (hdr_workflow).
    let mut project = aurastitch_project::AuraProjectV1::load_json(&write_two_exposure_project(
        &tmp.path().join("p4"),
        true,
        Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr),
        "tiff16",
    ))
    .unwrap();
    project.photometric.hdr_workflow = aurastitch_core::hdr::HdrWorkflow::MergeToHdr;
    let path = tmp.path().join("p4").join("project.json");
    write_project_json_unchecked(&project, &path);
    let out_dir = tmp.path().join("out4");
    let err = aurastitch_engine::run_project(engine_config(
        path,
        out_dir.clone(),
        tmp.path().join("cache4"),
    ))
    .expect_err("merge_using + hdr_workflow must fail the job");
    assert!(
        format!("{err:#}").contains("conflicts with"),
        "unexpected error: {err:#}"
    );
    assert!(!out_dir.join("panorama.tif").exists());
}

fn run_standalone_batch(project: &Path, out_dir: &Path, state: &Path, cache_dir: &Path) {
    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-batch"))
        .arg("run")
        .arg(project)
        .arg("--out-dir")
        .arg(out_dir)
        .arg("--state")
        .arg(state)
        .arg("--cache-dir")
        .arg(cache_dir)
        .status()
        .unwrap();
    let _ = status;
}

#[test]
fn standalone_batch_binary_emits_hdr_blend_planes_for_the_project_field() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"), true, None, "tiff16");
    let out_dir = tmp.path().join("out");
    let state = tmp.path().join("state").join("batch_state.json");
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();

    run_standalone_batch(&project, &out_dir, &state, &tmp.path().join("cache"));

    // Job format defaults to PNG (historical behavior); planes are float
    // TIFFs.
    assert!(out_dir.join("project.png").is_file());
    let planes = plane_paths(&out_dir, "project");
    assert_eq!(
        planes,
        vec![
            out_dir.join("project_exposure_1.tif"),
            out_dir.join("project_exposure_2.tif"),
        ],
        "two exposure groups → two HDR planes next to the main output"
    );
    for plane in &planes {
        let samples = decode_hdr_plane_f32(plane);
        assert_eq!(samples.len(), 64 * 32 * 3);
    }
}

#[test]
fn standalone_batch_binary_exposure_fusion_replaces_the_main_output() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(
        &tmp.path().join("proj"),
        true,
        Some(aurastitch_core::hdr::HdrMergeUsing::ExposureFusion),
        "tiff16",
    );
    let out_dir = tmp.path().join("out");
    let state = tmp.path().join("state").join("batch_state.json");
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-batch"))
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

    // The fused LDR panorama replaces the PNG main output (fused write in
    // the job's format); the HDR planes stay next to it.
    let fused = image::open(out_dir.join("project.png")).unwrap();
    assert_eq!(fused.dimensions(), (64, 32));
    assert_eq!(plane_paths(&out_dir, "project").len(), 2);
}

#[test]
fn standalone_batch_binary_rejects_true_hdr_into_a_low_dynamic_range_job_format() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(
        &tmp.path().join("proj"),
        true,
        Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr),
        "tiff16",
    );
    let out_dir = tmp.path().join("out");
    let state = tmp.path().join("state").join("batch_state.json");
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();

    // The job's format defaults to PNG (low-dynamic-range): the true_hdr
    // merge gate must fail the job before any render time is spent.
    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-batch"))
        .arg("run")
        .arg(&project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--state")
        .arg(&state)
        .arg("--cache-dir")
        .arg(tmp.path().join("cache"))
        .output()
        .unwrap();
    assert!(
        !status.status.success(),
        "true_hdr + PNG job format must fail the batch"
    );

    // The gate error is recorded on the job (before any render).
    let loaded = aurastitch_batch::load_state_detailed(&state).unwrap();
    let job = &loaded.state.jobs[0];
    let msg = job.last_error.clone().unwrap_or_default();
    assert!(
        msg.contains("low-dynamic-range container"),
        "unexpected job error: {msg}"
    );
    assert!(
        !out_dir.join("project.png").exists(),
        "the gate must fire before the main output is rendered"
    );
    assert!(plane_paths(&out_dir, "project").is_empty());
}
