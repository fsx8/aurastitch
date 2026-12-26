//! Automatic motion handling must not depend on the size a panorama is
//! rendered at. The desktop app exports at native resolution while reduced
//! exports and previews are used alongside it, and both must own a moving
//! subject the same way. The analysis grid therefore keeps a fixed cell size in
//! source pixels; the work-tile layout must not enter the result either.

use aurastitch_core::{
    ba_backend::BaBackend,
    color::transfer::linear_f32_to_srgb_u16,
    observations::schema::ProjectCameraSolutionV1,
    panorama::{compute_optimal_output, scale_crop_rect, EditorState, OptimalOutput},
    render::{bearing_from_pixel_for_editor_base, InMemoryTiledOutput},
    seam::SeamMap,
    types::{CameraPose, Projection},
};
use aurastitch_project::{
    camera_solution_inputs_hash, refresh_image_hash_identities, AuraProjectV1,
};
use image::Rgba;

const COUNT: usize = 7;

/// Seven frames of one row, 15 degrees apart. Only frame 3 photographed the
/// dark disc in its centre. Each frame also carries a radiometric ripple of
/// its own, standing in for the local differences that remain between real
/// photographs after alignment.
/// Scene cameras and per-frame `(width, height)`.
type Scene = (Vec<CameraPose>, Vec<(u32, u32)>);

fn write_scene(dir: &std::path::Path) -> anyhow::Result<Scene> {
    let (w, h, focal, step_deg) = (800u32, 800u32, 800.0f64, 15.0f64);
    let cameras: Vec<_> = (0..COUNT)
        .map(|i| {
            let yaw = (i as f64 - (COUNT - 1) as f64 / 2.0) * step_deg;
            let (s, c) = yaw.to_radians().sin_cos();
            CameraPose {
                rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
                focal_length_px: focal,
                lens: None,
                ca: None,
                translation: None,
            }
        })
        .collect();
    let center = f64::from(w - 1) * 0.5;
    for (i, camera) in cameras.iter().enumerate() {
        let [[r00, _, r02], [_, r11, _], [r20, _, r22]] = camera.rotation;
        let image = image::ImageBuffer::from_fn(w, h, |x, y| {
            let (px, py) = (f64::from(x) - center, f64::from(y) - center);
            let view = [px / focal, -py / focal, 1.0];
            let dir = [
                r00 * view[0] + r02 * view[2],
                r11 * view[1],
                r20 * view[0] + r22 * view[2],
            ];
            let norm = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
            let dir = dir.map(|value| value / norm);
            let disc = i == 3 && (px * px + py * py).sqrt() < 100.0;
            let level = if disc {
                0.02
            } else {
                0.45 + 0.25 * dir[0] + 0.10 * dir[1]
            };
            let ripple =
                1.0 + 0.3 * (f64::from(x) * std::f64::consts::TAU / 150.0 + i as f64 * 1.9).sin();
            let gain = level * ripple;
            Rgba([
                linear_f32_to_srgb_u16((gain * 1.05) as f32),
                linear_f32_to_srgb_u16(gain as f32),
                linear_f32_to_srgb_u16((gain * 0.9) as f32),
                u16::MAX,
            ])
        });
        image.save(dir.join(format!("{i}.png")))?;
    }
    Ok((cameras, vec![(w, h); COUNT]))
}

/// The `align` frame of the scene, on a canvas reduced by `divisor` like a
/// scaled export of it.
fn frame_editor(frame: &OptimalOutput, divisor: u32) -> EditorState {
    let width = (frame.base_width / divisor).max(64);
    let height = ((f64::from(frame.base_height) * f64::from(width) / f64::from(frame.base_width))
        .round() as u32)
        .max(2);
    let mut editor = EditorState::default();
    frame.apply_to(&mut editor);
    editor.crop_rect = scale_crop_rect(
        frame.crop,
        frame.base_width,
        frame.base_height,
        width,
        height,
    );
    editor.output_width = width;
    editor.output_height = height;
    editor
}

