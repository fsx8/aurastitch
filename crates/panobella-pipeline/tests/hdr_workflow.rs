use image::{Rgba, RgbaImage};
use panobella_core::hdr::HdrWorkflow;
use panobella_pipeline::Pipeline;
use panobella_project::{ImageRef, PanobellaProjectV1, ProjectImageV1};
use std::path::PathBuf;
use tempfile::tempdir;

#[test]
fn test_auto_detect_brackets() {
    let _ = tracing_subscriber::fmt::try_init();
    let mut project = PanobellaProjectV1 {
        version: 1,
        images: vec![
            mock_image(
                0,
                "2026:02:08 12:00:00",
                Some(1.0 / 60.0),
                Some(8.0),
                Some(100),
            ),
            mock_image(
                1,
                "2026:02:08 12:00:01",
                Some(1.0 / 15.0),
                Some(8.0),
                Some(100),
            ),
            mock_image(
                2,
                "2026:02:08 12:00:02",
                Some(1.0 / 250.0),
                Some(8.0),
                Some(100),
            ),
            mock_image(
                3,
                "2026:02:08 12:00:10",
                Some(1.0 / 60.0),
                Some(8.0),
                Some(100),
            ),
            mock_image(
                4,
                "2026:02:08 12:00:11",
                Some(1.0 / 15.0),
                Some(8.0),
                Some(100),
            ),
        ],
        ..blank_project()
    };

    let pipeline = Pipeline::new(PathBuf::from("/tmp/cache"));
    let count = pipeline.auto_detect_brackets(&mut project).unwrap();

    assert_eq!(count, 2);
    assert_eq!(project.images[0].bracket_id, Some("b1".to_string()));
    assert_eq!(project.images[1].bracket_id, Some("b1".to_string()));
    assert_eq!(project.images[2].bracket_id, Some("b1".to_string()));
    assert_eq!(project.images[3].bracket_id, Some("b2".to_string()));
    assert_eq!(project.images[4].bracket_id, Some("b2".to_string()));

    // Check exposure values
    assert!(project.images[0].exposure_value.is_some());
    assert!(project.images[1].exposure_value.unwrap() > project.images[0].exposure_value.unwrap());
}

/// Two viewpoints with three exposures each. The scene spans more light than
/// one exposure records, and its red-to-green ratio names the longitude, so the
/// render shows whether each viewpoint was merged from its own exposures and
/// put in its own place.
#[test]
fn brackets_merge_per_viewpoint_and_stitch_into_one_panorama() {
    use panobella_core::color::transfer::linear_f32_to_srgb_u8;
    use panobella_core::control_points::{ControlPoint, ControlPoints, ControlPointsV1};

    const SIZE: (u32, u32) = (240, 160);
    const YAWS: [f64; 2] = [0.0, 35.0];
    const EXPOSURES: [f32; 3] = [0.25, 1.0, 4.0];
    let focal = 120.0 / 30f64.to_radians().tan();
    let red_per_green = |lon: f64| 0.5 + (lon + 40.0) / 120.0;
    let green = |lat: f64| 10f64.powf(-0.8 + lat / 20.0);

    let dir = tempdir().unwrap();
    let mut images = Vec::new();
    for (view, yaw) in YAWS.iter().enumerate() {
        for exposure in EXPOSURES {
            let id = images.len() as u32;
            let name = format!("{id}.png");
            RgbaImage::from_fn(SIZE.0, SIZE.1, |x, y| {
                let right = (f64::from(x) + 0.5 - 120.0) / focal;
                let up = (80.0 - f64::from(y) - 0.5) / focal;
                let lon = yaw + right.atan().to_degrees();
                let lat = (up / right.hypot(1.0)).atan().to_degrees();
                let code = |v: f64| linear_f32_to_srgb_u8((v as f32 * exposure).min(1.0));
                let g = green(lat);
                Rgba([code(g * red_per_green(lon)), code(g), code(g), 255])
            })
            .save(dir.path().join(&name))
            .unwrap();
            let mut image = default_image();
            image.id = id;
            image.image.path = name.into();
            image.bracket_id = Some(format!("view{view}"));
            image.exposure_value = Some(exposure);
            images.push(image);
        }
    }
    let pixel = |yaw: f64, lon: f64, lat: f64| {
        let turn = (lon - yaw).to_radians();
        [
            120.0 + focal * turn.tan(),
            80.0 - focal * lat.to_radians().tan() / turn.cos(),
        ]
    };
    let points = (0..25)
        .map(|k| {
            let lon = 8.0 + 4.75 * f64::from(k % 5);
            let lat = -14.0 + 7.0 * f64::from(k / 5);
            ControlPoint {
                id: None,
                image_i: 0,
                image_j: 3,
                point_i: pixel(YAWS[0], lon, lat),
                point_j: pixel(YAWS[1], lon, lat),
                enabled: Some(true),
                weight: Some(1.0),
            }
        })
        .collect();

    let mut project = blank_project();
    project.images = images;
    project.control_points = Some(ControlPoints::V1(ControlPointsV1 { version: 1, points }));
    project.photometric.hdr_workflow = HdrWorkflow::MergeToHdr;
    project.photometric.exposure_comp = "off".to_string();
    project.photometric.wb_kelvin = 0;
    // The multiband blend spreads color past the covered area, and this output
    // has no alpha to tell the two apart.
    project.photometric.blend = "feather".to_string();
    project.editor.projection = panobella_core::types::Projection::Spherical;
    project.editor.output_width = 720;
    project.editor.output_height = 360;

    let mut out = panobella_core::render::InMemoryTiledOutputRgbF32::default();
    Pipeline::new(dir.path().join("cache"))
        .render_final_to_output_rgb_f32(
            &dir.path().join("project.json"),
            &project,
            panobella_core::ba_backend::BaBackend::InProcess,
            &mut out,
        )
        .unwrap();
    let (width, height, rgb) = out.into_rgb_f32().unwrap();
    let at = |x: u32, y: u32| {
        let k = (y * width + x) as usize * 3;
        [f64::from(rgb[k]), f64::from(rgb[k + 1])]
    };

    // Along the horizon: two pixels per degree, from -30 to 65 degrees.
    let row = height / 2;
    let covered: Vec<u32> = (0..width).filter(|&x| at(x, row)[1] > 0.0).collect();
    assert!(
        (186..=194).contains(&covered.len()),
        "{} columns covered",
        covered.len()
    );
    let first = covered[0];
    for &x in &covered[3..covered.len() - 3] {
        let [r, g] = at(x, row);
        let lon = -30.0 + (f64::from(x - first) + 0.5) / 2.0;
        let want = red_per_green(lon);
        assert!(
            (r / g / want - 1.0).abs() < 0.04,
            "column {x}: ratio {} instead of {want}",
            r / g
        );
    }
    // Up and down in the middle of each viewpoint: no exposure alone holds both.
    for yaw in YAWS {
        let x = first + ((yaw + 30.0) * 2.0) as u32;
        for lat in [-16.0, 0.0, 16.0] {
            let y = (f64::from(row) - lat * 2.0) as u32;
            let (got, want) = (at(x, y)[1], green(lat));
            assert!(
                (got / want - 1.0).abs() < 0.12,
                "view {yaw}, latitude {lat}: {got} instead of {want}"
            );
        }
    }
}

