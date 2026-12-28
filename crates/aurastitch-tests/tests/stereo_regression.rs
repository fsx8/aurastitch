use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aurastitch_core::ba_backend::BaBackend;
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_pipeline::Pipeline;
use sha2::Digest as _;

fn write_pattern(path: &Path, seed: u8) {
    let mut img = image::RgbaImage::new(64, 32);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(13) ^ y.wrapping_mul(7)) as u8).wrapping_add(seed);
            img.put_pixel(x, y, image::Rgba([v, 255 - v, v ^ 0x5A, 255]));
        }
    }
    img.save(path).unwrap();
}

fn img_ref(path: &str) -> aurastitch_project::ImageRef {
    aurastitch_project::ImageRef {
        path: PathBuf::from(path),
        content_hash: None,
        hash_algorithm: "sha256-first-1mb".to_string(),
        hash_mtime: None,
        hash_size: None,
    }
}

fn proj_img(id: u32, rel: &str) -> aurastitch_project::ProjectImageV1 {
    aurastitch_project::ProjectImageV1 {
        id,
        image: img_ref(rel),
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
    }
}

fn build_stereo_project(job: &Path, seeds: [u8; 4]) -> aurastitch_project::AuraProjectV1 {
    write_pattern(&job.join("l0.png"), seeds[0]);
    write_pattern(&job.join("r0.png"), seeds[1]);
    write_pattern(&job.join("l1.png"), seeds[2]);
    write_pattern(&job.join("r1.png"), seeds[3]);

    let rig = aurastitch_project::ProjectRigV1 {
        version: 1,
        name: "stereo".to_string(),
        slots: vec![
            aurastitch_project::RigSlotV1 {
                id: "left".to_string(),
                label: "Left".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
            aurastitch_project::RigSlotV1 {
                id: "right".to_string(),
                label: "Right".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
        ],
        instances: vec![
            aurastitch_project::RigInstanceV1 {
                id: "inst0".to_string(),
                slots: BTreeMap::from_iter([
                    ("left".to_string(), 0u32),
                    ("right".to_string(), 1u32),
                ]),
            },
            aurastitch_project::RigInstanceV1 {
                id: "inst1".to_string(),
                slots: BTreeMap::from_iter([
                    ("left".to_string(), 2u32),
                    ("right".to_string(), 3u32),
                ]),
            },
        ],
    };

    let stereo = aurastitch_project::StereoSettingsV1 {
        enabled: true,
        baseline_m: 0.064,
        left_slot_id: "left".to_string(),
        right_slot_id: "right".to_string(),
        convergence: aurastitch_project::StereoConvergenceV1::default(),
        lock_seams_across_eyes: true,
    };

    let cps = aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![
                aurastitch_core::control_points::ControlPoint {
                    id: Some("l0".to_string()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [10.0, 10.0],
                    point_j: [10.0, 10.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("l1".to_string()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [30.0, 12.0],
                    point_j: [30.0, 12.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("r0".to_string()),
                    image_i: 1,
                    image_j: 3,
                    point_i: [12.0, 9.0],
                    point_j: [12.0, 9.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("r1".to_string()),
                    image_i: 1,
                    image_j: 3,
                    point_i: [28.0, 15.0],
                    point_j: [28.0, 15.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
            ],
        },
    );

    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![
            proj_img(0, "l0.png"),
            proj_img(1, "r0.png"),
            proj_img(2, "l1.png"),
            proj_img(3, "r1.png"),
        ],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: Some(cps),
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: Some(rig),
        stereo: Some(stereo),
        photometric: {
            // These tests exercise seam locking across eyes; the seam
            // solver is opt-in (default off), so enable it explicitly.
            aurastitch_project::PhotometricSettingsV1 {
                seam: "on".to_string(),
                ..Default::default()
            }
        },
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
            output_width: 128,
            output_height: 64,
            projection: aurastitch_core::types::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    project.validate_basic().unwrap();
    project
}

fn best_shift_cost(
    left: &image::RgbaImage,
    right: &image::RgbaImage,
    max_dx: i32,
    max_dy: i32,
) -> (i32, i32, f64) {
    let (w, h) = left.dimensions();
    let luma = |img: &image::RgbaImage, x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64
    };
    let mut best = (0, 0, f64::INFINITY);
    for dy in -max_dy..=max_dy {
        for dx in -max_dx..=max_dx {
            let x_left_start = dx.max(0) as u32;
            let x_right_start = (-dx).max(0) as u32;
            let y_left_start = dy.max(0) as u32;
            let y_right_start = (-dy).max(0) as u32;
            let overlap_w = w.saturating_sub(dx.unsigned_abs());
            let overlap_h = h.saturating_sub(dy.unsigned_abs());
            if overlap_w < 16 || overlap_h < 16 {
                continue;
            }
            let mut sum = 0.0;
            let mut count = 0u64;
            for oy in 0..overlap_h {
                for ox in 0..overlap_w {
                    let lv = luma(left, x_left_start + ox, y_left_start + oy);
                    let rv = luma(right, x_right_start + ox, y_right_start + oy);
                    sum += (lv - rv).abs();
                    count += 1;
                }
            }
            let mean = sum / count.max(1) as f64;
            if mean < best.2 {
                best = (dx, dy, mean);
            }
        }
    }
    best
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn seam_label_bytes(seam: &aurastitch_core::seam::SeamMap) -> Vec<u8> {
    match seam {
        aurastitch_core::seam::SeamMap::LabelMap {
            width,
            height,
            labels,
        } => {
            let mut out = Vec::with_capacity(8 + labels.len() * 4);
            out.extend_from_slice(&width.to_le_bytes());
            out.extend_from_slice(&height.to_le_bytes());
            for &v in labels {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out
        }
    }
}

#[test]
fn stereo_tiny_is_pixel_deterministic() {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    let project = build_stereo_project(&job, [1, 2, 3, 4]);

    let project_path = job.join("project.json");
    project.save_json(&project_path).unwrap();

    let cache_dir = tmp.path().join("cache");
    let mut pipe = Pipeline::new(cache_dir);
    pipe.set_gpu_enabled(false);
    pipe.set_metrics_enabled(false);

    let mut out_l = InMemoryTiledOutput::default();
    let mut out_r = InMemoryTiledOutput::default();
    let (left_res, right_res) = pipe
        .render_final_stereo_to_outputs(
            &project_path,
            &project,
            BaBackend::InProcess,
            &mut out_l,
            &mut out_r,
        )
        .unwrap();

    // Seam determinism + locking across eyes.
    let seam_l = left_res.3.as_ref().expect("left seam");
    let seam_r = right_res.3.as_ref().expect("right seam");
    assert_eq!(seam_label_bytes(seam_l), seam_label_bytes(seam_r));

    // Camera translation signs (baseline).
    for cam in &left_res.1 {
        assert!(cam.translation.unwrap()[0] < 0.0);
    }
    for cam in &right_res.1 {
        assert!(cam.translation.unwrap()[0] > 0.0);
    }

    let img_l = out_l.into_image_rgba8().unwrap();
    let img_r = out_r.into_image_rgba8().unwrap();
    assert_eq!(img_l.dimensions(), img_r.dimensions());
    let raw_l = img_l.into_raw();
    let raw_r = img_r.into_raw();
    assert_ne!(raw_l, raw_r);

    // Stable regression hashes.
    let h_l = sha256_hex(&raw_l);
    let h_r = sha256_hex(&raw_r);
    let h_seam = sha256_hex(&seam_label_bytes(seam_l));

    // If this fails after an intentional pixel change, update these constants.
    // Updated 2026-10-08: solver world frame y-up (ADR-0011) — renders
    // corrected. Updated 2026-10-18: footprint-based auto multiband levels
    // — this 128x64 two-image-per-eye set drops from 4 to
    // 2 auto levels (mean footprint 64px -> log2(64/16) = 2); blend pixels
    // only. Updated 2026-10-18 (again): shared pow2 grid photometric
    // sampler — exposure comp is ON in this fixture (PhotometricSettingsV1
    // default), so the slightly different sample set shifts the solved gains
    // and hence blend pixels; seam labels unchanged. Updated 2026-11-06:
    // stride-2-consistent expansion in `pyr_up` (blend/pyramid.rs); seam labels
    // unchanged. Updated 2026-11-11: position-aware correspondence-ray origin
    // (photometric rays now start at each rig camera's translation instead of
    // the world origin). Same class as the 2026-10-18 sampler change: the
    // solved exposure gains shift, hence blend pixels; seam labels unchanged
    // and the vertical-disparity proxy still passes (geometry untouched).
    // Updated 2026-12-26: area-averaged exposure sampling (ADR-0054); gains
    // only, at most 1 levels, seam labels unchanged.
    // Updated 2026-12-27: the rig solve stops when nothing moves, so these poses
    // are the exact identity instead of 1e-15 off; one level in seven samples.
    const EXPECT_LEFT: &str = "ed762b1f506736170619e67528d0711ee6cf79aefee134583213f360145d3b5c";
    const EXPECT_RIGHT: &str = "b568b7b6899a7bdfb230cb907bfb7d64d65e8ee63e52ed894471f1f7562e0a83";
    const EXPECT_SEAM: &str = "f527a5a96fdb2f63e0b5d84a54021fe46ab1546d94e8511c78843e1a67103703";
    assert_eq!(h_l, EXPECT_LEFT, "left hash changed: {h_l}");
    assert_eq!(h_r, EXPECT_RIGHT, "right hash changed: {h_r}");
    assert_eq!(h_seam, EXPECT_SEAM, "seam hash changed: {h_seam}");
}

#[test]
fn stereo_vertical_disparity_proxy_stays_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    let project = build_stereo_project(&job, [1, 1, 3, 3]);

    let project_path = job.join("project.json");
    project.save_json(&project_path).unwrap();

    let cache_dir = tmp.path().join("cache");
    let mut pipe = Pipeline::new(cache_dir);
    pipe.set_gpu_enabled(false);
    pipe.set_metrics_enabled(false);

    let mut out_l = InMemoryTiledOutput::default();
    let mut out_r = InMemoryTiledOutput::default();
    let (left_res, right_res) = pipe
        .render_final_stereo_to_outputs(
            &project_path,
            &project,
            BaBackend::InProcess,
            &mut out_l,
            &mut out_r,
        )
        .unwrap();

    let seam_l = left_res.3.as_ref().expect("left seam");
    let seam_r = right_res.3.as_ref().expect("right seam");
    assert_eq!(seam_label_bytes(seam_l), seam_label_bytes(seam_r));

    let img_l = out_l.into_image_rgba8().unwrap();
    let img_r = out_r.into_image_rgba8().unwrap();
    let (_best_dx, best_dy, best_cost) = best_shift_cost(&img_l, &img_r, 16, 4);
    assert!(
        best_dy.abs() <= 1,
        "vertical disparity proxy exceeded bound: best_dy={best_dy}, best_cost={best_cost:.3}"
    );
}
