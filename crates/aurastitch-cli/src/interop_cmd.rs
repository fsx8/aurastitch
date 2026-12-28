//! PTGui/Hugin interop, layered round trips, QTVR conversion and the
//! bottom-face export.

use super::*;

pub(crate) fn cmd_export_ptgui(cmd: Command) -> anyhow::Result<()> {
    let Command::ExportPtgui {
        project,
        out,
        panorama_file,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    let mut proj = load_project_for_cli(&project)?;
    let project_dir = project.parent().unwrap_or_else(|| Path::new("."));
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    if proj.camera_solution.is_none() && proj.control_points.is_some() {
        // Non-pinhole projects (fisheye) keep no stored solution: `align`
        // solves pinhole-only and leaves the model-aware solve to the
        // pipeline. Solve here, in memory, with a throwaway cache; the
        // project file is not touched.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let cache = std::env::temp_dir().join(format!(
            "aurastitch-export-ptgui-{}-{nanos}",
            std::process::id()
        ));
        let mut pipeline = aurastitch_pipeline::Pipeline::new(cache.clone());
        let artifacts = pipeline.compute_alignment_artifacts(
            &project,
            &proj,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        );
        drop(pipeline);
        // The directory was created for this call only.
        let _ = std::fs::remove_dir_all(&cache);
        let artifacts = artifacts?;
        let solved = artifacts.project;
        let solution = aurastitch_project::build_camera_solution(
            &solved,
            &artifacts.cameras,
            "export-ptgui:pipeline",
            artifacts.ba.mean_reprojection_error,
        )
        .context("the solve returned no per-image poses (merged brackets?)")?;
        proj = solved;
        proj.camera_solution = Some(solution);
        tracing::info!(
            "export-ptgui: solved the cameras ({:.2} px mean reprojection)",
            artifacts.ba.mean_reprojection_error
        );
    }
    let report = aurastitch_project::ptgui_project_writer::write_ptgui_project(
        &proj,
        project_dir,
        &out,
        &mut |path| Ok(aurastitch_core::input::load_image_dimensions(path)?),
        &aurastitch_project::ptgui_project_writer::PtGuiExportOptions {
            output_file: panorama_file,
        },
    )?;
    tracing::info!(
        "wrote {}: {} images, {} lens(es), {} control points, {} {:.1}x{:.1} deg",
        out.display(),
        report.images,
        report.lenses,
        report.control_points,
        report.projection,
        report.hfov_deg,
        report.vfov_deg
    );
    for note in &report.notes {
        tracing::info!("export-ptgui: {note}");
    }
    Ok(())
}

