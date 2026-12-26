use std::path::{Path, PathBuf};

use aurastitch_batch::watch::{GroupingRule, WatchScanner, WatchScannerConfig};

fn write_test_images(dir: &Path, names: &[&str]) {
    std::fs::create_dir_all(dir).unwrap();
    for (i, name) in names.iter().enumerate() {
        let img = image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([(i as u8).wrapping_mul(40), 10, 200, 255]),
        );
        img.save(dir.join(name)).unwrap();
    }
}

fn write_template(path: &Path) {
    let t = aurastitch_project::TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "watch".to_string(),
        description: None,
        created_at: "2026-03-05T00:00:00Z".to_string(),
        settings: aurastitch_project::TemplateSettingsV1 {
            stitch_mode: Default::default(),
            planar: Default::default(),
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
            editor: aurastitch_core::panorama::EditorState {
                output_width: 256,
                output_height: 128,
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
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec_pretty(&t).unwrap()).unwrap();
}

fn cfg(
    template: aurastitch_project::TemplateV1,
    input_dir: PathBuf,
    output_dir: PathBuf,
) -> WatchScannerConfig {
    WatchScannerConfig {
        template,
        input_dir,
        output_dir,
        pattern: "*.png".to_string(),
        recursive: false,
        min_images: 2,
        grouping: GroupingRule::Subdir,
        manifest_name: "aurastitch.watch.manifest.json".to_string(),
        content_gap_multiple: None,
    }
}

#[test]
fn watch_scanner_manifest_parse_errors_are_recorded_and_do_not_abort_scan() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    // Two sets; one has a malformed manifest.
    let bad = input_dir.join("bad");
    let good = input_dir.join("good");
    write_test_images(&bad, &["a.png", "b.png"]);
    write_test_images(&good, &["a.png", "b.png"]);
    std::fs::write(
        bad.join("aurastitch.watch.manifest.json"),
        b"{not valid json",
    )
    .unwrap();
    let manifest = aurastitch_batch::watch::WatchManifestV1 {
        version: 1,
        output_name: Some("ok".to_string()),
        images: vec!["a.png".to_string(), "b.png".to_string()],
    };
    std::fs::write(
        good.join("aurastitch.watch.manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let mut cfg = cfg(template, input_dir, out_dir.clone());
    cfg.grouping = GroupingRule::Manifest;
    let watch_state = out_dir.join("watch_state.json");

    let mut s = WatchScanner::load_or_new(cfg, watch_state).unwrap();
    let r = s.scan_step(1024).unwrap();
    assert_eq!(r.new_jobs.len(), 1);
    assert_eq!(
        r.new_jobs[0]
            .output_dir
            .file_name()
            .unwrap()
            .to_string_lossy(),
        "ok"
    );

    let st = s.state();
    assert!(
        !st.errors.is_empty(),
        "expected manifest parse error to be recorded"
    );
}

#[test]
fn watch_scanner_state_config_mismatch_is_explicit_error() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();
    let watch_state = out_dir.join("watch_state.json");

    // Create a state file with default config.
    let mut s0 = WatchScanner::load_or_new(
        cfg(template.clone(), input_dir.clone(), out_dir.clone()),
        watch_state.clone(),
    )
    .unwrap();
    let _ = s0.scan_step(1).unwrap();

    // Reopen with a different pattern; should error instead of silently misbehaving.
    let mut cfg2 = cfg(template, input_dir, out_dir);
    cfg2.pattern = "*.jpg".to_string();
    let res = WatchScanner::load_or_new(cfg2, watch_state);
    assert!(res.is_err());
    let err = res.err().unwrap();
    assert!(
        format!("{err:#}").contains("watch scanner state was created with different settings"),
        "err={err:#}"
    );
}

#[test]
fn watch_scanner_detects_incremental_arrival_and_persists_state() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    let watch_state = out_dir.join("watch_state.json");
    let batch_state = out_dir.join("batch_state.json");

    let job_a = input_dir.join("jobA");
    write_test_images(&job_a, &["a.png"]);

    // First scan: insufficient images => no jobs.
    let mut s0 = WatchScanner::load_or_new(
        cfg(template.clone(), input_dir.clone(), out_dir.clone()),
        watch_state.clone(),
    )
    .unwrap();
    let r0 = s0.scan_step(1024).unwrap();
    assert_eq!(r0.new_jobs.len(), 0);

    // Add one more image; rescan after a simulated restart.
    write_test_images(&job_a, &["b.png"]);
    let mut s1 = WatchScanner::load_or_new(
        cfg(template.clone(), input_dir.clone(), out_dir.clone()),
        watch_state.clone(),
    )
    .unwrap();
    // Subdir grouping debounces: the file set must be observed identical across
    // two scans before it becomes a job (guards against still-copying files).
    let r_pre = s1.scan_step(1024).unwrap();
    assert_eq!(r_pre.new_jobs.len(), 0);
    let r1 = s1.scan_step(1024).unwrap();
    assert_eq!(r1.new_jobs.len(), 1);
    assert!(r1.new_jobs[0].project_path.is_file());
    assert!(r1.new_jobs[0].output_dir.is_dir());
    assert!(!r1.new_jobs[0].id.is_empty());

    let added =
        aurastitch_batch::watch::enqueue_jobs_into_state_file(&batch_state, r1.new_jobs.clone())
            .unwrap();
    assert_eq!(added, 1);
    let st = aurastitch_batch::load_state(&batch_state).unwrap();
    assert_eq!(st.jobs.len(), 1);
    assert_eq!(st.jobs[0].job.id, r1.new_jobs[0].id);

    // Another restart + scan must not duplicate.
    let mut s2 = WatchScanner::load_or_new(cfg(template, input_dir, out_dir), watch_state).unwrap();
    let r2 = s2.scan_step(1024).unwrap();
    assert_eq!(r2.new_jobs.len(), 0);
    let added2 =
        aurastitch_batch::watch::enqueue_jobs_into_state_file(&batch_state, r2.new_jobs).unwrap();
    assert_eq!(added2, 0);
    let st2 = aurastitch_batch::load_state(&batch_state).unwrap();
    assert_eq!(st2.jobs.len(), 1);
}

