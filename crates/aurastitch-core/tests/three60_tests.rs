use aurastitch_core::three60::{cube_faces_to_equirect, equirect_to_cube_faces, CubeFace};
use image::{DynamicImage, Rgba, RgbaImage};

/// A color that names a direction: x, y and z in the three channels.
fn direction_color(dir: [f64; 3]) -> [f64; 3] {
    let len = dir.iter().map(|v| v * v).sum::<f64>().sqrt();
    dir.map(|v| (v / len + 1.0) * 127.5)
}

/// A full sphere painted with [`direction_color`]: +Z in the middle, +X a
/// quarter turn to the right of it, +Y on top.
fn direction_sphere(w: u32, h: u32) -> DynamicImage {
    use std::f64::consts::PI;
    DynamicImage::ImageRgba8(RgbaImage::from_fn(w, h, |x, y| {
        let yaw = (f64::from(x) / f64::from(w - 1) - 0.5) * 2.0 * PI;
        let pitch = (0.5 - f64::from(y) / f64::from(h - 1)) * PI;
        let [r, g, b] = direction_color([
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            yaw.cos() * pitch.cos(),
        ])
        .map(|v| v.round() as u8);
        Rgba([r, g, b, 255])
    }))
}

/// Largest channel difference between a pixel and an expected color.
fn color_error(pixel: &Rgba<u8>, want: [f64; 3]) -> f64 {
    (0..3)
        .map(|c| (f64::from(pixel.0[c]) - want[c]).abs())
        .fold(f64::from(255 - pixel.0[3]), f64::max)
}

#[test]
fn test_equirect_to_cube_roundtrip() {
    let (w, h) = (512, 256);
    let sphere = direction_sphere(w, h);
    let faces = equirect_to_cube_faces(&sphere, 128);
    assert_eq!(faces.len(), 6);

    let reconstructed = cube_faces_to_equirect(&faces, w, h);
    let original = sphere.to_rgba8();
    for (x, y, pixel) in reconstructed.enumerate_pixels() {
        let want = original.get_pixel(x, y).0;
        let err = color_error(pixel, [want[0], want[1], want[2]].map(f64::from));
        assert!(err <= 4.0, "({x}, {y}): {pixel:?} instead of {want:?}");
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

/// Every pixel of every face, so a face that is turned, mirrored or swapped
/// with another one fails.
#[test]
fn test_cube_face_orientations() {
    // Looking at a face from the inside: the direction it faces, the one to
    // its right and the one to its top.
    let views: [(CubeFace, [[f64; 3]; 3]); 6] = [
        (CubeFace::Front, [[0., 0., 1.], [1., 0., 0.], [0., 1., 0.]]),
        (CubeFace::Right, [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]]),
        (CubeFace::Back, [[0., 0., -1.], [-1., 0., 0.], [0., 1., 0.]]),
        (CubeFace::Left, [[-1., 0., 0.], [0., 0., 1.], [0., 1., 0.]]),
        (CubeFace::Up, [[0., 1., 0.], [1., 0., 0.], [0., 0., -1.]]),
        (CubeFace::Down, [[0., -1., 0.], [1., 0., 0.], [0., 0., 1.]]),
    ];
    let sphere = direction_sphere(511, 255);
    let size = 65;
    let faces = equirect_to_cube_faces(&sphere, size);
    assert_eq!(faces.len(), views.len());

    for (face, [forward, right, up]) in views {
        let image = &faces.iter().find(|(f, _)| *f == face).unwrap().1;
        assert_eq!(image.dimensions(), (size, size));
        assert_eq!(
            image,
            &aurastitch_core::three60::extract_cube_face(&sphere, face, size)
        );
        for (x, y, pixel) in image.enumerate_pixels() {
            // -1 to 1 across the 90 degrees of the face.
            let s = 2.0 * f64::from(x) / f64::from(size - 1) - 1.0;
            let t = 1.0 - 2.0 * f64::from(y) / f64::from(size - 1);
            let dir = [0, 1, 2].map(|i| forward[i] + s * right[i] + t * up[i]);
            let want = direction_color(dir);
            let err = color_error(pixel, want);
            assert!(
                err <= 3.0,
                "{} ({x}, {y}): {pixel:?} instead of {want:?}",
                face.name()
            );
        }
    }
}