pub(crate) fn cmd_export_pto(cmd: Command) -> anyhow::Result<()> {
    let Command::ExportPto { project, out } = cmd else {
        unreachable!("dispatched by real_main")
    };
    let proj = load_project_for_cli(&project)?;
    let project_dir = project.parent().unwrap_or_else(|| Path::new("."));
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let (w, h) = proj.editor.output_size();
    let proj_code = match proj.editor.projection {
        aurastitch_core::Projection::Rectilinear => 0,
        aurastitch_core::Projection::Cylindrical
        | aurastitch_core::Projection::TransverseCylindrical => 1,
        // PTO export is a minimal subset; map remaining projections to equirectangular.
        _ => 2,
    };
    let pano_v = match proj.editor.projection {
        aurastitch_core::Projection::Rectilinear => proj.editor.rectilinear_hfov_deg_or_default(),
        aurastitch_core::Projection::CircularFisheye
        | aurastitch_core::Projection::FullframeFisheye
        | aurastitch_core::Projection::Stereographic
        | aurastitch_core::Projection::StereographicDown => 180.0,
        _ => 360.0,
    };

    let mut doc = aurastitch_core::interop::pto::PtoDocument::default();
    doc.comments
        .push("# Exported by AuraStitch (minimal subset)".to_string());
    doc.panorama.extras.insert(
        "w".to_string(),
        aurastitch_core::interop::pto::PtoValue::Number(w as f64),
    );
    doc.panorama.extras.insert(
        "h".to_string(),
        aurastitch_core::interop::pto::PtoValue::Number(h as f64),
    );
    doc.panorama.extras.insert(
        "f".to_string(),
        aurastitch_core::interop::pto::PtoValue::Number(proj_code as f64),
    );
    doc.panorama.extras.insert(
        "v".to_string(),
        aurastitch_core::interop::pto::PtoValue::Number(pano_v),
    );

    for img in &proj.images {
        let mut pi = aurastitch_core::interop::pto::PtoImage::default();
        let abs_image_path = if img.image.path.is_absolute() {
            img.image.path.clone()
        } else {
            project_dir.join(&img.image.path)
        };
        if let Ok((iw, ih)) = aurastitch_core::input_guard::image_reader(&abs_image_path)
            .and_then(|reader| reader.into_dimensions())
        {
            pi.extras.insert(
                "w".to_string(),
                aurastitch_core::interop::pto::PtoValue::Number(iw as f64),
            );
            pi.extras.insert(
                "h".to_string(),
                aurastitch_core::interop::pto::PtoValue::Number(ih as f64),
            );
        }
        pi.extras.insert(
            "n".to_string(),
            aurastitch_core::interop::pto::PtoValue::String(img.image.path.display().to_string()),
        );
        let capture_pose = img
            .source_metadata
            .as_ref()
            .and_then(|meta| meta.capture_pose.as_ref())
            .or_else(|| {
                img.exif
                    .as_ref()
                    .and_then(|meta| meta.capture_pose.as_ref())
            });
        pi.extras.insert(
            "y".to_string(),
            aurastitch_core::interop::pto::PtoValue::Number(
                capture_pose.and_then(|pose| pose.yaw_deg).unwrap_or(0.0),
            ),
        );
        pi.extras.insert(
            "p".to_string(),
            aurastitch_core::interop::pto::PtoValue::Number(
                capture_pose.and_then(|pose| pose.pitch_deg).unwrap_or(0.0),
            ),
        );
        pi.extras.insert(
            "r".to_string(),
            aurastitch_core::interop::pto::PtoValue::Number(
                capture_pose.and_then(|pose| pose.roll_deg).unwrap_or(0.0),
            ),
        );
        doc.images.push(pi);
    }

    if let Some(cps) = proj.control_points.as_ref() {
        match cps {
            aurastitch_core::control_points::ControlPoints::V1(v1) => {
                for cp in &v1.points {
                    let enabled = cp.enabled.unwrap_or(true);
                    if !enabled {
                        continue;
                    }
                    doc.control_points
                        .push(aurastitch_core::interop::pto::PtoControlPoint {
                            image_i: cp.image_i,
                            image_j: cp.image_j,
                            x_i: cp.point_i[0],
                            y_i: cp.point_i[1],
                            x_j: cp.point_j[0],
                            y_j: cp.point_j[1],
                            t: Some(0),
                        });
                }
            }
            aurastitch_core::control_points::ControlPoints::V2(_v2) => {
                tracing::warn!(
                                "PTO export: V2 (graph-style) control points are not representable in this PTO subset; export continues without control points"
                            );
            }
        }
    }

    let s = aurastitch_core::interop::pto::write_pto(&doc);
    std::fs::write(&out, s)?;
    tracing::info!("wrote {}", out.display());
    Ok(())
}