#[test]
fn watch_scanner_manifest_grouping_uses_explicit_name_and_sanitizes() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    let set = input_dir.join("set1");
    write_test_images(&set, &["a.png", "b.png"]);
    let manifest = aurastitch_batch::watch::WatchManifestV1 {
        version: 1,
        output_name: Some("My Set 01".to_string()),
        images: vec!["a.png".to_string(), "b.png".to_string()],
    };
    std::fs::write(
        set.join("aurastitch.watch.manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let mut cfg = cfg(template, input_dir, out_dir.clone());
    cfg.grouping = GroupingRule::Manifest;

    let watch_state = out_dir.join("watch_state.json");
    let mut s = WatchScanner::load_or_new(cfg, watch_state).unwrap();
    let r = s.scan_step(1024).unwrap();
    assert_eq!(r.new_jobs.len(), 1);
    let job = &r.new_jobs[0];
    let name = job
        .output_dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert_eq!(name, "My_Set_01");
    assert!(job.project_path.is_file());
}

#[test]
fn watch_scanner_job_name_collisions_are_stable_and_deterministic() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    // Create in reverse order to ensure traversal sorting, not creation order, drives naming.
    let d2 = input_dir.join("a_b");
    let d1 = input_dir.join("a b");
    write_test_images(&d2, &["a.png", "b.png"]);
    write_test_images(&d1, &["a.png", "b.png"]);

    let watch_state = out_dir.join("watch_state.json");
    let mut s =
        WatchScanner::load_or_new(cfg(template, input_dir, out_dir.clone()), watch_state).unwrap();
    // First observation only records the file-set signature (debounce).
    let _ = s.scan_step(1024).unwrap();
    let r = s.scan_step(1024).unwrap();
    assert_eq!(r.new_jobs.len(), 2);

    let mut names: Vec<String> = r
        .new_jobs
        .iter()
        .map(|j| {
            j.output_dir
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string()
        })
        .collect();
    names.sort();
    assert_eq!(names, vec!["a_b".to_string(), "a_b__2".to_string()]);
}

