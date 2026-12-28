use std::process::Command;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn write_test_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let mut img = RgbaImage::new(64, 32);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(3) ^ y.wrapping_mul(7)) & 0xFF) as u8;
            img.put_pixel(x, y, Rgba([v, 255 - v, v ^ 0x5A, 255]));
        }
    }
    img.save(dir.join("a.png")).unwrap();
    img.save(dir.join("b.png")).unwrap();
}

fn write_template(path: &std::path::Path) {
    let t = panobella_project::TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "t".to_string(),
        description: None,
        created_at: "2026-03-05T00:00:00Z".to_string(),
        settings: panobella_project::TemplateSettingsV1 {
            stitch_mode: Default::default(),
            planar: Default::default(),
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
            editor: panobella_core::panorama::EditorState {
                output_width: 256,
                output_height: 128,
                projection: panobella_core::Projection::Spherical,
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

#[test]
fn batch_watch_enqueues_jobs_incrementally_and_persists_scanner_state() {
    let tmp = tempdir().unwrap();
    let input_root = tmp.path().join("inputs");
    let out_root = tmp.path().join("out");
    std::fs::create_dir_all(&input_root).unwrap();
    std::fs::create_dir_all(&out_root).unwrap();

    let tmpl = tmp.path().join("template.json");
    write_template(&tmpl);

    let j1 = input_root.join("job1");
    write_test_images(&j1);

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = Command::new(bin)
        .arg("batch")
        .arg("watch")
        .arg("--template")
        .arg(&tmpl)
        .arg("--input-dir")
        .arg(&input_root)
        .arg("--output-dir")
        .arg(&out_root)
        .arg("--pattern")
        .arg("*.png")
        .arg("--dirs-per-step")
        .arg("1024")
        .arg("--interval-ms")
        .arg("0")
        .arg("--max-steps")
        .arg("2")
        .arg("--run=false")
        .status()
        .unwrap();
    assert!(status.success());

    let state_path = out_root.join("batch_state.json");
    let watch_state_path = out_root.join("watch_state.json");
    assert!(state_path.is_file());
    assert!(watch_state_path.is_file());

    let st = panobella_batch::load_state(&state_path).unwrap();
    assert_eq!(st.jobs.len(), 1);
    assert!(st.jobs[0].job.output_dir.join("project.json").is_file());

    // Add a second job and re-run watch; must append without duplicating.
    let j2 = input_root.join("job2");
    write_test_images(&j2);

    let status2 = Command::new(bin)
        .arg("batch")
        .arg("watch")
        .arg("--template")
        .arg(&tmpl)
        .arg("--input-dir")
        .arg(&input_root)
        .arg("--output-dir")
        .arg(&out_root)
        .arg("--pattern")
        .arg("*.png")
        .arg("--dirs-per-step")
        .arg("1024")
        .arg("--interval-ms")
        .arg("0")
        .arg("--max-steps")
        .arg("2")
        .arg("--run=false")
        .status()
        .unwrap();
    assert!(status2.success());

    let st2 = panobella_batch::load_state(&state_path).unwrap();
    assert_eq!(st2.jobs.len(), 2);
}

fn xmp_packet(capture_time: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/" xmlns:exif="http://ns.adobe.com/exif/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description tiff:Make="Panobella" tiff:Model="PanobellaCam" aux:LensModel="PanobellaLens" exif:DateTimeOriginal="{capture_time}"/></rdf:RDF></x:xmpmeta>"#
    )
}

fn write_jpeg_with_xmp(path: &std::path::Path, xmp: &str) {
    let mut img = image::RgbImage::new(128, 64);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x ^ y) & 0xFF) as u8;
            img.put_pixel(x, y, image::Rgb([v, 255 - v, (v / 2) ^ 0x5A]));
        }
    }
    img.save(path).unwrap();
    let jpeg_bytes = std::fs::read(path).unwrap();
    let with_xmp = panobella_core::export::metadata::jpeg_insert_xmp_app1(&jpeg_bytes, xmp)
        .expect("insert xmp");
    std::fs::write(path, with_xmp).unwrap();
}

#[test]
fn batch_watch_content_grouping_detects_exif_time_groups_via_cli() {
    let tmp = tempdir().unwrap();
    let input_root = tmp.path().join("inputs");
    let out_root = tmp.path().join("out");
    std::fs::create_dir_all(&input_root).unwrap();
    std::fs::create_dir_all(&out_root).unwrap();

    let tmpl = tmp.path().join("template.json");
    write_template(&tmpl);

    // One watched directory, two EXIF-time-separated panoramas.
    let card = input_root.join("card1");
    std::fs::create_dir_all(&card).unwrap();
    for (name, ts) in [
        ("a1.jpg", "2026-03-08T10:00:00Z"),
        ("a2.jpg", "2026-03-08T10:00:01Z"),
        ("b1.jpg", "2026-03-08T10:01:00Z"),
        ("b2.jpg", "2026-03-08T10:01:01Z"),
    ] {
        write_jpeg_with_xmp(&card.join(name), &xmp_packet(ts));
    }

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = Command::new(bin)
        .arg("batch")
        .arg("watch")
        .arg("--template")
        .arg(&tmpl)
        .arg("--input-dir")
        .arg(&input_root)
        .arg("--output-dir")
        .arg(&out_root)
        .arg("--pattern")
        .arg("*.jpg")
        .arg("--grouping")
        .arg("content")
        .arg("--content-gap-multiple")
        .arg("3")
        .arg("--dirs-per-step")
        .arg("1024")
        .arg("--interval-ms")
        .arg("0")
        .arg("--max-steps")
        .arg("2")
        .arg("--run=false")
        .status()
        .unwrap();
    assert!(status.success());

    // Two detected groups → two enqueued jobs, each carrying one panorama.
    let st = panobella_batch::load_state(&out_root.join("batch_state.json")).unwrap();
    assert_eq!(st.jobs.len(), 2, "two content groups must become two jobs");
    for j in &st.jobs {
        assert_eq!(j.job.inputs.len(), 2, "each group carries two images");
        assert!(j.job.output_dir.join("project.json").is_file());
    }
}
