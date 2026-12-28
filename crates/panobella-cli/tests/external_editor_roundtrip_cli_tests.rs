mod common;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn write_test_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let mut img = RgbaImage::new(64, 32);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(3) + y.wrapping_mul(7)) & 0xFF) as u8;
            img.put_pixel(x, y, Rgba([v, 255 - v, v ^ 0x55, 255]));
        }
    }
    img.save(dir.join("a.png")).unwrap();
    // Ensure per-image stable ids diverge.
    img.put_pixel(0, 0, Rgba([1, 2, 3, 255]));
    img.save(dir.join("b.png")).unwrap();
}

fn write_mask(dir: &std::path::Path) {
    // RGB mask: red=exclude, green=include preference.
    let mut m = RgbaImage::new(64, 32);
    for y in 0..m.height() {
        for x in 0..m.width() {
            let red = if x < 8 { 255 } else { 0 };
            let green = if x > 56 { 255 } else { 0 };
            m.put_pixel(x, y, Rgba([red, green, 0, 255]));
        }
    }
    m.save(dir.join("mask0.png")).unwrap();
}

fn write_project(dir: &std::path::Path) -> std::path::PathBuf {
    let p = panobella_project::PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            panobella_project::ProjectImageV1 {
                id: 0,
                image: panobella_project::ImageRef {
                    path: std::path::PathBuf::from("a.png"),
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
                    path: std::path::PathBuf::from("b.png"),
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
                    id: None,
                    image_i: 0,
                    image_j: 1,
                    point_i: [16.0, 16.0],
                    point_j: [16.0, 16.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        )),
        masks: std::collections::BTreeMap::from_iter([(
            0u32,
            panobella_project::MaskRefV1 {
                path: std::path::PathBuf::from("mask0.png"),
                content_hash: None,
                width: None,
                height: None,
            },
        )]),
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
            output_width: 64,
            output_height: 32,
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

    let path = dir.join("project.json");
    p.save_json(&path).unwrap();
    path
}

#[test]
fn layers_reimport_matches_masks_by_stable_id_after_reorder() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);

    let out_dir = tmp.path().join("layers_out");
    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("export-layers")
        .arg("--project")
        .arg(&project_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--format")
        .arg("png")
        .arg("--layers-mode")
        .arg("rgba")
        .arg("--include-seam")
        .arg("false")
        .status()
        .unwrap();
    assert!(status.success());

    // Reorder images in the project after export.
    let mut proj = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    proj.images.swap(0, 1);
    for (idx, img) in proj.images.iter_mut().enumerate() {
        img.id = idx as u32;
    }
    let map = std::collections::BTreeMap::from_iter([(0u32, 1u32), (1u32, 0u32)]);
    panobella_project::remap_project_image_indices_inplace(&mut proj, &map);
    proj.save_json(&project_path).unwrap();

    // After remap, the mask should have moved to key "1" but still point to the original file.
    let before: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&project_path).unwrap()).unwrap();
    let before_masks = before["masks"].as_object().unwrap();
    let before_path = before_masks.get("1").unwrap()["path"].as_str().unwrap();
    assert_eq!(before_path, "mask0.png");

    // Modify exported mask pixel (this mask originated from the old image_id=0).
    let exported_mask = out_dir.join("masks").join("mask_0_mask0.png");
    assert!(exported_mask.is_file());
    let mut mimg = image::open(&exported_mask).unwrap().to_rgba8();
    mimg.put_pixel(10, 10, Rgba([255, 0, 0, 255]));
    mimg.save(&exported_mask).unwrap();

    let status = common::command(bin)
        .arg("layers-reimport")
        .arg("--project")
        .arg(&project_path)
        .arg("--layers-dir")
        .arg(&out_dir)
        .arg("--no-backup")
        .status()
        .unwrap();
    assert!(status.success());

    let pbytes = std::fs::read(&project_path).unwrap();
    let pv: serde_json::Value = serde_json::from_slice(&pbytes).unwrap();
    let masks_obj = pv["masks"].as_object().unwrap();
    // After reorder+remap, the original image 0 mask should now live under key "1".
    let m1 = masks_obj.get("1").unwrap();
    let mpath = m1["path"].as_str().unwrap();
    assert!(mpath.starts_with("assets/"), "mpath={mpath}");
}

