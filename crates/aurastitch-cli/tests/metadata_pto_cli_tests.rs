use std::process::Command;
use tempfile::tempdir;

fn write_test_png(path: &std::path::Path, width: u32, height: u32) {
    let mut img = image::RgbImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            img.put_pixel(x, y, image::Rgb([(x & 255) as u8, (y & 255) as u8, 128]));
        }
    }
    img.save(path).unwrap();
}

#[test]
fn test_cli_metadata_set_and_clear() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let project_path = tmp.path().join("project.json");
    let project_json = r#"{
        "version": 1,
        "images": [
            {"id":0,"image":{"path":"a.jpg","hash_algorithm":"none"},"enabled":true},
            {"id":1,"image":{"path":"b.jpg","hash_algorithm":"none"},"enabled":true}
        ],
        "lens_groups": [],
        "masks": {},
        "patches": [],
        "photometric": {"exposure_comp":"on","exposure_mode":"scalar","seam":"on","seam_mode":"simple","mask_behavior":"transparent","seam_priority_weight":1.0,"seam_smoothness_weight":0.1,"seam_levels":1,"blend":"multiband","wb_kelvin":5500,"wb_tint":0.0,"vignetting_strength":1.0,"localwarp":"off","overlap_min":0.01,"flow_pairs_max":200,"flow_res":0.125,"flow_algo":"block","flow_max_mag_px":12,"flow_sample_step":4,"flow_patch_radius":2,"flow_conf_min":0.2,"flow_texture_grad_min":0.02,"mesh_fit_iterations":60,"mesh_fit_step":0.08,"mesh_lambda_smooth":0.35,"mesh_lambda_mag":0.02,"mesh_max_disp_px":64.0,"mesh_conf_min":0.25,"deghost":"off","deghost_preset":"custom","ghost_res":0.125,"deghost_mode":"soft","deghost_bias_weight":1.0,"deghost_smooth_radius":2,"deghost_min_views":2,"deghost_threshold":0.15,"deghost_dev_max":0.35,"deghost_texture_grad_min":0.02,"hole_fill":"off","hole_fill_iterations":200,"hole_fill_max_area":50000},
        "output": {"format":"jpg","colorspace":"srgb","input_assume":"srgb"},
        "metadata": {},
        "editor": {"output_width": 512, "output_height": 256, "projection":"Spherical","global_yaw_deg":0.0,"global_pitch_deg":0.0,"global_roll_deg":0.0},
        "editor_ui": {"overlays":{"grid_enabled":true,"grid_density":3,"horizon_enabled":true,"seam_overlay_enabled":false,"seam_overlay_mode":"lines","mask_overlay_enabled":false},"detail_viewer":{"mode":"zoom","zoom":4.0,"source_image_id":null}}
    }"#;
    std::fs::write(&project_path, project_json).unwrap();

    let status = Command::new(bin)
        .arg("metadata")
        .arg("--project")
        .arg(&project_path)
        .arg("--lat-deg")
        .arg("37.5")
        .arg("--lon-deg")
        .arg("-122.25")
        .arg("--heading-deg")
        .arg("90")
        .status()
        .unwrap();
    assert!(status.success());

    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&project_path).unwrap()).unwrap();
    assert_eq!(v["metadata"]["gps"]["lat_deg"].as_f64().unwrap(), 37.5);
    assert_eq!(v["metadata"]["heading_deg"].as_f64().unwrap(), 90.0);

    let status = Command::new(bin)
        .arg("metadata")
        .arg("--project")
        .arg(&project_path)
        .arg("--clear")
        .status()
        .unwrap();
    assert!(status.success());
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&project_path).unwrap()).unwrap();
    assert!(v["metadata"]["gps"].is_null());
}

