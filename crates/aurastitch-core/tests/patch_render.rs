use aurastitch_core::{
    panorama::{rotation_matrix_from_yaw_pitch_roll_deg, CropRect, EditorState},
    patch::{Patch, PatchSource},
    render::{CpuFeatherRenderer, FinalRenderer, InMemoryTiledOutput, MaskImage},
    types::{CameraPose, Projection},
};
use image::{DynamicImage, Rgba, RgbaImage};
use std::collections::BTreeMap;

fn cam_pose(yaw: f64, focal: f64) -> CameraPose {
    let r = rotation_matrix_from_yaw_pitch_roll_deg(yaw, 0.0, 0.0);
    // CameraPose.rotation is [[f64; 3]; 3]
    CameraPose {
        rotation: [
            [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
            [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
            [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
        ],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    }
}

#[test]
fn test_image_patch_rendering() {
    let red = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255])));
    let green = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([0, 255, 0, 255])));
    let images = vec![red, green];

    let cam0 = cam_pose(0.0, 20.0);
    let cam1 = cam_pose(90.0, 20.0);
    let cameras = vec![cam0, cam1];

    let mut patch = Patch::new(
        "p1".to_string(),
        "test-patch".to_string(),
        CropRect {
            x: 155,
            y: 60,
            width: 10,
            height: 10,
        },
        PatchSource::Image {
            image_id: 1,
            viewpoint_correction: false,
        },
    );
    patch.feather = 0.0;

    let renderer = CpuFeatherRenderer {
        tile_size: 256,
        plane_axis: "z".to_string(),
    };
    let mut out = InMemoryTiledOutput::default();
    renderer
        .render(
            &images,
            &cameras,
            Projection::Spherical,
            256,
            128,
            &BTreeMap::new(),
            &[patch],
            &mut out,
        )
        .unwrap();

    let img = out.into_image_rgba8().unwrap();
    assert_eq!(img.get_pixel(128, 64).0, [255, 0, 0, 255]);
    assert_eq!(img.get_pixel(160, 64).0, [0, 255, 0, 255]);
}

#[test]
fn test_clone_patch_rendering() {
    let red = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255])));
    let green = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([0, 255, 0, 255])));
    let images = vec![red, green];

    let cam0 = cam_pose(0.0, 20.0);
    let cam1 = cam_pose(90.0, 20.0);
    let cameras = vec![cam0, cam1];

    let mut patch = Patch::new(
        "p1".to_string(),
        "clone-patch".to_string(),
        CropRect {
            x: 123,
            y: 59,
            width: 10,
            height: 10,
        },
        PatchSource::Clone {
            source_yaw_deg: 90.0,
            source_pitch_deg: 0.0,
            clone_image_id: None,
        },
    );
    patch.feather = 0.0;

    let renderer = CpuFeatherRenderer {
        tile_size: 256,
        plane_axis: "z".to_string(),
    };
    let mut out = InMemoryTiledOutput::default();
    renderer
        .render(
            &images,
            &cameras,
            Projection::Spherical,
            256,
            128,
            &BTreeMap::new(),
            &[patch],
            &mut out,
        )
        .unwrap();

    let img = out.into_image_rgba8().unwrap();
    assert_eq!(img.get_pixel(128, 64).0, [0, 255, 0, 255]);
}

#[test]
fn test_patch_mask_red_is_direct_weight() {
    let red = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255])));
    let green = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([0, 255, 0, 255])));
    let images = vec![red, green];

    let cam0 = cam_pose(0.0, 20.0);
    let cam1 = cam_pose(90.0, 20.0);
    let cameras = vec![cam0, cam1];

    let renderer = CpuFeatherRenderer {
        tile_size: 256,
        plane_axis: "z".to_string(),
    };

    // Baseline reference without patch.
    let mut out_base = InMemoryTiledOutput::default();
    renderer
        .render(
            &images,
            &cameras,
            Projection::Spherical,
            256,
            128,
            &BTreeMap::new(),
            &[],
            &mut out_base,
        )
        .unwrap();
    let base_img = out_base.into_image_rgba8().unwrap();

    let mut patch = Patch::new(
        "p1".to_string(),
        "masked-patch".to_string(),
        CropRect {
            x: 155,
            y: 60,
            width: 10,
            height: 10,
        },
        PatchSource::Image {
            image_id: 1,
            viewpoint_correction: false,
        },
    );
    patch.feather = 0.0;

    // Red channel = weight (255 = fully applied).
    let mut mask = MaskImage::new_empty(10, 10);
    for p in 0..(10 * 10) {
        mask.values[(p * 3) as usize] = 255;
    }
    patch.mask = Some(mask);

    let mut out = InMemoryTiledOutput::default();
    renderer
        .render(
            &images,
            &cameras,
            Projection::Spherical,
            256,
            128,
            &BTreeMap::new(),
            &[patch],
            &mut out,
        )
        .unwrap();

    let img = out.into_image_rgba8().unwrap();
    assert_ne!(base_img.get_pixel(160, 64).0, img.get_pixel(160, 64).0);
    assert_eq!(img.get_pixel(160, 64).0, [0, 255, 0, 255]);
}

#[test]
fn test_patch_region_is_in_base_coords_under_crop() {
    let red = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255])));
    let green = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([0, 255, 0, 255])));
    let images = vec![red, green];

    let cam0 = cam_pose(0.0, 20.0);
    let cam1 = cam_pose(90.0, 20.0);
    let cameras = vec![cam0, cam1];

    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: 256,
        output_height: 128,
        crop_rect: Some(CropRect {
            x: 120,
            y: 0,
            width: 128,
            height: 128,
        }),
        ..EditorState::default()
    };

    let renderer = CpuFeatherRenderer {
        tile_size: 256,
        plane_axis: "z".to_string(),
    };

    let mut patch = Patch::new(
        "p1".to_string(),
        "cropped-patch".to_string(),
        // Base coordinates: x=155 is within crop starting at x=120, so output x should be 35.
        CropRect {
            x: 155,
            y: 60,
            width: 10,
            height: 10,
        },
        PatchSource::Image {
            image_id: 1,
            viewpoint_correction: false,
        },
    );
    patch.feather = 0.0;

    let mut out = InMemoryTiledOutput::default();
    renderer
        .render_with_editor(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &[patch],
            &mut out,
        )
        .unwrap();
    let img = out.into_image_rgba8().unwrap();

    // Base x=155 maps to output x=35 under crop_x=120.
    assert_eq!(img.get_pixel(35, 64).0, [0, 255, 0, 255]);
}
