#![cfg(unix)]

use std::path::{Path, PathBuf};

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

#[cfg(unix)]
fn sh_hook(
    id: &str,
    script: &str,
    timeout_ms: u64,
    on_failure: &str,
) -> aurastitch_project::hooks::HookSpecV1 {
    aurastitch_project::hooks::HookSpecV1 {
        id: id.to_string(),
        executable: PathBuf::from("/bin/sh"),
        args: vec!["-c".to_string(), script.to_string()],
        version_args: vec![],
        timeout_ms,
        work_dir: "output".to_string(),
        on_failure: on_failure.to_string(),
    }
}

#[cfg(unix)]
fn write_versioned_hook_script(dir: &Path) -> PathBuf {
    let path = dir.join("versioned_hook.sh");
    std::fs::write(
        &path,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo hook-tool 1.0\n  exit 0\nfi\necho ran > \"$AURASTITCH_OUTPUT_DIR/versioned_hook.txt\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
    path
}

#[test]
#[cfg(unix)]
fn hooks_run_pre_and_post_and_record_events() {
    let dir = tempfile::tempdir().unwrap();
    let job_dir = dir.path().join("job");
    let project_path = write_tiny_project(&job_dir);
    let out_dir = dir.path().join("out");
    let cache_dir = dir.path().join("cache");

    // Per-project hooks config.
    let hooks_path = aurastitch_project::hooks::default_project_hooks_config_path(&project_path);
    std::fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();

    let cfg = aurastitch_project::hooks::HooksConfigV1 {
        version: 1,
        enabled: true,
        pre: vec![sh_hook(
            "pre_marker",
            "echo pre > \"$AURASTITCH_OUTPUT_DIR/pre.txt\"; cp \"$AURASTITCH_HOOK_CONTEXT_PATH\" \"$AURASTITCH_OUTPUT_DIR/pre_ctx.json\"",
            5_000,
            "fail_job",
        )],
        post: vec![sh_hook(
            "post_marker",
            "echo post > \"$AURASTITCH_OUTPUT_DIR/post.txt\"; cp \"$AURASTITCH_HOOK_CONTEXT_PATH\" \"$AURASTITCH_OUTPUT_DIR/post_ctx.json\"",
            5_000,
            "fail_job",
        )],
    };
    cfg.save_json(&hooks_path).unwrap();

    let rep = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path: project_path.clone(),
        out_dir: out_dir.clone(),
        cache_dir,
        scratch_dir: None,
        shared_cache: false,
        resume: false,
        checkpoint_every_tiles: 2,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings {
            enabled: true,
            allow_user_config: false,
            allow_project_config: true,
            user_config_path: None,
            project_config_path: None,
        },
    })
    .unwrap();

    assert!(Path::new(&rep.output_path).is_file());
    assert!(out_dir.join("pre.txt").is_file());
    assert!(out_dir.join("post.txt").is_file());
    assert!(out_dir.join("pre_ctx.json").is_file());
    assert!(out_dir.join("post_ctx.json").is_file());

    let events = out_dir.join("hooks/hook_events.jsonl");
    assert!(events.is_file());
    let txt = std::fs::read_to_string(events).unwrap();
    assert!(txt.contains("\"hook_id\":\"pre_marker\""));
    assert!(txt.contains("\"hook_id\":\"post_marker\""));

    let pre_ctx: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out_dir.join("pre_ctx.json")).unwrap()).unwrap();
    assert_eq!(pre_ctx.get("version").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(pre_ctx.get("stage").and_then(|v| v.as_str()), Some("pre"));

    let post_ctx: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out_dir.join("post_ctx.json")).unwrap()).unwrap();
    assert_eq!(post_ctx.get("version").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(post_ctx.get("stage").and_then(|v| v.as_str()), Some("post"));
    assert_eq!(
        post_ctx.get("status").and_then(|v| v.as_str()),
        Some("done")
    );
    assert!(post_ctx.get("output_sha256").is_some());
}

#[test]
#[cfg(unix)]
fn hooks_do_not_change_output_hash_when_they_only_log() {
    let dir = tempfile::tempdir().unwrap();
    let job_dir = dir.path().join("job");
    let project_path = write_tiny_project(&job_dir);
    let cache_dir = dir.path().join("cache");

    let out_no_hooks = dir.path().join("out_no_hooks");
    let rep1 = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path: project_path.clone(),
        out_dir: out_no_hooks,
        cache_dir: cache_dir.clone(),
        scratch_dir: None,
        shared_cache: true,
        resume: false,
        checkpoint_every_tiles: 2,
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

    // Enable hooks with a config that only writes markers.
    let hooks_path = aurastitch_project::hooks::default_project_hooks_config_path(&project_path);
    std::fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    let cfg = aurastitch_project::hooks::HooksConfigV1 {
        version: 1,
        enabled: true,
        pre: vec![sh_hook(
            "pre",
            "echo hi > \"$AURASTITCH_OUTPUT_DIR/hook_hi.txt\"",
            5_000,
            "fail_job",
        )],
        post: vec![],
    };
    cfg.save_json(&hooks_path).unwrap();

    let out_hooks = dir.path().join("out_hooks");
    let rep2 = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path: project_path.clone(),
        out_dir: out_hooks,
        cache_dir,
        scratch_dir: None,
        shared_cache: true,
        resume: false,
        checkpoint_every_tiles: 2,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings {
            enabled: true,
            allow_user_config: false,
            allow_project_config: true,
            user_config_path: None,
            project_config_path: None,
        },
    })
    .unwrap();

    assert_eq!(rep1.output_sha256, rep2.output_sha256);
}