#[test]
fn test_exr_format_support() {
    let tmp = tempdir().unwrap();
    let exr_path = tmp.path().join("test.exr");

    // Create a float image
    let mut img = image::ImageBuffer::<image::Rgb<f32>, _>::new(4, 4);
    for p in img.pixels_mut() {
        *p = image::Rgb([1.5, 2.0, 3.0]);
    }

    // Save as EXR
    image::DynamicImage::ImageRgb32F(img)
        .save(&exr_path)
        .expect("Failed to save EXR");

    // Load back
    let loaded = image::open(&exr_path).expect("Failed to load EXR");
    assert!(matches!(loaded, image::DynamicImage::ImageRgb32F(_)));

    let p = loaded.to_rgb32f().get_pixel(0, 0).0;
    // Check if values are preserved (HDR values > 1.0)
    assert!(p[0] > 1.4);
    assert!(p[1] > 1.9);
}

fn mock_image(
    id: u32,
    time: &str,
    exp: Option<f64>,
    f: Option<f64>,
    iso: Option<u32>,
) -> ProjectImageV1 {
    ProjectImageV1 {
        id,
        image: ImageRef {
            path: PathBuf::from(format!("img{}.jpg", id)),
            content_hash: None,
            hash_algorithm: "none".to_string(),
            hash_mtime: None,
            hash_size: None,
        },
        exif: Some(panobella_core::exif::ExifSummary {
            has_exif: true,
            lens_model: None,
            make_name: None,
            model_name: None,
            focal_length_mm: None,
            focal_length_35mm: None,
            sensor_width_mm: None,
            sensor_height_mm: None,
            fov_diag_deg_35mm: None,
            fov_horiz_deg_35mm: None,
            white_balance_kelvin: None,
            white_balance_as_shot_neutral: None,
            exposure_time: exp,
            f_number: f,
            iso,
            orientation: None,
            capture_time: Some(time.to_string()),
            pano: None,
            capture_pose: None,
            matched_camera_sensor_db: None,
            provenance: Default::default(),
            issues: Vec::new(),
        }),
        enabled: true,
        bracket_id: None,
        exposure_value: None,
        ..default_image()
    }
}

fn default_image() -> ProjectImageV1 {
    ProjectImageV1 {
        id: 0,
        image: ImageRef {
            path: PathBuf::new(),
            content_hash: None,
            hash_algorithm: "none".to_string(),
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
    }
}

fn blank_project() -> PanobellaProjectV1 {
    PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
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
        control_points: None,
        masks: std::collections::BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: panobella_project::PhotometricSettingsV1::default(),
        output: panobella_project::OutputSettingsV1::default(),
        color_management: panobella_project::ColorManagementSettingsV1::default(),
        metadata: panobella_project::ProjectMetadataV1::default(),
        metadata_placement: panobella_project::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: panobella_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}