#[test]
fn export_handoff_manifest_and_reimport_dng_edit_adds_full_frame_patch() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);

    let out_dir = tmp.path().join("final_out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join("out.dng");
    let manifest = out_dir.join("handoff.json");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("dng")
        .arg("--hdr-sample-format")
        .arg("float16")
        .arg("--handoff-manifest")
        .arg(&manifest)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(manifest.is_file());

    // Simulate an external edit by overwriting the output with a different (but valid) DNG.
    let m: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    let w = m["output"]["width"].as_u64().unwrap() as u32;
    let h = m["output"]["height"].as_u64().unwrap() as u32;
    let mut rgb = vec![0.0f32; (w as usize) * (h as usize) * 3];
    rgb[0] = 0.25;
    panobella_core::export::formats::tiff::write_dng_rgb32f(
        &out,
        w,
        h,
        &rgb,
        panobella_core::export::options::TiffOptions {
            hdr_sample_format: panobella_core::export::options::HdrSampleFormat::Float16,
            ..Default::default()
        },
    )
    .unwrap();

    let status = common::command(bin)
        .arg("handoff-reimport")
        .arg("--project")
        .arg(&project_path)
        .arg("--manifest")
        .arg(&manifest)
        .arg("--no-backup")
        .status()
        .unwrap();
    assert!(status.success());

    let pv: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&project_path).unwrap()).unwrap();
    let patches = pv["patches"].as_array().unwrap();
    assert!(!patches.is_empty());
    let found = patches.iter().any(|p| {
        p["source"]["type"].as_str() == Some("external_layer")
            && p["source"]["rgb_path"]
                .as_str()
                .is_some_and(|s| s.contains("assets") && s.contains("roundtrip"))
    });
    assert!(found);

    // Audit report written.
    let reports_dir = job.join("assets").join("roundtrip").join("reports");
    assert!(reports_dir.is_dir());
    assert!(std::fs::read_dir(reports_dir).unwrap().count() >= 1);

    // Regression: after reimport, exporting again must succeed (patch rendering resolves DNG assets).
    let out2 = out_dir.join("out2.dng");
    let status = common::command(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out2)
        .arg("--format")
        .arg("dng")
        .arg("--hdr-sample-format")
        .arg("float16")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn external_tools_handoff_dry_run_resolves_actions() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);
    let cfg_path = tmp.path().join("external_tools.json");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("external-tools")
        .arg("init")
        .arg("--config")
        .arg(&cfg_path)
        .status()
        .unwrap();
    assert!(status.success());

    let out = common::command(bin)
        .arg("external-tools")
        .arg("handoff")
        .arg("--config")
        .arg(&cfg_path)
        .arg("--project")
        .arg(&project_path)
        .arg("--preset")
        .arg("lightroom_dng")
        .arg("--dry-run")
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("\"actions\""));
    assert!(s.contains("export"));
}

#[test]
fn handoff_reimport_resolves_manifest_relative_output_path_from_manifest_dir() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);

    let out_dir = tmp.path().join("handoff");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join("out.dng");
    let manifest = out_dir.join("handoff.json");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("dng")
        .arg("--hdr-sample-format")
        .arg("float16")
        .arg("--handoff-manifest")
        .arg(&manifest)
        .status()
        .unwrap();
    assert!(status.success());

    let mut mv: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    mv["output"]["path"] = serde_json::Value::String("out.dng".to_string());
    std::fs::write(&manifest, serde_json::to_vec_pretty(&mv).unwrap()).unwrap();

    panobella_core::export::formats::tiff::write_dng_rgb32f(
        &out,
        64,
        32,
        &vec![0.5f32; 64 * 32 * 3],
        panobella_core::export::options::TiffOptions {
            hdr_sample_format: panobella_core::export::options::HdrSampleFormat::Float16,
            ..Default::default()
        },
    )
    .unwrap();

    let other_cwd = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&other_cwd).unwrap();
    let status = common::command(bin)
        .current_dir(&other_cwd)
        .arg("handoff-reimport")
        .arg("--project")
        .arg(&project_path)
        .arg("--manifest")
        .arg(&manifest)
        .arg("--no-backup")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn handoff_reimport_rejects_canvas_size_mismatch() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);

    let out_dir = tmp.path().join("final_out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join("out.dng");
    let manifest = out_dir.join("handoff.json");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("dng")
        .arg("--hdr-sample-format")
        .arg("float16")
        .arg("--handoff-manifest")
        .arg(&manifest)
        .status()
        .unwrap();
    assert!(status.success());

    let mut proj = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    proj.editor.output_width = 80;
    proj.editor.output_height = 40;
    proj.save_json(&project_path).unwrap();

    let out = common::command(bin)
        .arg("handoff-reimport")
        .arg("--project")
        .arg(&project_path)
        .arg("--manifest")
        .arg(&manifest)
        .arg("--no-backup")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("output size differs"), "{stderr}");
}

#[test]
fn layers_reimport_rejects_canvas_size_mismatch() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);

    let out_dir = tmp.path().join("layers_out");
    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("export-layers")
        .arg("--project")
        .arg(&project_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--format")
        .arg("png")
        .arg("--layers-mode")
        .arg("rgba")
        .status()
        .unwrap();
    assert!(status.success());

    let mut proj = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    proj.editor.output_width = 80;
    proj.editor.output_height = 40;
    proj.save_json(&project_path).unwrap();

    let out = common::command(bin)
        .arg("layers-reimport")
        .arg("--project")
        .arg(&project_path)
        .arg("--layers-dir")
        .arg(&out_dir)
        .arg("--no-backup")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("output size differs"), "{stderr}");
}

