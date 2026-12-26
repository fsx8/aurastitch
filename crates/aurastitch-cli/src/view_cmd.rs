//! Single-view extraction and defishing.

use super::*;

pub(crate) fn detect_fisheye_format_auto(
    img: &image::RgbaImage,
) -> aurastitch_core::lens::FisheyeFormat {
    use aurastitch_core::lens::FisheyeFormat;
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        return FisheyeFormat::Fullframe;
    }

    let patch = |x0: u32, y0: u32, pw: u32, ph: u32| -> u64 {
        let mut sum: u64 = 0;
        let mut n: u64 = 0;
        for y in y0..(y0 + ph).min(h) {
            for x in x0..(x0 + pw).min(w) {
                let p = img.get_pixel(x, y).0;
                // Integer luma-ish (BT.709-ish), deterministic.
                let l = (54u64 * p[0] as u64 + 183u64 * p[1] as u64 + 19u64 * p[2] as u64) >> 8;
                sum += l;
                n += 1;
            }
        }
        sum.checked_div(n).unwrap_or(0)
    };

    let pw = (w / 16).max(4);
    let ph = (h / 16).max(4);
    let cx0 = w / 2 - pw / 2;
    let cy0 = h / 2 - ph / 2;

    let center = patch(cx0, cy0, pw, ph);
    let c1 = patch(0, 0, pw, ph);
    let c2 = patch(w - pw, 0, pw, ph);
    let c3 = patch(0, h - ph, pw, ph);
    let c4 = patch(w - pw, h - ph, pw, ph);
    let corners = (c1 + c2 + c3 + c4) / 4;

    if center >= 20 && corners * 10 < center {
        FisheyeFormat::Circular
    } else {
        FisheyeFormat::Fullframe
    }
}