pub(crate) fn cmd_import_pto(cmd: Command) -> anyhow::Result<()> {
    let Command::ImportPto { input, out } = cmd else {
        unreachable!("dispatched by real_main")
    };
    let bytes = std::fs::read(&input)?;
    let s = String::from_utf8(bytes)?;
    let doc = aurastitch_core::interop::pto::parse_pto(&s)?;

    let w = doc.panorama.width.unwrap_or(2048);
    let h = doc.panorama.height.unwrap_or(1024);
    let proj_kind = match doc.panorama.projection_f.unwrap_or(2) {
        0 => aurastitch_core::Projection::Rectilinear,
        1 => aurastitch_core::Projection::Cylindrical,
        _ => aurastitch_core::Projection::Spherical,
    };

    let images: Vec<aurastitch_project::ProjectImageV1> = doc
                    .images
                    .iter()
                    .enumerate()
                    .map(|(idx, i)| {
                        let name = i
                            .filename
                            .clone()
                            .unwrap_or_else(|| format!("img{idx}.jpg"));
                        let capture_pose = if i.yaw_deg.is_some()
                            || i.pitch_deg.is_some()
                            || i.roll_deg.is_some()
                        {
                            Some(aurastitch_core::exif::CapturePoseSummary {
                                yaw_deg: i.yaw_deg,
                                pitch_deg: i.pitch_deg,
                                roll_deg: i.roll_deg,
                                confidence: 1.0,
                                source_kind:
                                    aurastitch_core::exif::CapturePoseSourceKind::Generic,
                                tags_used: vec!["pto-import".to_string()],
                            })
                        } else {
                            None
                        };
                        let mut source_metadata = capture_pose.as_ref().map(|pose| {
                            aurastitch_core::exif::ExifSummary {
                                has_exif: false,
                                capture_pose: Some(pose.clone()),
                                provenance: aurastitch_core::exif::ExifSummaryProvenance {
                                    capture_pose:
                                        aurastitch_core::exif::MetadataValueSource::Override,
                                    ..Default::default()
                                },
                                ..Default::default()
                            }
                        });
                        if i.width.is_some()
                            || i.height.is_some()
                            || i.projection_f.is_some()
                            || i.hfov_deg.is_some()
                        {
                            let summary = format!(
                                "PTO import observed image tokens w={:?} h={:?} f={:?} v={:?}; AuraStitch currently preserves filename and pose, but not per-image lens geometry from the PTO bridge.",
                                i.width, i.height, i.projection_f, i.hfov_deg
                            );
                            source_metadata
                                .get_or_insert_with(Default::default)
                                .issues
                                .push(aurastitch_core::exif::MetadataIssue {
                                    path: name.clone(),
                                    field: "interop.panotools.image_tokens".to_string(),
                                    source: aurastitch_core::exif::MetadataValueSource::Override,
                                    message: summary,
                                });
                        }
                        aurastitch_project::ProjectImageV1 {
                            id: idx as u32,
                            image: aurastitch_project::ImageRef {
                                path: PathBuf::from(name),
                                content_hash: None,
                                hash_algorithm: "sha256-first-1mb".to_string(),
                                hash_mtime: None,
                                hash_size: None,
                            },
                            exif: None,
                            source_metadata,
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
                        }
                    })
                    .collect();

    let cps = if doc.control_points.is_empty() {
        None
    } else {
        Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: doc
                    .control_points
                    .iter()
                    .enumerate()
                    .map(|(idx, cp)| aurastitch_core::control_points::ControlPoint {
                        id: Some(format!("cp{idx}")),
                        image_i: cp.image_i,
                        image_j: cp.image_j,
                        point_i: [cp.x_i, cp.y_i],
                        point_j: [cp.x_j, cp.y_j],
                        enabled: Some(true),
                        weight: None,
                    })
                    .collect(),
            },
        ))
    };

    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images,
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
        control_points: cps,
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
        editor: aurastitch_core::panorama::EditorState {
            output_width: w,
            output_height: h,
            projection: proj_kind,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    project.save_json(&out)?;
    tracing::info!("wrote {}", out.display());
    Ok(())
}

