use std::process::Command;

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
    let p = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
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
            aurastitch_project::ProjectImageV1 {
                id: 1,
                image: aurastitch_project::ImageRef {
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
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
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
            aurastitch_project::MaskRefV1 {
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
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1 {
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
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            projection: aurastitch_core::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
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
fn export_layers_manifest_has_hashes_and_reimport_adds_external_patch_and_updates_mask() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project = write_project(&job);

    let out_dir = tmp.path().join("layers_out");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export-layers")
        .arg("--project")
        .arg(&project)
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

    let manifest_path = out_dir.join("manifest.json");
    assert!(manifest_path.is_file());
    let mbytes = std::fs::read(&manifest_path).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&mbytes).unwrap();
    assert_eq!(v["version"].as_u64().unwrap(), 1);
    assert!(v["layers"].as_array().unwrap().len() >= 2);
    // Pixel hashes exist.
    let l0 = &v["layers"][0];
    assert!(l0["rgb_pixel_hash"].as_str().unwrap().len() > 10);
    assert_eq!(l0["rgb_pixel_format"].as_str().unwrap(), "rgba8");
    assert!(!v["masks"].as_array().unwrap().is_empty());

    // Simulate an external edit: modify one exported layer pixel.
    let layer0 = out_dir.join("layer_000.png");
    let mut img = image::open(&layer0).unwrap().to_rgba8();
    img.put_pixel(0, 0, Rgba([0, 0, 255, 255]));
    img.save(&layer0).unwrap();

    // Modify exported mask pixel.
    let exported_mask = out_dir.join("masks").join("mask_0_mask0.png");
    assert!(exported_mask.is_file());
    let mut mimg = image::open(&exported_mask).unwrap().to_rgba8();
    mimg.put_pixel(10, 10, Rgba([255, 0, 0, 255]));
    mimg.save(&exported_mask).unwrap();

    // Reimport edits.
    let status = Command::new(bin)
        .arg("layers-reimport")
        .arg("--project")
        .arg(&project)
        .arg("--layers-dir")
        .arg(&out_dir)
        .arg("--no-backup")
        .status()
        .unwrap();
    assert!(status.success());

    // Project now has an external layer patch and an updated mask asset.
    let pbytes = std::fs::read(&project).unwrap();
    let pv: serde_json::Value = serde_json::from_slice(&pbytes).unwrap();
    let patches = pv["patches"].as_array().unwrap();
    assert!(!patches.is_empty());
    let found = patches.iter().any(|p| {
        p["source"]["type"].as_str() == Some("external_layer")
            && p["source"]["rgb_path"]
                .as_str()
                .is_some_and(|s| s.contains("assets") && s.contains("roundtrip"))
    });
    assert!(found, "expected at least one external_layer patch");

    let masks_obj = pv["masks"].as_object().unwrap();
    let m0 = masks_obj.get("0").unwrap();
    let mpath = m0["path"].as_str().unwrap();
    assert!(mpath.starts_with("assets/"));

    // Audit report written.
    let reports_dir = job.join("assets").join("roundtrip").join("reports");
    assert!(reports_dir.is_dir());
    let count = std::fs::read_dir(reports_dir).unwrap().count();
    assert!(count >= 1);

    // Regression: after reimport, exporting layers again must succeed (patch layer rendering
    // requires resolving ExternalLayer assets).
    let out_dir2 = tmp.path().join("layers_out_2");
    let status = Command::new(bin)
        .arg("export-layers")
        .arg("--project")
        .arg(&project)
        .arg("--out-dir")
        .arg(&out_dir2)
        .arg("--format")
        .arg("png")
        .arg("--layers-mode")
        .arg("rgba")
        .arg("--include-seam")
        .arg("false")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn layers_reimport_errors_on_missing_manifest() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project = write_project(&job);

    let bad_dir = tmp.path().join("no_manifest");
    std::fs::create_dir_all(&bad_dir).unwrap();

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let out = Command::new(bin)
        .arg("layers-reimport")
        .arg("--project")
        .arg(&project)
        .arg("--layers-dir")
        .arg(&bad_dir)
        .arg("--no-backup")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(s.contains("manifest.json") || s.contains("manifest"));
}

#[test]
fn layers_reimport_errors_on_missing_layer_file() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project = write_project(&job);

    let out_dir = tmp.path().join("layers_out");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export-layers")
        .arg("--project")
        .arg(&project)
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

    // Remove one layer file.
    std::fs::remove_file(out_dir.join("layer_000.png")).unwrap();

    let out = Command::new(bin)
        .arg("layers-reimport")
        .arg("--project")
        .arg(&project)
        .arg("--layers-dir")
        .arg(&out_dir)
        .arg("--no-backup")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(s.contains("missing layer") || s.contains("missing"));
}

/// The base project with fabricated per-image EXIF exposure triples: image 0
/// at 1/60 f2.8 ISO100, image 1 at 1/500 f4 ISO100 → two distinct exposure
/// levels → two blend planes (darkest first: `_exposure_1` = image 1's group).
fn write_two_exposure_project(dir: &std::path::Path) -> std::path::PathBuf {
    let project = write_project(dir);
    let mut p = aurastitch_project::AuraProjectV1::load_json(&project).unwrap();
    let triples = [
        (Some(1.0 / 60.0), Some(2.8), Some(100u32)),
        (Some(1.0 / 500.0), Some(4.0), Some(100u32)),
    ];
    for (img, (t, n, iso)) in p.images.iter_mut().zip(triples) {
        img.exif = Some(aurastitch_core::exif::ExifSummary {
            has_exif: true,
            exposure_time: t,
            f_number: n,
            iso,
            ..Default::default()
        });
    }
    p.save_json(&project).unwrap();
    project
}

#[test]
fn export_layers_blend_planes_flag_emits_standalone_files_and_named_bundle_layers() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    write_mask(&job);
    let project = write_two_exposure_project(&job);

    let out_dir = tmp.path().join("layers_out");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export-layers")
        .arg("--project")
        .arg(&project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--format")
        .arg("png")
        .arg("--layers-mode")
        .arg("rgba")
        .arg("--include-seam")
        .arg("false")
        .arg("--blend-planes")
        .status()
        .unwrap();
    assert!(status.success());

    // Bundle manifest carries the two named "Exposure N" layers.
    let mbytes = std::fs::read(out_dir.join("manifest.json")).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&mbytes).unwrap();
    let planes = v["blend_planes"].as_array().expect("blend_planes key");
    assert_eq!(planes.len(), 2);
    assert_eq!(planes[0]["name"].as_str().unwrap(), "Exposure 1");
    assert_eq!(planes[1]["name"].as_str().unwrap(), "Exposure 2");
    assert!(!planes[0]["hdr"].as_bool().unwrap());
    assert!(!planes[1]["hdr"].as_bool().unwrap());
    // Plane provenance: darkest group first (image 1), then image 0's group.
    assert_eq!(
        planes[0]["source_image_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![1]
    );
    assert_eq!(
        planes[1]["source_image_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![0]
    );
    // Each plane layer's file exists (rgb/alpha point at the same TIFF).
    for plane in planes {
        let f = plane["rgb"].as_str().unwrap();
        assert!(out_dir.join(f).is_file(), "plane layer file {f} missing");
        assert_eq!(plane["alpha"].as_str().unwrap(), f);
    }

    // Standalone `<project-stem>_exposure_<n>.tif` convention, same pixels as
    // the bundle layer (render-once reuse).
    for (index, plane) in planes.iter().enumerate() {
        let standalone = out_dir.join(format!("project_exposure_{}.tif", index + 1));
        assert!(standalone.is_file(), "{} missing", standalone.display());
        let bundled_bytes = std::fs::read(out_dir.join(plane["rgb"].as_str().unwrap())).unwrap();
        let standalone_bytes = std::fs::read(&standalone).unwrap();
        assert_eq!(
            bundled_bytes, standalone_bytes,
            "bundle layer and standalone plane must be byte-identical"
        );
    }

    // The folder can be reimported, also with a layered Photoshop file, but
    // not with a file the export did not write.
    let manifest_path = out_dir.join("manifest.json");
    let mut manifest = v.clone();
    manifest["layered_psd"] = "layers.psd".into();
    std::fs::write(&manifest_path, manifest.to_string()).unwrap();
    std::fs::write(out_dir.join("layers.psd"), b"8BPS").unwrap();
    let reimport = || {
        Command::new(bin)
            .arg("layers-reimport")
            .arg("--project")
            .arg(&project)
            .arg("--layers-dir")
            .arg(&out_dir)
            .arg("--dry-run")
            .output()
            .unwrap()
    };
    let out = reimport();
    assert!(out.status.success(), "{out:?}");
    std::fs::write(out_dir.join("other_exposure_9.tif"), b"").unwrap();
    let out = reimport();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("other_exposure_9.tif"));
}

#[test]
fn export_layers_default_stays_plane_less_byte_identical() {
    let tmp = tempdir().unwrap();
    let out_dirs = ["layers_plain_a", "layers_plain_b", "layers_flag"];
    let mut manifests = Vec::new();
    for (i, name) in out_dirs.iter().enumerate() {
        let job = tmp.path().join(format!("job{i}"));
        write_test_images(&job);
        write_mask(&job);
        let project = write_two_exposure_project(&job);

        let out_dir = tmp.path().join(name);
        let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
        let mut cmd = Command::new(bin);
        cmd.arg("export-layers")
            .arg("--project")
            .arg(&project)
            .arg("--out-dir")
            .arg(&out_dir)
            .arg("--format")
            .arg("png")
            .arg("--layers-mode")
            .arg("rgba")
            .arg("--include-seam")
            .arg("false");
        if name == &"layers_flag" {
            // Control: the flag changes the manifest; plain runs must not.
            cmd.arg("--blend-planes");
        }
        let status = cmd.status().unwrap();
        assert!(status.success());

        let raw = std::fs::read(out_dir.join("manifest.json")).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        if name != &"layers_flag" {
            // The writer skips the key entirely when empty (default/legacy
            // manifests stay byte-identical).
            assert!(
                !v.as_object().unwrap().contains_key("blend_planes"),
                "default export must not carry a blend_planes key"
            );
        }
        if name != &"layers_flag" {
            assert!(
                !out_dir.read_dir().unwrap().any(|e| e
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("_exposure_")),
                "default export must not emit any `_exposure_<n>.tif` plane files"
            );
        }
        manifests.push((name, raw));
    }
    assert_ne!(
        manifests[0].1, manifests[2].1,
        "flag run must differ from the plane-less default"
    );
    assert_eq!(
        manifests[0].1, manifests[1].1,
        "two default runs must produce byte-identical manifests"
    );
}
