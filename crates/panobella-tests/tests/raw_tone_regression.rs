use panobella_core::{
    ba_backend::BaBackend,
    color::{ColorPolicy, ViewTransform},
    control_points::{ControlPoint, ControlPoints, ControlPointsV1},
    observations::schema::ProjectCameraSolutionV1,
    render::InMemoryTiledOutput,
    types::{CameraPose, Projection},
};
use panobella_project::{
    camera_solution_inputs_hash, refresh_image_hash_identities, PanobellaProjectV1,
};

const SIZE: u32 = 48;

fn aligned_raw_chart(dir: &std::path::Path) -> anyhow::Result<PanobellaProjectV1> {
    let mut project: PanobellaProjectV1 = serde_json::from_value(serde_json::json!({
        "version": 1,
        "images": [
            {"id": 0, "image": {"path": "left.dng"}},
            {"id": 1, "image": {"path": "right.dng"}}
        ],
    }))?;
    project.editor.projection = Projection::Rectilinear;
    project.editor.output_width = SIZE;
    project.editor.output_height = SIZE;
    project.editor.rectilinear_hfov_deg = Some(90.0);
    project.photometric.exposure_comp = "off".into();
    project.photometric.exposure_fusion_auto = false;
    project.photometric.seam = "off".into();
    project.control_points = Some(ControlPoints::V1(ControlPointsV1 {
        version: 1,
        points: [[12.0, 12.0], [35.0, 12.0], [12.0, 35.0], [35.0, 35.0]]
            .into_iter()
            .map(|xy| ControlPoint {
                id: None,
                image_i: 0,
                image_j: 1,
                point_i: xy,
                point_j: xy,
                enabled: None,
                weight: None,
            })
            .collect(),
    }));
    refresh_image_hash_identities(dir, &mut project);
    let pose = CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: (f64::from(SIZE) - 1.0) / 2.0,
        lens: None,
        translation: None,
        ca: None,
    };
    project.camera_solution = Some(ProjectCameraSolutionV1 {
        version: 2,
        poses: [(0, pose.clone()), (1, pose)].into(),
        inputs_hash: camera_solution_inputs_hash(&project),
        mean_reprojection_error_px: 0.0,
        solver: "synthetic fixture".to_string(),
        placement: None,
    });
    Ok(project)
}

#[test]
fn automatic_raw_export_increases_midtone_contrast_with_a_fixed_shadow() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let project_path = dir.path().join("project.json");
    let chart = include_bytes!("../fixtures/synthetic-raw-tone/chart.dng");
    std::fs::write(dir.path().join("left.dng"), chart)?;
    std::fs::write(dir.path().join("right.dng"), chart)?;
    let project = aligned_raw_chart(dir.path())?;
    let decoded = panobella_core::input::load_any_image(&dir.path().join("left.dng"), None, None)?;
    let source = decoded
        .as_rgb32f()
        .expect("DNG chart must decode as linear RGB");
    let mut pipe = panobella_pipeline::Pipeline::new(dir.path().join("cache"));
    let mut output = InMemoryTiledOutput::default();
    pipe.render_final_to_output(&project_path, &project, BaBackend::InProcess, &mut output)?;
    let image = output.into_image_rgba8()?;
    pipe.set_final_render_tile_size(16);
    let mut tiled = InMemoryTiledOutput::default();
    pipe.render_final_to_output(&project_path, &project, BaBackend::InProcess, &mut tiled)?;
    assert_eq!(image, tiled.into_image_rgba8()?);
    let policy = ColorPolicy::with_strings("linear-srgb", "srgb", "srgb");
    let previous = |y| {
        let pixel = source.get_pixel(24, y).0;
        policy.encode_linear_rgb_to_u8(ViewTransform::RawSdr.apply_linear_rgb(pixel))[0]
    };
    let received_shadow = image.get_pixel(24, 8);
    let received_mid = image.get_pixel(24, 24);
    assert_eq!(received_shadow[3], 255);
    assert_eq!(received_mid[3], 255);
    assert!(received_shadow[0].abs_diff(previous(8)) <= 1);
    assert!(received_mid[0].saturating_sub(previous(24)) >= 10);
    assert!(image.get_pixel(24, 41)[0] > received_mid[0]);
    Ok(())
}

#[test]
fn low_exposure_raw_export_recovers_cloud_contrast_with_a_deep_shadow() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let chart = include_bytes!("../fixtures/synthetic-raw-tone/chart-low-exposure.dng");
    for name in ["left.dng", "right.dng"] {
        std::fs::write(dir.path().join(name), chart)?;
    }
    let project_path = dir.path().join("project.json");
    let mut project = aligned_raw_chart(dir.path())?;
    let mut pipe = panobella_pipeline::Pipeline::new(dir.path().join("cache"));
    let mut render = |project: &PanobellaProjectV1| -> anyhow::Result<image::RgbaImage> {
        let mut output = InMemoryTiledOutput::default();
        pipe.render_final_to_output(&project_path, project, BaBackend::InProcess, &mut output)?;
        Ok(output.into_image_rgba8()?)
    };
    let baseline = render(&project)?;
    project.photometric.exposure_comp = "on".into();
    let automatic = render(&project)?;
    assert!(baseline
        .pixels()
        .zip(automatic.pixels())
        .all(|(a, b)| a[3] == b[3]));
    assert!(baseline.get_pixel(24, 6)[0].saturating_sub(automatic.get_pixel(24, 6)[0]) >= 5);
    assert!(automatic.get_pixel(24, 41)[0].saturating_sub(baseline.get_pixel(24, 41)[0]) >= 10);
    Ok(())
}