#[test]
fn watch_scanner_late_arriving_images_produce_a_new_job_not_a_latched_partial_set() {
    // Regression: subdir job ids used to depend only on the directory name, so
    // images arriving after the job was enqueued were silently ignored forever.
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    let watch_state = out_dir.join("watch_state.json");
    let job_a = input_dir.join("jobA");
    write_test_images(&job_a, &["a.png", "b.png"]);

    let mut s = WatchScanner::load_or_new(
        cfg(template.clone(), input_dir.clone(), out_dir.clone()),
        watch_state.clone(),
    )
    .unwrap();
    let _ = s.scan_step(1024).unwrap();
    let r1 = s.scan_step(1024).unwrap();
    assert_eq!(r1.new_jobs.len(), 1);
    let first_id = r1.new_jobs[0].id.clone();
    let first_project = r1.new_jobs[0].project_path.clone();

    // A third image lands in the same directory after the job was created.
    write_test_images(&job_a, &["c.png"]);
    let _ = s.scan_step(1024).unwrap();
    let r2 = s.scan_step(1024).unwrap();
    assert_eq!(
        r2.new_jobs.len(),
        1,
        "late-arriving image must produce a new content-addressed job"
    );
    assert_ne!(r2.new_jobs[0].id, first_id);
    assert_ne!(r2.new_jobs[0].project_path, first_project);

    // The regenerated project must reference all three images.
    let proj_bytes = std::fs::read(&r2.new_jobs[0].project_path).unwrap();
    let proj: serde_json::Value = serde_json::from_slice(&proj_bytes).unwrap();
    let n_images = proj["images"].as_array().map(|a| a.len()).unwrap_or(0);
    assert_eq!(n_images, 3, "regenerated project must include late image");
}

#[test]
#[ignore]
fn watch_scanner_perf_harness_large_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    // Create a moderately large tree (dirs only) to measure traversal overhead.
    for i in 0..2000u32 {
        let d = input_dir.join(format!("job_{:04}", i));
        std::fs::create_dir_all(&d).unwrap();
    }

    let watch_state = out_dir.join("watch_state.json");
    let mut s = WatchScanner::load_or_new(
        WatchScannerConfig {
            template,
            input_dir: input_dir.clone(),
            output_dir: out_dir,
            pattern: "*.png".to_string(),
            recursive: false,
            min_images: 2,
            grouping: GroupingRule::Subdir,
            manifest_name: "aurastitch.watch.manifest.json".to_string(),
            content_gap_multiple: None,
        },
        watch_state,
    )
    .unwrap();

    let t0 = std::time::Instant::now();
    let _ = s.scan_step(10_000).unwrap();
    eprintln!("scan elapsed: {:?}", t0.elapsed());
}

// --- content grouping (GroupingRule::Content) ---

/// JPEG with an XMP packet carrying Make/Model/Lens + exif:DateTimeOriginal,
/// the same fixture shape the batch-builder grouping tests use, so
/// `collect_image_records_from_paths_v1` sees a real EXIF capture timeline.
fn write_jpeg_with_xmp(path: &Path, xmp: &str) {
    let mut img = image::RgbImage::new(128, 64);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x ^ y) & 0xFF) as u8;
            img.put_pixel(x, y, image::Rgb([v, 255 - v, (v / 2) ^ 0x5A]));
        }
    }
    img.save(path).unwrap();
    let jpeg_bytes = std::fs::read(path).unwrap();
    let with_xmp = aurastitch_core::export::metadata::jpeg_insert_xmp_app1(&jpeg_bytes, xmp)
        .expect("insert xmp");
    std::fs::write(path, with_xmp).unwrap();
}

fn xmp_packet(capture_time: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/" xmlns:exif="http://ns.adobe.com/exif/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description tiff:Make="Aura" tiff:Model="AuraCam" aux:LensModel="AuraLens" exif:DateTimeOriginal="{capture_time}"/></rdf:RDF></x:xmpmeta>"#
    )
}

/// One watch directory holding two EXIF-time-separated panoramas:
/// a1/a2 at 10:00:00/01 and b1/b2 at 10:01:00/01 → 1s cadence inside each
/// group, 59s gap between groups.
fn write_two_group_timeline(dir: &Path) {
    let files = [
        ("a1.jpg", "2026-03-08T10:00:00Z"),
        ("a2.jpg", "2026-03-08T10:00:01Z"),
        ("b1.jpg", "2026-03-08T10:01:00Z"),
        ("b2.jpg", "2026-03-08T10:01:01Z"),
    ];
    std::fs::create_dir_all(dir).unwrap();
    for (name, ts) in files {
        write_jpeg_with_xmp(&dir.join(name), &xmp_packet(ts));
    }
}

fn content_cfg(
    template: aurastitch_project::TemplateV1,
    input_dir: PathBuf,
    output_dir: PathBuf,
    gap_multiple: Option<u32>,
) -> WatchScannerConfig {
    WatchScannerConfig {
        template,
        input_dir,
        output_dir,
        pattern: "*.jpg".to_string(),
        recursive: false,
        min_images: 2,
        grouping: GroupingRule::Content,
        manifest_name: "aurastitch.watch.manifest.json".to_string(),
        content_gap_multiple: gap_multiple,
    }
}

