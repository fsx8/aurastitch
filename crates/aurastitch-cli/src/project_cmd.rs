//! Project-level commands: templates, recipes, review, cleanup, cache and
//! config maintenance.

use super::*;

pub(crate) fn cmd_cache(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts { metrics_on, .. } = g;
    let Command::Cache { command, cache_dir } = cmd else {
        unreachable!("dispatched by real_main")
    };
    let cache_dir = cache_dir.unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
    let store = aurastitch_cache::CacheStore::new(cache_dir.clone());
    match command {
        CacheCommand::Stats => {
            let total = store.total_bytes()?;
            let by_ns = store.usage_by_namespace().unwrap_or_default();
            let out = serde_json::json!({
                "cache_dir": cache_dir,
                "total_bytes": total,
                "bytes_by_namespace": by_ns,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        CacheCommand::Check { fix } => {
            let report = store.integrity_check(fix)?;
            let out = serde_json::json!({
                "cache_dir": cache_dir,
                "fix": fix,
                "report": report,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        CacheCommand::Prune { max_mb } => {
            let (removed, scratch) =
                store.prune_with_scratch(max_mb.saturating_mul(1024 * 1024))?;
            let out = serde_json::json!({
                "cache_dir": cache_dir,
                "removed_bytes": removed,
                "scratch_swept_files": scratch.removed_files,
                "scratch_swept_bytes": scratch.removed_bytes,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        CacheCommand::Repair { project } => {
            let report = store.integrity_check(true)?;
            let p = aurastitch_project::AuraProjectV1::load_json(&project)?;
            let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
            // Best-effort recompute: preview path covers observations/BA/exposure/seam/preview.
            pipeline.set_metrics_enabled(metrics_on);
            let _ = pipeline.stitch_preview(
                &project,
                &p,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )?;
            let out = serde_json::json!({
                "cache_dir": cache_dir,
                "recomputed": true,
                "purged": report.corrupt.len(),
                "report": report,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
    }
}

pub(crate) fn cmd_config(cmd: Command) -> anyhow::Result<()> {
    let Command::Config { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        ConfigCommand::Show { json } => {
            let user_config_dir = aurastitch_project::default_user_config_dir()?;
            let global_config_dir = aurastitch_project::global_config_dir();
            let managed = aurastitch_project::load_managed_defaults();

            let out = serde_json::json!({
                "env": {
                    "AURASTITCH_CONFIG_DIR": std::env::var("AURASTITCH_CONFIG_DIR").ok(),
                    "AURASTITCH_GLOBAL_CONFIG_DIR": std::env::var(aurastitch_project::ENV_GLOBAL_CONFIG_DIR).ok(),
                },
                "user_config_dir": user_config_dir,
                "global_config_dir": global_config_dir,
                "managed_defaults": {
                    "search_paths": managed.search_paths,
                    "used_path": managed.used_path,
                    "warnings": managed.warnings,
                }
            });

            if json {
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                println!("user_config_dir: {}", user_config_dir.display());
                if let Some(d) = global_config_dir.as_ref() {
                    println!("global_config_dir: {}", d.display());
                } else {
                    println!("global_config_dir: (none)");
                }
                if let Some(p) = managed.used_path.as_ref() {
                    println!("managed_defaults: {}", p.display());
                } else {
                    println!("managed_defaults: (none)");
                }
                if !managed.warnings.is_empty() {
                    println!("warnings:");
                    for w in &managed.warnings {
                        println!("- {w}");
                    }
                }
            }
            Ok(())
        }
    }
}

pub(crate) fn cmd_template(cmd: Command) -> anyhow::Result<()> {
    let Command::Template { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        TemplateCommand::New {
            out,
            name,
            from_project,
            app_version_min,
        } => {
            let settings = if let Some(p) = from_project {
                let proj = aurastitch_project::AuraProjectV1::load_json(&p)?;
                aurastitch_project::TemplateSettingsV1 {
                    stitch_mode: proj.stitch_mode,
                    planar: proj.planar.clone(),
                    photometric: proj.photometric.clone(),
                    output: proj.output.clone(),
                    color_management: proj.color_management.clone(),
                    editor: proj.editor.clone(),
                    optimize: proj.optimize.clone(),
                    control_point_assistant: proj.control_point_assistant.clone(),
                    lens_groups: proj.lens_groups.clone(),
                    response_curves: proj.response_curves.clone(),
                    lens_group_response_curves: proj.lens_group_response_curves.clone(),
                    image_response_curves: proj.image_response_curves.clone(),
                    response_curve_behavior: Default::default(),
                    image_camera_overrides: proj
                        .images
                        .iter()
                        .filter_map(|image| {
                            image
                                .camera_metadata_override
                                .clone()
                                .map(|value| (image.id, value))
                        })
                        .collect(),
                    lens_group_camera_overrides: proj.lens_group_camera_overrides.clone(),
                    rig: proj
                        .rig
                        .as_ref()
                        .map(|r| aurastitch_project::RigTemplateV1 {
                            version: 1,
                            name: r.name.clone(),
                            slots: r
                                .slots
                                .iter()
                                .map(|s| aurastitch_project::RigTemplateSlotV1 {
                                    id: s.id.clone(),
                                    label: s.label.clone(),
                                    rotation_rig_from_cam: s.rotation_rig_from_cam,
                                    translation_rig: s.translation_rig,
                                    match_glob: None,
                                })
                                .collect(),
                            manifest_filename: "rig_manifest.json".to_string(),
                            allow_partial: false,
                        }),
                    stereo: proj.stereo.clone(),
                    sequence: proj.sequence.clone(),
                }
            } else {
                aurastitch_project::TemplateSettingsV1 {
                    stitch_mode: Default::default(),
                    planar: Default::default(),
                    photometric: aurastitch_project::PhotometricSettingsV1::default(),
                    output: aurastitch_project::OutputSettingsV1::default(),
                    color_management: aurastitch_project::ColorManagementSettingsV1::default(),
                    editor: aurastitch_core::panorama::EditorState::default(),
                    optimize: None,
                    control_point_assistant: Default::default(),
                    lens_groups: Vec::new(),
                    response_curves: Vec::new(),
                    lens_group_response_curves: std::collections::BTreeMap::new(),
                    image_response_curves: std::collections::BTreeMap::new(),
                    response_curve_behavior: Default::default(),
                    image_camera_overrides: std::collections::BTreeMap::new(),
                    lens_group_camera_overrides: std::collections::BTreeMap::new(),
                    rig: None,
                    stereo: None,
                    sequence: None,
                }
            };

            let created_at = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)?;
            let t = aurastitch_project::TemplateV1 {
                version: 1,
                app_version_min,
                name,
                description: None,
                created_at,
                settings,
            };
            t.save_json(&out)?;
            tracing::info!("wrote template to {}", out.display());
            Ok(())
        }
        TemplateCommand::Apply { template, project } => {
            let t = aurastitch_project::TemplateV1::load_json(&template)?;
            let mut p = aurastitch_project::AuraProjectV1::load_json(&project)?;
            t.settings.apply_to_project(&mut p);
            if let Some(rig_t) = t.settings.rig.as_ref() {
                p.rig = Some(build_rig_project_from_template_for_existing_project(
                    rig_t, &project, &p.images,
                )?);
            }
            aurastitch_project::resolve_project_camera_metadata(
                &mut p,
                &load_global_camera_sensor_db()?,
                None,
                aurastitch_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
            )?;
            p.save_json(&project)?;
            tracing::info!(
                "applied template {} to {}",
                template.display(),
                project.display()
            );
            Ok(())
        }

        TemplateCommand::LockAlignmentFromProject {
            template,
            project,
            out,
            cache_dir,
            ba_backend,
            enable,
        } => {
            let mut t = aurastitch_project::TemplateV1::load_json(&template)?;
            let p = aurastitch_project::AuraProjectV1::load_json(&project)?;

            let project_dir = project.parent().unwrap_or_else(|| Path::new("."));
            let cache_dir = cache_dir.unwrap_or_else(|| project_dir.join(".aurastitch-cache"));
            std::fs::create_dir_all(&cache_dir)?;

            let backend = parse_ba_backend(&ba_backend)?;
            let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
            pipeline.set_gpu_enabled(false);
            pipeline.set_metrics_enabled(false);

            let artifacts = pipeline.compute_alignment_artifacts(&project, &p, backend)?;

            let created_at = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_else(|_| "".to_string());

            let pairs = aurastitch_pipeline::sequence::connected_pairs_from_observations(
                &artifacts.obs_schema,
            );
            let cameras = artifacts
                .cameras
                .iter()
                .map(|c| aurastitch_project::SequenceCameraSeedV1 {
                    rotation: c.rotation,
                    translation: c.translation,
                    focal_length_px: Some(c.focal_length_px),
                    lens: c.lens,
                    ca: c.ca,
                })
                .collect::<Vec<_>>();
            let lock = aurastitch_project::SequenceAlignmentLockV1 {
                version: 1,
                created_at: Some(created_at),
                cameras,
                connected_pairs: pairs.into_iter().collect(),
                reference_mean_reprojection_error_px: Some(artifacts.ba.mean_reprojection_error),
            };

            let mut seq = t.settings.sequence.take().unwrap_or_default();
            seq.enabled = enable;
            // Default to locking poses when generating a lock from a project.
            // Users can relax this by editing the template JSON.
            if seq.lock == aurastitch_project::SequenceLockPolicyV1::default() {
                seq.lock.lock_poses = true;
            }
            seq.alignment_lock = Some(lock);
            t.settings.sequence = Some(seq);

            let out_path = out.unwrap_or_else(|| template.clone());
            t.save_json(&out_path)?;
            tracing::info!("wrote template alignment lock to {}", out_path.display());
            Ok(())
        }

        TemplateCommand::ListProvisioned { json } => {
            #[derive(serde::Serialize)]
            struct TemplateRow {
                id: String,
                name: String,
                path: PathBuf,
                source: String,
            }

            let managed = aurastitch_project::load_managed_defaults();
            let mut dirs: Vec<(String, PathBuf)> = Vec::new();
            if let Some(md) = managed.managed_defaults.as_ref() {
                let base_dir = managed
                    .used_path
                    .as_ref()
                    .and_then(|p| p.parent())
                    .map(|p| p.to_path_buf())
                    .or_else(aurastitch_project::global_config_dir)
                    .unwrap_or_else(|| PathBuf::from("."));
                for d in md.resolved_template_dirs(&base_dir) {
                    dirs.push(("managed".to_string(), d));
                }
            }
            if let Ok(user_dir) = aurastitch_project::default_user_templates_dir() {
                dirs.push(("user".to_string(), user_dir));
            }

            let mut by_id: std::collections::BTreeMap<String, TemplateRow> =
                std::collections::BTreeMap::new();

            // Scan in precedence order: managed first, then user (user overwrites).
            for (source, dir) in dirs {
                if !dir.is_dir() {
                    continue;
                }
                for entry in walkdir::WalkDir::new(&dir)
                    .follow_links(false)
                    .max_depth(4)
                    .into_iter()
                    .filter_map(|e| e.ok())
                {
                    if !entry.file_type().is_file() {
                        continue;
                    }
                    let path = entry.path();
                    if path.extension().and_then(|s| s.to_str()) != Some("json") {
                        continue;
                    }
                    let Ok(t) = aurastitch_project::TemplateV1::load_json(path) else {
                        continue;
                    };
                    let id = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("template")
                        .to_string();
                    by_id.insert(
                        id.clone(),
                        TemplateRow {
                            id,
                            name: t.name,
                            path: path.to_path_buf(),
                            source: source.clone(),
                        },
                    );
                }
            }

            let rows: Vec<TemplateRow> = by_id.into_values().collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for r in &rows {
                    println!("{}\t{}\t{}\t{}", r.id, r.source, r.name, r.path.display());
                }
            }
            Ok(())
        }
    }
}

pub(crate) fn cmd_recipe(cmd: Command) -> anyhow::Result<()> {
    let Command::Recipe { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        RecipeCommand::ListBuiltin => {
            let recipes = aurastitch_project::recipes::builtin_recipes();
            let out = recipes
                .into_iter()
                .map(|r| {
                    serde_json::json!({
                        "id": r.id,
                        "name": r.name,
                        "description": r.description,
                        "app_version_min": r.app_version_min,
                    })
                })
                .collect::<Vec<_>>();
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        RecipeCommand::ExportBuiltin { id, out } => {
            let recipes = aurastitch_project::recipes::builtin_recipes();
            let r = recipes
                .into_iter()
                .find(|r| r.id == id)
                .ok_or_else(|| anyhow::anyhow!("unknown builtin recipe id={id}"))?;
            r.save_json(&out)?;
            tracing::info!("wrote recipe to {}", out.display());
            Ok(())
        }
        RecipeCommand::New {
            out,
            name,
            id,
            from_project,
            explanation_md,
            app_version_min,
        } => {
            let settings = if let Some(p) = from_project {
                let proj = aurastitch_project::AuraProjectV1::load_json(&p)?;
                aurastitch_project::TemplateSettingsV1 {
                    stitch_mode: proj.stitch_mode,
                    planar: proj.planar.clone(),
                    photometric: proj.photometric.clone(),
                    output: proj.output.clone(),
                    color_management: proj.color_management.clone(),
                    editor: proj.editor.clone(),
                    optimize: proj.optimize.clone(),
                    control_point_assistant: proj.control_point_assistant.clone(),
                    lens_groups: proj.lens_groups.clone(),
                    response_curves: proj.response_curves.clone(),
                    lens_group_response_curves: proj.lens_group_response_curves.clone(),
                    image_response_curves: proj.image_response_curves.clone(),
                    response_curve_behavior: Default::default(),
                    image_camera_overrides: proj
                        .images
                        .iter()
                        .filter_map(|image| {
                            image
                                .camera_metadata_override
                                .clone()
                                .map(|value| (image.id, value))
                        })
                        .collect(),
                    lens_group_camera_overrides: proj.lens_group_camera_overrides.clone(),
                    rig: None,
                    stereo: proj.stereo.clone(),
                    sequence: proj.sequence.clone(),
                }
            } else {
                aurastitch_project::TemplateSettingsV1 {
                    stitch_mode: Default::default(),
                    planar: Default::default(),
                    photometric: aurastitch_project::PhotometricSettingsV1::default(),
                    output: aurastitch_project::OutputSettingsV1::default(),
                    color_management: aurastitch_project::ColorManagementSettingsV1::default(),
                    editor: aurastitch_core::panorama::EditorState::default(),
                    optimize: None,
                    control_point_assistant: Default::default(),
                    lens_groups: Vec::new(),
                    response_curves: Vec::new(),
                    lens_group_response_curves: std::collections::BTreeMap::new(),
                    image_response_curves: std::collections::BTreeMap::new(),
                    response_curve_behavior: Default::default(),
                    image_camera_overrides: std::collections::BTreeMap::new(),
                    lens_group_camera_overrides: std::collections::BTreeMap::new(),
                    rig: None,
                    stereo: None,
                    sequence: None,
                }
            };

            let created_at = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)?;
            let r = aurastitch_project::RecipeV1 {
                version: 1,
                app_version_min,
                id,
                name,
                description: None,
                created_at,
                explanation_md,
                settings,
            };
            r.save_json(&out)?;
            tracing::info!("wrote recipe to {}", out.display());
            Ok(())
        }
        RecipeCommand::Apply {
            recipe,
            project,
            no_backup,
        } => {
            let r = aurastitch_project::RecipeV1::load_json(&recipe)?;
            let mut p = aurastitch_project::AuraProjectV1::load_json(&project)?;
            let before = p.clone();

            if !no_backup {
                let stem = project
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("project");
                let ts = time::OffsetDateTime::now_utc().unix_timestamp();
                let backup = project
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."))
                    .join(format!("{stem}.recipe-backup.{ts}.json"));
                before.save_json(&backup)?;
                tracing::info!("wrote backup to {}", backup.display());
            }

            r.apply_to_project(&mut p);
            let diff = aurastitch_project::RecipeV1::diff_summary_paths(&before, &p)?;
            p.save_json(&project)?;
            let out = serde_json::json!({
                "recipe_id": r.id,
                "project": project.display().to_string(),
                "changed": diff,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
    }
}

pub(crate) fn cmd_sample(cmd: Command) -> anyhow::Result<()> {
    let Command::Sample { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        SampleCommand::TutorialTiny { out_dir } => {
            let written = aurastitch_project::samples::write_sample_project(
                aurastitch_project::samples::SampleProjectKind::TutorialTiny,
                &out_dir,
            )?;
            let out = serde_json::json!({
                "kind": "tutorial_tiny",
                "dir": written.dir.display().to_string(),
                "project": written.project_path.display().to_string(),
                "inputs": written
                    .input_paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>(),
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        SampleCommand::SmokePackTiny { out_dir } => {
            let base = out_dir;
            let mut projects = Vec::new();
            for (name, kind) in [
                (
                    "tutorial_tiny",
                    aurastitch_project::samples::SampleProjectKind::TutorialTiny,
                ),
                (
                    "smoke_mask_tiny",
                    aurastitch_project::samples::SampleProjectKind::SmokeMaskTiny,
                ),
                (
                    "smoke_patch_tiny",
                    aurastitch_project::samples::SampleProjectKind::SmokePatchTiny,
                ),
            ] {
                let dir = base.join(name);
                let written = aurastitch_project::samples::write_sample_project(kind, &dir)?;
                projects.push(serde_json::json!({
                    "name": name,
                    "dir": written.dir.display().to_string(),
                    "project": written.project_path.display().to_string(),
                }));
            }
            let out = serde_json::json!({
                "kind": "smoke_pack_tiny",
                "out_dir": base.display().to_string(),
                "projects": projects,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
    }
}

pub(crate) fn cmd_review(cmd: Command) -> anyhow::Result<()> {
    let Command::Review { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        ReviewCommand::Export {
            project,
            out,
            cache_dir,
            ba_backend,
            created_at,
            include_settings,
            include_overlays,
        } => {
            let created_at = created_at.unwrap_or_else(|| {
                time::OffsetDateTime::now_utc()
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap_or_else(|_| "".to_string())
            });
            let cache_dir = cache_dir.unwrap_or_else(|| {
                project
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(".aurastitch-cache")
            });
            let opts = review_bundle::ReviewExportOptions {
                cache_dir,
                ba_backend: parse_ba_backend(&ba_backend)?,
                created_at,
                include_settings,
                include_overlays,
            };
            let manifest = review_bundle::export_review_bundle_zip(&project, &out, &opts)?;
            println!("{}", serde_json::to_string_pretty(&manifest)?);
            Ok(())
        }
        ReviewCommand::Import {
            project,
            bundle,
            out,
            dry_run,
            ignore_base_digest,
            annotation_on_conflict,
            apply_annotation_deletes,
            apply_editor,
            apply_metadata,
            apply_overlays,
            settings_on_conflict,
        } => {
            let (manifest, _preview, annotations_bytes, settings_bytes) =
                review_bundle::read_review_bundle_zip(&bundle)?;

            let mut proj = load_project_for_cli(&project)?;

            let local_base_digest_v1 = review_bundle::review_base_digest_v1(&proj);
            if local_base_digest_v1 != manifest.base_digest_v1 {
                if ignore_base_digest {
                    tracing::warn!(
                                "review bundle base_digest_v1 mismatch (bundle={}, local={}); continuing due to --ignore-base-digest",
                                manifest.base_digest_v1,
                                local_base_digest_v1
                            );
                } else {
                    anyhow::bail!(
                                "review bundle base_digest_v1 mismatch (bundle={}, local={}); refuse to import. Re-export the bundle from this project, or re-run with --ignore-base-digest",
                                manifest.base_digest_v1,
                                local_base_digest_v1
                            );
                }
            }

            let incoming_annotations: aurastitch_project::annotations::AnnotationDocumentV1 =
                serde_json::from_slice(&annotations_bytes)
                    .with_context(|| "parse annotations.json")?;

            let ann_opts = aurastitch_project::annotations::AnnotationMergeOptions {
                        apply_deletes: apply_annotation_deletes,
                        on_conflict: match annotation_on_conflict {
                            ReviewAnnotationConflictMode::Fail => {
                                aurastitch_project::annotations::AnnotationConflictStrategy::Fail
                            }
                            ReviewAnnotationConflictMode::KeepLocal => {
                                aurastitch_project::annotations::AnnotationConflictStrategy::KeepLocal
                            }
                            ReviewAnnotationConflictMode::TakeIncoming => {
                                aurastitch_project::annotations::AnnotationConflictStrategy::TakeIncoming
                            }
                            ReviewAnnotationConflictMode::DuplicateIncoming => {
                                aurastitch_project::annotations::AnnotationConflictStrategy::DuplicateIncoming
                            }
                        },
                    };

            let ann_rep = aurastitch_project::annotations::merge_annotation_documents(
                &mut proj.editor_ui.annotations,
                &incoming_annotations,
                &ann_opts,
            )?;

            if matches!(annotation_on_conflict, ReviewAnnotationConflictMode::Fail)
                && !ann_rep.conflicts.is_empty()
            {
                anyhow::bail!(
                                "annotation merge conflicts ({}); re-run with --annotation-on-conflict keep-local|take-incoming|duplicate-incoming",
                                ann_rep.conflicts.len()
                            );
            }

            let mut settings_rep =
                aurastitch_project::review::ReviewSettingsMergeReportV1::default();
            if let Some(b) = settings_bytes.as_ref() {
                let incoming_settings: aurastitch_project::review::ReviewSettingsV1 =
                    serde_json::from_slice(b).with_context(|| "parse settings.json")?;

                let sopts = aurastitch_project::review::ReviewSettingsMergeOptions {
                    apply_editor,
                    apply_metadata,
                    apply_overlays,
                    on_conflict: match settings_on_conflict {
                        ReviewSettingsConflictMode::Fail => {
                            aurastitch_project::review::SettingsConflictStrategy::Fail
                        }
                        ReviewSettingsConflictMode::KeepLocal => {
                            aurastitch_project::review::SettingsConflictStrategy::KeepLocal
                        }
                        ReviewSettingsConflictMode::TakeIncoming => {
                            aurastitch_project::review::SettingsConflictStrategy::TakeIncoming
                        }
                    },
                };
                settings_rep = aurastitch_project::review::merge_review_settings_into_project(
                    &mut proj,
                    &incoming_settings,
                    &sopts,
                )?;

                if matches!(settings_on_conflict, ReviewSettingsConflictMode::Fail)
                    && !settings_rep.conflicts.is_empty()
                {
                    anyhow::bail!(
                                    "settings merge conflicts ({}); re-run with --settings-on-conflict keep-local|take-incoming",
                                    settings_rep.conflicts.len()
                                );
                }
            }

            if !dry_run {
                let out_path = out.unwrap_or_else(|| project.clone());
                proj.save_json(&out_path)?;
                tracing::info!(
                    "imported review bundle into {} (base_digest_v1={})",
                    out_path.display(),
                    manifest.base_digest_v1
                );
            }

            let out_json = serde_json::json!({
                "bundle": bundle,
                "project": project,
                "dry_run": dry_run,
                "base_digest_v1": manifest.base_digest_v1,
                "local_base_digest_v1": local_base_digest_v1,
                "annotations": ann_rep,
                "settings": settings_rep,
            });
            println!("{}", serde_json::to_string_pretty(&out_json)?);
            Ok(())
        }
    }
}

pub(crate) fn cmd_project(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        ..
    } = g;
    let Command::Project { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    match command {
        ProjectCommand::Append {
            dst,
            incoming,
            out,
            id_conflict,
            settings_conflict,
        } => {
            run_project_append(dst, incoming, out, id_conflict, settings_conflict)?;
            Ok(())
        }
        ProjectCommand::AddImages {
            project,
            images,
            keep_existing_alignment,
            out,
        } => {
            run_project_add_images(project, images, keep_existing_alignment, out)?;
            Ok(())
        }
        ProjectCommand::AlignToReference {
            project,
            reference_image_id,
            lock_pose,
            lock_exposure,
            validate,
            cache_dir,
            ba_backend,
            out,
        } => {
            run_project_align_to_reference(
                project,
                reference_image_id,
                lock_pose,
                lock_exposure,
                validate,
                cache_dir,
                ba_backend,
                out,
                gpu_on,
                vram_cap_bytes_global,
            )?;
            Ok(())
        }
    }
}

pub(crate) fn cmd_hooks(cmd: Command) -> anyhow::Result<()> {
    let Command::Hooks { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    fn resolve_hooks_path(
        user: bool,
        project: Option<PathBuf>,
        path: Option<PathBuf>,
    ) -> anyhow::Result<PathBuf> {
        if let Some(p) = path {
            return Ok(p);
        }
        if let Some(p) = project {
            return Ok(aurastitch_project::hooks::default_project_hooks_config_path(&p));
        }
        if user {
            return aurastitch_project::hooks::default_user_hooks_config_path();
        }
        // Default: user scope.
        aurastitch_project::hooks::default_user_hooks_config_path()
    }

    match command {
        HooksCommand::Init {
            user,
            project,
            path,
            force,
        } => {
            let out_path = resolve_hooks_path(user, project, path)?;
            if out_path.exists() && !force {
                anyhow::bail!(
                    "hooks config already exists at {}; re-run with --force to overwrite",
                    out_path.display()
                );
            }
            let cfg = aurastitch_project::hooks::HooksConfigV1::default();
            cfg.save_json(&out_path)?;
            let out = serde_json::json!({
                "version": 1,
                "config": out_path.display().to_string(),
                "enabled": cfg.enabled,
                "pre": cfg.pre.len(),
                "post": cfg.post.len(),
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        HooksCommand::List {
            user,
            project,
            path,
        } => {
            let cfg_path = resolve_hooks_path(user, project, path)?;
            let cfg = aurastitch_project::hooks::HooksConfigV1::load_json(&cfg_path)?;
            let out = serde_json::json!({
                "version": 1,
                "config": cfg_path.display().to_string(),
                "data": cfg,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
    }
}

pub(crate) fn cmd_open(cmd: Command) -> anyhow::Result<()> {
    let Command::Open(args) = cmd else {
        unreachable!("dispatched by real_main")
    };
    let mut target = args.path.clone();
    if args.containing_folder {
        target = target
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
    }
    if args.print {
        println!("{}", target.display());
        return Ok(());
    }

    if !target.exists() {
        anyhow::bail!("path not found: {}", target.display());
    }

    #[cfg(target_os = "windows")]
    {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg("start").arg("").arg(&target);
        c.spawn()
            .with_context(|| format!("open {}", target.display()))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&target)
            .spawn()
            .with_context(|| format!("open {}", target.display()))?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&target)
            .spawn()
            .with_context(|| format!("open {}", target.display()))?;
        return Ok(());
    }
}

pub(crate) fn cmd_cleanup(cmd: Command, g: GlobalOpts) -> anyhow::Result<()> {
    let GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        ..
    } = g;
    let Command::Cleanup {
        project,
        output,
        max_index_distance,
        max_graph_distance,
        cache_dir,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    let mut p = load_project_for_cli(&project)?;
    let cache_dir = cache_dir.unwrap_or_else(|| {
        project
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch-cache")
    });
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(gpu_on);
    pipeline.set_gpu_vram_budget_bytes(vram_cap_bytes_global);

    let project_dir = project.parent().unwrap_or_else(|| Path::new("."));
    let (images, _, _sensor_clip_levels) =
        aurastitch_pipeline::load_images_and_masks(project_dir, &p)?;

    let graph =
        pipeline.compute_observations_graph(&p, &images, &mut PipelineRunStats::default())?;
    let (auto_before, manual_before, _, _) = graph.stats_counts();

    let cleaned = graph.cleanup_non_adjacent(max_index_distance, max_graph_distance);
    let (auto_after, manual_after, _, _) = cleaned.stats_counts();

    // Filter manual control points in the project (do not attempt to synthesize
    // new CPs from the observations graph).
    let n_images = graph.image_sizes.len();
    let mut adj: Vec<std::collections::BTreeSet<usize>> = Vec::new();
    if max_graph_distance.is_some() {
        adj = vec![std::collections::BTreeSet::new(); n_images];
        for t in &graph.tracks {
            let images: Vec<u32> = t.observations.iter().map(|o| o.image_idx).collect();
            for a in 0..images.len() {
                for b in (a + 1)..images.len() {
                    let i = images[a] as usize;
                    let j = images[b] as usize;
                    if i < n_images && j < n_images {
                        adj[i].insert(j);
                        adj[j].insert(i);
                    }
                }
            }
        }
    }

    let graph_dist = |i: u32, j: u32| -> u32 {
        if i == j {
            return 0;
        }
        let i = i as usize;
        let j = j as usize;
        if i >= adj.len() || j >= adj.len() {
            return u32::MAX;
        }
        let mut q = std::collections::VecDeque::new();
        q.push_back((i, 0u32));
        let mut visited = vec![false; adj.len()];
        visited[i] = true;
        while let Some((u, d)) = q.pop_front() {
            if u == j {
                return d;
            }
            for &v in &adj[u] {
                if v < visited.len() && !visited[v] {
                    visited[v] = true;
                    q.push_back((v, d + 1));
                }
            }
        }
        u32::MAX
    };

    let mut manual_points_before = 0usize;
    let mut manual_points_after = 0usize;
    if let Some(cps) = &mut p.control_points {
        match cps {
            aurastitch_core::control_points::ControlPoints::V1(v1) => {
                manual_points_before = v1.points.len();
                v1.points.retain(|cp| {
                    if let Some(max_d) = max_index_distance {
                        if cp.image_i.abs_diff(cp.image_j) > max_d {
                            return false;
                        }
                    }
                    if let Some(max_g) = max_graph_distance {
                        if graph_dist(cp.image_i, cp.image_j) > max_g {
                            return false;
                        }
                    }
                    true
                });
                manual_points_after = v1.points.len();
            }
            aurastitch_core::control_points::ControlPoints::V2(v2) => {
                use aurastitch_core::control_points::ImageRef;
                manual_points_before = v2.points.len();
                let mut id_to_idx: std::collections::BTreeMap<String, usize> =
                    std::collections::BTreeMap::new();
                for (idx, pt) in v2.points.iter().enumerate() {
                    id_to_idx.insert(pt.id.clone(), idx);
                }
                let mut to_unlink: std::collections::BTreeSet<String> =
                    std::collections::BTreeSet::new();
                for pt in &v2.points {
                    let Some(linked) = pt.linked_to.as_ref() else {
                        continue;
                    };
                    let Some(&other_idx) = id_to_idx.get(linked) else {
                        continue;
                    };
                    let other = &v2.points[other_idx];

                    let Some(i) = (match &pt.image {
                        ImageRef::Index(i) => Some(*i),
                        ImageRef::Id(_) => None,
                    }) else {
                        continue;
                    };
                    let Some(j) = (match &other.image {
                        ImageRef::Index(j) => Some(*j),
                        ImageRef::Id(_) => None,
                    }) else {
                        continue;
                    };

                    let mut bad = false;
                    if let Some(max_d) = max_index_distance {
                        if i.abs_diff(j) > max_d {
                            bad = true;
                        }
                    }
                    if let Some(max_g) = max_graph_distance {
                        if graph_dist(i, j) > max_g {
                            bad = true;
                        }
                    }
                    if bad {
                        to_unlink.insert(pt.id.clone());
                        to_unlink.insert(other.id.clone());
                    }
                }
                if !to_unlink.is_empty() {
                    for pt in &mut v2.points {
                        if to_unlink.contains(&pt.id) {
                            pt.linked_to = None;
                        }
                    }
                }
                manual_points_after = v2.points.len();
            }
        }
    }

    let out_path = output.unwrap_or(project);
    p.save_json(&out_path)?;

    println!("Cleanup complete:");
    println!(
        "  Control points (auto):   {} -> {}",
        auto_before, auto_after
    );
    println!(
        "  Control points (manual graph): {} -> {}",
        manual_before, manual_after
    );
    if manual_points_before > 0 || manual_points_after > 0 {
        println!(
            "  Manual points in project: {} -> {}",
            manual_points_before, manual_points_after
        );
    }
    println!("Wrote updated project to {}", out_path.display());

    Ok(())
}
