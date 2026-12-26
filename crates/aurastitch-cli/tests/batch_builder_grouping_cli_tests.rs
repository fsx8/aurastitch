use std::process::Command;

use tempfile::tempdir;

fn write_template(path: &std::path::Path, w: u32, h: u32, format: &str) {
    let t = aurastitch_project::TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "t".to_string(),
        description: None,
        created_at: "2026-02-15T00:00:00Z".to_string(),
        settings: aurastitch_project::TemplateSettingsV1 {
            stitch_mode: Default::default(),
            planar: Default::default(),
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output: aurastitch_project::OutputSettingsV1 {
                format: format.to_string(),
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
            editor: aurastitch_core::panorama::EditorState {
                output_width: w,
                output_height: h,
                projection: aurastitch_core::Projection::Spherical,
                ..Default::default()
            },
            optimize: None,
            sequence: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: std::collections::BTreeMap::new(),
            lens_group_camera_overrides: std::collections::BTreeMap::new(),
            rig: None,
            stereo: None,
        },
    };
    std::fs::write(path, serde_json::to_vec_pretty(&t).unwrap()).unwrap();
}

fn write_jpeg_with_xmp(path: &std::path::Path, xmp: &str) {
    // These grouping tests also run real alignment. Use enough unique
    // texture for honest geometric verification, rather than relying on
    // the old bug that counted every raw match as an inlier.
    let mut img = image::RgbImage::new(256, 128);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 16) as u8;
            img.put_pixel(x, y, image::Rgb([v, 255 - v, (v / 2) ^ 0x5A]));
        }
    }

    // Write a baseline JPEG.
    img.save(path).unwrap();
    let jpeg_bytes = std::fs::read(path).unwrap();
    let with_xmp = aurastitch_core::export::metadata::jpeg_insert_xmp_app1(&jpeg_bytes, xmp)
        .expect("insert xmp");
    std::fs::write(path, with_xmp).unwrap();

    // Sanity-check the bytes contain our packet.
    let bytes2 = std::fs::read(path).unwrap();
    let packets = aurastitch_core::export::metadata::jpeg_extract_xmp_packets(&bytes2);
    assert_eq!(packets.len(), 1);
    let extracted = String::from_utf8(packets[0].clone()).unwrap();
    assert!(extracted.contains("exif:DateTimeOriginal"));
}

fn xmp_packet(capture_time: &str) -> String {
    // The metadata parser is a simple string/attr extractor.
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/" xmlns:exif="http://ns.adobe.com/exif/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description tiff:Make="Aura" tiff:Model="AuraCam" aux:LensModel="AuraLens" exif:DateTimeOriginal="{capture_time}"/></rdf:RDF></x:xmpmeta>"#
    )
}

#[test]
fn batch_scan_exif_time_groups_and_writes_manifest_and_brackets() {
    let tmp = tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();

    // Two panorama groups split by time gap.
    let files = [
        ("a1.jpg", "2026-03-08T10:00:00Z"),
        ("a2.jpg", "2026-03-08T10:00:01Z"),
        ("b1.jpg", "2026-03-08T10:01:00Z"),
        ("b2.jpg", "2026-03-08T10:01:01Z"),
    ];
    for (name, ts) in files {
        write_jpeg_with_xmp(&input_dir.join(name), &xmp_packet(ts));
    }

    // Sanity-check grouping logic (same codepath as the CLI subcommand).
    {
        let cfg = aurastitch_batch::grouping::GroupingConfigV1 {
            mode: "exif-time".to_string(),
            pano_gap_seconds: 10,
            min_images: 2,
            bracket_size_override: Some(2),
            ..Default::default()
        };
        let paths =
            aurastitch_batch::grouping::discover_images_under_dir(&input_dir, "*.jpg", true)
                .unwrap();
        assert_eq!(paths.len(), 4);
        let recs = aurastitch_batch::grouping::collect_image_records_from_paths_v1(
            &input_dir, paths, &cfg,
        );
        assert!(
            recs.iter()
                .all(|r| r.capture_time.as_deref().unwrap_or("").contains('T')),
            "records missing capture_time: {:?}",
            recs.iter()
                .map(|r| (r.rel_path.clone(), r.capture_time.clone()))
                .collect::<Vec<_>>()
        );
        let plan = aurastitch_batch::grouping::plan_grouping_from_inputs_v1(cfg, recs);
        assert_eq!(plan.manifest.groups.len(), 2);
    }

    let template = tmp.path().join("template.json");
    write_template(&template, 320, 160, "png");

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("batch")
        .arg("scan")
        .arg("--template")
        .arg(&template)
        .arg("--input-dir")
        .arg(&input_dir)
        .arg("--output-dir")
        .arg(&out_dir)
        .arg("--pattern")
        .arg("*.jpg")
        .arg("--grouping")
        .arg("exif-time")
        .arg("--pano-gap-seconds")
        .arg("10")
        .arg("--bracket-size")
        .arg("2")
        .status()
        .unwrap();
    assert!(status.success());

    // Manifest + diagnostics are written by default for EXIF-time grouping.
    let manifest_path = out_dir.join("grouping_manifest.json");
    let diag_path = out_dir.join("grouping_diagnostics.json");
    assert!(manifest_path.is_file());
    assert!(diag_path.is_file());

    let m_bytes = std::fs::read(&manifest_path).unwrap();
    let m_val: serde_json::Value = serde_json::from_slice(&m_bytes).unwrap();
    let groups = m_val.get("groups").and_then(|v| v.as_array()).unwrap();
    assert_eq!(groups.len(), 2);
    // Bracket override should create at least one bracket per group.
    for g in groups {
        let brackets = g.get("brackets").and_then(|v| v.as_array()).unwrap();
        assert_eq!(brackets.len(), 1);
    }

    // Batch queue should have 2 jobs.
    let state = aurastitch_batch::load_state(&out_dir.join("batch_state.json")).unwrap();
    assert_eq!(state.jobs.len(), 2);

    // Projects should have bracket ids applied for both images in each job.
    for js in &state.jobs {
        let proj = aurastitch_project::AuraProjectV1::load_json(&js.job.project_path).unwrap();
        let bracketed = proj
            .images
            .iter()
            .filter(|img| img.bracket_id.as_deref().unwrap_or("").trim() != "")
            .count();
        assert_eq!(bracketed, 2);
    }

    // Import manifest should reproduce the same job count.
    let out_dir2 = tmp.path().join("out2");
    let status2 = Command::new(bin)
        .arg("batch")
        .arg("scan")
        .arg("--template")
        .arg(&template)
        .arg("--input-dir")
        .arg(&input_dir)
        .arg("--output-dir")
        .arg(&out_dir2)
        .arg("--grouping-manifest-in")
        .arg(&manifest_path)
        .arg("--grouping")
        .arg("exif-time")
        .status()
        .unwrap();
    assert!(status2.success());
    let state2 = aurastitch_batch::load_state(&out_dir2.join("batch_state.json")).unwrap();
    assert_eq!(state2.jobs.len(), 2);
}

