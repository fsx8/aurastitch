use std::process::Command;
use tempfile::tempdir;

#[test]
fn test_cli_export_embeds_xmp_gps_and_heading_in_jpeg() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    // Two tiny inputs.
    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    image::RgbaImage::from_pixel(32, 16, image::Rgba([255, 0, 0, 255]))
        .save(&a)
        .unwrap();
    image::RgbaImage::from_pixel(32, 16, image::Rgba([0, 255, 0, 255]))
        .save(&b)
        .unwrap();

    let project_path = tmp.path().join("project.json");
    let project_json = format!(
        r#"{{
  "version": 1,
  "images": [
    {{"id":0,"image":{{"path":"{}","hash_algorithm":"none"}},"enabled":true}},
    {{"id":1,"image":{{"path":"{}","hash_algorithm":"none"}},"enabled":true}}
  ],
  "lens_groups": [],
  "control_points": {{"version":1,"points":[{{"image_i":0,"image_j":1,"point_i":[16.0,8.0],"point_j":[16.0,8.0],"enabled":true,"weight":1.0}}]}},
  "masks": {{}},
  "patches": [],
  "photometric": {{"exposure_comp":"on","exposure_mode":"scalar","seam":"off","seam_mode":"simple","mask_behavior":"transparent","seam_priority_weight":1.0,"seam_smoothness_weight":0.1,"seam_levels":1,"blend":"feather","wb_kelvin":5500,"wb_tint":0.0,"vignetting_strength":1.0,"localwarp":"off","overlap_min":0.01,"flow_pairs_max":200,"flow_res":0.125,"flow_algo":"block","flow_max_mag_px":12,"flow_sample_step":4,"flow_patch_radius":2,"flow_conf_min":0.2,"flow_texture_grad_min":0.02,"mesh_fit_iterations":60,"mesh_fit_step":0.08,"mesh_lambda_smooth":0.35,"mesh_lambda_mag":0.02,"mesh_max_disp_px":64.0,"mesh_conf_min":0.25,"deghost":"off","deghost_preset":"custom","ghost_res":0.125,"deghost_mode":"soft","deghost_bias_weight":1.0,"deghost_smooth_radius":2,"deghost_min_views":2,"deghost_threshold":0.15,"deghost_dev_max":0.35,"deghost_texture_grad_min":0.02,"hole_fill":"off","hole_fill_iterations":200,"hole_fill_max_area":50000}},
  "output": {{"format":"jpg","colorspace":"srgb","input_assume":"srgb"}},
  "metadata": {{
    "gps": {{"lat_deg": 37.5, "lon_deg": -122.25, "alt_m": 12.0}},
    "heading_deg": 90.0
  }},
  "editor": {{"output_width": 128, "output_height": 64, "projection":"Spherical","global_yaw_deg":0.0,"global_pitch_deg":0.0,"global_roll_deg":0.0}},
  "editor_ui": {{"overlays":{{"grid_enabled":true,"grid_density":3,"horizon_enabled":true,"seam_overlay_enabled":false,"seam_overlay_mode":"lines","mask_overlay_enabled":false}},"detail_viewer":{{"mode":"zoom","zoom":4.0,"source_image_id":null}}}}
}}"#,
        a.file_name().unwrap().to_str().unwrap(),
        b.file_name().unwrap().to_str().unwrap()
    );
    std::fs::write(&project_path, project_json).unwrap();

    let out = tmp.path().join("out.jpg");
    let status = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--bundle")
        .arg("basic")
        .status()
        .unwrap();
    assert!(status.success());
    let bytes = std::fs::read(&out).unwrap();
    let packets = aurastitch_core::export::metadata::jpeg_extract_xmp_packets(&bytes);
    assert_eq!(packets.len(), 1);
    let xmp = String::from_utf8(packets[0].clone()).unwrap();
    assert!(xmp.contains("exif:GPSLatitude=\"37.5\""));
    assert!(xmp.contains("exif:GPSLongitude=\"-122.25\""));
    assert!(xmp.contains("GPano:PoseHeadingDegrees=\"90\""));
}

