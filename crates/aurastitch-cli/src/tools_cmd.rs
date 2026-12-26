//! External tool presets and metadata commands.

use super::*;

pub(crate) fn cmd_external_tools(cmd: Command) -> anyhow::Result<()> {
    let Command::ExternalTools { command } = cmd else {
        unreachable!("dispatched by real_main")
    };
    fn resolve_config_path(p: Option<PathBuf>) -> anyhow::Result<PathBuf> {
        Ok(p.unwrap_or(aurastitch_project::external_tools::default_external_tools_config_path()?))
    }

    fn launch_path(
        path: &Path,
        editor: Option<&Path>,
        editor_args: &[String],
    ) -> anyhow::Result<()> {
        let mut cmd = if let Some(e) = editor {
            let mut c = std::process::Command::new(e);
            c.args(editor_args);
            c
        } else {
            #[cfg(target_os = "macos")]
            {
                std::process::Command::new("open")
            }
            #[cfg(target_os = "windows")]
            {
                let mut c = std::process::Command::new("cmd");
                // The empty title argument is required: `start`
                // treats the first quoted argument as the window
                // title, so a path with spaces would open a
                // console instead of the file. The path itself is
                // appended by the caller below (cmd.arg(path)).
                c.arg("/C").arg("start").arg("");
                c
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                std::process::Command::new("xdg-open")
            }
        };
        cmd.arg(path);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("launch external editor for {}", path.display()))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    match command {
        ExternalToolsCommand::Init { config, force } => {
            let path = resolve_config_path(config)?;
            if path.exists() && !force {
                anyhow::bail!(
                    "config already exists at {}; re-run with --force to overwrite",
                    path.display()
                );
            }
            let cfg = aurastitch_project::external_tools::ExternalToolsConfigV1::default();
            cfg.save_json(&path)?;
            let out = serde_json::json!({
                "version": 1,
                "config": path.display().to_string(),
                "presets": cfg.presets.len(),
                "editors": cfg.editors.len(),
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        ExternalToolsCommand::List { config } => {
            let path = resolve_config_path(config)?;
            let cfg = aurastitch_project::external_tools::ExternalToolsConfigV1::load_json(&path)?;
            let out = serde_json::json!({
                "version": 1,
                "config": path.display().to_string(),
                "data": cfg,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        ExternalToolsCommand::Export { config, out } => {
            let path = resolve_config_path(config)?;
            let cfg = aurastitch_project::external_tools::ExternalToolsConfigV1::load_json(&path)?;
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&out, serde_json::to_vec_pretty(&cfg)?)
                .with_context(|| format!("write {}", out.display()))?;
            let rep = serde_json::json!({
                "version": 1,
                "config": path.display().to_string(),
                "out": out.display().to_string(),
            });
            println!("{}", serde_json::to_string_pretty(&rep)?);
            Ok(())
        }
        ExternalToolsCommand::Import {
            config,
            input,
            merge,
        } => {
            let path = resolve_config_path(config)?;
            let incoming =
                aurastitch_project::external_tools::ExternalToolsConfigV1::load_json(&input)?;
            let mut cfg = if path.exists() && merge {
                aurastitch_project::external_tools::ExternalToolsConfigV1::load_json(&path)?
            } else {
                aurastitch_project::external_tools::ExternalToolsConfigV1::default()
            };

            if merge {
                use std::collections::BTreeMap;
                let mut by_id: BTreeMap<
                    String,
                    aurastitch_project::external_tools::ExternalEditorV1,
                > = cfg.editors.into_iter().map(|e| (e.id.clone(), e)).collect();
                for e in incoming.editors {
                    by_id.insert(e.id.clone(), e);
                }
                cfg.editors = by_id.into_values().collect();

                let mut p_by_id: BTreeMap<
                    String,
                    aurastitch_project::external_tools::HandoffPresetV1,
                > = cfg.presets.into_iter().map(|p| (p.id.clone(), p)).collect();
                for p in incoming.presets {
                    p_by_id.insert(p.id.clone(), p);
                }
                cfg.presets = p_by_id.into_values().collect();
            } else {
                cfg = incoming;
            }

            cfg.save_json(&path)?;
            let rep = serde_json::json!({
                "version": 1,
                "config": path.display().to_string(),
                "imported_from": input.display().to_string(),
                "merge": merge,
                "presets": cfg.presets.len(),
                "editors": cfg.editors.len(),
            });
            println!("{}", serde_json::to_string_pretty(&rep)?);
            Ok(())
        }
        ExternalToolsCommand::Handoff {
            project,
            preset,
            config,
            out_dir,
            no_open,
            dry_run,
        } => {
            let cfg_path = resolve_config_path(config)?;
            let cfg =
                aurastitch_project::external_tools::ExternalToolsConfigV1::load_json(&cfg_path)?;

            let preset_key = preset.trim().to_ascii_lowercase();
            let p = cfg
                .presets
                .iter()
                .find(|p| p.id.to_ascii_lowercase() == preset_key)
                .or_else(|| {
                    cfg.presets
                        .iter()
                        .find(|p| p.name.to_ascii_lowercase() == preset_key)
                })
                .with_context(|| format!("unknown preset '{preset}'"))?;

            let (editor_exe, editor_args): (Option<PathBuf>, Vec<String>) =
                if let Some(eid) = p.editor_id.as_deref() {
                    let e = cfg
                        .editors
                        .iter()
                        .find(|e| e.id == eid)
                        .with_context(|| format!("unknown editor_id '{eid}'"))?;
                    validate_external_editor_approval(e)?;
                    (Some(e.executable.clone()), e.args.clone())
                } else {
                    (None, vec![])
                };

            let project_dir = project.parent().unwrap_or_else(|| Path::new("."));
            let resolved_out_dir = out_dir.unwrap_or_else(|| project_dir.join(&p.out_dir));
            std::fs::create_dir_all(&resolved_out_dir)?;
            let stem = project
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output");

            let exe = std::env::current_exe().context("resolve current executable")?;
            let mut actions: Vec<serde_json::Value> = Vec::new();

            match &p.kind {
                aurastitch_project::external_tools::HandoffPresetKindV1::Final {
                    format,
                    compression,
                    bigtiff,
                    hdr_sample_format,
                    exr_compression,
                    handoff_manifest,
                } => {
                    let fmt = format.trim().to_ascii_lowercase();
                    let ext = match fmt.as_str() {
                        "jpg" | "jpeg" => "jpg",
                        "png" => "png",
                        "tiff16" | "tiff16f" | "tiff32f" | "tif" | "tiff" => "tif",
                        "exr" => "exr",
                        "dng" => "dng",
                        other => other,
                    };
                    let out_path = resolved_out_dir.join(format!("{stem}.{ext}"));
                    let manifest_path = resolved_out_dir.join(format!("{stem}.handoff.json"));

                    let mut args: Vec<String> = vec![
                        "export".to_string(),
                        "--project".to_string(),
                        project.display().to_string(),
                        "--out".to_string(),
                        out_path.display().to_string(),
                        "--format".to_string(),
                        fmt.clone(),
                        "--bundle".to_string(),
                        "basic".to_string(),
                    ];
                    if let Some(c) = compression.as_deref() {
                        args.push("--compression".to_string());
                        args.push(c.to_string());
                    }
                    if let Some(b) = bigtiff.as_deref() {
                        args.push("--bigtiff".to_string());
                        args.push(b.to_string());
                    }
                    if let Some(h) = hdr_sample_format.as_deref() {
                        args.push("--hdr-sample-format".to_string());
                        args.push(h.to_string());
                    }
                    if let Some(e) = exr_compression.as_deref() {
                        args.push("--exr-compression".to_string());
                        args.push(e.to_string());
                    }
                    if *handoff_manifest {
                        args.push("--handoff-manifest".to_string());
                        args.push(manifest_path.display().to_string());
                    }

                    actions.push(serde_json::json!({
                        "type": "export",
                        "exe": exe.display().to_string(),
                        "args": args.clone(),
                    }));
                    if !dry_run {
                        let status = std::process::Command::new(&exe)
                            .args(&args)
                            .status()
                            .with_context(|| "run export")?;
                        if !status.success() {
                            anyhow::bail!("export failed");
                        }
                    }

                    if !no_open {
                        let open_target = if p.open == "dir" {
                            resolved_out_dir.clone()
                        } else {
                            out_path.clone()
                        };
                        actions.push(serde_json::json!({
                            "type": "open",
                            "path": open_target.display().to_string(),
                            "editor": editor_exe.as_ref().map(|p| p.display().to_string()),
                        }));
                        if !dry_run {
                            launch_path(&open_target, editor_exe.as_deref(), &editor_args)?;
                        }
                    }
                }
                aurastitch_project::external_tools::HandoffPresetKindV1::Layers {
                    downscale,
                    format,
                    layers_mode,
                    include_masks,
                    include_seam,
                    compression,
                    bigtiff,
                    photoshop_bridge,
                } => {
                    let mut args: Vec<String> = vec![
                        "export-layers".to_string(),
                        "--project".to_string(),
                        project.display().to_string(),
                        "--out-dir".to_string(),
                        resolved_out_dir.display().to_string(),
                        "--downscale".to_string(),
                        (*downscale).max(1).to_string(),
                        "--format".to_string(),
                        format.trim().to_ascii_lowercase(),
                        "--layers-mode".to_string(),
                        layers_mode.clone(),
                        "--include-masks".to_string(),
                        include_masks.to_string(),
                        "--include-seam".to_string(),
                        include_seam.to_string(),
                    ];
                    if let Some(c) = compression.as_deref() {
                        args.push("--compression".to_string());
                        args.push(c.to_string());
                    }
                    if let Some(b) = bigtiff.as_deref() {
                        args.push("--bigtiff".to_string());
                        args.push(b.to_string());
                    }
                    actions.push(serde_json::json!({
                        "type": "export_layers",
                        "exe": exe.display().to_string(),
                        "args": args.clone(),
                    }));
                    if !dry_run {
                        let status = std::process::Command::new(&exe)
                            .args(&args)
                            .status()
                            .with_context(|| "run export-layers")?;
                        if !status.success() {
                            anyhow::bail!("export-layers failed");
                        }
                    }
                    if *photoshop_bridge {
                        let args = vec![
                            "layers-bridge-photoshop".to_string(),
                            "--layers-dir".to_string(),
                            resolved_out_dir.display().to_string(),
                        ];
                        actions.push(serde_json::json!({
                            "type": "layers_bridge_photoshop",
                            "exe": exe.display().to_string(),
                            "args": args.clone(),
                        }));
                        if !dry_run {
                            let status = std::process::Command::new(&exe)
                                .args(&args)
                                .status()
                                .with_context(|| "run layers-bridge-photoshop")?;
                            if !status.success() {
                                anyhow::bail!("layers-bridge-photoshop failed");
                            }
                        }
                    }
                    if !no_open {
                        let open_target = if p.open == "output" {
                            resolved_out_dir.join("manifest.json")
                        } else {
                            resolved_out_dir.clone()
                        };
                        actions.push(serde_json::json!({
                            "type": "open",
                            "path": open_target.display().to_string(),
                            "editor": editor_exe.as_ref().map(|p| p.display().to_string()),
                        }));
                        if !dry_run {
                            launch_path(&open_target, editor_exe.as_deref(), &editor_args)?;
                        }
                    }
                }
            }

            let out_json = serde_json::json!({
                "version": 1,
                "config": cfg_path.display().to_string(),
                "preset_id": p.id,
                "preset_name": p.name,
                "out_dir": resolved_out_dir.display().to_string(),
                "dry_run": dry_run,
                "no_open": no_open,
                "actions": actions,
            });
            println!("{}", serde_json::to_string_pretty(&out_json)?);
            Ok(())
        }
    }
}

pub(crate) fn cmd_metadata(cmd: Command) -> anyhow::Result<()> {
    let Command::Metadata {
        project,
        lat_deg,
        lon_deg,
        alt_m,
        heading_deg,
        pitch_deg,
        roll_deg,
        clear,
        clear_gps,
    } = cmd
    else {
        unreachable!("dispatched by real_main")
    };
    let mut proj = load_project_for_cli(&project)?;
    if clear {
        proj.metadata = aurastitch_project::ProjectMetadataV1::default();
    }
    if clear_gps {
        proj.metadata.gps = None;
    }
    if lat_deg.is_some() || lon_deg.is_some() || alt_m.is_some() {
        let lat = lat_deg.ok_or_else(|| anyhow::anyhow!("--lat-deg requires --lon-deg"))?;
        let lon = lon_deg.ok_or_else(|| anyhow::anyhow!("--lon-deg requires --lat-deg"))?;
        proj.metadata.gps = Some(aurastitch_project::GpsMetadataV1 {
            lat_deg: lat,
            lon_deg: lon,
            alt_m,
        });
    }
    if let Some(v) = heading_deg {
        proj.metadata.heading_deg = Some(v);
    }
    if let Some(v) = pitch_deg {
        proj.metadata.pitch_deg = Some(v);
    }
    if let Some(v) = roll_deg {
        proj.metadata.roll_deg = Some(v);
    }
    proj.save_json(&project)?;
    tracing::info!("updated metadata in {}", project.display());
    Ok(())
}