#[test]
fn test_cli_export_and_import_pto_minimal() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let project_path = tmp.path().join("project.json");
    write_test_png(&tmp.path().join("a.jpg"), 640, 320);
    write_test_png(&tmp.path().join("b.jpg"), 800, 400);
    let project_json = r#"{
        "version": 1,
        "images": [
            {"id":0,"image":{"path":"a.jpg","hash_algorithm":"none"},"enabled":true,"source_metadata":{"has_exif":false,"capture_pose":{"yaw_deg":12.5,"pitch_deg":-3.0,"roll_deg":1.25,"confidence":1.0,"source_kind":"generic","tags_used":["pto-import"]}}},
            {"id":1,"image":{"path":"b.jpg","hash_algorithm":"none"},"enabled":true}
        ],
        "control_points": {"version":1,"points":[{"image_i":0,"image_j":1,"point_i":[10.0,20.0],"point_j":[11.0,21.0]}]},
        "lens_groups": [],
        "masks": {},
        "patches": [],
        "photometric": {"exposure_comp":"on","exposure_mode":"scalar","seam":"on","seam_mode":"simple","mask_behavior":"transparent","seam_priority_weight":1.0,"seam_smoothness_weight":0.1,"seam_levels":1,"blend":"multiband","wb_kelvin":5500,"wb_tint":0.0,"vignetting_strength":1.0,"localwarp":"off","overlap_min":0.01,"flow_pairs_max":200,"flow_res":0.125,"flow_algo":"block","flow_max_mag_px":12,"flow_sample_step":4,"flow_patch_radius":2,"flow_conf_min":0.2,"flow_texture_grad_min":0.02,"mesh_fit_iterations":60,"mesh_fit_step":0.08,"mesh_lambda_smooth":0.35,"mesh_lambda_mag":0.02,"mesh_max_disp_px":64.0,"mesh_conf_min":0.25,"deghost":"off","deghost_preset":"custom","ghost_res":0.125,"deghost_mode":"soft","deghost_bias_weight":1.0,"deghost_smooth_radius":2,"deghost_min_views":2,"deghost_threshold":0.15,"deghost_dev_max":0.35,"deghost_texture_grad_min":0.02,"hole_fill":"off","hole_fill_iterations":200,"hole_fill_max_area":50000},
        "output": {"format":"png","colorspace":"srgb","input_assume":"srgb"},
        "metadata": {},
        "editor": {"output_width": 4000, "output_height": 2000, "projection":"Spherical","global_yaw_deg":0.0,"global_pitch_deg":0.0,"global_roll_deg":0.0},
        "editor_ui": {"overlays":{"grid_enabled":true,"grid_density":3,"horizon_enabled":true,"seam_overlay_enabled":false,"seam_overlay_mode":"lines","mask_overlay_enabled":false},"detail_viewer":{"mode":"zoom","zoom":4.0,"source_image_id":null}}
    }"#;
    std::fs::write(&project_path, project_json).unwrap();

    let pto_path = tmp.path().join("out.pto");
    let status = Command::new(bin)
        .arg("export-pto")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&pto_path)
        .status()
        .unwrap();
    assert!(status.success());
    let pto = std::fs::read_to_string(&pto_path).unwrap();
    assert!(pto.contains("p w4000 h2000"));
    assert!(pto.contains("i w640 h320 y12.5 p-3 r1.25 n\"a.jpg\""));
    assert!(pto.contains("c n0 N1"));

    let pto_in = tmp.path().join("in.pto");
    std::fs::write(
        &pto_in,
        "p w4000 h2000 f2 v360\n\
         i w640 h320 f0 v90 n\"a.jpg\" y0 p0 r0\n\
         i w800 h400 f0 v95 n\"b.jpg\" y10 p-2 r1\n\
         c n0 N1 x1 y2 X3 Y4 t0\n",
    )
    .unwrap();
    let project_out = tmp.path().join("imported.json");
    let status = Command::new(bin)
        .arg("import-pto")
        .arg("--input")
        .arg(&pto_in)
        .arg("--out")
        .arg(&project_out)
        .status()
        .unwrap();
    assert!(status.success());

    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&project_out).unwrap()).unwrap();
    assert_eq!(v["images"].as_array().unwrap().len(), 2);
    assert_eq!(v["control_points"]["version"].as_u64().unwrap(), 1);
    assert_eq!(
        v["images"][0]["source_metadata"]["capture_pose"]["yaw_deg"]
            .as_f64()
            .unwrap(),
        0.0
    );
    assert!(v["images"][0]["source_metadata"]["issues"][0]["message"]
        .as_str()
        .unwrap()
        .contains("currently preserves filename and pose"));
}

