//! Lens profile, camera database and lens database commands.

use super::*;

pub(crate) fn cmd_lens_profile(cmd: Command) -> anyhow::Result<()> {
    let Command::LensProfile { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        LensProfileCommand::List { project } => {
            let proj = load_project_for_cli(&project)?;
            let mut bound_by_profile: std::collections::BTreeMap<&str, Vec<&str>> =
                std::collections::BTreeMap::new();
            for (gid, b) in &proj.lens_profile_bindings {
                bound_by_profile
                    .entry(b.profile_id.as_str())
                    .or_default()
                    .push(gid.as_str());
            }
            let mut out = Vec::new();
            for p in &proj.lens_profiles {
                let hash = p.payload_hash().unwrap_or_else(|_| "".to_string());
                out.push(serde_json::json!({
                            "id": p.id,
                            "name": p.name,
                            "kind": format!("{:?}", p.kind),
                            "has_vignetting": p.vignetting.is_some(),
                            "has_chromatic_aberration": p.chromatic_aberration.is_some(),
                            "payload_hash": hash,
                            "bound_lens_groups": bound_by_profile.get(p.id.as_str()).cloned().unwrap_or_default(),
                        }));
            }
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        LensProfileCommand::CreateFromLensGroup {
            project,
            lens_group_id,
            name,
            id,
            out,
        } => {
            let mut proj = load_project_for_cli(&project)?;
            let g = proj
                .lens_groups
                .iter()
                .find(|g| g.id == lens_group_id)
                .ok_or_else(|| anyhow::anyhow!("lens group not found: {lens_group_id}"))?;
            let pid = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let profile = aurastitch_project::lens_profiles::make_profile_from_lens_group(
                g,
                pid.clone(),
                name,
            );
            proj.add_lens_profile(profile)?;
            let out_path = out.unwrap_or_else(|| project.clone());
            proj.save_json(&out_path)?;
            let resp = serde_json::json!({
                "profile_id": pid,
                "project_out": out_path,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensProfileCommand::Apply {
            project,
            lens_group_id,
            profile_id,
            lock,
            intrinsics,
            locks_priors,
            photometric,
            out,
        } => {
            let mut proj = load_project_for_cli(&project)?;
            let opts = aurastitch_project::lens_profiles::ApplyLensProfileOptions {
                apply_intrinsics: intrinsics,
                apply_locks_and_priors: locks_priors,
                apply_photometric: photometric,
            };
            proj.apply_lens_profile_to_group(&lens_group_id, &profile_id, lock, opts)?;
            let out_path = out.unwrap_or_else(|| project.clone());
            proj.save_json(&out_path)?;
            let binding = proj.lens_profile_bindings.get(&lens_group_id).cloned();
            let resp = serde_json::json!({
                "lens_group_id": lens_group_id,
                "profile_id": profile_id,
                "locked": lock,
                "binding": binding,
                "project_out": out_path,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensProfileCommand::ImportOpenCv {
            project,
            input,
            name,
            id,
            out,
        } => {
            let mut proj = load_project_for_cli(&project)?;
            let bytes =
                std::fs::read(&input).with_context(|| format!("read {}", input.display()))?;
            let pid = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let profile = aurastitch_project::lens_profiles::import_profile_from_opencv_json(
                &bytes,
                pid.clone(),
                name,
                Some(input.clone()),
            )?;
            proj.add_lens_profile(profile)?;
            let out_path = out.unwrap_or_else(|| project.clone());
            proj.save_json(&out_path)?;
            let resp = serde_json::json!({
                "profile_id": pid,
                "project_out": out_path,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }

        LensProfileCommand::ImportAura {
            project,
            input,
            name,
            id,
            out,
        } => {
            let mut proj = load_project_for_cli(&project)?;
            let mut profile =
                aurastitch_project::lens_profiles::load_exchange_profile_json(&input)?;

            if let Some(id) = id {
                profile.id = id;
            }
            if let Some(name) = name {
                profile.name = name;
            }
            let pid = profile.id.clone();
            // Avoid embedding local machine paths inside projects by default.
            profile.source =
                aurastitch_project::lens_profiles::LensProfileSourceV1::AuraExchange { path: None };
            profile.validate_basic()?;

            proj.add_lens_profile(profile)?;
            let out_path = out.unwrap_or_else(|| project.clone());
            proj.save_json(&out_path)?;

            let resp = serde_json::json!({
                "profile_id": pid,
                "project_out": out_path,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensProfileCommand::Export {
            project,
            profile_id,
            format,
            out,
        } => {
            let proj = load_project_for_cli(&project)?;
            let p = proj
                .lens_profiles
                .iter()
                .find(|p| p.id == profile_id)
                .ok_or_else(|| anyhow::anyhow!("lens profile not found: {profile_id}"))?;
            match format.to_lowercase().as_str() {
                "aura" => {
                    aurastitch_project::lens_profiles::save_exchange_profile_json(p, &out)?;
                }
                "opencv" => {
                    let bytes =
                        aurastitch_project::lens_profiles::export_profile_to_opencv_json(p)?;
                    if let Some(parent) = out.parent() {
                        std::fs::create_dir_all(parent)
                            .with_context(|| format!("create {}", parent.display()))?;
                    }
                    std::fs::write(&out, bytes)
                        .with_context(|| format!("write {}", out.display()))?;
                }
                other => anyhow::bail!(
                    "unsupported lens-profile export format {other} (expected aura|opencv)"
                ),
            }
            let resp = serde_json::json!({
                "format": format,
                "out": out,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensProfileCommand::Remove {
            project,
            profile_id,
            out,
        } => {
            let mut proj = load_project_for_cli(&project)?;
            let removed = proj.remove_lens_profile(&profile_id);
            let out_path = out.unwrap_or_else(|| project.clone());
            proj.save_json(&out_path)?;
            let resp = serde_json::json!({
                "removed": removed,
                "profile_id": profile_id,
                "project_out": out_path,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
    }
}

pub(crate) fn cmd_camera_db(cmd: Command) -> anyhow::Result<()> {
    let Command::CameraDb { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        CameraDbCommand::Path => {
            println!("{}", global_camera_sensor_db_path()?.display());
            Ok(())
        }
        CameraDbCommand::Show => {
            let path = global_camera_sensor_db_path()?;
            let db = load_global_camera_sensor_db()?;
            let resp = serde_json::json!({
                "path": path,
                "db": db,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        CameraDbCommand::ExportSeed { out } => {
            let db = aurastitch_project::seed_camera_sensor_db();
            db.save_json(&out)?;
            let resp = serde_json::json!({
                "path": out,
                "entries": db.entries.len(),
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        CameraDbCommand::Replace { input } => {
            let db = aurastitch_project::CameraSensorDbV1::load_json(&input)?;
            let path = global_camera_sensor_db_path()?;
            db.save_json(&path)?;
            let resp = serde_json::json!({
                "path": path,
                "entries": db.entries.len(),
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        CameraDbCommand::ApplyProject {
            project,
            out,
            image_id,
            allow_model_only_fallback,
        } => {
            let mut proj = load_project_for_cli(&project)?;
            let db = load_global_camera_sensor_db()?;
            let selected = if image_id.is_empty() {
                None
            } else {
                Some(image_id.as_slice())
            };
            aurastitch_project::resolve_project_camera_metadata(
                &mut proj,
                &db,
                selected,
                if allow_model_only_fallback {
                    aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Allow
                } else {
                    aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny
                },
            )?;
            aurastitch_project::refresh_project_metadata_placement(&mut proj, selected, true);
            let out_path = out.unwrap_or_else(|| project.clone());
            proj.save_json(&out_path)?;
            let resp = serde_json::json!({
                "project_out": out_path,
                "image_ids": image_id,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        CameraDbCommand::List { source } => {
            let filter = db_source_filter(&source)?;
            let user_db = load_global_camera_sensor_db()?;
            let facts = aurastitch_project::factory_db::factory_camera_facts();
            let merged = aurastitch_project::factory_db::merged_camera_db(&user_db);
            let entries: Vec<serde_json::Value> = merged
                        .entries
                        .iter()
                        .filter_map(|entry| {
                            let origin =
                                if aurastitch_project::factory_db::is_factory_provenance(
                                    entry.provenance.as_deref(),
                                ) {
                                    "factory"
                                } else {
                                    "user"
                                };
                            if filter != "all" && filter != origin {
                                return None;
                            }
                            Some(serde_json::json!({
                                "stable_id": entry.stable_id,
                                "make": entry.make,
                                "model": entry.model,
                                "sensor_width_mm": entry.sensor_width_mm,
                                "sensor_height_mm": entry.sensor_height_mm,
                                "origin": origin,
                                "source": facts.get(&entry.stable_id).map(|f| f.source.clone()),
                                "lens_type": facts.get(&entry.stable_id).and_then(|f| f.lens_type.clone()),
                                "sensor_format": facts.get(&entry.stable_id).and_then(|f| f.sensor_format.clone()),
                            }))
                        })
                        .collect();
            let resp = serde_json::json!({
                "global_db_path": global_camera_sensor_db_path()?,
                "origin_filter": filter,
                "user_entries": user_db.entries.len(),
                "entries": entries,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
    }
}

pub(crate) fn cmd_lens_db(cmd: Command) -> anyhow::Result<()> {
    let Command::LensDb { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        LensDbCommand::Path => {
            println!("{}", global_lens_db_path()?.display());
            Ok(())
        }
        LensDbCommand::Show => {
            let path = global_lens_db_path()?;
            let db = load_global_lens_db()?;
            let resp = serde_json::json!({
                "path": path,
                "db": db,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensDbCommand::Replace { input } => {
            let db = aurastitch_project::LensDatabaseV1::load_json(&input)?;
            let path = global_lens_db_path()?;
            db.save_json(&path)?;
            let resp = serde_json::json!({
                "path": path,
                "entries": db.entries.len(),
                "backups": db.backups.len(),
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensDbCommand::AutoMatch {
            project,
            lens_group_id,
        } => {
            let proj = load_project_for_cli(&project)?;
            let db = load_global_lens_db()?;
            let outcome = proj.auto_match_lens_group_from_db(&lens_group_id, &db)?;
            let resp = serde_json::json!({
                "project": project,
                "lens_group_id": lens_group_id,
                "mixed_queries": proj.lens_db_group_has_mixed_queries(&lens_group_id)?,
                "query_count": proj.lens_db_query_count_for_group(&lens_group_id)?,
                "outcome": outcome,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensDbCommand::ApplyAutoMatch {
            project,
            lens_group_id,
            out,
        } => {
            let mut proj = load_project_for_cli(&project)?;
            let db = load_global_lens_db()?;
            let outcome = proj.auto_match_lens_group_from_db(&lens_group_id, &db)?;
            match &outcome {
                aurastitch_project::LensDbAutoMatchOutcomeV1::Matched(resolved) => {
                    let project_dir = std::path::Path::new(&project)
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_default();
                    let target_size = aurastitch_project::lens_db::probe_group_image_size(
                        &project_dir,
                        &proj,
                        &lens_group_id,
                    );
                    proj.apply_lens_db_match_to_group(&lens_group_id, &db, resolved, target_size)?;
                }
                _ => {
                    proj.record_lens_db_no_match_for_group(&lens_group_id, &outcome)?;
                }
            }
            let out_path = out.unwrap_or_else(|| project.clone());
            proj.save_json(&out_path)?;
            let resp = serde_json::json!({
                "project_out": out_path,
                "lens_group_id": lens_group_id,
                "outcome": outcome,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensDbCommand::SaveFromGroup {
            project,
            lens_group_id,
            entry_stable_id,
            display_name,
            camera_make,
            camera_model,
            lens_model,
            lens_alias,
            variant_stable_id,
            replace,
            focal_length_mm,
            focal_length_tolerance_mm,
            orientation,
            focus_distance_m,
            focus_distance_tolerance_m,
            sample_count,
            mean_reprojection_error_px,
            confidence_score,
            recommendation,
            confirm,
        } => {
            let proj = load_project_for_cli(&project)?;
            let mut db = load_global_lens_db()?;
            let group = proj
                .lens_groups
                .iter()
                .find(|group| group.id == lens_group_id)
                .ok_or_else(|| anyhow::anyhow!("lens group not found: {lens_group_id}"))?;
            let target = if replace {
                aurastitch_project::lens_db::LensDbSaveTargetV1::ReplaceVariant {
                    entry_stable_id: entry_stable_id.clone(),
                    variant_stable_id: variant_stable_id.clone(),
                }
            } else if db.entry_by_id(&entry_stable_id).is_some() {
                aurastitch_project::lens_db::LensDbSaveTargetV1::CreateVariant {
                    entry_stable_id: entry_stable_id.clone(),
                    variant_stable_id: variant_stable_id.clone(),
                }
            } else {
                let inferred_query = proj
                    .lens_db_query_for_group(&lens_group_id)?
                    .unwrap_or_default();
                aurastitch_project::lens_db::LensDbSaveTargetV1::CreateEntry {
                    entry_stable_id: entry_stable_id.clone(),
                    display_name: display_name.clone().unwrap_or_else(|| {
                        format!(
                            "{} / {}",
                            inferred_query
                                .camera_model
                                .clone()
                                .unwrap_or_else(|| "Unknown camera".to_string()),
                            inferred_query
                                .lens_model
                                .clone()
                                .unwrap_or_else(|| lens_group_id.clone())
                        )
                    }),
                    camera_make: camera_make.or(inferred_query.camera_make.clone()),
                    camera_model: camera_model
                        .or(inferred_query.camera_model.clone())
                        .unwrap_or_else(|| "Unknown Camera".to_string()),
                    lens_model: lens_model
                        .or(inferred_query.lens_model.clone())
                        .unwrap_or_else(|| lens_group_id.clone()),
                    lens_aliases: lens_alias,
                    variant_stable_id: variant_stable_id.clone(),
                }
            };
            let preview = db.prepare_save_from_lens_group(
                group,
                target,
                aurastitch_project::lens_db::LensDbVariantKeyV1 {
                    focal_length_mm,
                    focal_length_tolerance_mm,
                    orientation,
                    focus_distance_m,
                    focus_distance_tolerance_m,
                },
                aurastitch_project::lens_db::LensDbQualityMetricsV1 {
                    sample_count: sample_count.unwrap_or(0),
                    mean_reprojection_error_px,
                    confidence_score,
                    recommendation,
                },
                &proj.lens_db_compatibility_corpus(
                    project
                        .file_stem()
                        .and_then(|value| value.to_str())
                        .unwrap_or("project"),
                ),
                aurastitch_project::lens_db::probe_group_image_size(
                    project
                        .parent()
                        .unwrap_or_else(|| std::path::Path::new(".")),
                    &proj,
                    &lens_group_id,
                ),
            )?;
            if confirm {
                db.commit_save_preview(&preview, true)?;
                db.save_json(&global_lens_db_path()?)?;
            }
            let resp = serde_json::json!({
                "confirmed": confirm,
                "global_db_path": global_lens_db_path()?,
                "preview": preview,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensDbCommand::RestoreBackup { backup_id } => {
            let mut db = load_global_lens_db()?;
            db.restore_backup(&backup_id)?;
            let path = global_lens_db_path()?;
            db.save_json(&path)?;
            let resp = serde_json::json!({
                "path": path,
                "backup_id": backup_id,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensDbCommand::List { source } => {
            let filter = db_source_filter(&source)?;
            let user_db = load_global_lens_db()?;
            let facts = aurastitch_project::factory_db::factory_lens_facts();
            let merged = aurastitch_project::factory_db::merged_lens_db(&user_db);
            let entries: Vec<serde_json::Value> = merged
                        .entries
                        .iter()
                        .filter_map(|entry| {
                            let origin =
                                if aurastitch_project::factory_db::is_factory_provenance(
                                    entry.provenance.as_deref(),
                                ) {
                                    "factory"
                                } else {
                                    "user"
                                };
                            if filter != "all" && filter != origin {
                                return None;
                            }
                            Some(serde_json::json!({
                                "stable_id": entry.stable_id,
                                "display_name": entry.display_name,
                                "camera_make": entry.camera_make,
                                "camera_model": entry.camera_model,
                                "camera_model_any": entry.camera_model_any,
                                "lens_model": entry.lens_model,
                                "variant_count": entry.variants.len(),
                                "origin": origin,
                                "source": facts.get(&entry.stable_id).map(|f| f.source.clone()),
                                "variants": entry.variants.iter().map(|variant| {
                                    let facts = facts.get(&entry.stable_id).and_then(|f| {
                                        f.variants
                                            .iter()
                                            .find(|vf| vf.stable_id == variant.stable_id)
                                    });
                                    serde_json::json!({
                                        "stable_id": variant.stable_id,
                                        "focal_length_mm": variant.key.focal_length_mm,
                                        "lens_type": facts.and_then(|vf| vf.lens_type.clone()),
                                        "fov_deg": facts.and_then(|vf| vf.fov_deg),
                                        "image_circle_diameter_mm": facts.and_then(|vf| vf.image_circle_diameter_mm),
                                        "sensor_format": facts.and_then(|vf| vf.sensor_format.clone()),
                                    })
                                }).collect::<Vec<_>>(),
                            }))
                        })
                        .collect();
            let resp = serde_json::json!({
                "global_db_path": global_lens_db_path()?,
                "origin_filter": filter,
                "user_entries": user_db.entries.len(),
                "entries": entries,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        LensDbCommand::ImportPtGui { input, confirm } => {
            let bytes =
                std::fs::read(&input).with_context(|| format!("read {}", input.display()))?;
            let report = aurastitch_project::ptgui_lens_db::import_ptgui_lens_db(&bytes)?;
            let mut db = load_global_lens_db()?;
            let mut appended: Vec<String> = Vec::new();
            let mut already_present: Vec<String> = Vec::new();
            for entry in report.entries {
                if db.entry_by_id(&entry.stable_id).is_some() {
                    already_present.push(entry.stable_id);
                } else {
                    appended.push(entry.stable_id.clone());
                    db.entries.push(entry);
                }
            }
            let mut camera_db = load_global_camera_sensor_db()?;
            let mut sensors_appended: Vec<String> = Vec::new();
            let mut sensors_already_present: Vec<String> = Vec::new();
            for sensor in report.sensor_size_entries {
                if camera_db
                    .entries
                    .iter()
                    .any(|e| e.stable_id == sensor.stable_id)
                {
                    sensors_already_present.push(sensor.stable_id);
                } else {
                    sensors_appended.push(sensor.stable_id.clone());
                    camera_db.entries.push(sensor);
                }
            }
            if confirm {
                db.save_json(&global_lens_db_path()?)?;
                camera_db.save_json(&global_camera_sensor_db_path()?)?;
            }
            let resp = serde_json::json!({
                "confirmed": confirm,
                "global_db_path": global_lens_db_path()?,
                "imported": appended.len() + already_present.len(),
                "appended": appended,
                "already_present": already_present,
                "skipped": report.skipped.iter().map(|s| serde_json::json!({
                    "lens_name": s.lens_name,
                    "reason": s.reason,
                })).collect::<Vec<_>>(),
                "distortion_dropped": report.distortion_dropped,
                "geometry_notes": report.geometry_notes,
                "sensor_sizes_seen": report.sensor_sizes_seen,
                "sensor_sizes_appended": sensors_appended,
                "sensor_sizes_already_present": sensors_already_present,
                "sensor_sizes_skipped": report.sensor_sizes_skipped.iter()
                    .map(|s| serde_json::json!({
                        "make": s.make,
                        "model": s.model,
                        "reason": s.reason,
                    })).collect::<Vec<_>>(),
                "camera_db_path": global_camera_sensor_db_path()?,
                "source_software": report.source_software,
                "source_fileversion": report.source_fileversion,
            });
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
    }
}
