mod common;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

#[test]
fn test_cli_reconstruct_360() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_panobella-cli");

    // Create 6 dummy cube faces
    let faces = ["front", "back", "up", "down", "left", "right"];
    for name in faces {
        let path = tmp.path().join(format!("face_{}.png", name));
        let img = RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255]));
        img.save(path).unwrap();
    }

    let output = tmp.path().join("reconstructed.png");

    let status = common::command(bin)
        .arg("reconstruct360")
        .arg("--input")
        .args(
            faces
                .iter()
                .map(|f| tmp.path().join(format!("face_{}.png", f))),
        )
        .arg("--output")
        .arg(&output)
        .arg("--width")
        .arg("256")
        .arg("--height")
        .arg("128")
        .status()
        .expect("failed to execute process");

    assert!(status.success());
    assert!(output.exists());

    let img = image::open(output).unwrap();
    assert_eq!(img.width(), 256);
    assert_eq!(img.height(), 128);
}

#[test]
fn test_cli_nadir_patch() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_panobella-cli");

    let project_path = tmp.path().join("project.json");
    let project_json = r#"{
        "version": 1,
        "images": [],
        "lens_groups": [],
        "masks": {},
        "patches": [],
        "photometric": {
            "exposure_comp": "on",
            "exposure_mode": "scalar",
            "seam": "on",
            "seam_mode": "simple",
            "mask_behavior": "transparent",
            "seam_priority_weight": 1.0,
            "seam_smoothness_weight": 0.1,
            "seam_levels": 1,
            "blend": "multiband",
            "wb_kelvin": 5500,
            "wb_tint": 0.0,
            "vignetting_strength": 1.0,
            "localwarp": "off",
            "overlap_min": 0.01,
            "flow_pairs_max": 200,
            "flow_res": 0.125,
            "flow_algo": "block",
            "flow_max_mag_px": 12,
            "flow_sample_step": 4,
            "flow_patch_radius": 2,
            "flow_conf_min": 0.2,
            "flow_texture_grad_min": 0.02,
            "mesh_fit_iterations": 60,
            "mesh_fit_step": 0.08,
            "mesh_lambda_smooth": 0.35,
            "mesh_lambda_mag": 0.02,
            "mesh_max_disp_px": 64.0,
            "mesh_conf_min": 0.25,
            "deghost": "off",
            "deghost_preset": "custom",
            "ghost_res": 0.125,
            "deghost_mode": "soft",
            "deghost_bias_weight": 1.0,
            "deghost_smooth_radius": 2,
            "deghost_min_views": 2,
            "deghost_threshold": 0.15,
            "deghost_dev_max": 0.35,
            "deghost_texture_grad_min": 0.02,
            "hole_fill": "off",
            "hole_fill_iterations": 200,
            "hole_fill_max_area": 50000
        },
        "output": {
            "format": "png",
            "colorspace": "srgb",
            "input_assume": "srgb"
        },
        "editor": {
            "output_width": 2048,
            "output_height": 1024,
            "projection": "Spherical",
            "global_yaw_deg": 0.0,
            "global_pitch_deg": 0.0,
            "global_roll_deg": 0.0
        },
        "editor_ui": {
            "overlays": {
                "grid_enabled": true,
                "grid_density": 3,
                "horizon_enabled": true,
                "seam_overlay_enabled": false,
                "seam_overlay_mode": "lines",
                "mask_overlay_enabled": false
            },
            "detail_viewer": {
                "mode": "zoom",
                "zoom": 4.0,
                "source_image_id": null
            }
        }
    }"#;
    std::fs::write(&project_path, project_json).unwrap();

    let status = common::command(bin)
        .arg("nadir-patch")
        .arg("--project")
        .arg(&project_path)
        .arg("--size")
        .arg("256")
        .status()
        .expect("failed to execute process");

    assert!(status.success());

    let updated_json = std::fs::read_to_string(&project_path).unwrap();
    assert!(updated_json.contains("nadir_patch"));
}