#[test]
fn batch_scan_fixed_count_groups_by_filename_order_and_rejects_small_remainder() {
    let tmp = tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();

    // Five identically-patterned images (same robust-fixture recipe as the
    // EXIF-time test above); no EXIF needed for fixed-count grouping.
    for i in 1..=5 {
        // These grouping tests also run real alignment. Use enough unique
        // texture for honest geometric verification, rather than relying on
        // the old bug that counted every raw match as an inlier.
        let mut img = image::RgbImage::new(256, 128);
        for y in 0..img.height() {
            for x in 0..img.width() {
                let v = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 16) as u8;
                img.put_pixel(x, y, image::Rgb([v, 255 - v, (v / 2) ^ 0x5A]));
            }
        }
        img.save(input_dir.join(format!("f{i:02}.jpg"))).unwrap();
    }

    let template = tmp.path().join("template.json");
    write_template(&template, 320, 160, "png");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    // Missing --fixed-count is an explicit error, never a silent fallback.
    let missing = Command::new(bin)
        .arg("batch")
        .arg("scan")
        .arg("--template")
        .arg(&template)
        .arg("--input-dir")
        .arg(&input_dir)
        .arg("--output-dir")
        .arg(&out_dir)
        .arg("--grouping")
        .arg("fixed-count")
        .output()
        .unwrap();
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(
        stderr.contains("--fixed-count"),
        "error must name the flag: {stderr}"
    );

    // N=2 over 5 images: groups [f01,f02], [f03,f04]; the single-image
    // remainder is below --min-images 2 and is reported unassigned.
    let run = Command::new(bin)
        .arg("batch")
        .arg("scan")
        .arg("--template")
        .arg(&template)
        .arg("--input-dir")
        .arg(&input_dir)
        .arg("--output-dir")
        .arg(&out_dir)
        .arg("--pattern")
        .arg("*.jpg")
        .arg("--grouping")
        .arg("fixed-count")
        .arg("--fixed-count")
        .arg("2")
        .arg("--min-images")
        .arg("2")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "batch scan failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );

    let manifest_path = out_dir.join("grouping_manifest.json");
    assert!(manifest_path.is_file());
    let m_val: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    let groups = m_val.get("groups").and_then(|v| v.as_array()).unwrap();
    assert_eq!(groups.len(), 2);
    let members: Vec<Vec<String>> = groups
        .iter()
        .map(|g| {
            g.get("slots")
                .and_then(|s| s.get("cam0"))
                .and_then(|v| v.as_array())
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect()
        })
        .collect();
    assert_eq!(
        members,
        vec![
            vec!["f01.jpg".to_string(), "f02.jpg".to_string()],
            vec!["f03.jpg".to_string(), "f04.jpg".to_string()],
        ]
    );
    // Config echo records the mode and size for repro.
    let cfg = m_val.get("config").unwrap();
    assert_eq!(
        cfg.get("mode").and_then(|v| v.as_str()),
        Some("fixed-count")
    );
    assert_eq!(
        cfg.get("fixed_count_size").and_then(|v| v.as_u64()),
        Some(2)
    );

    let unassigned = m_val.get("unassigned").and_then(|v| v.as_array()).unwrap();
    assert_eq!(unassigned.len(), 1);
    assert_eq!(
        unassigned[0].get("path").and_then(|v| v.as_str()),
        Some("f05.jpg")
    );
    assert_eq!(
        unassigned[0].get("reason").and_then(|v| v.as_str()),
        Some("remainder_too_small")
    );

    // Diagnostics explain the rejection.
    let diag_val: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out_dir.join("grouping_diagnostics.json")).unwrap())
            .unwrap();
    let events = diag_val.get("events").and_then(|v| v.as_array()).unwrap();
    assert!(events.iter().any(|ev| {
        ev.get("kind").and_then(|k| k.as_str()) == Some("unassigned")
            && ev.get("image").and_then(|i| i.as_str()) == Some("f05.jpg")
    }));

    let state = aurastitch_batch::load_state(&out_dir.join("batch_state.json")).unwrap();
    assert_eq!(state.jobs.len(), 2);
}