fn project(
    dir: &std::path::Path,
    cameras: &[CameraPose],
    editor: EditorState,
) -> anyhow::Result<AuraProjectV1> {
    let images = (0..COUNT)
        .map(|id| serde_json::json!({"id": id, "image": {"path": format!("{id}.png")}}))
        .collect::<Vec<_>>();
    let mut project: AuraProjectV1 =
        serde_json::from_value(serde_json::json!({ "version": 1, "images": images }))?;
    refresh_image_hash_identities(dir, &mut project);
    project.editor = editor;
    project.photometric.deghost = "auto".to_string();
    project.photometric.exposure_comp = "off".to_string();
    project.photometric.seam = "on".to_string();
    project.photometric.seam_mode = "graphcut".to_string();
    // Poses are in the y-up solver world frame (ADR-0011), so the pipeline
    // reuses the solution instead of aligning the synthetic frames again.
    project.camera_solution = Some(ProjectCameraSolutionV1 {
        version: 2,
        poses: project
            .images
            .iter()
            .zip(cameras)
            .map(|(image, camera)| (image.id, camera.clone()))
            .collect(),
        inputs_hash: camera_solution_inputs_hash(&project),
        mean_reprojection_error_px: 0.0,
        solver: "synthetic fixture".to_string(),
        placement: None,
    });
    Ok(project)
}

fn motion_owners(bias: &aurastitch_core::deghost::DeghostBias) -> std::collections::BTreeSet<u16> {
    bias.preferred_label
        .iter()
        .zip(&bias.ghost)
        .filter(|(_, &ghost)| ghost > 0.0)
        .map(|(&label, _)| label)
        .collect()
}