#[test]
#[cfg(unix)]
fn hook_timeout_fails_before_render_and_does_not_write_output() {
    let dir = tempfile::tempdir().unwrap();
    let job_dir = dir.path().join("job");
    let project_path = write_tiny_project(&job_dir);
    let out_dir = dir.path().join("out");
    let cache_dir = dir.path().join("cache");

    let hooks_path = aurastitch_project::hooks::default_project_hooks_config_path(&project_path);
    std::fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    let cfg = aurastitch_project::hooks::HooksConfigV1 {
        version: 1,
        enabled: true,
        pre: vec![sh_hook("sleep", "sleep 2", 50, "fail_job")],
        post: vec![],
    };
    cfg.save_json(&hooks_path).unwrap();

    let err = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path: project_path.clone(),
        out_dir: out_dir.clone(),
        cache_dir,
        scratch_dir: None,
        shared_cache: true,
        resume: false,
        checkpoint_every_tiles: 2,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings {
            enabled: true,
            allow_user_config: false,
            allow_project_config: true,
            user_config_path: None,
            project_config_path: None,
        },
    })
    .unwrap_err();

    let msg = format!("{err:#}");
    assert!(msg.contains("E_HOOK_TIMEOUT"));
    assert!(!out_dir.join("panorama.tif").exists());
}

#[test]
#[cfg(unix)]
fn hooks_are_disabled_by_default_even_if_config_is_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let job_dir = dir.path().join("job");
    let project_path = write_tiny_project(&job_dir);
    let out_dir = dir.path().join("out");
    let cache_dir = dir.path().join("cache");

    let hooks_path = aurastitch_project::hooks::default_project_hooks_config_path(&project_path);
    std::fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    let cfg = aurastitch_project::hooks::HooksConfigV1 {
        version: 1,
        enabled: true,
        pre: vec![sh_hook(
            "marker",
            "echo should_not_run > \"$AURASTITCH_OUTPUT_DIR/should_not_run.txt\"",
            5_000,
            "fail_job",
        )],
        post: vec![],
    };
    cfg.save_json(&hooks_path).unwrap();

    let _rep = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path: project_path.clone(),
        out_dir: out_dir.clone(),
        cache_dir,
        scratch_dir: None,
        shared_cache: true,
        resume: false,
        checkpoint_every_tiles: 2,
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

    assert!(!out_dir.join("should_not_run.txt").exists());
}

#[test]
#[cfg(unix)]
fn hook_spawn_failures_are_recorded_in_events() {
    let dir = tempfile::tempdir().unwrap();
    let job_dir = dir.path().join("job");
    let project_path = write_tiny_project(&job_dir);
    let out_dir = dir.path().join("out");
    let cache_dir = dir.path().join("cache");

    let hooks_path = aurastitch_project::hooks::default_project_hooks_config_path(&project_path);
    std::fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    let cfg = aurastitch_project::hooks::HooksConfigV1 {
        version: 1,
        enabled: true,
        pre: vec![aurastitch_project::hooks::HookSpecV1 {
            id: "missing".to_string(),
            executable: PathBuf::from("/definitely/missing/hook"),
            args: vec![],
            version_args: vec!["--version".to_string()],
            timeout_ms: 1_000,
            work_dir: "output".to_string(),
            on_failure: "fail_job".to_string(),
        }],
        post: vec![],
    };
    cfg.save_json(&hooks_path).unwrap();

    let err = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path: project_path.clone(),
        out_dir: out_dir.clone(),
        cache_dir,
        scratch_dir: None,
        shared_cache: true,
        resume: false,
        checkpoint_every_tiles: 2,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings {
            enabled: true,
            allow_user_config: false,
            allow_project_config: true,
            user_config_path: None,
            project_config_path: None,
        },
    })
    .unwrap_err();
    assert!(format!("{err:#}").contains("E_HOOK_SPAWN_FAILED"));

    let events = out_dir.join("hooks/hook_events.jsonl");
    let txt = std::fs::read_to_string(events).unwrap();
    assert!(txt.contains("\"outcome\":\"spawn_failed\""), "{txt}");
    assert!(txt.contains("\"hook_id\":\"missing\""), "{txt}");
}

#[test]
#[cfg(unix)]
fn hook_events_capture_reported_version() {
    let dir = tempfile::tempdir().unwrap();
    let job_dir = dir.path().join("job");
    let project_path = write_tiny_project(&job_dir);
    let out_dir = dir.path().join("out");
    let cache_dir = dir.path().join("cache");
    let hook_exe = write_versioned_hook_script(dir.path());

    let hooks_path = aurastitch_project::hooks::default_project_hooks_config_path(&project_path);
    std::fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    let cfg = aurastitch_project::hooks::HooksConfigV1 {
        version: 1,
        enabled: true,
        pre: vec![aurastitch_project::hooks::HookSpecV1 {
            id: "versioned".to_string(),
            executable: hook_exe,
            args: vec![],
            version_args: vec!["--version".to_string()],
            timeout_ms: 5_000,
            work_dir: "output".to_string(),
            on_failure: "fail_job".to_string(),
        }],
        post: vec![],
    };
    cfg.save_json(&hooks_path).unwrap();

    let _ = aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
        project_path: project_path.clone(),
        out_dir: out_dir.clone(),
        cache_dir,
        scratch_dir: None,
        shared_cache: true,
        resume: false,
        checkpoint_every_tiles: 2,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings {
            enabled: true,
            allow_user_config: false,
            allow_project_config: true,
            user_config_path: None,
            project_config_path: None,
        },
    })
    .unwrap();

    let events = out_dir.join("hooks/hook_events.jsonl");
    let txt = std::fs::read_to_string(events).unwrap();
    assert!(
        txt.contains("\"reported_version\":\"hook-tool 1.0\""),
        "{txt}"
    );
}