#[test]
fn test_cli_align_dual_fisheye() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_panobella-cli");

    // Create a synthetic dual-fisheye image (2:1 aspect) with enough texture to
    // avoid pathological "no keypoints" / slow alignment behavior.
    let path = tmp.path().join("dual.png");
    let w = 256u32;
    let h = 128u32;
    let half = w / 2;
    let mut img = RgbaImage::new(w, h);

    // Make both fisheye halves share the same texture so the matcher can find correspondences.
    for y in 0..h {
        for x in 0..half {
            let cx = x / 8;
            let cy = y / 8;
            let chk = ((cx ^ cy) & 1) as u8;
            let v = if chk == 0 { 25u8 } else { 235u8 };
            let g = ((x.wrapping_mul(17) ^ y.wrapping_mul(31)) & 255) as u8;
            let b = (v / 2).wrapping_add(g / 4);
            let px = Rgba([v, g, b, 255]);
            img.put_pixel(x, y, px);
            img.put_pixel(x + half, y, px);
        }
    }
    img.save(&path).unwrap();

    let output = tmp.path().join("project.json");

    let status = common::command(bin)
        .arg("align")
        .arg("--input")
        .arg(&path)
        .arg("--output")
        .arg(&output)
        .arg("--dual-fisheye")
        .arg("--fisheye-model")
        .arg("ricoh_theta")
        .arg("--preset")
        .arg("fast")
        .arg("--detector")
        .arg("akaze")
        .arg("--max-dimension")
        .arg("128")
        .arg("--target-keypoints")
        .arg("600")
        .arg("--ba-iterations")
        .arg("10")
        .status()
        .expect("failed to execute process");

    assert!(status.success());
    assert!(output.exists());
}

/// Checkerboard texture shared by the .insp CLI tests (JPEG-encoded so the
/// .insp files carry real JPEG content).
fn write_dual_fisheye_checkerboard(path: &std::path::Path, w: u32, h: u32) {
    use image::DynamicImage;
    let half = w / 2;
    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..half {
            let cx = x / 8;
            let cy = y / 8;
            let chk = ((cx ^ cy) & 1) as u8;
            let v = if chk == 0 { 25u8 } else { 235u8 };
            let g = ((x.wrapping_mul(17) ^ y.wrapping_mul(31)) & 255) as u8;
            let b = (v / 2).wrapping_add(g / 4);
            let px = Rgba([v, g, b, 255]);
            img.put_pixel(x, y, px);
            img.put_pixel(x + half, y, px);
        }
    }
    DynamicImage::ImageRgba8(img)
        .save_with_format(path, image::ImageFormat::Jpeg)
        .unwrap();
}

fn run_align_dual_fisheye(input: &std::path::Path, output: &std::path::Path) -> bool {
    common::command(env!("CARGO_BIN_EXE_panobella-cli"))
        .arg("align")
        .arg("--input")
        .arg(input)
        .arg("--output")
        .arg(output)
        .arg("--dual-fisheye")
        .arg("--fisheye-model")
        .arg("insta360")
        .arg("--preset")
        .arg("fast")
        .arg("--detector")
        .arg("akaze")
        .arg("--max-dimension")
        .arg("128")
        .arg("--target-keypoints")
        .arg("600")
        .arg("--ba-iterations")
        .arg("10")
        .status()
        .expect("failed to execute process")
        .success()
}

/// A 2:1 `.insp` source (Insta360 dual-fisheye still shape: JPEG content with a
/// vendor extension) routes through the dual-fisheye split as on import: the
/// project ends up with the front/back split images.
#[test]
fn test_cli_align_dual_fisheye_insp_split() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("IMG_0001.insp");
    write_dual_fisheye_checkerboard(&path, 256, 128);

    let output = tmp.path().join("project.json");
    assert!(run_align_dual_fisheye(&path, &output));

    let project = std::fs::read_to_string(&output).unwrap();
    assert!(
        project.contains("assets/IMG_0001_front_0.png"),
        "project must reference the front split: {project}"
    );
    assert!(
        project.contains("assets/IMG_0001_back_0.png"),
        "project must reference the back split: {project}"
    );
    // The circular auto-mask assets are written next to the splits.
    assert!(tmp.path().join("assets/IMG_0001_front_0.png").exists());
    assert!(tmp.path().join("assets/IMG_0001_back_0.png").exists());
}

