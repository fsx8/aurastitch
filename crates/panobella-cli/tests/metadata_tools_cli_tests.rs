mod common;

use image::{Rgb, RgbImage};
use panobella_core::export::metadata::{
    read_embedded_metadata, write_embedded_metadata, GpsMetadata, OutputMetadata,
};
use tempfile::tempdir;

fn write_rgb_image(path: &std::path::Path, format: &str) {
    let mut img = RgbImage::new(8, 4);
    for y in 0..img.height() {
        for x in 0..img.width() {
            img.put_pixel(x, y, Rgb([(x * 17) as u8, (y * 31) as u8, 200]));
        }
    }
    match format {
        "jpg" => image::DynamicImage::ImageRgb8(img)
            .save_with_format(path, image::ImageFormat::Jpeg)
            .unwrap(),
        "tiff" => image::DynamicImage::ImageRgb8(img)
            .save_with_format(path, image::ImageFormat::Tiff)
            .unwrap(),
        "png" => image::DynamicImage::ImageRgb8(img)
            .save_with_format(path, image::ImageFormat::Png)
            .unwrap(),
        other => panic!("unsupported test format {other}"),
    }
}

#[test]
fn output_metadata_inject_jpeg_roundtrips_and_verifies() {
    let tmp = tempdir().unwrap();
    let input = tmp.path().join("pano.jpg");
    write_rgb_image(&input, "jpg");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("output-metadata")
        .arg("inject")
        .arg("--input")
        .arg(&input)
        .arg("--heading-deg")
        .arg("450")
        .arg("--pitch-deg")
        .arg("1.5")
        .arg("--roll-deg")
        .arg("-2.0")
        .arg("--lat-deg")
        .arg("37.25")
        .arg("--lon-deg")
        .arg("-122.5")
        .arg("--alt-m")
        .arg("5")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "inject failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    assert!(tmp.path().join("pano.jpg.bak").is_file());
    let meta = read_embedded_metadata(&input).unwrap();
    assert!(meta.photosphere_equirect());
    assert_eq!(meta.metadata.heading_deg, Some(90.0));
    assert_eq!(meta.metadata.pitch_deg, Some(1.5));
    assert_eq!(meta.metadata.roll_deg, Some(-2.0));
    assert_eq!(meta.metadata.gps.as_ref().unwrap().lat_deg, 37.25);
    assert_eq!(meta.metadata.gps.as_ref().unwrap().lon_deg, -122.5);
    assert_eq!(meta.gpano.full_width_pixels, Some(8));
    assert_eq!(meta.gpano.full_height_pixels, Some(4));

    let verify = common::command(bin)
        .arg("output-metadata")
        .arg("verify")
        .arg("--input")
        .arg(&input)
        .output()
        .unwrap();
    assert!(verify.status.success());
    let json: serde_json::Value = serde_json::from_slice(&verify.stdout).unwrap();
    assert!(json["photosphere_equirect"].as_bool().unwrap());
    assert_eq!(json["metadata"]["heading_deg"].as_f64().unwrap(), 90.0);
}

#[test]
fn output_metadata_inject_tiff_roundtrips_and_verifies() {
    let tmp = tempdir().unwrap();
    let input = tmp.path().join("pano.tiff");
    write_rgb_image(&input, "tiff");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("output-metadata")
        .arg("inject")
        .arg("--input")
        .arg(&input)
        .arg("--heading-deg")
        .arg("123")
        .arg("--lat-deg")
        .arg("1")
        .arg("--lon-deg")
        .arg("2")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "inject failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let meta = read_embedded_metadata(&input).unwrap();
    assert!(meta.photosphere_equirect());
    assert_eq!(meta.metadata.heading_deg, Some(123.0));
    assert_eq!(meta.metadata.gps.as_ref().unwrap().lat_deg, 1.0);
    assert_eq!(meta.metadata.gps.as_ref().unwrap().lon_deg, 2.0);
}

#[test]
fn output_metadata_batch_repair_applies_heading_and_only_fills_missing_gps() {
    let tmp = tempdir().unwrap();
    let first = tmp.path().join("first.jpg");
    let second = tmp.path().join("second.tiff");
    write_rgb_image(&first, "jpg");
    write_rgb_image(&second, "tiff");

    write_embedded_metadata(
        &second,
        &OutputMetadata {
            gps: Some(GpsMetadata {
                lat_deg: 9.0,
                lon_deg: 10.0,
                alt_m: Some(11.0),
            }),
            heading_deg: None,
            pitch_deg: None,
            roll_deg: None,
        },
        false,
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("output-metadata")
        .arg("batch-repair")
        .arg("--input-dir")
        .arg(tmp.path())
        .arg("--preset")
        .arg("initial-heading")
        .arg("--preset")
        .arg("missing-gps")
        .arg("--heading-deg")
        .arg("725")
        .arg("--lat-deg")
        .arg("3")
        .arg("--lon-deg")
        .arg("4")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "batch repair failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let first_meta = read_embedded_metadata(&first).unwrap();
    assert_eq!(first_meta.metadata.heading_deg, Some(5.0));
    assert_eq!(first_meta.metadata.gps.as_ref().unwrap().lat_deg, 3.0);
    assert_eq!(first_meta.metadata.gps.as_ref().unwrap().lon_deg, 4.0);

    let second_meta = read_embedded_metadata(&second).unwrap();
    assert_eq!(second_meta.metadata.heading_deg, Some(5.0));
    assert_eq!(second_meta.metadata.gps.as_ref().unwrap().lat_deg, 9.0);
    assert_eq!(second_meta.metadata.gps.as_ref().unwrap().lon_deg, 10.0);

    let summary: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(summary["updated_files"].as_u64().unwrap(), 2);
}

#[test]
fn output_metadata_rejects_unsupported_format() {
    let tmp = tempdir().unwrap();
    let input = tmp.path().join("plain.png");
    write_rgb_image(&input, "png");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("output-metadata")
        .arg("inject")
        .arg("--input")
        .arg(&input)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("unsupported metadata container"));
}

#[test]
fn output_metadata_creates_unique_backups_on_repeated_repairs() {
    let tmp = tempdir().unwrap();
    let input = tmp.path().join("repeat.jpg");
    write_rgb_image(&input, "jpg");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let first = common::command(bin)
        .arg("output-metadata")
        .arg("inject")
        .arg("--input")
        .arg(&input)
        .arg("--heading-deg")
        .arg("10")
        .output()
        .unwrap();
    assert!(first.status.success());

    let second = common::command(bin)
        .arg("output-metadata")
        .arg("repair")
        .arg("--input")
        .arg(&input)
        .arg("--preset")
        .arg("initial-heading")
        .arg("--heading-deg")
        .arg("20")
        .output()
        .unwrap();
    assert!(second.status.success());

    assert!(tmp.path().join("repeat.jpg.bak").is_file());
    assert!(tmp.path().join("repeat.jpg.bak.1").is_file());
}
