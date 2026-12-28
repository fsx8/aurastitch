use std::path::PathBuf;

fn minimal_project_with_images(paths: &[&str]) -> aurastitch_project::AuraProjectV1 {
    aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: paths
            .iter()
            .enumerate()
            .map(|(i, p)| aurastitch_project::ProjectImageV1 {
                id: i as u32,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from(*p),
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
            })
            .collect(),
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
        control_points: None,
        masks: std::collections::BTreeMap::new(),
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
    }
}

#[test]
fn append_project_merges_assets_and_remaps_ids_deterministically() {
    let dir = tempfile::tempdir().unwrap();
    let dst_dir = dir.path().join("dst");
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(&dst_dir).unwrap();
    std::fs::create_dir_all(&src_dir).unwrap();

    // Create placeholder input files.
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([10, 20, 30, 255]),
    ))
    .save(dst_dir.join("a.png"))
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([40, 50, 60, 255]),
    ))
    .save(dst_dir.join("b.png"))
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([70, 80, 90, 255]),
    ))
    .save(src_dir.join("c.png"))
    .unwrap();

    // Destination project.
    let mut dst0 = minimal_project_with_images(&["a.png", "b.png"]);
    dst0.lens_groups.push(aurastitch_core::lens::LensGroup {
        id: "g1".to_string(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: aurastitch_core::lens::LensParams::from_image_size_default(8, 8),
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    });
    dst0.patches.push(aurastitch_core::patch::Patch::new(
        "p1".to_string(),
        "Existing".to_string(),
        aurastitch_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        aurastitch_core::patch::PatchSource::Image {
            image_id: 0,
            viewpoint_correction: false,
        },
    ));

    // Incoming project.
    let mut src = minimal_project_with_images(&["c.png"]);
    src.images[0].lens_group_id = Some("g1".to_string());
    // Lens group with colliding id but different payload.
    src.lens_groups.push(aurastitch_core::lens::LensGroup {
        id: "g1".to_string(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: aurastitch_core::lens::LensParams {
            fx: 123.0,
            fy: 124.0,
            cx: 4.0,
            cy: 4.0,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
        },
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    });

    // Incoming mask asset (relative path).
    let assets = src_dir.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([255, 0, 0])))
        .save(assets.join("mask.png"))
        .unwrap();
    src.masks.insert(
        0,
        aurastitch_project::MaskRefV1 {
            path: PathBuf::from("assets/mask.png"),
            content_hash: None,
            width: Some(8),
            height: Some(8),
        },
    );

    // Incoming patch with colliding id.
    src.patches.push(aurastitch_core::patch::Patch::new(
        "p1".to_string(),
        "Incoming".to_string(),
        aurastitch_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        aurastitch_core::patch::PatchSource::Image {
            image_id: 0,
            viewpoint_correction: false,
        },
    ));

    let dst_path = dst_dir.join("project.json");
    let src_path = src_dir.join("project.json");
    dst0.save_json(&dst_path).unwrap();
    src.save_json(&src_path).unwrap();

    let opts = aurastitch_project::append::AppendProjectOptions {
        id_conflict: aurastitch_project::append::IdConflictStrategy::RenameIncoming,
        settings_conflict: aurastitch_project::append::SettingsConflictStrategy::KeepLocal,
        copy_relative_mask_assets: true,
        resolve_incoming_relative_inputs_to_absolute: false,
        ..Default::default()
    };
    let mut dst = dst0.clone();
    let rep = aurastitch_project::append::append_project_into(
        &dst_path, &mut dst, &src_path, &src, &opts,
    )
    .unwrap();

    // Image id remap: src(0) -> dst(2)
    assert_eq!(rep.image_id_map.get(&0).copied(), Some(2));
    assert_eq!(dst.images.len(), 3);
    assert_eq!(dst.images[2].id, 2);

    // Lens group id collision resolved.
    let mapped_gid = rep
        .renamed_lens_groups
        .get("g1")
        .expect("renamed lens group g1 should exist");
    assert_eq!(
        dst.images[2].lens_group_id.as_deref(),
        Some(mapped_gid.as_str())
    );

    // Patch id collision resolved and image_id remapped.
    let incoming_patch = dst.patches.iter().find(|p| p.name == "Incoming").unwrap();
    assert_ne!(incoming_patch.id, "p1");
    if let aurastitch_core::patch::PatchSource::Image { image_id, .. } = incoming_patch.source {
        assert_eq!(image_id, 2);
    } else {
        panic!("expected image patch");
    }

    // Mask asset copied into destination assets.
    let mask_ref = dst.masks.get(&2).unwrap();
    assert!(mask_ref.path.starts_with("assets"));
    assert!(dst_dir.join(&mask_ref.path).is_file());

    // Determinism: applying the same append again to a fresh copy yields same JSON.
    let mut dst2 = dst0.clone();
    let rep2 = aurastitch_project::append::append_project_into(
        &dst_path, &mut dst2, &src_path, &src, &opts,
    )
    .unwrap();
    assert_eq!(rep.appended_images, rep2.appended_images);
    let a = serde_json::to_vec_pretty(&dst).unwrap();
    let b = serde_json::to_vec_pretty(&dst2).unwrap();
    assert_eq!(a, b);
}