#[test]
fn test_cli_export_pto_allows_pts_extension() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let project_path = tmp.path().join("project.json");
    let project_json = r#"{
        "version": 1,
        "images": [
            {"id":0,"image":{"path":"a.jpg","hash_algorithm":"none"},"enabled":true},
            {"id":1,"image":{"path":"b.jpg","hash_algorithm":"none"},"enabled":true}
        ],
        "control_points": {"version":1,"points":[{"image_i":0,"image_j":1,"point_i":[10.0,20.0],"point_j":[11.0,21.0]}]},
        "lens_groups": [],
        "masks": {},
        "patches": [],
        "photometric": {"exposure_comp":"on","exposure_mode":"scalar","seam":"on","seam_mode":"simple","mask_behavior":"transparent","seam_priority_weight":1.0,"seam_smoothness_weight":0.1,"seam_levels":1,"blend":"multiband","wb_kelvin":5500,"wb_tint":0.0,"vignetting_strength":1.0,"localwarp":"off","overlap_min":0.01,"flow_pairs_max":200,"flow_res":0.125,"flow_algo":"block","flow_max_mag_px":12,"flow_sample_step":4,"flow_patch_radius":2,"flow_conf_min":0.2,"flow_texture_grad_min":0.02,"mesh_fit_iterations":60,"mesh_fit_step":0.08,"mesh_lambda_smooth":0.35,"mesh_lambda_mag":0.02,"mesh_max_disp_px":64.0,"mesh_conf_min":0.25,"deghost":"off","deghost_preset":"custom","ghost_res":0.125,"deghost_mode":"soft","deghost_bias_weight":1.0,"deghost_smooth_radius":2,"deghost_min_views":2,"deghost_threshold":0.15,"deghost_dev_max":0.35,"deghost_texture_grad_min":0.02,"hole_fill":"off","hole_fill_iterations":200,"hole_fill_max_area":50000},
        "output": {"format":"png","colorspace":"srgb","input_assume":"srgb"},
        "metadata": {},
        "editor": {"output_width": 4000, "output_height": 2000, "projection":"Spherical","global_yaw_deg":0.0,"global_pitch_deg":0.0,"global_roll_deg":0.0},
        "editor_ui": {"overlays":{"grid_enabled":true,"grid_density":3,"horizon_enabled":true,"seam_overlay_enabled":false,"seam_overlay_mode":"lines","mask_overlay_enabled":false},"detail_viewer":{"mode":"zoom","zoom":4.0,"source_image_id":null}}
    }"#;
    std::fs::write(&project_path, project_json).unwrap();

    let pts_path = tmp.path().join("out.pts");
    let status = Command::new(bin)
        .arg("export-pto")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&pts_path)
        .status()
        .unwrap();
    assert!(status.success());
    let pts = std::fs::read_to_string(&pts_path).unwrap();
    assert!(pts.contains("p w4000 h2000"));
    assert!(pts.contains("c n0 N1"));
}

#[test]
fn test_cli_import_pto_rejects_unsupported_tokens_in_strict_subset() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let input = tmp.path().join("bad.pto");
    std::fs::write(&input, "p w10 h10 f2 v360 z1\n").unwrap();
    let out = tmp.path().join("out.json");

    let output = Command::new(bin)
        .arg("import-pto")
        .arg("--input")
        .arg(&input)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unsupported PTO token"));
}
