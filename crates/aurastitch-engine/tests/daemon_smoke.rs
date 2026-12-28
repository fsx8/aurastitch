use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

use aurastitch_engine::daemon::{RpcRequest, RpcResponse};

fn write_tiny_project(project_dir: &Path) -> PathBuf {
    std::fs::create_dir_all(project_dir).unwrap();
    let img = image::RgbaImage::from_pixel(32, 16, image::Rgba([200, 50, 10, 255]));
    img.save(project_dir.join("a.png")).unwrap();
    img.save(project_dir.join("b.png")).unwrap();

    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: None,
                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
                unplaced: None,
            },
            aurastitch_project::ProjectImageV1 {
                id: 1,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("b.png"),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: None,
                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
                unplaced: None,
            },
        ],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: std::collections::BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: None,
                    image_i: 0,
                    image_j: 1,
                    point_i: [16.0, 8.0],
                    point_j: [16.0, 8.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        )),
        masks: std::collections::BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        color_management: Default::default(),
        output: aurastitch_project::OutputSettingsV1 {
            format: "tiff16".to_string(),
            ldr_profile: None,
            hdr_profile: None,
            colorspace: "srgb".to_string(),
            input_assume: "srgb".to_string(),
            stereo_layout: "separate".to_string(),
            dither: Default::default(),

            blend_planes: false,
            hdr_blend_planes: false,
        },
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    let path = project_dir.join("project.json");
    project.save_json(&path).unwrap();
    path
}

fn rpc_call(stream: &mut TcpStream, req: &RpcRequest) -> (Vec<serde_json::Value>, RpcResponse) {
    let line = serde_json::to_string(req).unwrap() + "\n";
    stream.write_all(line.as_bytes()).unwrap();
    stream.flush().unwrap();

    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut events = Vec::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0, "connection closed");
        let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        if v.get("event").is_some() {
            events.push(v);
            continue;
        }
        let resp: RpcResponse = serde_json::from_value(v).unwrap();
        assert_eq!(resp.id, req.id);
        return (events, resp);
    }
}

