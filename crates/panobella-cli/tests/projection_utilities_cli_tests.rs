mod common;

use image::{DynamicImage, Rgba, RgbaImage};
use tempfile::tempdir;

fn write_test_equirect(path: &std::path::Path) {
    let mut img = RgbaImage::new(9, 5);
    for y in 0..img.height() {
        for x in 0..img.width() {
            img.put_pixel(
                x,
                y,
                Rgba([
                    (x as u8).wrapping_mul(10),
                    (y as u8).wrapping_mul(20),
                    7,
                    255,
                ]),
            );
        }
    }
    DynamicImage::ImageRgba8(img).save(path).unwrap();
}

fn write_test_fisheye(path: &std::path::Path) {
    let mut img = RgbaImage::from_pixel(8, 4, Rgba([0, 0, 0, 255]));
    img.put_pixel(7, 1, Rgba([0, 255, 0, 255]));
    img.put_pixel(7, 2, Rgba([0, 255, 0, 255]));
    DynamicImage::ImageRgba8(img).save(path).unwrap();
}

fn write_test_pinhole_grid(path: &std::path::Path) {
    let mut img = RgbaImage::new(5, 5);
    for y in 0..img.height() {
        for x in 0..img.width() {
            img.put_pixel(
                x,
                y,
                Rgba([
                    (x as u8).wrapping_mul(10),
                    (y as u8).wrapping_mul(20),
                    7,
                    255,
                ]),
            );
        }
    }
    DynamicImage::ImageRgba8(img).save(path).unwrap();
}

#[test]
fn extract_view_smoke_and_pixels() {
    let tmp = tempdir().unwrap();
    let in_path = tmp.path().join("pano.png");
    let out_path = tmp.path().join("view.png");
    write_test_equirect(&in_path);

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("extract-view")
        .arg("--input")
        .arg(&in_path)
        .arg("--output")
        .arg(&out_path)
        .arg("--yaw")
        .arg("0")
        .arg("--pitch")
        .arg("0")
        .arg("--hfov")
        .arg("90")
        .arg("--width")
        .arg("3")
        .arg("--height")
        .arg("3")
        .status()
        .unwrap();
    assert!(status.success());

    let img = image::open(&out_path).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (3, 3));
    assert_eq!(img.get_pixel(1, 1).0, [40, 40, 7, 255]);
    assert_eq!(img.get_pixel(0, 1).0, [30, 40, 7, 255]);
    assert_eq!(img.get_pixel(2, 1).0, [50, 40, 7, 255]);
    assert_eq!(img.get_pixel(1, 0).0, [40, 20, 7, 255]);
    assert_eq!(img.get_pixel(1, 2).0, [40, 60, 7, 255]);
}

#[test]
fn extract_view_params_roundtrip() {
    let tmp = tempdir().unwrap();
    let in_path = tmp.path().join("pano.png");
    write_test_equirect(&in_path);

    let params_path = tmp.path().join("params.json");
    let out1 = tmp.path().join("a.png");
    let out2 = tmp.path().join("b.png");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("extract-view")
        .arg("--input")
        .arg(&in_path)
        .arg("--output")
        .arg(&out1)
        .arg("--yaw")
        .arg("90")
        .arg("--pitch")
        .arg("0")
        .arg("--hfov")
        .arg("90")
        .arg("--width")
        .arg("3")
        .arg("--height")
        .arg("3")
        .arg("--save-params")
        .arg(&params_path)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(params_path.is_file());

    let status = common::command(bin)
        .arg("extract-view")
        .arg("--input")
        .arg(&in_path)
        .arg("--output")
        .arg(&out2)
        .arg("--params")
        .arg(&params_path)
        .status()
        .unwrap();
    assert!(status.success());

    let a = std::fs::read(&out1).unwrap();
    let b = std::fs::read(&out2).unwrap();
    assert_eq!(a, b);
}

#[test]
fn defish_fullframe_vs_circular_differs() {
    let tmp = tempdir().unwrap();
    let in_path = tmp.path().join("fish.png");
    write_test_fisheye(&in_path);

    let out_full = tmp.path().join("full.png");
    let out_circ = tmp.path().join("circ.png");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let common = [
        "defish",
        "--input",
        in_path.to_str().unwrap(),
        "--fov-diag",
        "120",
        "--out-hfov",
        "120",
        "--width",
        "8",
        "--height",
        "4",
    ];

    let status = common::command(bin)
        .args(common)
        .arg("--fisheye-format")
        .arg("fullframe")
        .arg("--output")
        .arg(&out_full)
        .status()
        .unwrap();
    assert!(status.success());

    let status = common::command(bin)
        .args(common)
        .arg("--fisheye-format")
        .arg("circular")
        .arg("--output")
        .arg(&out_circ)
        .status()
        .unwrap();
    assert!(status.success());

    let full = image::open(&out_full).unwrap().to_rgba8();
    let circ = image::open(&out_circ).unwrap().to_rgba8();
    assert_eq!(full.dimensions(), (8, 4));
    assert_eq!(circ.dimensions(), (8, 4));

    let f = full.get_pixel(7, 2).0;
    let c = circ.get_pixel(7, 2).0;
    assert!(f[1] > 0, "fullframe pixel={:?}", f);
    assert_eq!(c[1], 0, "circular pixel={:?}", c);
}

#[test]
fn defish_can_use_panobella_lens_profile_params() {
    let tmp = tempdir().unwrap();
    let in_path = tmp.path().join("grid.png");
    let out_path = tmp.path().join("out.png");
    write_test_pinhole_grid(&in_path);

    // Create a lens profile whose parameters match an ideal pinhole for hfov=90 on a 5px-wide image.
    let hfov = 90.0f64;
    let w = 5u32;
    let h = 5u32;
    let fx = (w as f64 * 0.5) / (hfov.to_radians() * 0.5).tan();
    let profile = panobella_project::lens_profiles::LensProfileV1 {
        version: 1,
        id: "test-profile".to_string(),
        name: "Test Profile".to_string(),
        created_at: None,
        updated_at: None,
        tags: Vec::new(),
        source: panobella_project::lens_profiles::LensProfileSourceV1::Manual,
        kind: panobella_core::lens::LensModelKind::PinholeRadtan,
        params: panobella_core::lens::LensParams {
            fx,
            fy: fx,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..panobella_core::lens::LensParams::from_image_size_default(1, 1)
        },
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    let profile_path = tmp.path().join("profile.panobella-lens-profile.json");
    panobella_project::lens_profiles::save_exchange_profile_json(&profile, &profile_path).unwrap();

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = common::command(bin)
        .arg("defish")
        .arg("--input")
        .arg(&in_path)
        .arg("--lens-profile")
        .arg(&profile_path)
        .arg("--out-hfov")
        .arg("90")
        .arg("--width")
        .arg("5")
        .arg("--height")
        .arg("5")
        .arg("--output")
        .arg(&out_path)
        .status()
        .unwrap();
    assert!(status.success());

    let a = image::open(&in_path).unwrap().to_rgba8();
    let b = image::open(&out_path).unwrap().to_rgba8();
    assert_eq!(a, b);
}
