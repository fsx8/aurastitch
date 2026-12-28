mod common;

use std::process::Command;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn write_frame(dir: &std::path::Path, name: &str, seed: u8) {
    std::fs::create_dir_all(dir).unwrap();
    let mut img = RgbaImage::new(96, 48);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(31) ^ y.wrapping_mul(17)) as u8).wrapping_add(seed);
            img.put_pixel(x, y, Rgba([v, 255 - v, v ^ 0x5A, 255]));
        }
    }
    img.save(dir.join(name)).unwrap();
}

fn build_reference_project(project_dir: &std::path::Path) -> std::path::PathBuf {
    let project_path = project_dir.join("reference_project.json");

    let project = panobella_project::PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            panobella_project::ProjectImageV1 {
                id: 0,
                image: panobella_project::ImageRef {
                    path: std::path::PathBuf::from("cam0_frame_000001.png"),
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
            },
            panobella_project::ProjectImageV1 {
                id: 1,
                image: panobella_project::ImageRef {
                    path: std::path::PathBuf::from("cam1_frame_000001.png"),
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
            },
        ],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: std::collections::BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: Some(panobella_core::control_points::ControlPoints::V1(
            panobella_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![panobella_core::control_points::ControlPoint {
                    id: Some("cp0".to_string()),
                    image_i: 0,
                    image_j: 1,
                    point_i: [30.0, 20.0],
                    point_j: [30.0, 20.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        )),
        masks: std::collections::BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: panobella_project::PhotometricSettingsV1::default(),
        output: panobella_project::OutputSettingsV1 {
            format: "png".to_string(),
            ldr_profile: None,
            hdr_profile: None,
            colorspace: "srgb".to_string(),
            input_assume: "srgb".to_string(),
            stereo_layout: "separate".to_string(),
            dither: Default::default(),

            blend_planes: false,
            hdr_blend_planes: false,
        },
        color_management: panobella_project::ColorManagementSettingsV1::default(),
        metadata: panobella_project::ProjectMetadataV1::default(),
        metadata_placement: panobella_project::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState {
            output_width: 128,
            output_height: 64,
            projection: panobella_core::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: panobella_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    project.save_json(&project_path).unwrap();
    project_path
}

fn read_json_stdout(out: &std::process::Output) -> serde_json::Value {
    assert!(
        out.status.success(),
        "status={:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn pixel_hash_rgba8(path: &std::path::Path) -> String {
    use sha2::Digest as _;
    let img = image::open(path).unwrap().to_rgba8();
    let mut h = sha2::Sha256::new();
    h.update(img.width().to_le_bytes());
    h.update(img.height().to_le_bytes());
    h.update(img.as_raw());
    hex::encode(h.finalize())
}

#[test]
fn video_ingest_and_stitch_produces_deterministic_frames() {
    let tmp = tempdir().unwrap();
    let cam0 = tmp.path().join("cam0");
    let cam1 = tmp.path().join("cam1");

    // Three frames per camera.
    write_frame(&cam0, "frame_000001.png", 1);
    write_frame(&cam0, "frame_000002.png", 2);
    write_frame(&cam0, "frame_000003.png", 3);
    write_frame(&cam1, "frame_000001.png", 10);
    write_frame(&cam1, "frame_000002.png", 20);
    write_frame(&cam1, "frame_000003.png", 30);

    // Reference project uses the first frame images placed next to project.json.
    write_frame(tmp.path(), "cam0_frame_000001.png", 1);
    write_frame(tmp.path(), "cam1_frame_000001.png", 10);
    let reference_project = build_reference_project(tmp.path());

    let bin = env!("CARGO_BIN_EXE_panobella-cli");

    // Ingest
    let ingest_out = tmp.path().join("ingest");
    let ingest = common::command(bin)
        .arg("video")
        .arg("ingest")
        .arg("--camera-dir")
        .arg(&cam0)
        .arg("--camera-dir")
        .arg(&cam1)
        .arg("--out-dir")
        .arg(&ingest_out)
        .output()
        .unwrap();
    let ingest_json = read_json_stdout(&ingest);
    assert_eq!(ingest_json["frames"].as_u64().unwrap(), 3);
    assert_eq!(ingest_json["dropped"].as_u64().unwrap(), 0);
    let manifest_path = ingest_out.join("frames_manifest.json");
    assert!(manifest_path.is_file());

    // Stitch twice into two output dirs and compare frame hashes.
    let run_stitch = |out_dir: &std::path::Path| {
        let out = common::command(bin)
            .arg("video")
            .arg("stitch")
            .arg("--manifest")
            .arg(&manifest_path)
            .arg("--reference-project")
            .arg(&reference_project)
            .arg("--out-dir")
            .arg(out_dir)
            .arg("--workers")
            .arg("2")
            .arg("--resume")
            .arg("false")
            .output()
            .unwrap();
        let j = read_json_stdout(&out);
        assert!(j["done"].as_bool().unwrap());
        let frames_dir = out_dir.join("frames");
        let f1 = frames_dir.join("frame_000001.png");
        let f2 = frames_dir.join("frame_000002.png");
        let f3 = frames_dir.join("frame_000003.png");
        assert!(f1.is_file());
        assert!(f2.is_file());
        assert!(f3.is_file());
        vec![
            pixel_hash_rgba8(&f1),
            pixel_hash_rgba8(&f2),
            pixel_hash_rgba8(&f3),
        ]
    };

    let out1 = tmp.path().join("stitch1");
    let out2 = tmp.path().join("stitch2");
    let h1 = run_stitch(&out1);
    let h2 = run_stitch(&out2);
    assert_eq!(h1, h2);
}

#[test]
fn video_ingest_reports_dropped_frames_and_stitch_skips_them() {
    let tmp = tempdir().unwrap();
    let cam0 = tmp.path().join("cam0");
    let cam1 = tmp.path().join("cam1");
    std::fs::create_dir_all(&cam0).unwrap();
    std::fs::create_dir_all(&cam1).unwrap();

    write_frame(&cam0, "frame_000001.png", 1);
    write_frame(&cam0, "frame_000002.png", 2);
    write_frame(&cam0, "frame_000003.png", 3);
    write_frame(&cam1, "frame_000001.png", 10);
    // frame_000002 missing on cam1
    write_frame(&cam1, "frame_000003.png", 30);

    // Reference project (first frame).
    write_frame(tmp.path(), "cam0_frame_000001.png", 1);
    write_frame(tmp.path(), "cam1_frame_000001.png", 10);
    let reference_project = build_reference_project(tmp.path());

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let ingest_out = tmp.path().join("ingest");
    let ingest = common::command(bin)
        .arg("video")
        .arg("ingest")
        .arg("--camera-dir")
        .arg(&cam0)
        .arg("--camera-dir")
        .arg(&cam1)
        .arg("--out-dir")
        .arg(&ingest_out)
        .output()
        .unwrap();
    let ingest_json = read_json_stdout(&ingest);
    assert_eq!(ingest_json["frames"].as_u64().unwrap(), 2);
    assert_eq!(ingest_json["dropped"].as_u64().unwrap(), 1);
    let manifest_path = ingest_out.join("frames_manifest.json");
    assert!(manifest_path.is_file());

    let out_dir = tmp.path().join("stitch");
    let stitch = common::command(bin)
        .arg("video")
        .arg("stitch")
        .arg("--manifest")
        .arg(&manifest_path)
        .arg("--reference-project")
        .arg(&reference_project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--workers")
        .arg("2")
        .arg("--resume")
        .arg("false")
        .output()
        .unwrap();
    let stitch_json = read_json_stdout(&stitch);
    assert!(stitch_json["done"].as_bool().unwrap());
    assert_eq!(stitch_json["dropped"].as_u64().unwrap(), 1);

    let frames_dir = out_dir.join("frames");
    assert!(frames_dir.join("frame_000001.png").is_file());
    assert!(!frames_dir.join("frame_000002.png").is_file());
    assert!(frames_dir.join("frame_000003.png").is_file());
}

#[test]
fn video_stitch_resume_is_idempotent() {
    let tmp = tempdir().unwrap();
    let cam0 = tmp.path().join("cam0");
    let cam1 = tmp.path().join("cam1");

    write_frame(&cam0, "frame_000001.png", 1);
    write_frame(&cam0, "frame_000002.png", 2);
    write_frame(&cam1, "frame_000001.png", 10);
    write_frame(&cam1, "frame_000002.png", 20);

    write_frame(tmp.path(), "cam0_frame_000001.png", 1);
    write_frame(tmp.path(), "cam1_frame_000001.png", 10);
    let reference_project = build_reference_project(tmp.path());

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let ingest_out = tmp.path().join("ingest");
    let ingest = common::command(bin)
        .arg("video")
        .arg("ingest")
        .arg("--camera-dir")
        .arg(&cam0)
        .arg("--camera-dir")
        .arg(&cam1)
        .arg("--out-dir")
        .arg(&ingest_out)
        .output()
        .unwrap();
    let _ = read_json_stdout(&ingest);
    let manifest_path = ingest_out.join("frames_manifest.json");

    let out_dir = tmp.path().join("stitch");
    let run = || {
        let out = common::command(bin)
            .arg("video")
            .arg("stitch")
            .arg("--manifest")
            .arg(&manifest_path)
            .arg("--reference-project")
            .arg(&reference_project)
            .arg("--out-dir")
            .arg(&out_dir)
            .arg("--workers")
            .arg("1")
            .arg("--resume")
            .arg("true")
            .output()
            .unwrap();
        let j = read_json_stdout(&out);
        assert!(j["done"].as_bool().unwrap());
        let frames_dir = out_dir.join("frames");
        let f1 = frames_dir.join("frame_000001.png");
        let f2 = frames_dir.join("frame_000002.png");
        vec![pixel_hash_rgba8(&f1), pixel_hash_rgba8(&f2)]
    };

    let h1 = run();
    let h2 = run();
    assert_eq!(h1, h2);
}

#[test]
fn video_encode_runs_if_ffmpeg_is_available() {
    // Skip if ffmpeg isn't present.
    let ok = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipping: ffmpeg is not installed");
        return;
    }

    let tmp = tempdir().unwrap();
    let frames_dir = tmp.path().join("frames");
    std::fs::create_dir_all(&frames_dir).unwrap();
    // Two tiny frames, ffmpeg expects %06d starting at 1.
    let img = RgbaImage::from_pixel(32, 16, Rgba([10, 20, 30, 255]));
    img.save(frames_dir.join("frame_000001.png")).unwrap();
    img.save(frames_dir.join("frame_000002.png")).unwrap();

    let out_video = tmp.path().join("out.mp4");
    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("video")
        .arg("encode")
        .arg("--frames-dir")
        .arg(&frames_dir)
        .arg("--out")
        .arg(&out_video)
        .arg("--fps")
        .arg("30")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out_video.is_file());
    assert!(std::fs::metadata(&out_video).unwrap().len() > 0);
}

#[test]
fn video_stitch_resume_reuses_existing_batch_state_instead_of_overwriting() {
    let tmp = tempdir().unwrap();
    let cam0 = tmp.path().join("cam0");
    let cam1 = tmp.path().join("cam1");

    write_frame(&cam0, "frame_000001.png", 1);
    write_frame(&cam0, "frame_000002.png", 2);
    write_frame(&cam1, "frame_000001.png", 10);
    write_frame(&cam1, "frame_000002.png", 20);

    write_frame(tmp.path(), "cam0_frame_000001.png", 1);
    write_frame(tmp.path(), "cam1_frame_000001.png", 10);
    let reference_project = build_reference_project(tmp.path());

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let ingest_out = tmp.path().join("ingest");
    let ingest = common::command(bin)
        .arg("video")
        .arg("ingest")
        .arg("--camera-dir")
        .arg(&cam0)
        .arg("--camera-dir")
        .arg(&cam1)
        .arg("--out-dir")
        .arg(&ingest_out)
        .output()
        .unwrap();
    let _ = read_json_stdout(&ingest);
    let manifest_path = ingest_out.join("frames_manifest.json");

    let out_dir = tmp.path().join("stitch");
    // First run: creates batch_state.json.
    let out1 = common::command(bin)
        .arg("video")
        .arg("stitch")
        .arg("--manifest")
        .arg(&manifest_path)
        .arg("--reference-project")
        .arg(&reference_project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--workers")
        .arg("1")
        .arg("--resume")
        .arg("true")
        .output()
        .unwrap();
    let j1 = read_json_stdout(&out1);
    assert!(j1["done"].as_bool().unwrap());

    // Mutate the persisted state file to detect overwrite on resume.
    let state_path = out_dir.join("batch_state.json");
    let bytes = std::fs::read(&state_path).unwrap();
    let mut st: panobella_batch::BatchState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(st.jobs.len(), 2);
    st.jobs[0].attempts = 99;
    std::fs::write(&state_path, serde_json::to_vec_pretty(&st).unwrap()).unwrap();

    // Second run: must reuse existing state when --resume=true.
    let out2 = common::command(bin)
        .arg("video")
        .arg("stitch")
        .arg("--manifest")
        .arg(&manifest_path)
        .arg("--reference-project")
        .arg(&reference_project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--workers")
        .arg("1")
        .arg("--resume")
        .arg("true")
        .output()
        .unwrap();
    let j2 = read_json_stdout(&out2);
    assert!(j2["done"].as_bool().unwrap());

    let bytes2 = std::fs::read(&state_path).unwrap();
    let st2: panobella_batch::BatchState = serde_json::from_slice(&bytes2).unwrap();
    assert_eq!(st2.jobs[0].attempts, 99);
}