#[test]
fn append_project_copies_external_layer_assets_safely_and_merges_cp_exclusions() {
    let dir = tempfile::tempdir().unwrap();
    let dst_dir = dir.path().join("dst");
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(&dst_dir).unwrap();
    std::fs::create_dir_all(&src_dir).unwrap();

    // Create placeholder input files.
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([10, 20, 30, 255]),
    ))
    .save(dst_dir.join("a.png"))
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([40, 50, 60, 255]),
    ))
    .save(dst_dir.join("b.png"))
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        8,
        8,
        image::Rgba([70, 80, 90, 255]),
    ))
    .save(src_dir.join("c.png"))
    .unwrap();

    // Destination project.
    let dst0 = minimal_project_with_images(&["a.png", "b.png"]);

    // Incoming project.
    let mut src = minimal_project_with_images(&["c.png"]);

    // External layer asset with a patch id containing path traversal characters.
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        4,
        4,
        image::Rgba([1, 2, 3, 255]),
    ))
    .save(src_dir.join("layer.png"))
    .unwrap();
    src.patches.push(aurastitch_core::patch::Patch::new(
        "../evil/..".to_string(),
        "External".to_string(),
        aurastitch_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        },
        aurastitch_core::patch::PatchSource::ExternalLayer {
            rgb_path: PathBuf::from("layer.png"),
            alpha_path: None,
            encoding: "srgb".to_string(),
            scale_num: 1,
            scale_den: 1,
            rgb_content_hash: None,
            alpha_content_hash: None,
            hash_algorithm: "sha256-first-1mb".to_string(),
            hash_mtime: None,
            resolved_rgb_path: None,
            resolved_alpha_path: None,
        },
    ));

    // CP exclusion rects should be merged and remapped.
    src.control_point_assistant.exclusion_rects.insert(
        0,
        vec![aurastitch_project::ExclusionRectV1 {
            x: 1,
            y: 2,
            w: 3,
            h: 4,
        }],
    );

    let dst_path = dst_dir.join("project.json");
    let src_path = src_dir.join("project.json");
    dst0.save_json(&dst_path).unwrap();
    src.save_json(&src_path).unwrap();

    let opts = aurastitch_project::append::AppendProjectOptions::default();

    let mut dst = dst0.clone();
    let _rep = aurastitch_project::append::append_project_into(
        &dst_path, &mut dst, &src_path, &src, &opts,
    )
    .unwrap();

    // External layer asset is copied into destination assets and cannot escape.
    let patch = dst.patches.iter().find(|p| p.name == "External").unwrap();
    let aurastitch_core::patch::PatchSource::ExternalLayer { rgb_path, .. } = &patch.source else {
        panic!("expected external layer patch");
    };
    assert!(!rgb_path.is_absolute());
    assert!(rgb_path.starts_with("assets"));
    assert!(
        !rgb_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir)),
        "rgb_path contains parent dir components: {}",
        rgb_path.display()
    );
    assert!(dst_dir.join(rgb_path).is_file());

    // Exclusion rects merged for the appended image (src image 0 -> dst image 2).
    let rects = dst
        .control_point_assistant
        .exclusion_rects
        .get(&2)
        .cloned()
        .unwrap_or_default();
    assert_eq!(rects.len(), 1);
    assert_eq!(rects[0].x, 1);
    assert_eq!(rects[0].y, 2);
    assert_eq!(rects[0].w, 3);
    assert_eq!(rects[0].h, 4);
}