pub(crate) fn cmd_import_pt_gui_poses(cmd: Command) -> anyhow::Result<()> {
    let Command::ImportPtGuiPoses {
        ptgui_project,
        project,
        out,
        ptgui_output,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    use aurastitch_project::ptgui_pose_bridge::{
        apply_ptgui_poses, convert_ptgui_geometry, plan_editor_geometry, read_ptgui_project_facts,
    };

    let pts_bytes = std::fs::read(&ptgui_project)?;
    let pts_text = String::from_utf8(pts_bytes)
        .map_err(|e| anyhow::anyhow!("{} is not UTF-8: {e}", ptgui_project.display()))?;
    let doc =
        aurastitch_core::interop::pts_json::PtsDocument::from_str(&pts_text).map_err(|e| {
            anyhow::anyhow!(
                "{} is not a readable .pts document: {e}",
                ptgui_project.display()
            )
        })?;
    let facts = read_ptgui_project_facts(&doc)?;
    let conversion = convert_ptgui_geometry(&facts)?;

    let mut loaded = load_project_for_cli(&project)?;
    let project_dir = project
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    // Output geometry: PTGui's raster (the calibration flow) or,
    // without it, a same-scale crop box derived from the .pts
    // FOVs at the project's current canvas scale.
    let (raster_w, raster_h) = match ptgui_output.as_ref() {
        Some(path) => {
            let img =
                image::open(path).map_err(|e| anyhow::anyhow!("open {}: {e}", path.display()))?;
            (img.width(), img.height())
        }
        None => {
            let (w, _h) = loaded.editor.output_size();
            let f = f64::from(w) / std::f64::consts::TAU;
            let hw = facts.panorama.hfov_deg.to_radians();
            (
                ((hw * f).round() as u32).max(2),
                ((2.0 * f * (facts.panorama.vfov_deg.to_radians() / 2.0).tan()).round() as u32)
                    .max(2),
            )
        }
    };
    let editor_plan = plan_editor_geometry(&facts, raster_w, raster_h)?;

    let report = apply_ptgui_poses(&mut loaded, &project_dir, &facts, &conversion, &editor_plan)?;

    let dest = out.clone().unwrap_or_else(|| project.clone());
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    loaded.save_json(&dest)?;
    println!(
        "bridged {} PTGui poses into {} ({} control points, focal {:.2}px, \
                     self-check residual {:.2}px, editor {}x{} crop {}x{}+{}+{} {:?})",
        report.image_count,
        dest.display(),
        report.control_point_count,
        report.focal_length_px,
        report.mean_control_point_residual_px,
        report.editor.canvas_width,
        report.editor.canvas_height,
        report.editor.crop.width,
        report.editor.crop.height,
        report.editor.crop.x,
        report.editor.crop.y,
        report.editor.projection,
    );
    for note in &report.lens_notes {
        println!("note: {note}");
    }
    if report.skipped_control_points > 0 {
        println!(
            "note: {} control points skipped (unverified types/indices)",
            report.skipped_control_points
        );
    }
    Ok(())
}

pub(crate) fn cmd_export_layers(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        ..
    } = g;
    let Command::ExportLayers {
        project,
        out_dir,
        downscale,
        format,
        layers_mode,
        include_masks,
        include_seam,
        blend_planes,
        compression,
        bigtiff,
        layered_psd,
        psd_blended,
        cache_dir,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    let layered_psd = match layered_psd.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => None,
        "psd" => Some(aurastitch_core::export::formats::psd::PsdVersion::Psd),
        "psb" => Some(aurastitch_core::export::formats::psd::PsdVersion::Psb),
        other => anyhow::bail!("--layered-psd must be off, psd or psb (got '{other}')"),
    };
    let proj = load_project_for_cli(&project)?;
    let project_dir = project.parent().unwrap_or_else(|| Path::new("."));
    let cache_dir = cache_dir.unwrap_or_else(|| {
        project
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch-cache")
    });
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(gpu_on);
    pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes_global);
    let artifacts = pipeline.compute_final_artifacts(
        &project,
        &proj,
        aurastitch_core::ba_backend::BaBackend::InProcess,
    )?;

    // Optional blend planes: rendered once, emitted into both destinations
    // (mirrors the desktop create flow): standalone
    // `<project-stem>_exposure_<n>.tif` files in `out_dir` plus the bundle's named
    // "Exposure N" layers. The DNG gate and the single-blend-plane rule
    // for patches reuse the same shared pipeline helpers desktop jobs.rs gates
    // with (the renderer re-enforces both).
    let mut rendered_blend_planes: Vec<roundtrip::layers_export::BlendPlaneLayerInput> = Vec::new();
    if blend_planes {
        if downscale != 1 {
            anyhow::bail!(
                "--blend-planes requires --downscale 1: planes are rendered at the \
                             full export canvas and cannot be downscaled independently of the \
                             image layers"
            );
        }
        if proj.output.format.eq_ignore_ascii_case("dng") {
            anyhow::bail!(
                "blend planes output is not available for DNG output; \
                             use a TIFF-family output format instead"
            );
        }
        aurastitch_pipeline::blend_planes::validate_patches_single_plane_precondition(&proj)?;
        let planes = aurastitch_pipeline::blend_planes::render_blend_planes(&artifacts)?;
        let stem = project
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("panorama")
            .to_string();
        let plane_paths = aurastitch_pipeline::blend_planes::write_rendered_blend_planes(
            &out_dir.join(format!("{stem}.tif")),
            &planes,
        )?;
        tracing::info!(
            "wrote {} blend plane(s) into {}",
            plane_paths.len(),
            out_dir.display()
        );
        rendered_blend_planes = planes
            .groups
            .iter()
            .zip(&planes.planes)
            .enumerate()
            .map(
                |(plane_index, (group, rgba))| roundtrip::layers_export::BlendPlaneLayerInput {
                    plane_index: plane_index as u32,
                    hdr: false,
                    source_image_ids: group
                        .iter()
                        .filter_map(|&i| artifacts.project.images.get(i).map(|im| im.id))
                        .collect(),
                    rgba: rgba.clone(),
                },
            )
            .collect();
    }

    // Optional blended panorama as the layered document's top layer
    // ("blended panorama and individual layers"): the regular final
    // render at the full export canvas.
    let blended = if psd_blended {
        if layered_psd.is_none() {
            anyhow::bail!("--psd-blended needs --layered-psd psd|psb");
        }
        if downscale != 1 {
            anyhow::bail!("--psd-blended requires --downscale 1");
        }
        let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
        pipeline.render_final_to_output(
            &project,
            &proj,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut out,
        )?;
        Some(out.into_image_rgba8()?)
    } else {
        None
    };

    let tiff_opts = aurastitch_core::export::options::TiffOptions {
        bigtiff: match bigtiff.as_str() {
            "on" => aurastitch_core::export::options::BigTiffMode::On,
            "off" => aurastitch_core::export::options::BigTiffMode::Off,
            _ => aurastitch_core::export::options::BigTiffMode::Auto,
        },
        compression: match compression.as_str() {
            "zip" | "deflate" => aurastitch_core::export::options::TiffCompression::Deflate,
            "lzw" => aurastitch_core::export::options::TiffCompression::Lzw,
            "jxl" => aurastitch_core::export::options::TiffCompression::JpegXl,
            _ => aurastitch_core::export::options::TiffCompression::None,
        },
        hdr_sample_format: aurastitch_core::export::options::HdrSampleFormat::Float32,
        dng_f16_baseline_exposure_shift: None,
    };
    roundtrip::layers_export::write_layers_export(
        &roundtrip::layers_export::LayersExportInputs {
            project: &artifacts.project,
            rendered_images: &artifacts.images,
            cameras: &artifacts.cameras,
            masks: &artifacts.masks,
            gains: &artifacts.exposure.gains,
            vignetting: artifacts.vignetting.as_ref(),
            localwarp: artifacts.localwarp.as_ref(),
            seam: artifacts.seam.as_ref(),
            // Plane-less by default (byte-identical); --blend-planes
            // renders the planes once above and feeds both the
            // standalone `_exposure_<n>.tif` emission (F2a naming,
            // keyed on the project stem) and these named bundle
            // layers, mirroring the desktop create flow's
            // render-once reuse.
            blend_planes: &rendered_blend_planes,
            blended: blended.as_ref(),
            project_dir,
            out_dir: &out_dir,
        },
        &roundtrip::layers_export::LayersExportOptions {
            format: if format == "png" {
                roundtrip::layers_export::LayersExportFileFormat::Png
            } else {
                roundtrip::layers_export::LayersExportFileFormat::Tiff16
            },
            mode: if layers_mode == "rgba" {
                roundtrip::layers_export::LayersExportMode::Rgba
            } else {
                roundtrip::layers_export::LayersExportMode::RgbAlpha
            },
            downscale,
            include_masks,
            include_seam,
            tiff: tiff_opts,
            layered_psd,
        },
    )?;

    tracing::info!("wrote layers to {}", out_dir.display());
    Ok(())
}