pub(crate) fn run_extract_view(args: ExtractViewArgs) -> anyhow::Result<()> {
    use aurastitch_core::export::utilities::{
        extract_rectilinear_view_from_equirect, RectilinearViewExtractParamsV1,
    };

    if args.input.len() > 1 && args.output.is_some() {
        return Err(ExitCodeError::new(2, "--output only supports a single --input").into());
    }
    if args.input.len() > 1 && args.out_dir.is_none() {
        return Err(ExitCodeError::new(2, "missing --out-dir for multiple inputs").into());
    }
    if args.input.len() == 1 && args.output.is_none() && args.out_dir.is_none() {
        return Err(ExitCodeError::new(2, "provide --output or --out-dir").into());
    }

    let mut params = RectilinearViewExtractParamsV1::default();
    if let Some(p) = args.params.as_ref() {
        params = RectilinearViewExtractParamsV1::load_json(p)
            .map_err(|e| ExitCodeError::new(11, format!("params load failed: {e:#}")))?;
    }
    if let Some(tpath) = args.template.as_ref() {
        let t = aurastitch_project::TemplateV1::load_json(tpath)
            .map_err(|e| ExitCodeError::new(11, format!("template load failed: {e:#}")))?;
        let ed = &t.settings.editor;
        params.yaw_deg = ed.global_yaw_deg;
        params.pitch_deg = ed.global_pitch_deg;
        params.roll_deg = ed.global_roll_deg;
        params.hfov_deg = ed.rectilinear_hfov_deg_or_default();
        params.out_w = ed.output_width;
        params.out_h = ed.output_height;
    }
    if let Some(v) = args.yaw {
        params.yaw_deg = v;
    }
    if let Some(v) = args.pitch {
        params.pitch_deg = v;
    }
    if let Some(v) = args.roll {
        params.roll_deg = v;
    }
    if let Some(v) = args.hfov {
        params.hfov_deg = v;
    }
    if let Some(v) = args.width {
        params.out_w = v;
    }
    if let Some(v) = args.height {
        params.out_h = v;
    }
    params.clamp_sane();

    if let Some(save) = args.save_params.as_ref() {
        params
            .save_json(save)
            .map_err(|e| ExitCodeError::new(11, format!("params save failed: {e:#}")))?;
        tracing::info!("wrote extract-view params to {}", save.display());
    }

    let mut outputs: Vec<PathBuf> = Vec::new();

    for input in &args.input {
        let out = if let Some(p) = args.output.as_ref() {
            p.clone()
        } else {
            let dir = args.out_dir.as_deref().unwrap_or_else(|| Path::new("."));
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("pano");
            let name = format!(
                "{stem}.view_y{}_p{}_r{}_hfov{}_{}x{}.png",
                fmt_f_for_filename(params.yaw_deg),
                fmt_f_for_filename(params.pitch_deg),
                fmt_f_for_filename(params.roll_deg),
                fmt_f_for_filename(params.hfov_deg),
                params.out_w,
                params.out_h
            );
            dir.join(name)
        };

        let out = if out.extension().is_some() {
            out
        } else {
            out.with_extension("png")
        };

        if args.resume && out.is_file() {
            tracing::info!("skip (exists): {}", out.display());
            outputs.push(out);
            continue;
        }

        let src = image::open(input).with_context(|| format!("open {}", input.display()))?;
        let extracted = extract_rectilinear_view_from_equirect(&src, params)
            .map_err(|e| ExitCodeError::new(12, format!("extract-view failed: {e}")))?;
        write_dyn_image_by_extension(&out, &extracted, args.jpeg_quality)
            .with_context(|| format!("write {}", out.display()))?;
        tracing::info!("wrote {}", out.display());
        outputs.push(out);
    }

    let out = serde_json::json!({
        "version": 1,
        "command": "extract-view",
        "params": params,
        "outputs": outputs,
        "resumed": args.resume,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

pub(crate) fn run_defish(mut args: DefishArgs) -> anyhow::Result<()> {
    use aurastitch_core::lens::{
        undistort_fisheye_equidistant_to_rectilinear_with_format,
        undistort_lens_radtan_to_rectilinear, FisheyeEquidistantParams, FisheyeFormat,
        RectilinearParams,
    };

    // Optional lens model override via lens profile / project lens groups.
    let mut lens_params: Option<aurastitch_core::lens::LensParams> = None;
    let mut lens_source: Option<String> = None;
    if let Some(lp_path) = args.lens_profile.as_ref() {
        if args.project.is_some() {
            tracing::warn!(
                "defish: both --lens-profile and --project provided; using --lens-profile and ignoring --project lens groups"
            );
        }
        let profile = aurastitch_project::lens_profiles::load_exchange_profile_json(lp_path)
            .map_err(|e| ExitCodeError::new(11, format!("lens profile load failed: {e:#}")))?;
        lens_params = Some(profile.params);
        lens_source = Some(format!("lens-profile:{}", lp_path.display()));
    }

    if lens_params.is_none() {
        if let Some(project_path) = args.project.as_ref() {
            let project = aurastitch_project::AuraProjectV1::load_json(project_path)
                .map_err(|e| ExitCodeError::new(11, format!("project load failed: {e:#}")))?;

            // If no explicit input was provided, allow sourcing it from the project.
            if args.input.is_empty() {
                let image_id = args.image_id.ok_or_else(|| {
                    anyhow::anyhow!(ExitCodeError::new(
                        2,
                        "--project without --input requires --image-id",
                    ))
                })?;
                let Some(img) = project.images.get(image_id as usize) else {
                    return Err(ExitCodeError::new(
                        2,
                        format!("image_id out of range: {image_id}"),
                    )
                    .into());
                };
                let proj_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
                args.input
                    .push(resolve_project_path(proj_dir, &img.image.path));
            }

            // Pick lens params.
            let group_id = if let Some(gid) = args
                .lens_group_id
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                Some(gid.to_string())
            } else if let Some(image_id) = args.image_id {
                project
                    .images
                    .get(image_id as usize)
                    .and_then(|img| img.lens_group_id.clone())
            } else {
                None
            };

            if let Some(gid) = group_id {
                if let Some(g) = project.lens_groups.iter().find(|g| g.id == gid) {
                    lens_params = Some(g.params);
                    lens_source = Some(format!("project:lens_group:{}", g.id));
                } else {
                    tracing::warn!(
                        "defish: lens group '{}' not found in project; falling back to fisheye heuristic",
                        gid
                    );
                }
            } else if project.lens_groups.len() == 1 {
                let g = &project.lens_groups[0];
                lens_params = Some(g.params);
                lens_source = Some(format!("project:lens_group:{}", g.id));
            } else if !project.lens_groups.is_empty() {
                tracing::warn!(
                    "defish: project has multiple lens groups; pass --lens-group-id or --image-id to select one; falling back to fisheye heuristic"
                );
            }
        }
    }

    if args.input.len() > 1 && args.output.is_some() {
        return Err(ExitCodeError::new(2, "--output only supports a single --input").into());
    }
    if args.input.len() > 1 && args.out_dir.is_none() {
        return Err(ExitCodeError::new(2, "missing --out-dir for multiple inputs").into());
    }
    if args.input.len() == 1 && args.output.is_none() && args.out_dir.is_none() {
        return Err(ExitCodeError::new(2, "provide --output or --out-dir").into());
    }

    let template_editor = if let Some(tpath) = args.template.as_ref() {
        Some(
            aurastitch_project::TemplateV1::load_json(tpath)
                .map_err(|e| ExitCodeError::new(11, format!("template load failed: {e:#}")))?
                .settings
                .editor,
        )
    } else {
        None
    };

    let mut outputs: Vec<PathBuf> = Vec::new();
    let mode = if lens_params.is_some() {
        "lens_radtan"
    } else {
        "fisheye_equidistant"
    };
    for input in &args.input {
        let src = image::open(input).with_context(|| format!("open {}", input.display()))?;
        let (iw, ih) = src.dimensions();
        if iw == 0 || ih == 0 {
            return Err(ExitCodeError::new(2, "input image dimensions must be non-zero").into());
        }

        let out_w = args
            .width
            .or_else(|| template_editor.as_ref().map(|e| e.output_width))
            .unwrap_or(iw)
            .max(1);
        let out_h = args
            .height
            .or_else(|| template_editor.as_ref().map(|e| e.output_height))
            .unwrap_or(ih)
            .max(1);
        let out_hfov = args
            .out_hfov
            .or_else(|| {
                template_editor
                    .as_ref()
                    .map(|e| e.rectilinear_hfov_deg_or_default())
            })
            .unwrap_or(90.0);

        let format = match args.fisheye_format.trim().to_ascii_lowercase().as_str() {
            "circular" => FisheyeFormat::Circular,
            "fullframe" | "full-frame" | "full" => FisheyeFormat::Fullframe,
            "auto" => {
                let detected = detect_fisheye_format_auto(&src.to_rgba8());
                tracing::warn!(
                    "defish: --fisheye-format=auto detected {} for {}",
                    match detected {
                        FisheyeFormat::Circular => "circular",
                        FisheyeFormat::Fullframe => "fullframe",
                    },
                    input.display()
                );
                detected
            }
            other => {
                return Err(ExitCodeError::new(
                    2,
                    format!("--fisheye-format must be auto|circular|fullframe (got '{other}')"),
                )
                .into())
            }
        };

        let fov_diag = if lens_params.is_some() {
            // Not used for lens-profile/project lens modes.
            args.fov_diag.unwrap_or(0.0)
        } else if let Some(v) = args.fov_diag {
            v
        } else {
            match aurastitch_core::exif::read_exif_summary(input.as_path()) {
                Ok(Some(ex)) => {
                    if let Some(v) = ex.fov_diag_deg_35mm {
                        v
                    } else {
                        tracing::warn!(
                            "defish: missing EXIF fov estimate; defaulting fisheye fov_diag_deg=160 for {}",
                            input.display()
                        );
                        160.0
                    }
                }
                Ok(None) => {
                    tracing::warn!(
                        "defish: no EXIF available for {}; defaulting fisheye fov_diag_deg=160",
                        input.display()
                    );
                    160.0
                }
                Err(e) => {
                    tracing::warn!(
                        "defish: EXIF read failed for {}: {}; defaulting fisheye fov_diag_deg=160",
                        input.display(),
                        e
                    );
                    160.0
                }
            }
        };

        let out = if let Some(p) = args.output.as_ref() {
            p.clone()
        } else {
            let dir = args.out_dir.as_deref().unwrap_or_else(|| Path::new("."));
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            let stem = input
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("fisheye");
            let name = if lens_params.is_some() {
                format!(
                    "{stem}.defish_lens_hfov{}_{}x{}.png",
                    fmt_f_for_filename(out_hfov),
                    out_w,
                    out_h
                )
            } else {
                let fmt = match format {
                    FisheyeFormat::Circular => "circular",
                    FisheyeFormat::Fullframe => "fullframe",
                };
                format!(
                    "{stem}.defish_{fmt}_diag{}_hfov{}_{}x{}.png",
                    fmt_f_for_filename(fov_diag),
                    fmt_f_for_filename(out_hfov),
                    out_w,
                    out_h
                )
            };
            dir.join(name)
        };
        let out = if out.extension().is_some() {
            out
        } else {
            out.with_extension("png")
        };
        if args.resume && out.is_file() {
            tracing::info!("skip (exists): {}", out.display());
            outputs.push(out);
            continue;
        }

        let defished = if let Some(lp) = lens_params {
            if args.fov_diag.is_some() {
                tracing::warn!(
                    "defish: --fov-diag ignored when using lens parameters ({})",
                    lens_source.as_deref().unwrap_or("unknown")
                );
            }
            if !args.fisheye_format.trim().eq_ignore_ascii_case("auto") {
                tracing::warn!(
                    "defish: --fisheye-format ignored when using lens parameters ({})",
                    lens_source.as_deref().unwrap_or("unknown")
                );
            }
            undistort_lens_radtan_to_rectilinear(
                &src,
                lp,
                RectilinearParams {
                    fov_horiz_deg: out_hfov,
                },
                out_w,
                out_h,
            )
            .map_err(|e| ExitCodeError::new(12, format!("defish failed: {e}")))?
        } else {
            undistort_fisheye_equidistant_to_rectilinear_with_format(
                &src,
                FisheyeEquidistantParams {
                    fov_diag_deg: fov_diag,
                },
                RectilinearParams {
                    fov_horiz_deg: out_hfov,
                },
                out_w,
                out_h,
                format,
            )
            .map_err(|e| ExitCodeError::new(12, format!("defish failed: {e}")))?
        };

        write_dyn_image_by_extension(&out, &defished, args.jpeg_quality)
            .with_context(|| format!("write {}", out.display()))?;
        tracing::info!("wrote {}", out.display());
        outputs.push(out);
    }

    let out = serde_json::json!({
        "version": 1,
        "command": "defish",
        "mode": mode,
        "lens_source": lens_source,
        "outputs": outputs,
        "resumed": args.resume,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
