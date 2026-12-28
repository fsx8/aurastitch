//! Semantic mask and seam plugins.

use super::*;

#[test]
fn seam_cache_key_includes_plugin_signature() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.photometric.seam = "on".to_string();

    let cam = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 100.0,
        lens: None,
        ca: None,
        translation: None,
    };
    let cameras = vec![cam; 2];
    let exposure = ExposureResult {
        gains: vec![aurastitch_core::photometric::exposure::ImageGain::default(); 2],
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let k1 = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        "seam:mock-v1;api_major=1;out_v=1",
        None,
    )
    .unwrap();
    let k2 = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        "seam:mock-v1;api_major=1;out_v=2",
        None,
    )
    .unwrap();
    assert_ne!(k1.0, k2.0);
}

#[test]
fn semantic_masks_cache_key_includes_plugin_signature() {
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
                    content_hash: Some("ha".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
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
                    content_hash: Some("hb".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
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
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    let k1 = key_for_semantic_masks(&project, &[], "semantic:mock-v1;api_major=1;out_v=1").unwrap();
    let k2 = key_for_semantic_masks(&project, &[], "semantic:mock-v1;api_major=1;out_v=2").unwrap();
    assert_ne!(k1.0, k2.0);
}

#[test]
fn semantic_masks_noop_plugin_runs_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    // Default registry includes semantic:empty-v1
    let out1 = p
        .suggest_semantic_masks(&project_path, &project, "semantic:empty-v1")
        .unwrap();
    assert!(out1.is_empty());
    let out2 = p
        .suggest_semantic_masks(&project_path, &project, "semantic:empty-v1")
        .unwrap();
    assert_eq!(out2, out1);
}

#[test]
fn semantic_masks_plugin_outputs_are_deterministic_and_cached_as_bin() {
    struct P;
    impl aurastitch_plugins::SemanticMaskPlugin for P {
        fn descriptor(&self) -> aurastitch_plugins::SemanticMaskPluginDescriptor {
            aurastitch_plugins::SemanticMaskPluginDescriptor {
                id: "semantic:test-v1",
                supported_api_majors: &[aurastitch_plugins::SEMANTIC_MASK_API_MAJOR],
                output_version: 1,
                capabilities: &["deterministic"],
            }
        }

        fn compute_masks(
            &self,
            ctx: &aurastitch_plugins::SemanticMaskContext<'_>,
        ) -> Result<BTreeMap<u32, MaskImage>, aurastitch_core::Error> {
            let mut out = BTreeMap::new();
            for (idx, &id) in ctx.image_ids.iter().enumerate() {
                let img = ctx.images.get(idx).ok_or_else(|| {
                    aurastitch_core::Error::InvalidProjectFile {
                        message: "semantic ctx mismatch".to_string(),
                    }
                })?;
                let (w, h) = img.dimensions();
                let mut values = vec![0u8; (w as usize) * (h as usize) * 3];
                // Deterministic pattern: red = image_id mod 256, green = x parity, blue unused.
                for y in 0..h {
                    for x in 0..w {
                        let i = ((y as usize) * (w as usize) + (x as usize)) * 3;
                        values[i] = (id % 256) as u8;
                        values[i + 1] = if (x & 1) == 0 { 255 } else { 0 };
                    }
                }
                out.insert(id, MaskImage::new(w, h, values).unwrap());
            }
            Ok(out)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache.clone());
    p.plugins.register_semantic(P);

    let out1 = p
        .suggest_semantic_masks(&project_path, &project, "semantic:test-v1")
        .unwrap();
    assert_eq!(out1.len(), 2);
    let m0 = out1.get(&0).unwrap();
    let m1 = out1.get(&1).unwrap();
    assert_eq!((m0.width, m0.height), (32, 16));
    assert_eq!((m1.width, m1.height), (32, 16));
    // Spot-check a couple deterministic pixels.
    assert_eq!(m0.values[0], 0);
    assert_eq!(m1.values[0], 1);
    assert_eq!(m0.values[1], 255); // x=0 -> green=255
    assert_eq!(m0.values[4], 0); // x=1 -> green=0

    let out2 = p
        .suggest_semantic_masks(&project_path, &project, "semantic:test-v1")
        .unwrap();
    assert_eq!(out2, out1);

    // Cache should store semantic masks as .bin (plus .meta.json), not as a huge .json blob.
    fn has_semantic_json_blob(root: &Path) -> bool {
        let Ok(level1) = std::fs::read_dir(root) else {
            return false;
        };
        for e1 in level1.flatten() {
            let p1 = e1.path();
            if p1.is_dir() {
                let Ok(level2) = std::fs::read_dir(&p1) else {
                    continue;
                };
                for e2 in level2.flatten() {
                    let p2 = e2.path();
                    if !p2.is_file() {
                        continue;
                    }
                    let name = p2.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    if name.starts_with("semantic_masks_")
                        && name.ends_with(".json")
                        && !name.ends_with(".meta.json")
                    {
                        return true;
                    }
                }
            } else if p1.is_file() {
                let name = p1.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name.starts_with("semantic_masks_")
                    && name.ends_with(".json")
                    && !name.ends_with(".meta.json")
                {
                    return true;
                }
            }
        }
        false
    }
    assert!(
        !has_semantic_json_blob(&cache),
        "expected no semantic_masks_*.json blobs"
    );
}

#[test]
fn seam_plugin_panic_is_isolated() {
    struct PanicPlugin;
    impl aurastitch_plugins::SeamFinderPlugin for PanicPlugin {
        fn descriptor(&self) -> aurastitch_plugins::SeamFinderPluginDescriptor {
            aurastitch_plugins::SeamFinderPluginDescriptor {
                id: "seam:panic-v1",
                supported_api_majors: &[aurastitch_plugins::SEAM_FINDER_API_MAJOR],
                output_version: 1,
                capabilities: &["deterministic"],
            }
        }
        fn compute_seam(
            &self,
            _ctx: &aurastitch_core::seam::SeamContext<'_>,
        ) -> Result<aurastitch_core::seam::SeamMap, aurastitch_core::Error> {
            panic!("boom")
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    project.photometric.seam_mode = "seam:panic-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.plugins.register_seam(PanicPlugin);
    let err = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .err()
        .unwrap();
    let s = format!("{err:#}");
    assert!(s.contains("seam plugin panicked"), "{s}");
    assert!(s.contains("seam:panic-v1"), "{s}");
}