pub(crate) fn cmd_layers_reimport(cmd: Command) -> anyhow::Result<()> {
    let Command::LayersReimport {
        project,
        layers_dir,
        no_backup,
        dry_run,
        apply_editor,
        ingest_layers,
        ingest_masks,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    if !dry_run && !no_backup {
        let stem = project
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("project");
        let ts = time::OffsetDateTime::now_utc().unix_timestamp();
        let backup = project
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join(format!("{stem}.layers-backup.{ts}.json"));
        std::fs::copy(&project, &backup)
            .with_context(|| format!("backup {} -> {}", project.display(), backup.display()))?;
        tracing::info!("wrote backup to {}", backup.display());
    }

    let opts = roundtrip::layers_roundtrip::ReimportOptions {
        dry_run,
        apply_editor,
        ingest_layers,
        ingest_masks,
    };
    let report = roundtrip::layers_roundtrip::reimport_layers_export(&project, &layers_dir, &opts)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

pub(crate) fn cmd_handoff_reimport(cmd: Command) -> anyhow::Result<()> {
    let Command::HandoffReimport {
        project,
        manifest,
        edited,
        no_backup,
        dry_run,
        apply_editor,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    if !dry_run && !no_backup {
        let stem = project
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("project");
        let ts = time::OffsetDateTime::now_utc().unix_timestamp();
        let backup = project
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join(format!("{stem}.handoff-backup.{ts}.json"));
        std::fs::copy(&project, &backup)
            .with_context(|| format!("backup {} -> {}", project.display(), backup.display()))?;
        tracing::info!("wrote backup to {}", backup.display());
    }

    let opts = roundtrip::handoff_roundtrip::ReimportOptions {
        dry_run,
        apply_editor,
    };
    let report = roundtrip::handoff_roundtrip::reimport_handoff_edit(
        &project,
        &manifest,
        edited.as_deref(),
        &opts,
    )?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

pub(crate) fn cmd_layers_open(cmd: Command) -> anyhow::Result<()> {
    let Command::LayersOpen {
        path,
        editor,
        editor_args,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    let mut cmd = if let Some(e) = editor {
        let mut c = std::process::Command::new(e);
        c.args(&editor_args);
        c
    } else {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
        }
        #[cfg(target_os = "windows")]
        {
            let mut c = std::process::Command::new("cmd");
            // Empty title argument: `start` treats the first
            // quoted argument as the window title (see the
            // matching comment at the external-tools launch site).
            c.arg("/C").arg("start").arg("");
            c
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::process::Command::new("xdg-open")
        }
    };
    cmd.arg(&path);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("launch external editor for {}", path.display()))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub(crate) fn cmd_qtvr_convert(cmd: Command) -> anyhow::Result<()> {
    let Command::QtvrConvert {
        input,
        out_dir,
        mode,
        cubemap_face_size,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    if mode != "equirect" && mode != "cubemap" && mode != "both" {
        return Err(ExitCodeError::new(2, "--mode must be equirect|cubemap|both").into());
    }
    std::fs::create_dir_all(&out_dir)?;

    let extracted = aurastitch_core::export::qtvr::extract_legacy_qtvr_first_jpeg(&input)
        .map_err(|e| ExitCodeError::new(12, format!("qtvr-convert failed: {e:#}")))?;

    aurastitch_core::export::vr360::validate_equirect_image_dimensions(
        extracted.width,
        extracted.height,
    )
    .map_err(|e| ExitCodeError::new(12, format!("qtvr-convert unsupported input: {e}")))?;

    if mode == "equirect" || mode == "both" {
        let out = out_dir.join("equirect.jpg");
        std::fs::write(&out, &extracted.jpeg_bytes)
            .with_context(|| format!("write {}", out.display()))?;
    }
    if mode == "cubemap" || mode == "both" {
        let face_size = cubemap_face_size.max(1);
        let dyn_img = image::load_from_memory(&extracted.jpeg_bytes)
            .map_err(|e| ExitCodeError::new(12, format!("qtvr-convert decode failed: {e}")))?;
        let faces =
            aurastitch_core::export::vr360::equirect_to_cubemap_faces_rgba8(&dyn_img, face_size)
                .map_err(|e| ExitCodeError::new(12, format!("qtvr-convert failed: {e:#}")))?;
        for (name, img) in faces {
            let p = out_dir.join(format!("cubemap_{name}.png"));
            img.save(&p)
                .map_err(|e| ExitCodeError::new(12, format!("qtvr-convert save failed: {e}")))?;
        }
    }
    tracing::info!("wrote converted outputs to {}", out_dir.display());
    Ok(())
}

pub(crate) fn cmd_export_bottom_face(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        ..
    } = g;
    let Command::ExportBottomFace {
        project,
        output,
        size,
        cache_dir,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    use aurastitch_core::three60::*;
    let proj = load_project_for_cli(&project)?;
    let cache_dir = cache_dir.unwrap_or_else(|| {
        project
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch-cache")
    });
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(gpu_on);
    pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes_global);
    let mut mem = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_metrics, _cameras, _exposure, _seam, _stats, _run_report) = pipeline
        .render_final_to_output(
            &project,
            &proj,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut mem,
        )?;
    let rgba = mem.into_image_rgba8().map_err(|e| anyhow::anyhow!("{e}"))?;
    let dyn_img = image::DynamicImage::ImageRgba8(rgba);

    tracing::info!("Extracting bottom cube face (size {})...", size);
    let bottom = extract_cube_face(&dyn_img, CubeFace::Down, size);
    bottom.save(&output)?;
    tracing::info!("Saved bottom face to {}", output.display());
    Ok(())
}