/// A single-eye `.insp` (photo aspect ratio) passes through dual-fisheye
/// ingest as a normal source image instead of being split.
#[test]
fn test_cli_align_dual_fisheye_insp_single_eye_passthrough() {
    let tmp = tempdir().unwrap();
    use image::DynamicImage;
    let mut paths = Vec::new();
    for name in ["shot1.insp", "shot2.insp"] {
        let path = tmp.path().join(name);
        // Identical square texture so the two pass-through sources align.
        let mut img = RgbaImage::new(128, 128);
        for y in 0..128u32 {
            for x in 0..128u32 {
                let cx = x / 8;
                let cy = y / 8;
                let chk = ((cx ^ cy) & 1) as u8;
                let v = if chk == 0 { 30u8 } else { 220u8 };
                img.put_pixel(x, y, Rgba([v, (x % 256) as u8, (y % 256) as u8, 255]));
            }
        }
        DynamicImage::ImageRgba8(img)
            .save_with_format(&path, image::ImageFormat::Jpeg)
            .unwrap();
        paths.push(path);
    }

    let output = tmp.path().join("project.json");
    let status = common::command(env!("CARGO_BIN_EXE_panobella-cli"))
        .arg("align")
        .arg("--input")
        .args(&paths)
        .arg("--output")
        .arg(&output)
        .arg("--dual-fisheye")
        .arg("--fisheye-model")
        .arg("insta360")
        .arg("--preset")
        .arg("fast")
        .arg("--detector")
        .arg("akaze")
        .arg("--max-dimension")
        .arg("128")
        .arg("--target-keypoints")
        .arg("600")
        .arg("--ba-iterations")
        .arg("10")
        .status()
        .expect("failed to execute process");
    assert!(status.success());

    let project = std::fs::read_to_string(&output).unwrap();
    // The original files are referenced directly (no front/back split).
    assert!(project.contains("shot1.insp"), "{project}");
    assert!(project.contains("shot2.insp"), "{project}");
    assert!(!project.contains("_front_"), "{project}");
    assert!(!project.contains("_back_"), "{project}");
}

/// A dual-fisheye `.insp` and a single-eye `.insp` mix in one run: the split
/// route and the pass-through route coexist with sequential ids.
#[test]
fn test_cli_align_dual_fisheye_insp_mixed() {
    let tmp = tempdir().unwrap();
    let dual = tmp.path().join("pano.insp");
    write_dual_fisheye_checkerboard(&dual, 256, 128);
    let single = tmp.path().join("flat.insp");
    use image::DynamicImage;
    let mut img = RgbaImage::new(128, 128);
    for y in 0..128u32 {
        for x in 0..128u32 {
            let cx = x / 8;
            let cy = y / 8;
            let chk = ((cx ^ cy) & 1) as u8;
            let v = if chk == 0 { 25u8 } else { 235u8 };
            img.put_pixel(x, y, Rgba([v, (x % 256) as u8, (y % 256) as u8, 255]));
        }
    }
    DynamicImage::ImageRgba8(img)
        .save_with_format(&single, image::ImageFormat::Jpeg)
        .unwrap();

    let output = tmp.path().join("project.json");
    let report_path = tmp.path().join("report.json");
    let status = common::command(env!("CARGO_BIN_EXE_panobella-cli"))
        .arg("align")
        .arg("--report")
        .arg(&report_path)
        .arg("--input")
        .arg(&dual)
        .arg("--input")
        .arg(&single)
        .arg("--output")
        .arg(&output)
        .arg("--dual-fisheye")
        .arg("--fisheye-model")
        .arg("insta360")
        .arg("--preset")
        .arg("fast")
        .arg("--detector")
        .arg("akaze")
        .arg("--max-dimension")
        .arg("128")
        .arg("--target-keypoints")
        .arg("600")
        .arg("--ba-iterations")
        .arg("10")
        .status()
        .expect("failed to execute process");
    // These unrelated synthetic views have no verified common geometry.
    // Ingest must still split/pass through all three images, and alignment
    // must report the disconnected graph instead of writing a bogus solve.
    assert!(!status.success());
    let project = panobella_project::PanobellaProjectV1::load_json(&output).unwrap();
    assert_eq!(project.images.len(), 3);
    assert!(
        project.camera_solution.is_none(),
        "failed solve must not be reusable"
    );
    assert!(project.images[0]
        .image
        .path
        .to_string_lossy()
        .contains("pano_front_0"));
    assert!(project.images[1]
        .image
        .path
        .to_string_lossy()
        .contains("pano_back_0"));
    assert!(project.images[2]
        .image
        .path
        .to_string_lossy()
        .contains("flat.insp"));
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report_path).unwrap()).unwrap();
    assert_eq!(report["summary"]["num_images"], 3);
    assert_eq!(report["summary"]["graph_connected"], false);
    assert!(tmp.path().join("assets/pano_front_0.png").is_file());
    assert!(tmp.path().join("assets/pano_back_0.png").is_file());
    assert!(!tmp.path().join("assets/flat_front_1.png").exists());
}