/// The native canvas of this scene is about 2 MP. Solving its seam and
/// rendering it costs minutes in a debug build, so that half of the evidence
/// runs under the same env gate as the dataset suites.
fn datasets_enabled() -> bool {
    std::env::var("AURASTITCH_RUN_DATASETS")
        .ok()
        .is_some_and(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

struct Fixture {
    dir: tempfile::TempDir,
    cameras: Vec<CameraPose>,
    frame: OptimalOutput,
}

fn fixture() -> anyhow::Result<Fixture> {
    let dir = tempfile::tempdir()?;
    let (cameras, sizes) = write_scene(dir.path())?;
    let frame = compute_optimal_output(&cameras, &sizes).expect("the sweep frames");
    assert_eq!(frame.suggested_projection, Projection::Cylindrical);
    Ok(Fixture {
        dir,
        cameras,
        frame,
    })
}

fn subject_labels(
    artifacts: &aurastitch_pipeline::FinalArtifacts,
    project: &AuraProjectV1,
    reach: i64,
) -> (u16, [u16; 4]) {
    let Some(SeamMap::LabelMap {
        width,
        height,
        labels,
    }) = &artifacts.seam
    else {
        panic!("expected a graph-cut label map");
    };
    assert_eq!((*width, *height), project.editor.output_size());
    let forward = nalgebra::Vector3::new(0.0, 0.0, 1.0);
    let (x, y) = bearing_from_pixel_for_editor_base(&project.editor, forward).unwrap();
    let (origin_x, origin_y) = project.editor.crop_offset();
    let (cx, cy) = (x - f64::from(origin_x), y - f64::from(origin_y));
    let at = |dx: i64, dy: i64| {
        labels[(cy as i64 + dy) as usize * *width as usize + (cx as i64 + dx) as usize]
    };
    let center = at(0, 0);
    (
        center,
        [at(reach, 0), at(-reach, 0), at(0, reach), at(0, -reach)],
    )
}

fn render_tiles(
    pipeline: &mut aurastitch_pipeline::Pipeline,
    path: &std::path::Path,
    project: &AuraProjectV1,
    tile_sizes: [u32; 2],
) -> anyhow::Result<[image::RgbaImage; 2]> {
    let mut renders = Vec::new();
    for tile_size in tile_sizes {
        pipeline.set_final_render_tile_size(tile_size);
        let mut pixels = InMemoryTiledOutput::default();
        pipeline.render_final_to_output(path, project, BaBackend::InProcess, &mut pixels)?;
        renders.push(pixels.into_image_rgba8()?);
    }
    let mut renders = renders.into_iter();
    Ok([renders.next().unwrap(), renders.next().unwrap()])
}

#[test]
fn reduced_export_keeps_one_owner_whatever_the_tile_layout() -> anyhow::Result<()> {
    let scene = fixture()?;
    let path = scene.dir.path().join("reduced.json");
    let project = project(
        scene.dir.path(),
        &scene.cameras,
        frame_editor(&scene.frame, 4),
    )?;
    let mut pipeline = aurastitch_pipeline::Pipeline::new(scene.dir.path().join("cache"));
    let reduced = pipeline.compute_final_artifacts(&path, &project, BaBackend::InProcess)?;
    let motion = reduced
        .deghost
        .as_ref()
        .expect("the reduced export handles the moving subject");
    let owners = motion_owners(motion);
    assert_eq!(
        owners.len(),
        1,
        "one moving subject keeps one owner: {owners:?}"
    );
    let owner = owners.iter().copied().next().unwrap();
    let (center, around) = subject_labels(&reduced, &project, 3);
    assert_eq!(center, owner);
    for label in around {
        assert_eq!(
            label, owner,
            "the seam leaves the whole subject to its owner"
        );
    }
    if !datasets_enabled() {
        return Ok(());
    }
    let [small_tiles, one_tile] = render_tiles(&mut pipeline, &path, &project, [128, 1024])?;
    assert_eq!(small_tiles, one_tile);
    Ok(())
}

#[test]
fn native_export_matches_the_reduced_motion_decision() -> anyhow::Result<()> {
    if !datasets_enabled() {
        // Same env gate as the dataset suites: AURASTITCH_RUN_DATASETS=1.
        return Ok(());
    }
    let scene = fixture()?;
    let reduced_path = scene.dir.path().join("reduced.json");
    let native_path = scene.dir.path().join("native.json");
    let reduced = project(
        scene.dir.path(),
        &scene.cameras,
        frame_editor(&scene.frame, 4),
    )?;
    let native = project(
        scene.dir.path(),
        &scene.cameras,
        frame_editor(&scene.frame, 1),
    )?;
    let mut pipeline = aurastitch_pipeline::Pipeline::new(scene.dir.path().join("cache"));
    let small = pipeline.compute_final_artifacts(&reduced_path, &reduced, BaBackend::InProcess)?;
    let full = pipeline.compute_final_artifacts(&native_path, &native, BaBackend::InProcess)?;
    let small_motion = small
        .deghost
        .as_ref()
        .expect("the reduced export handles the moving subject");
    let full_motion = full
        .deghost
        .as_ref()
        .expect("the native export handles the moving subject");
    assert_eq!(
        (full_motion.w, full_motion.h),
        (small_motion.w, small_motion.h)
    );
    let differing = full_motion
        .ghost
        .iter()
        .zip(&small_motion.ghost)
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differing * 100 < full_motion.ghost.len(),
        "{differing} cells differ"
    );
    assert_eq!(motion_owners(full_motion), motion_owners(small_motion));
    let owner = motion_owners(full_motion).iter().copied().next().unwrap();
    let (center, around) = subject_labels(&full, &native, 12);
    assert_eq!(center, owner);
    for label in around {
        assert_eq!(
            label, owner,
            "the seam leaves the whole subject to its owner"
        );
    }
    let [small_tiles, one_tile] = render_tiles(&mut pipeline, &native_path, &native, [256, 1024])?;
    assert_eq!(small_tiles, one_tile);
    // Not a blank canvas: the subject's own source shows the dark disc.
    let forward = nalgebra::Vector3::new(0.0, 0.0, 1.0);
    let (x, y) = bearing_from_pixel_for_editor_base(&native.editor, forward).unwrap();
    let (origin_x, origin_y) = native.editor.crop_offset();
    let (cx, cy) = (x - f64::from(origin_x), y - f64::from(origin_y));
    let luma = |pixel: &Rgba<u8>| u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]);
    assert!(
        luma(small_tiles.get_pixel(cx as u32, cy as u32)) * 4
            < luma(small_tiles.get_pixel(cx as u32 + 300, cy as u32))
    );
    Ok(())
}
