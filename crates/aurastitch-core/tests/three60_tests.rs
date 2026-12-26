use aurastitch_core::three60::{cube_faces_to_equirect, equirect_to_cube_faces, CubeFace};
use image::{DynamicImage, Rgba, RgbaImage};

#[test]
fn test_equirect_to_cube_roundtrip() {
    let w = 512;
    let h = 256;
    let mut eq = RgbaImage::new(w, h);

    // Create a pattern in the equirectangular image
    for y in 0..h {
        for x in 0..w {
            let r = (x as f32 / w as f32 * 255.0) as u8;
            let g = (y as f32 / h as f32 * 255.0) as u8;
            eq.put_pixel(x, y, Rgba([r, g, 128, 255]));
        }
    }
    let eq_img = DynamicImage::ImageRgba8(eq);

    let face_size = 128;
    let faces = equirect_to_cube_faces(&eq_img, face_size);
    assert_eq!(faces.len(), 6);

    let reconstructed = cube_faces_to_equirect(&faces, w, h);

    // Check a few points. Due to resampling, they won't be exact.
    let orig = eq_img.to_rgba8();
    let pts = [(100, 100), (256, 128), (400, 200), (10, 10)];
    for (px, py) in pts {
        let p1 = orig.get_pixel(px, py).0;
        let p2 = reconstructed.get_pixel(px, py).0;

        // Tolerance for resampling errors
        for c in 0..3 {
            let diff = (p1[c] as i32 - p2[c] as i32).abs();
            assert!(
                diff < 15,
                "Pixel at ({}, {}) color {} differs: {} vs {}",
                px,
                py,
                c,
                p1[c],
                p2[c]
            );
        }
    }
}

#[test]
fn test_cube_face_names_and_all() {
    let all = CubeFace::all();
    assert_eq!(all.len(), 6);
    assert_eq!(CubeFace::Front.name(), "front");
    assert_eq!(CubeFace::Back.name(), "back");
    assert_eq!(CubeFace::Up.name(), "up");
    assert_eq!(CubeFace::Down.name(), "down");
    assert_eq!(CubeFace::Left.name(), "left");
    assert_eq!(CubeFace::Right.name(), "right");
}

#[test]
fn test_detect_cube_faces() {
    let paths = vec![
        std::path::PathBuf::from("my_pano_front.png"),
        std::path::PathBuf::from("my_pano_back.png"),
        std::path::PathBuf::from("my_pano_up.png"),
        std::path::PathBuf::from("my_pano_down.png"),
        std::path::PathBuf::from("my_pano_left.png"),
        std::path::PathBuf::from("my_pano_right.png"),
    ];
    let detected = aurastitch_core::three60::detect_cube_faces(&paths);
    assert_eq!(detected.len(), 6);

    let faces: std::collections::HashSet<_> = detected.iter().map(|(f, _)| *f).collect();
    assert_eq!(faces.len(), 6);

    // Test alternative names
    let alt_paths = vec![
        std::path::PathBuf::from("pz.png"),
        std::path::PathBuf::from("nx.png"),
    ];
    let detected_alt = aurastitch_core::three60::detect_cube_faces(&alt_paths);
    assert_eq!(detected_alt.len(), 2);
    assert!(detected_alt.iter().any(|(f, _)| *f == CubeFace::Front));
    assert!(detected_alt.iter().any(|(f, _)| *f == CubeFace::Left));
}

#[test]
fn test_create_nadir_patch() {
    let pw = 2048;
    let ph = 1024;
    let size = 256;
    let patch = aurastitch_core::three60::create_nadir_patch(pw, ph, size);

    assert_eq!(patch.region.width, size);
    assert_eq!(patch.region.height, size);
    // Centered at pw/2, bottom at ph
    assert_eq!(patch.region.x, 1024 - 128);
    assert_eq!(patch.region.y, 1024 - 256);
}

#[test]
fn test_cube_face_orientations() {
    let w = 511;
    let h = 255;
    let mut eq = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255]));

    // Put a region of specific color at the center of the equirectangular (Front center)
    for dy in -2..=2 {
        for dx in -2..=2 {
            eq.put_pixel((255 + dx) as u32, (127 + dy) as u32, Rgba([255, 0, 0, 255]));
            eq.put_pixel((383 + dx) as u32, (127 + dy) as u32, Rgba([0, 255, 0, 255]));
            eq.put_pixel((255 + dx) as u32, dy.max(0) as u32, Rgba([0, 0, 255, 255]));
        }
    }

    let eq_img = DynamicImage::ImageRgba8(eq);
    let face_size = 65;
    let faces = equirect_to_cube_faces(&eq_img, face_size);

    let find_face = |f: CubeFace| &faces.iter().find(|(cf, _)| *cf == f).unwrap().1;

    let front = find_face(CubeFace::Front);
    assert_eq!(front.get_pixel(32, 32).0, [255, 0, 0, 255]);

    let right = find_face(CubeFace::Right);
    assert_eq!(right.get_pixel(32, 32).0, [0, 255, 0, 255]);

    let up = find_face(CubeFace::Up);
    assert_eq!(up.get_pixel(32, 32).0, [0, 0, 255, 255]);
}