#[test]
fn append_records_dropped_sections_and_dedups_straighten_constraints() {
    let dir = tempfile::tempdir().unwrap();
    let dst_dir = dir.path().join("dst");
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(&dst_dir).unwrap();
    std::fs::create_dir_all(&src_dir).unwrap();

    let dst = minimal_project_with_images(&["a.png"]);
    let mut src = minimal_project_with_images(&["b.png"]);

    // Incoming sections the append implementation does not merge yet.
    src.response_curves
        .push(aurastitch_core::hdr::ResponseCurveAssetV1 {
            version: 1,
            id: "curve1".to_string(),
            name: "Curve One".to_string(),
            camera_model_key: None,
            channels: aurastitch_core::hdr::ResponseCurveChannelsV1::default(),
            provenance: aurastitch_core::hdr::ResponseCurveProvenanceV1::default(),
        });
    src.sequence = Some(aurastitch_project::SequenceSettingsV1::default());
    src.metadata_placement.images.insert(
        0,
        aurastitch_project::MetadataPlacementImageV1 {
            enabled: false,
            prior: None,
            warning: None,
        },
    );

    // A duplicated straighten constraint in the incoming project.
    let constraint = aurastitch_core::types::StraightenConstraint::VerticalLine {
        image_idx: 0,
        point_a: [1.0, 1.0],
        point_b: [1.0, 2.0],
    };
    src.straighten_constraints = Some(vec![constraint.clone(), constraint]);

    let dst_path = dst_dir.join("p.json");
    let src_path = src_dir.join("p.json");
    dst.save_json(&dst_path).unwrap();
    src.save_json(&src_path).unwrap();
    let mut dst = aurastitch_project::AuraProjectV1::load_json(&dst_path).unwrap();
    let src = aurastitch_project::AuraProjectV1::load_json(&src_path).unwrap();

    let opts = aurastitch_project::append::AppendProjectOptions::default();
    let rep = aurastitch_project::append::append_project_into(
        &dst_path, &mut dst, &src_path, &src, &opts,
    )
    .unwrap();

    // Dropped sections are recorded, not silently lost.
    for section in [
        "response_curves",
        "lens_group_response_curves",
        "image_response_curves",
        "lens_group_camera_overrides",
        "metadata_placement",
        "sequence",
    ] {
        let recorded = rep.dropped_sections.iter().any(|s| s == section);
        if section == "lens_group_response_curves"
            || section == "image_response_curves"
            || section == "lens_group_camera_overrides"
        {
            // Not populated by this fixture.
            continue;
        }
        assert!(recorded, "expected dropped section {section} in report");
    }
    assert_eq!(
        dst.response_curves.len(),
        0,
        "unmerged sections must not appear in dst"
    );
    assert!(dst.sequence.is_none());

    // The duplicated constraint is appended exactly once.
    assert_eq!(dst.straighten_constraints.as_ref().unwrap().len(), 1);
    assert_eq!(rep.deduplicated_straighten_constraints, 1);
}