#[test]
fn daemon_preview_and_final_render_match_direct_engine_output() {
    let dir = tempfile::tempdir().unwrap();
    let job_dir = dir.path().join("job");
    let project_path = write_tiny_project(&job_dir);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let h = std::thread::spawn(move || aurastitch_engine::daemon::serve_with_listener(listener));
    std::thread::sleep(std::time::Duration::from_millis(30));

    // An HTTP request prefix must close this JSON-only connection before
    // its body can be interpreted as RPCs (browser cross-protocol attack).
    let mut http = TcpStream::connect(addr).unwrap();
    http.set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    http.write_all(
        b"POST / HTTP/1.1\r\n{\"id\":\"smuggled\",\"method\":\"ping\",\"params\":null}\n",
    )
    .unwrap();
    http.shutdown(std::net::Shutdown::Write).unwrap();
    let mut response = String::new();
    http.read_to_string(&mut response).unwrap();
    assert!(response.contains("parse_error"));
    assert!(
        !response.contains("smuggled"),
        "HTTP body executed as RPC: {response}"
    );

    let mut stream = TcpStream::connect(addr).unwrap();

    // ping
    let (_ev, resp) = rpc_call(
        &mut stream,
        &RpcRequest {
            id: "1".to_string(),
            method: "ping".to_string(),
            params: serde_json::Value::Null,
        },
    );
    assert!(resp.ok);

    let cache_dir = dir.path().join("cache");
    let preview_out = dir.path().join("preview_out");
    let (ev_preview, resp_preview) = rpc_call(
        &mut stream,
        &RpcRequest {
            id: "2".to_string(),
            method: "preview".to_string(),
            params: serde_json::json!({
                "project_path": project_path,
                "out_dir": preview_out,
                "cache_dir": cache_dir,
                "ba_backend": "noop",
            }),
        },
    );
    assert!(resp_preview.ok);
    assert!(ev_preview
        .iter()
        .any(|e| e.get("event").and_then(|v| v.as_str()) == Some("progress")));
    let preview_path = resp_preview
        .result
        .get("preview_path")
        .and_then(|v| v.as_str())
        .unwrap();
    assert!(Path::new(preview_path).is_file());

    let out_daemon = dir.path().join("out_daemon");
    let (ev_final, resp_final) = rpc_call(
        &mut stream,
        &RpcRequest {
            id: "3".to_string(),
            method: "final_render".to_string(),
            params: serde_json::json!({
                "project_path": job_dir.join("project.json"),
                "out_dir": out_daemon.clone(),
                "cache_dir": dir.path().join("cache2"),
                "resume": false,
                "tile_size": 16,
                "checkpoint_every_tiles": 1,
                "ba_backend": "noop",
                "gpu": false,
            }),
        },
    );
    assert!(resp_final.ok);
    assert!(ev_final
        .iter()
        .any(|e| e.get("event").and_then(|v| v.as_str()) == Some("progress")));

    let daemon_sha = resp_final
        .result
        .get("output_sha256")
        .and_then(|v| v.as_str())
        .unwrap()
        .to_string();

    // Export (assemble from tiles) should be deterministic and match.
    let (ev_export, resp_export) = rpc_call(
        &mut stream,
        &RpcRequest {
            id: "3b".to_string(),
            method: "export".to_string(),
            params: serde_json::json!({
                "project_path": job_dir.join("project.json"),
                "out_dir": out_daemon.clone(),
                "format": "tiff16",
            }),
        },
    );
    assert!(resp_export.ok);
    assert!(ev_export.is_empty());
    let export_sha = resp_export
        .result
        .get("output_sha256")
        .and_then(|v| v.as_str())
        .unwrap();
    assert_eq!(export_sha, daemon_sha);

    // Direct engine run for comparison.
    let out_direct = dir.path().join("out_direct");
    let rep_direct = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path: job_dir.join("project.json"),
        out_dir: out_direct,
        cache_dir: dir.path().join("cache3"),
        scratch_dir: None,
        shared_cache: false,
        resume: false,
        checkpoint_every_tiles: 1,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings::default(),
    })
    .unwrap();
    assert_eq!(daemon_sha, rep_direct.output_sha256.unwrap());

    // final_render responses include the job id; cancel/status handle unknown ids.
    let job_id = resp_final
        .result
        .get("job_id")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    assert!(job_id.starts_with("job-"), "missing job_id: {resp_final:?}");

    let (_ev, resp_status) = rpc_call(
        &mut stream,
        &RpcRequest {
            id: "3c".to_string(),
            method: "job.status".to_string(),
            params: serde_json::json!({"job_id": "job-does-not-exist"}),
        },
    );
    assert!(resp_status.ok);
    assert_eq!(
        resp_status.result.get("state").and_then(|v| v.as_str()),
        Some("unknown")
    );

    let (_ev, resp_cancel_missing) = rpc_call(
        &mut stream,
        &RpcRequest {
            id: "3d".to_string(),
            method: "job.cancel".to_string(),
            params: serde_json::json!({"job_id": "job-does-not-exist"}),
        },
    );
    assert!(!resp_cancel_missing.ok);

    // shutdown
    let (_ev, resp_shutdown) = rpc_call(
        &mut stream,
        &RpcRequest {
            id: "4".to_string(),
            method: "shutdown".to_string(),
            params: serde_json::Value::Null,
        },
    );
    assert!(resp_shutdown.ok);

    let _ = h.join().unwrap();
}

/// Cancelling a render must stop it at a tile boundary, persist a resumable
/// checkpoint, and mark the report as cancelled; a resumed run then completes.
#[test]
fn cancelled_render_leaves_resumable_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let job_dir = dir.path().join("job");
    let project_path = write_tiny_project(&job_dir);
    let out_dir = dir.path().join("out_cancelled");

    // Cancel before the first tile: the render must stop within one tile.
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let err = aurastitch_engine::run_project_with_progress_and_cancel(
        aurastitch_engine::EngineRunConfig {
            project_path: project_path.clone(),
            out_dir: out_dir.clone(),
            cache_dir: dir.path().join("cache"),
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 1,
            tile_size: 16,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: aurastitch_engine::EngineHookSettings::default(),
        },
        Some(cancel),
        None,
    )
    .expect_err("cancelled render must return an error");
    assert!(
        format!("{err:#}").contains("cancelled"),
        "unexpected error: {err:#}"
    );

    // The report marks the run as cancelled, and a checkpoint exists.
    let report_bytes = std::fs::read(out_dir.join("report.json")).unwrap();
    let report: serde_json::Value = serde_json::from_slice(&report_bytes).unwrap();
    assert_eq!(
        report.get("cancelled").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert!(out_dir.join("render_state.json").is_file());

    // Resume (no cancel) completes the render.
    let rep = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path,
        out_dir: out_dir.clone(),
        cache_dir: dir.path().join("cache"),
        scratch_dir: None,
        shared_cache: false,
        resume: true,
        checkpoint_every_tiles: 1,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings::default(),
    })
    .unwrap();
    assert!(rep.output_sha256.is_some());
    assert!(!rep.cancelled);
}