#[test]
fn watch_content_grouping_splits_exif_timeline_into_jobs() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    // Flat timeline directly inside a watched subdirectory.
    let set = input_dir.join("card1");
    write_two_group_timeline(&set);

    let watch_state = out_dir.join("watch_state.json");
    let mut s = WatchScanner::load_or_new(
        content_cfg(
            template.clone(),
            input_dir.clone(),
            out_dir.clone(),
            None, // default multiple (3): 59s gap >> 3x1s median → split
        ),
        watch_state.clone(),
    )
    .unwrap();
    // Quiescence: the first observation only records the file-set signature.
    let r0 = s.scan_step(1024).unwrap();
    assert_eq!(r0.new_jobs.len(), 0, "first observation must only debounce");
    let r1 = s.scan_step(1024).unwrap();
    assert_eq!(r1.new_jobs.len(), 2, "two detected groups → two jobs");

    // Both jobs share the same rel_dir and carry the group's images.
    let mut member_counts: Vec<usize> = r1
        .new_jobs
        .iter()
        .map(|j| j.inputs.len())
        .collect::<Vec<_>>();
    member_counts.sort();
    assert_eq!(member_counts, vec![2, 2]);
    for j in &r1.new_jobs {
        assert!(
            j.project_path.is_file(),
            "{} missing",
            j.project_path.display()
        );
        let bytes = std::fs::read(&j.project_path).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["images"].as_array().unwrap().len(), 2);
    }

    // Rescan must not duplicate (content-addressed job ids).
    let mut s2 = WatchScanner::load_or_new(
        content_cfg(template.clone(), input_dir.clone(), out_dir.clone(), None),
        watch_state.clone(),
    )
    .unwrap();
    let r2 = s2.scan_step(1024).unwrap();
    assert_eq!(r2.new_jobs.len(), 0, "settled dir must not re-detect");

    // A larger multiple keeps the whole timeline in one job.
    let out_merged = out_dir.join("merged");
    std::fs::create_dir_all(&out_merged).unwrap();
    let mut s3 = WatchScanner::load_or_new(
        content_cfg(template, input_dir, out_merged.clone(), Some(60)),
        out_merged.join("watch_state.json"),
    )
    .unwrap();
    let _ = s3.scan_step(1024).unwrap();
    let r4 = s3.scan_step(1024).unwrap();
    assert_eq!(
        r4.new_jobs.len(),
        1,
        "60x median keeps the 59s gap inside one group"
    );
    assert_eq!(r4.new_jobs[0].inputs.len(), 4);
}

#[test]
fn watch_content_grouping_state_rejects_changed_gap_multiple() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();
    let watch_state = out_dir.join("watch_state.json");

    let mut s0 = WatchScanner::load_or_new(
        content_cfg(template.clone(), input_dir.clone(), out_dir.clone(), None),
        watch_state.clone(),
    )
    .unwrap();
    let _ = s0.scan_step(1).unwrap();

    // Same grouping but a different content_gap_multiple: explicit mismatch.
    let res = WatchScanner::load_or_new(
        content_cfg(template, input_dir, out_dir, Some(5)),
        watch_state,
    );
    assert!(res.is_err());
    let err = format!("{:#}", res.err().unwrap());
    assert!(
        err.contains("watch scanner state was created with different settings")
            && err.contains("content_gap_multiple"),
        "err={err}"
    );
}

#[test]
fn watch_content_grouping_late_arrival_replaces_group() {
    // Same content-addressing contract as the subdir rule: images landing in
    // a settled timeline change the group membership, so a new job (with the
    // full set) is produced instead of the old one latching.
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    let set = input_dir.join("card1");
    std::fs::create_dir_all(&set).unwrap();
    for (name, ts) in [
        ("a1.jpg", "2026-03-08T10:00:00Z"),
        ("a2.jpg", "2026-03-08T10:00:01Z"),
    ] {
        write_jpeg_with_xmp(&set.join(name), &xmp_packet(ts));
    }

    let watch_state = out_dir.join("watch_state.json");
    let mut s = WatchScanner::load_or_new(
        content_cfg(template.clone(), input_dir.clone(), out_dir.clone(), None),
        watch_state.clone(),
    )
    .unwrap();
    let _ = s.scan_step(1024).unwrap();
    let r1 = s.scan_step(1024).unwrap();
    assert_eq!(r1.new_jobs.len(), 1);
    let first_id = r1.new_jobs[0].id.clone();
    assert_eq!(r1.new_jobs[0].inputs.len(), 2);

    // A third image lands in the same (settled) timeline.
    write_jpeg_with_xmp(&set.join("a3.jpg"), &xmp_packet("2026-03-08T10:00:02Z"));
    let _ = s.scan_step(1024).unwrap();
    let r2 = s.scan_step(1024).unwrap();
    assert_eq!(
        r2.new_jobs.len(),
        1,
        "membership change must produce a new job"
    );
    assert_ne!(r2.new_jobs[0].id, first_id);
    assert_eq!(r2.new_jobs[0].inputs.len(), 3);

    // The regenerated project references all three images.
    let bytes = std::fs::read(&r2.new_jobs[0].project_path).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["images"].as_array().unwrap().len(), 3);
}

