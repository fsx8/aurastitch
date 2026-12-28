use super::*;

mod adapters;
mod alignment;
mod cache_keys;
mod emor;
mod f04_render_gate;
mod f04_rig_gate;
mod hash_refresh;
mod plugins;
mod preview_and_render;
mod raw_display;
mod seam;

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
use aurastitch_core::panorama::EditorState;
use aurastitch_core::patch::{Patch, PatchSource};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) fn minimal_project(tmp: &Path) -> aurastitch_project::AuraProjectV1 {
    let a = tmp.join("a.png");
    let b = tmp.join("b.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        16,
        image::Rgba([0, 255, 0, 255]),
    ))
    .save(&b)
    .unwrap();

    aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: Some("ha".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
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
                    path: PathBuf::from("b.png"),
                    content_hash: Some("hb".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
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
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: EditorState {
            output_width: 64,
            output_height: 32,
            ..EditorState::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

/// `minimal_project` plus one identity control point linking the two
/// images. The render gate refuses multi-image panorama renders whose
/// correspondence graph does not connect every image and that carry no
/// explicit geometry; plumbing tests that
/// only need *a* renderable project (cache keys, adapters, progress, run
/// reports) use this so they exercise the same stages with explicit
/// manual geometry instead of the historical failed-auto-align identity
/// stack. Single identity points leave the solved rotations at identity,
/// so the rendered geometry matches the pre-gate fixtures.
pub(crate) fn minimal_renderable_project(tmp: &Path) -> aurastitch_project::AuraProjectV1 {
    let mut project = minimal_project(tmp);
    project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![aurastitch_core::control_points::ControlPoint {
                id: Some("cp-min".into()),
                image_i: 0,
                image_j: 1,
                point_i: [16.0, 8.0],
                point_j: [16.0, 8.0],
                enabled: Some(true),
                weight: Some(1.0),
            }],
        },
    ));
    project
}

fn two_image_project_with_cps() -> aurastitch_project::AuraProjectV1 {
    let mk_image = |id: u32, name: &str| aurastitch_project::ProjectImageV1 {
        id,
        image: aurastitch_project::ImageRef {
            path: PathBuf::from(name),
            content_hash: Some(format!("hash-{name}")),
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
    };
    let mut project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![mk_image(0, "a.png"), mk_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: Default::default(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: Default::default(),
        lens_db_decisions: Default::default(),
        response_curves: Vec::new(),
        lens_group_response_curves: Default::default(),
        image_response_curves: Default::default(),
        optimize: None,
        sequence: None,
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![
                    aurastitch_core::control_points::ControlPoint {
                        id: Some("cp0".to_string()),
                        image_i: 0,
                        image_j: 1,
                        point_i: [10.0, 10.0],
                        point_j: [14.0, 11.0],
                        enabled: Some(true),
                        weight: Some(1.0),
                    },
                    aurastitch_core::control_points::ControlPoint {
                        id: Some("cp1".to_string()),
                        image_i: 0,
                        image_j: 1,
                        point_i: [40.0, 22.0],
                        point_j: [45.0, 23.0],
                        enabled: Some(true),
                        weight: Some(1.0),
                    },
                ],
            },
        )),
        masks: Default::default(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: Default::default(),
        output: Default::default(),
        color_management: Default::default(),
        metadata: Default::default(),
        metadata_placement: Default::default(),
        editor: Default::default(),
        parallax: Default::default(),
        editor_ui: Default::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    let _ = &mut project;
    project
}

/// The final panorama of a project, rendered on the CPU with a fresh cache.
fn render_final_image(
    cache: &std::path::Path,
    project_path: &std::path::Path,
    memory_budget: Option<u64>,
) -> image::RgbaImage {
    let project = aurastitch_project::AuraProjectV1::load_json(project_path).unwrap();
    let mut pipeline = Pipeline::new(cache.to_path_buf());
    pipeline.set_gpu_enabled(false);
    pipeline.set_memory_budget_bytes(memory_budget);
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    pipeline
        .render_final_to_output(
            project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .expect("the render completes");
    out.into_image_rgba8().unwrap()
}

/// The panorama is neither empty nor black.
fn assert_shows_a_picture(image: &image::RgbaImage) {
    let opaque = image.pixels().filter(|p| p[3] == 255).count();
    let colored = image
        .pixels()
        .filter(|p| p[3] == 255 && p.0[..3].iter().any(|v| *v > 16))
        .count();
    println!("{:?} {opaque} {colored}", image.dimensions());
    assert!(
        opaque * 100 > image.len() / 4 && colored * 2 > opaque,
        "{opaque} opaque and {colored} colored pixels in {:?}",
        image.dimensions()
    );
}

fn minimal_two_image_obs() -> aurastitch_core::observations::schema::ObservationsV2 {
    let mk_obs = |image_idx: u32, point_idx: u32, x: f64, y: f64| {
        aurastitch_core::observations::schema::ObservationV1 {
            image_idx,
            point_idx,
            x_px: x,
            y_px: y,
            weight: 1.0,
            enabled: true,
            source: "manual".to_string(),
            user_id: None,
        }
    };
    let camera = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 800.0,
        lens: None,
        ca: None,
        translation: None,
    };
    aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations: vec![
            mk_obs(0, 0, 10.0, 10.0),
            mk_obs(1, 0, 14.0, 11.0),
            mk_obs(0, 1, 40.0, 22.0),
            mk_obs(1, 1, 45.0, 23.0),
        ],
        image_sizes: vec![(64, 48), (64, 48)],
        initial_cameras: vec![camera.clone(), camera],
        lens_groups: Vec::new(),
        image_lens_group_ids: Vec::new(),
        optimize: Default::default(),
        viewpoint_images: Vec::new(),
        rig: None,
    }
}
