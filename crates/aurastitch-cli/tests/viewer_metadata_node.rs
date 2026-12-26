use std::process::Command;

use aurastitch_core::export::metadata::{write_embedded_metadata, OutputMetadata};
use image::{Rgb, RgbImage};

#[test]
fn viewer_test_api_reads_embedded_heading_metadata_for_initial_view() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let viewer_js = dir.join("assets").join("web_viewer").join("viewer.js");
    assert!(
        viewer_js.is_file(),
        "missing viewer.js at {}",
        viewer_js.display()
    );

    let tmp = tempfile::tempdir().unwrap();
    let image_path = tmp.path().join("pano.jpg");
    let mut img = RgbImage::new(8, 4);
    for y in 0..img.height() {
        for x in 0..img.width() {
            img.put_pixel(x, y, Rgb([(x * 17) as u8, (y * 31) as u8, 200]));
        }
    }
    image::DynamicImage::ImageRgb8(img)
        .save_with_format(&image_path, image::ImageFormat::Jpeg)
        .unwrap();
    write_embedded_metadata(
        &image_path,
        &OutputMetadata {
            heading_deg: Some(135.0),
            ..Default::default()
        },
        true,
    )
    .unwrap();

    let code = r#"
import { pathToFileURL } from 'node:url';
import fs from 'node:fs/promises';
const m = await import(pathToFileURL(process.argv[1]));
const api = m.AuraStitchViewer && m.AuraStitchViewer.__test;
if (!api || typeof api.resolveInitialView !== 'function' || typeof api.extractEmbeddedMetadataFromBytes !== 'function') process.exit(2);
const bytes = await fs.readFile(process.argv[2]);
const embedded = api.extractEmbeddedMetadataFromBytes(bytes);
if (!embedded || !embedded.metadata || embedded.metadata.heading_deg !== 135) process.exit(3);
const cfg = api.normalizeSceneConfig({
  version: 2,
  mode: 'equirect',
  width: 4000,
  height: 2000,
  assets: { equirect: 'assets/panorama.jpg' },
  metadata: embedded.metadata,
  scene: { id: 'scene' },
});
const init = api.resolveInitialView(null, cfg, null);
if (!init) process.exit(4);
if (init.yaw_deg !== 135 || init.pitch_deg !== 0 || init.fov_deg !== 75) process.exit(5);
"#;

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(code)
        .arg(viewer_js)
        .arg(image_path)
        .output()
        .expect("run node metadata view smoke");

    assert!(
        out.status.success(),
        "node metadata view smoke failed: status={:?}\nstdout={}\nstderr={}\n",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