#[test]
fn watch_content_grouping_missing_capture_times_are_unassigned_not_jobs() {
    // Plain PNGs carry no EXIF: every candidate group falls out as
    // unassigned (missing capture time) and no job is detected.
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    let set = input_dir.join("plain");
    write_test_images(&set, &["a.png", "b.png"]);

    let mut cfg = content_cfg(template, input_dir, out_dir.clone(), None);
    cfg.pattern = "*.png".to_string();
    let mut s = WatchScanner::load_or_new(cfg, out_dir.join("watch_state.json")).unwrap();
    let _ = s.scan_step(1024).unwrap();
    let r = s.scan_step(1024).unwrap();
    assert_eq!(r.new_jobs.len(), 0, "no timestamps → no content groups");
}

/// Relative --input-dir/--output-dir values must be absolutized once at
/// scanner construction: generated projects resolve image paths against the
/// project dir, so CWD-relative stored roots produced nonexistent per-job
/// image paths and every generated job failed.
#[test]
fn watch_scanner_relative_dirs_are_absolutized_into_generated_projects() {
    let tmp = tempfile::tempdir().unwrap();
    // Physical layout: <tmp>/inputs/jobA/*.png, output at <tmp>/out.
    let physical_input = tmp.path().join("inputs");
    let physical_out = tmp.path().join("out");
    std::fs::create_dir_all(&physical_input).unwrap();
    std::fs::create_dir_all(&physical_out).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    write_test_images(&physical_input.join("jobA"), &["a.png", "b.png"]);

    // Pretend the CWD is <tmp> and the CLI passed RELATIVE dirs.
    let prev_cwd = std::env::current_dir().unwrap();
    std::env::set_current_dir(tmp.path()).unwrap();
    let scan = (|| -> anyhow::Result<_> {
        let mut s = WatchScanner::load_or_new(
            cfg(
                template.clone(),
                PathBuf::from("inputs"),
                PathBuf::from("out"),
            ),
            physical_out.join("watch_state.json"),
        )?;
        // Two cycles: the first records the dir signature, the second
        // confirms quiescence and emits the job.
        let _ = s.scan_step(1024)?;
        let r = s.scan_step(1024)?;
        Ok((s, r))
    })();
    std::env::set_current_dir(prev_cwd).unwrap();
    let (_s, r) = scan.unwrap();

    assert_eq!(r.new_jobs.len(), 1, "one complete subdir job expected");
    let project_path = &r.new_jobs[0].project_path;
    assert!(
        project_path.is_absolute(),
        "generated project path must be absolute, got {project_path:?}"
    );
    let project_json = std::fs::read_to_string(project_path).unwrap();
    let v: serde_json::Value = serde_json::from_str(&project_json).unwrap();
    let img = v["images"][0]["image"]["path"]
        .as_str()
        .expect("generated project must carry image paths");
    // The image path must resolve against the PROJECT dir on disk.
    let resolved = project_path.parent().unwrap().join(img);
    assert!(
        resolved.exists(),
        "generated image path {img:?} must exist when resolved against the project dir ({resolved:?})"
    );
}