#[test]
fn handoff_reimport_rejects_untracked_edited_file() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);

    let out_dir = tmp.path().join("final_out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join("out.dng");
    let manifest = out_dir.join("handoff.json");
    let other = out_dir.join("unexpected.dng");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("dng")
        .arg("--hdr-sample-format")
        .arg("float16")
        .arg("--handoff-manifest")
        .arg(&manifest)
        .status()
        .unwrap();
    assert!(status.success());

    std::fs::copy(&out, &other).unwrap();
    let result = common::command(bin)
        .arg("handoff-reimport")
        .arg("--project")
        .arg(&project_path)
        .arg("--manifest")
        .arg(&manifest)
        .arg("--edited")
        .arg(&other)
        .arg("--no-backup")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("manifest-tracked output"), "{stderr}");
}

#[test]
fn layers_reimport_rejects_unexpected_files_in_export_dir() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);

    let out_dir = tmp.path().join("layers_out");
    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("export-layers")
        .arg("--project")
        .arg(&project_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--format")
        .arg("png")
        .arg("--layers-mode")
        .arg("rgba")
        .status()
        .unwrap();
    assert!(status.success());

    std::fs::write(out_dir.join("surprise.txt"), b"oops").unwrap();
    let result = common::command(bin)
        .arg("layers-reimport")
        .arg("--project")
        .arg(&project_path)
        .arg("--layers-dir")
        .arg(&out_dir)
        .arg("--no-backup")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("unexpected files in export directory"),
        "{stderr}"
    );
}

/// A manifest decides neither which files of this computer are copied into the
/// project nor which ones a bridge script opens.
#[test]
fn manifests_cannot_name_files_outside_their_folder() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project_path = write_project(&job);
    let before = std::fs::read(&project_path).unwrap();
    let run = |args: &[&std::ffi::OsStr]| {
        let out = common::command(env!("CARGO_BIN_EXE_panobella-cli"))
            .args(args)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    macro_rules! args {
        ($($arg:expr),* $(,)?) => { &[$(std::ffi::OsStr::new($arg)),*] };
    }
    let edit_json = |path: &std::path::Path, edit: &dyn Fn(&mut serde_json::Value)| {
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        edit(&mut json);
        std::fs::write(path, serde_json::to_vec(&json).unwrap()).unwrap();
    };

    // Layers: a valid image next to the folder stands in for a private file.
    let layers = tmp.path().join("layers");
    let (ok, err) = run(args![
        "export-layers",
        "--project",
        &project_path,
        "--out-dir",
        &layers,
        "--format",
        "png",
        "--layers-mode",
        "rgba",
    ]);
    assert!(ok, "{err}");
    let manifest = layers.join("manifest.json");
    let layer = |json: &serde_json::Value| json["layers"][0]["rgb"].as_str().unwrap().to_string();
    let json = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    std::fs::rename(layers.join(layer(&json)), tmp.path().join("private.png")).unwrap();
    edit_json(&manifest, &|json| {
        json["layers"][0]["rgb"] = "../private.png".into();
        json["layers"][0]["alpha"] = "../private.png".into();
        json["layers"][0]["rgb_pixel_hash"] = "changed".into();
    });
    for command in [
        args![
            "layers-reimport",
            "--project",
            &project_path,
            "--layers-dir",
            &layers,
            "--no-backup",
        ] as &[&std::ffi::OsStr],
        args!["layers-bridge-photoshop", "--layers-dir", &layers],
    ] {
        let (ok, err) = run(command);
        assert!(!ok);
        assert!(err.contains("outside the exported folder"), "{err}");
    }
    assert!(!layers.join("photoshop_import.jsx").exists());

    // Final output: accepted elsewhere only when the user names the file.
    let output = tmp.path().join("out.png");
    let handoff = tmp.path().join("handoff").join("handoff.json");
    std::fs::create_dir_all(handoff.parent().unwrap()).unwrap();
    let (ok, err) = run(args![
        "export",
        "--project",
        &project_path,
        "--out",
        &output,
        "--format",
        "png",
        "--handoff-manifest",
        &handoff,
    ]);
    assert!(ok, "{err}");
    edit_json(&handoff, &|json| {
        json["output"]["pixel_hash"] = "changed".into();
    });
    let reimport: &[&std::ffi::OsStr] = args![
        "handoff-reimport",
        "--project",
        &project_path,
        "--manifest",
        &handoff,
        "--no-backup",
    ];
    let (ok, err) = run(reimport);
    assert!(!ok);
    assert!(err.contains("outside its own folder"), "{err}");
    assert_eq!(std::fs::read(&project_path).unwrap(), before);
    let (ok, err) = run(&[reimport, args!["--edited", &output]].concat());
    assert!(ok, "{err}");
    assert_ne!(std::fs::read(&project_path).unwrap(), before);
}
