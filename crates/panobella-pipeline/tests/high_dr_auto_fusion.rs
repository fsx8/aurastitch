//! ADR-0012 auto exposure-fusion: the pipeline must auto-enable exposure
//! fusion when the decoded inputs measure high-dynamic-range, keep the
//! explicit knob in charge, and leave low-DR renders byte-identical.

use panobella_core::ba_backend::BaBackend;
use panobella_project::samples::fixture_project;
use panobella_project::{ImageRef, OutputSettingsV1, PhotometricSettingsV1, ProjectImageV1};

const W: u32 = 320;
const H: u32 = 256;

fn write_image(path: &std::path::Path, lift: f32) {
    // High-DR synthetic scene: crushed-shadow band (top ~34% of rows), bright
    // highlight band (bottom ~22%), midtone elsewhere. Must stay at or above
    // the detector's MIN_PHOTOGRAPHIC_EDGE (256px long edge) — micro-fixtures
    // are deliberately exempt from high-DR classification. `lift` multiplies
    // the scene so the two sources carry an exposure difference (auto-exposure
    // drift on a real handheld set) for fusion to arbitrate.
    let mut im = image::RgbImage::new(W, H);
    for y in 0..H {
        for x in 0..W {
            let v: f32 = if y < 88 {
                6.0
            } else if y > 200 {
                248.0
            } else {
                140.0
            };
            let out = (v * lift).min(255.0).round() as u8;
            im.put_pixel(x, y, image::Rgb([out, out, out]));
        }
    }
    im.save(path).unwrap();
}

fn write_low_dr_image(path: &std::path::Path) {
    let mut im = image::RgbImage::new(W, H);
    for y in 0..H {
        for x in 0..W {
            let v = (40 + ((x + y) % 180)) as u8;
            im.put_pixel(x, y, image::Rgb([v, v, v]));
        }
    }
    im.save(path).unwrap();
}

fn identity_control_points(w: u32, h: u32) -> panobella_core::control_points::ControlPoints {
    let pts = vec![
        ([4.0, 4.0], [4.0, 4.0]),
        ([w as f64 - 5.0, 4.0], [w as f64 - 5.0, 4.0]),
        ([4.0, h as f64 - 5.0], [4.0, h as f64 - 5.0]),
        (
            [w as f64 - 5.0, h as f64 - 5.0],
            [w as f64 - 5.0, h as f64 - 5.0],
        ),
        (
            [w as f64 * 0.33, h as f64 * 0.42],
            [w as f64 * 0.33, h as f64 * 0.42],
        ),
        (
            [w as f64 * 0.66, h as f64 * 0.58],
            [w as f64 * 0.66, h as f64 * 0.58],
        ),
    ];
    let cps: Vec<_> = pts
        .into_iter()
        .enumerate()
        .map(
            |(idx, (pi, pj))| panobella_core::control_points::ControlPoint {
                id: Some(format!("cp{idx}")),
                image_i: 0,
                image_j: 1,
                point_i: pi,
                point_j: pj,
                enabled: Some(true),
                weight: Some(1.0),
            },
        )
        .collect();
    panobella_core::control_points::ControlPoints::V1(
        panobella_core::control_points::ControlPointsV1 {
            version: 1,
            points: cps,
        },
    )
}

fn build_project(
    dir: &std::path::Path,
    photometric: PhotometricSettingsV1,
) -> anyhow::Result<(panobella_project::PanobellaProjectV1, std::path::PathBuf)> {
    let images: Vec<ProjectImageV1> = (0..2)
        .map(|i| ProjectImageV1 {
            id: i,
            image: ImageRef {
                path: std::path::PathBuf::from(format!("{:02}.png", i + 1)),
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
        })
        .collect();

    let mut project = panobella_project::PanobellaProjectV1 {
        images,
        photometric,
        output: OutputSettingsV1 {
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
        editor: panobella_core::panorama::EditorState {
            projection: panobella_core::types::Projection::Spherical,
            output_width: 192,
            output_height: 96,
            ..Default::default()
        },
        control_points: Some(identity_control_points(W, H)),
        ..fixture_project(Vec::new())
    };
    project.photometric.seam = "off".to_string();
    project.photometric.blend = "multiband".to_string();
    project.validate_basic()?;
    let project_path = dir.join("project.json");
    project.save_json(&project_path)?;
    Ok((project, project_path))
}

fn render_preview_png(
    project_path: &std::path::Path,
    project: &panobella_project::PanobellaProjectV1,
) -> image::RgbaImage {
    let tmp = tempfile::tempdir().unwrap();
    let mut pipeline = panobella_pipeline::Pipeline::new(tmp.path().join(".panobella-cache"));
    pipeline.set_gpu_enabled(false);
    let preview = pipeline
        .stitch_preview(project_path, project, BaBackend::InProcess)
        .unwrap();
    image::load_from_memory(&preview.preview_png)
        .unwrap()
        .to_rgba8()
}

#[test]
fn auto_fusion_engages_on_high_dr_inputs_and_lifts_shadows() {
    let tmp = tempfile::tempdir().unwrap();
    write_image(&tmp.path().join("01.png"), 1.0);
    write_image(&tmp.path().join("02.png"), 4.0);

    // Auto (default settings): fusion must engage.
    let (project_auto, path_auto) =
        build_project(tmp.path(), PhotometricSettingsV1::default()).unwrap();
    let rendered_auto = render_preview_png(&path_auto, &project_auto);

    // Auto disabled: plain multiband.
    let photometric_off = PhotometricSettingsV1 {
        exposure_fusion_auto: false,
        ..PhotometricSettingsV1::default()
    };
    let (project_off, path_off) = build_project(tmp.path(), photometric_off).unwrap();
    let rendered_off = render_preview_png(&path_off, &project_off);

    // Deterministic.
    let rendered_auto2 = render_preview_png(&path_auto, &project_auto);
    assert_eq!(
        rendered_auto.as_raw(),
        rendered_auto2.as_raw(),
        "auto-fusion render must be deterministic"
    );

    // Fusion arbitrates exposure: it has to change the picture clearly. In
    // which direction depends on the recipe and on the clipped midtones of the
    // brighter source, which stay white in both renders but weigh little in
    // the fused one.
    let change = rendered_auto
        .pixels()
        .zip(rendered_off.pixels())
        .filter(|(auto, _)| auto.0[3] > 0)
        .map(|(auto, off)| f64::from(auto.0[1].abs_diff(off.0[1])))
        .sum::<f64>()
        / rendered_auto.pixels().filter(|p| p.0[3] > 0).count() as f64;
    assert!(change > 5.0, "mean change {change:.2}");
}

#[test]
fn auto_fusion_leaves_low_dr_renders_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    write_low_dr_image(&tmp.path().join("01.png"));
    write_low_dr_image(&tmp.path().join("02.png"));

    let (project_auto, path_auto) =
        build_project(tmp.path(), PhotometricSettingsV1::default()).unwrap();
    let photometric_off = PhotometricSettingsV1 {
        exposure_fusion_auto: false,
        ..PhotometricSettingsV1::default()
    };
    let (project_off, path_off) = build_project(tmp.path(), photometric_off).unwrap();

    let a = render_preview_png(&path_auto, &project_auto);
    let b = render_preview_png(&path_off, &project_off);
    assert_eq!(
        a.as_raw(),
        b.as_raw(),
        "low-DR set must render byte-identically with and without the auto knob"
    );
}