#[test]
fn test_cli_export360_writes_photosphere_jpeg() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    image::RgbaImage::from_pixel(32, 16, image::Rgba([10, 20, 30, 255]))
        .save(&a)
        .unwrap();
    image::RgbaImage::from_pixel(32, 16, image::Rgba([40, 50, 60, 255]))
        .save(&b)
        .unwrap();

    let project_path = tmp.path().join("project.json");
    let project_json = format!(
        r#"{{
  "version": 1,
  "images": [
    {{"id":0,"image":{{"path":"{}","hash_algorithm":"none"}},"enabled":true}},
    {{"id":1,"image":{{"path":"{}","hash_algorithm":"none"}},"enabled":true}}
  ],
  "lens_groups": [],
  "control_points": {{"version":1,"points":[{{"image_i":0,"image_j":1,"point_i":[16.0,8.0],"point_j":[16.0,8.0],"enabled":true,"weight":1.0}}]}},
  "masks": {{}},
  "patches": [],
  "photometric": {{"exposure_comp":"on","exposure_mode":"scalar","seam":"off","seam_mode":"simple","mask_behavior":"transparent","seam_priority_weight":1.0,"seam_smoothness_weight":0.1,"seam_levels":1,"blend":"feather","wb_kelvin":5500,"wb_tint":0.0,"vignetting_strength":1.0,"localwarp":"off","overlap_min":0.01,"flow_pairs_max":200,"flow_res":0.125,"flow_algo":"block","flow_max_mag_px":12,"flow_sample_step":4,"flow_patch_radius":2,"flow_conf_min":0.2,"flow_texture_grad_min":0.02,"mesh_fit_iterations":60,"mesh_fit_step":0.08,"mesh_lambda_smooth":0.35,"mesh_lambda_mag":0.02,"mesh_max_disp_px":64.0,"mesh_conf_min":0.25,"deghost":"off","deghost_preset":"custom","ghost_res":0.125,"deghost_mode":"soft","deghost_bias_weight":1.0,"deghost_smooth_radius":2,"deghost_min_views":2,"deghost_threshold":0.15,"deghost_dev_max":0.35,"deghost_texture_grad_min":0.02,"hole_fill":"off","hole_fill_iterations":200,"hole_fill_max_area":50000}},
  "output": {{"format":"png","colorspace":"srgb","input_assume":"srgb"}},
  "metadata": {{}},
  "editor": {{"output_width": 128, "output_height": 64, "projection":"Spherical","global_yaw_deg":0.0,"global_pitch_deg":0.0,"global_roll_deg":0.0}},
  "editor_ui": {{"overlays":{{"grid_enabled":true,"grid_density":3,"horizon_enabled":true,"seam_overlay_enabled":false,"seam_overlay_mode":"lines","mask_overlay_enabled":false}},"detail_viewer":{{"mode":"zoom","zoom":4.0,"source_image_id":null}}}}
}}"#,
        a.file_name().unwrap().to_str().unwrap(),
        b.file_name().unwrap().to_str().unwrap()
    );
    std::fs::write(&project_path, project_json).unwrap();

    let out_dir = tmp.path().join("out360");
    let status = Command::new(bin)
        .arg("export360")
        .arg("--project")
        .arg(&project_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--mode")
        .arg("equirect")
        .arg("--metadata")
        .arg("false")
        .status()
        .unwrap();
    assert!(status.success());

    let jpg = out_dir.join("equirect.jpg");
    assert!(jpg.exists());
    let bytes = std::fs::read(&jpg).unwrap();
    let packets = aurastitch_core::export::metadata::jpeg_extract_xmp_packets(&bytes);
    assert_eq!(packets.len(), 1);
    let xmp = String::from_utf8(packets[0].clone()).unwrap();
    assert!(xmp.contains("GPano:ProjectionType=\"equirectangular\""));
    assert!(xmp.contains("GPano:FullPanoWidthPixels=\"128\""));
    assert!(xmp.contains("GPano:FullPanoHeightPixels=\"64\""));
}