/// A symlink loop inside the input tree (`ln -s . loop`) must not make the
/// scanner recurse forever with unbounded queue growth: symlinked DIRECTORIES
/// are never descended into, while symlinked files still match as inputs.
#[cfg(unix)]
#[test]
fn watch_scanner_does_not_descend_into_symlink_directory_loops() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    // A real job set, a symlinked FILE that must still count as an input, and
    // a self-symlink directory cycle pointing back at the input root.
    let job_a = input_dir.join("jobA");
    write_test_images(&job_a, &["a.png", "b.png"]);
    std::os::unix::fs::symlink(job_a.join("a.png"), job_a.join("link.png")).unwrap();
    std::os::unix::fs::symlink(&input_dir, input_dir.join("loop")).unwrap();

    let mut watch_cfg = cfg(template, input_dir, out_dir.clone());
    watch_cfg.recursive = true;
    let mut s = WatchScanner::load_or_new(watch_cfg, out_dir.join("watch_state.json")).unwrap();

    // A bounded number of steps must terminate with a bounded queue; before
    // the fix, every visited directory re-enqueued the loop symlink with
    // ever-growing `loop/loop/...` path sets and the queue never drained.
    let mut detected = 0usize;
    for step in 0..8 {
        let r = s.scan_step(1024).unwrap();
        assert!(
            r.queue_len < 10,
            "step {step}: symlink loop must not enqueue unbounded child paths (queue={})",
            r.queue_len
        );
        detected += r.new_jobs.len();
    }
    assert_eq!(detected, 1, "exactly one job (jobA, incl. the linked file)");

    // The job must not live inside the symlinked directory.
    for job in s.state().jobs.values() {
        assert!(
            !job.rel_dir.contains("loop"),
            "no job may be detected inside the symlinked directory"
        );
    }
}

/// A pre-existing `<out>/<job>/project.json` must only be reused when it
/// matches the currently detected inputs; a stale one (inputs gained a file
/// since the project was written) is rebuilt with the full new set.
#[test]
fn watch_scanner_rebuilds_stale_project_when_inputs_gained_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    let template_path = tmp.path().join("template.json");
    write_template(&template_path);
    let template = aurastitch_project::TemplateV1::load_json(&template_path).unwrap();

    let job_a = input_dir.join("jobA");
    write_test_images(&job_a, &["a.png", "b.png"]);

    let project_path = out_dir.join("jobA").join("project.json");
    let watch_state = out_dir.join("watch_state.json");
    let count_images = |path: &Path| -> usize {
        let bytes = std::fs::read(path).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        v["images"].as_array().map(|a| a.len()).unwrap_or(0)
    };

    // First detection builds the project with the original two images.
    let mut s = WatchScanner::load_or_new(
        cfg(template.clone(), input_dir.clone(), out_dir.clone()),
        watch_state.clone(),
    )
    .unwrap();
    let _ = s.scan_step(1024).unwrap();
    let r1 = s.scan_step(1024).unwrap();
    assert_eq!(r1.new_jobs.len(), 1);
    assert_eq!(count_images(&project_path), 2);

    // A third image lands, and the scanner state is lost (fresh state, out
    // dirs persist): the new detection resolves to the same job NAME and out
    // dir, which still holds the STALE two-image project.
    write_test_images(&job_a, &["c.png"]);
    std::fs::remove_file(&watch_state).unwrap();
    let mut s2 = WatchScanner::load_or_new(
        cfg(template, input_dir.clone(), out_dir.clone()),
        watch_state.clone(),
    )
    .unwrap();
    let _ = s2.scan_step(1024).unwrap();
    let r2 = s2.scan_step(1024).unwrap();
    assert_eq!(r2.new_jobs.len(), 1, "changed inputs must re-detect");
    assert_eq!(
        r2.new_jobs[0].project_path, project_path,
        "fresh state reuses the existing job name and out dir"
    );

    // The stale project must have been rebuilt with the full new set.
    assert_eq!(
        count_images(&project_path),
        3,
        "regenerated project must include the newly arrived image"
    );

    // An EQUAL project is reused (not rewritten): with the state lost again
    // but unchanged inputs, the re-detection must leave the project untouched.
    let mtime_before = std::fs::metadata(&project_path)
        .unwrap()
        .modified()
        .unwrap();
    std::fs::remove_file(&watch_state).unwrap();
    let mut s3 = WatchScanner::load_or_new(
        cfg(
            aurastitch_project::TemplateV1::load_json(&template_path).unwrap(),
            input_dir,
            out_dir,
        ),
        watch_state,
    )
    .unwrap();
    let _ = s3.scan_step(1024).unwrap();
    let r3 = s3.scan_step(1024).unwrap();
    assert_eq!(r3.new_jobs.len(), 1, "state loss must re-detect");
    let mtime_after = std::fs::metadata(&project_path)
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(
        mtime_before, mtime_after,
        "matching project must be reused, not rebuilt"
    );
}
