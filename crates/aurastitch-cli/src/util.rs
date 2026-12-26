//! Shared CLI helpers: option parsers, path handling, camera/lens databases.

use super::*;

pub(crate) fn parse_projection(s: &str) -> anyhow::Result<aurastitch_core::Projection> {
    let raw = s.trim().to_ascii_lowercase();
    let mut key = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        let mapped = match ch {
            '_' | ' ' => '-',
            _ => ch,
        };
        if mapped == '-' {
            if prev_dash {
                continue;
            }
            prev_dash = true;
            key.push('-');
        } else {
            prev_dash = false;
            key.push(mapped);
        }
    }
    let key = key.trim_matches('-');

    match key {
        "spherical" | "equirectangular" => Ok(aurastitch_core::Projection::Spherical),
        "cylindrical" => Ok(aurastitch_core::Projection::Cylindrical),
        "mercator" => Ok(aurastitch_core::Projection::Mercator),
        "transverse-equirectangular" => Ok(aurastitch_core::Projection::TransverseEquirectangular),
        "transverse-cylindrical" => Ok(aurastitch_core::Projection::TransverseCylindrical),
        "transverse-mercator" => Ok(aurastitch_core::Projection::TransverseMercator),
        "rectilinear" | "rect" | "plane" => Ok(aurastitch_core::Projection::Rectilinear),
        "circular-fisheye" | "circular" => Ok(aurastitch_core::Projection::CircularFisheye),
        "fullframe-fisheye" | "fullframe" | "full-frame-fisheye" => {
            Ok(aurastitch_core::Projection::FullframeFisheye)
        }
        "vedutismo" => Ok(aurastitch_core::Projection::Vedutismo),
        "transverse-vedutismo" => Ok(aurastitch_core::Projection::TransverseVedutismo),
        "stereographic" => Ok(aurastitch_core::Projection::Stereographic),
        "stereographic-down" | "stereographic-down-facing" | "stereographic-downfacing" => {
            Ok(aurastitch_core::Projection::StereographicDown)
        }
        other => anyhow::bail!(
            "unknown projection '{other}' (supported: spherical, cylindrical, mercator, \
             transverse-equirectangular, transverse-cylindrical, transverse-mercator, \
             rectilinear, circular-fisheye, fullframe-fisheye, vedutismo, \
             transverse-vedutismo, stereographic, stereographic-down)"
        ),
    }
}

pub(crate) fn parse_crop_rect(s: &str) -> anyhow::Result<aurastitch_core::CropRect> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        anyhow::bail!("invalid --crop (expected x,y,w,h)");
    }
    let x: u32 = parts[0].trim().parse()?;
    let y: u32 = parts[1].trim().parse()?;
    let w: u32 = parts[2].trim().parse()?;
    let h: u32 = parts[3].trim().parse()?;
    Ok(aurastitch_core::CropRect {
        x,
        y,
        width: w,
        height: h,
    })
}

pub(crate) fn load_control_points(
    path: &Path,
) -> anyhow::Result<aurastitch_core::control_points::ControlPoints> {
    let bytes = std::fs::read(path)
        .map_err(|e| anyhow::anyhow!("failed to read control points {}: {e}", path.display()))?;
    let cps: aurastitch_core::control_points::ControlPoints = serde_json::from_slice(&bytes)
        .map_err(|e| {
            anyhow::anyhow!(
                "failed to parse control points JSON {}: {e}",
                path.display()
            )
        })?;
    Ok(cps)
}

pub(crate) fn write_mask_images_to_dir(
    out_dir: &Path,
    masks: &std::collections::BTreeMap<u32, aurastitch_core::render::MaskImage>,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    for (id, mask) in masks {
        let img = mask_image_to_rgb8(mask)?;
        let path = out_dir.join(format!("suggest_mask_{id}.png"));
        image::DynamicImage::ImageRgb8(img).save(&path)?;
        tracing::info!("wrote suggested mask to {}", path.display());
    }
    Ok(())
}

pub(crate) fn mask_image_to_rgb8(
    mask: &aurastitch_core::render::MaskImage,
) -> anyhow::Result<image::RgbImage> {
    let w = mask.width;
    let h = mask.height;
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(3);
    if mask.values.len() != expected {
        anyhow::bail!(
            "invalid mask values length: got {} expected {} for {}x{} RGB",
            mask.values.len(),
            expected,
            w,
            h
        );
    }
    let mut img = image::RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = ((y as usize) * (w as usize) + (x as usize)) * 3;
            img.put_pixel(
                x,
                y,
                image::Rgb([mask.values[i], mask.values[i + 1], mask.values[i + 2]]),
            );
        }
    }
    Ok(img)
}

pub(crate) fn sanitize_id_for_filename(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "plugin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Strict `--hdr-workflow` parser: a typo must not silently mean "none".
pub(crate) fn parse_hdr_workflow(s: &str) -> anyhow::Result<aurastitch_core::hdr::HdrWorkflow> {
    match s.trim().to_ascii_lowercase().as_str() {
        "none" | "off" => Ok(aurastitch_core::hdr::HdrWorkflow::None),
        "merge" | "radiance" => Ok(aurastitch_core::hdr::HdrWorkflow::MergeToHdr),
        "fusion" => Ok(aurastitch_core::hdr::HdrWorkflow::ExposureFusion),
        other => anyhow::bail!(
            "unknown --hdr-workflow '{other}' (supported: none|merge|fusion; 'radiance' is an alias for merge)"
        ),
    }
}

/// Strict `--tonemap-operator` parser: a typo must not silently mean "classic".
pub(crate) fn parse_tonemap_operator(
    s: &str,
) -> anyhow::Result<aurastitch_core::hdr::ToneMapOperator> {
    match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "classic" => Ok(aurastitch_core::hdr::ToneMapOperator::Classic),
        "extended_reinhard" => Ok(aurastitch_core::hdr::ToneMapOperator::ExtendedReinhard),
        "filmic_hable" => Ok(aurastitch_core::hdr::ToneMapOperator::FilmicHable),
        other => anyhow::bail!(
            "unknown --tonemap-operator '{other}' (supported: classic|extended_reinhard|filmic_hable)"
        ),
    }
}

/// Strict `--raw-nr` parser: a typo must not silently mean "off".
/// `Legacy` keeps the historical fixed 3x3 median filter (the persisted
/// serde default defers to the legacy bool); the other levels select the
/// deterministic edge-aware bilateral filter.
pub(crate) fn parse_raw_noise_reduction(
    s: &str,
) -> anyhow::Result<aurastitch_core::raw::RawNoiseReduction> {
    match s.trim().to_ascii_lowercase().as_str() {
        "off" => Ok(aurastitch_core::raw::RawNoiseReduction::Off),
        "legacy" => Ok(aurastitch_core::raw::RawNoiseReduction::Legacy),
        "low" => Ok(aurastitch_core::raw::RawNoiseReduction::Low),
        "medium" => Ok(aurastitch_core::raw::RawNoiseReduction::Medium),
        "high" => Ok(aurastitch_core::raw::RawNoiseReduction::High),
        other => {
            anyhow::bail!("unknown --raw-nr '{other}' (supported: off|legacy|low|medium|high)")
        }
    }
}

/// Strict `--raw-ca` parser: a typo must not silently mean "off".
/// `None` = off; `LegacyFixed` keeps the historical fixed radial scales
/// (the persisted serde default defers to the legacy bool).
pub(crate) fn parse_raw_ca_mode(
    s: &str,
) -> anyhow::Result<Option<aurastitch_core::raw::RawCaMode>> {
    match s.trim().to_ascii_lowercase().as_str() {
        "off" => Ok(None),
        "legacy" => Ok(Some(aurastitch_core::raw::RawCaMode::LegacyFixed)),
        "adaptive" => Ok(Some(aurastitch_core::raw::RawCaMode::Adaptive)),
        "manual" => Ok(Some(aurastitch_core::raw::RawCaMode::Manual)),
        other => {
            anyhow::bail!("unknown --raw-ca '{other}' (supported: off|legacy|adaptive|manual)")
        }
    }
}

/// Strict `--raw-ca-scales` parser: exactly two finite comma-separated
/// numbers `<r>,<b>`. Values are offsets added to 1.0 (sampling position
/// `center + d * (1 + offset)`), so the legacy fixed scales are
/// `0.0005,-0.0005`.
pub(crate) fn parse_raw_ca_scales(s: &str) -> anyhow::Result<(f64, f64)> {
    let Some((r_raw, b_raw)) = s.trim().split_once(',') else {
        anyhow::bail!(
            "invalid --raw-ca-scales '{s}' (expected two comma-separated numbers <r>,<b>, e.g. 0.0005,-0.0005)"
        );
    };
    let parse_one = |raw: &str, channel: &str| -> anyhow::Result<f64> {
        let value = raw
            .trim()
            .parse::<f64>()
            .map_err(|_| {
                anyhow::anyhow!(
                    "invalid --raw-ca-scales red/blue offset '{raw}' for '{channel}' (expected a finite number)"
                )
            })?;
        if !value.is_finite() {
            anyhow::bail!("invalid --raw-ca-scales {channel} offset '{raw}' (must be finite)");
        }
        Ok(value)
    };
    Ok((parse_one(r_raw, "red")?, parse_one(b_raw, "blue")?))
}

/// Build the persisted RAW preprocess params from the `--raw-*` flags.
///
/// Mapping (the strength/mode fields take precedence over the legacy bools
/// inside `RawProcessor`, so the bools only carry the legacy semantics):
/// - `--raw-nr off`     -> `noise_reduction=false`, strength `Legacy` (the
///   historical serde-default representation of "no noise reduction"; renders
///   identically to `Off` and keeps fresh project JSON byte-stable)
/// - `--raw-nr legacy`  -> `noise_reduction=true`,  strength `Legacy`
///   (the historical median filter; bare `--raw-nr` means this too)
/// - `--raw-nr low|medium|high` -> strength selects the bilateral filter
/// - `--raw-ca off`     -> `ca_removal=false`, mode `LegacyFixed`
/// - `--raw-ca legacy`  -> `ca_removal=true`,  mode `LegacyFixed`
/// - `--raw-ca adaptive|manual` -> mode takes precedence (`manual` requires
///   `--raw-ca-scales <r>,<b>`; the scales require `--raw-ca manual`)
pub(crate) fn raw_preprocess_from_args(
    raw_nr: &str,
    raw_ca: &str,
    raw_ca_scales: Option<&str>,
    raw_highlight_recovery: bool,
) -> anyhow::Result<aurastitch_core::raw::RawPreprocessParams> {
    let nr = parse_raw_noise_reduction(raw_nr)?;
    let ca = parse_raw_ca_mode(raw_ca)?;
    let ca_scales = match (raw_ca_scales, ca) {
        (Some(spec), Some(aurastitch_core::raw::RawCaMode::Manual)) => {
            let (r, b) = parse_raw_ca_scales(spec)?;
            Some(aurastitch_core::raw::RawCaManualScales { r, b })
        }
        (Some(_), _) => {
            anyhow::bail!("--raw-ca-scales requires --raw-ca manual");
        }
        (None, Some(aurastitch_core::raw::RawCaMode::Manual)) => {
            anyhow::bail!(
                "--raw-ca manual requires --raw-ca-scales <r>,<b> (e.g. --raw-ca-scales 0.0005,-0.0005)"
            );
        }
        (None, _) => None,
    };
    // `Off` keeps the legacy serde-default representation (bool=false +
    // `Legacy`); the explicit `Off` strength only exists on the persisted
    // surface to beat a `true` legacy bool.
    let nr_requested = nr != aurastitch_core::raw::RawNoiseReduction::Off;
    let nr = if nr_requested {
        nr
    } else {
        aurastitch_core::raw::RawNoiseReduction::Legacy
    };
    Ok(aurastitch_core::raw::RawPreprocessParams {
        noise_reduction: nr_requested,
        ca_removal: ca.is_some(),
        noise_reduction_strength: nr,
        ca_mode: ca.unwrap_or(aurastitch_core::raw::RawCaMode::LegacyFixed),
        ca_manual_scales: ca_scales.unwrap_or_default(),
        highlight_recovery: raw_highlight_recovery,
    })
}

/// `Some(params)` only when at least one `--raw-*` flag was set explicitly;
/// `None` (leave the project's own params untouched / serde defaults) keeps
/// fresh `align`/`stitch` projects byte-identical when no raw flag is given.
pub(crate) fn raw_preprocess_opt_from_args(
    raw_nr: &str,
    raw_ca: &str,
    raw_ca_scales: Option<&str>,
    raw_highlight_recovery: bool,
) -> anyhow::Result<Option<aurastitch_core::raw::RawPreprocessParams>> {
    if raw_nr == "off" && raw_ca == "off" && raw_ca_scales.is_none() && !raw_highlight_recovery {
        return Ok(None);
    }
    Ok(Some(raw_preprocess_from_args(
        raw_nr,
        raw_ca,
        raw_ca_scales,
        raw_highlight_recovery,
    )?))
}

pub(crate) fn ba_backend_from_args(
    args: &StitchArgs,
) -> anyhow::Result<aurastitch_core::ba_backend::BaBackend> {
    match args.ba_backend.as_str() {
        "external" => {
            if args.ba_cmd.is_empty() {
                anyhow::bail!("--ba-backend external requires --ba-cmd <exe> [args...]");
            }
            Ok(aurastitch_core::ba_backend::BaBackend::ExternalProcess {
                cmd: args.ba_cmd.clone(),
                timeout_ms: args.ba_timeout_ms,
            })
        }
        "inproc" => Ok(aurastitch_core::ba_backend::BaBackend::InProcess),
        "noop" => Ok(aurastitch_core::ba_backend::BaBackend::Noop),
        other => anyhow::bail!("unsupported --ba-backend {other} (expected inproc|external|noop)"),
    }
}

pub(crate) fn default_project_path(args: &StitchArgs) -> anyhow::Result<PathBuf> {
    if let Some(p) = &args.project {
        return Ok(p.clone());
    }
    if let Some(p) = &args.write_project {
        return Ok(p.clone());
    }
    if let Some(out) = &args.output {
        let dir = out.parent().unwrap_or_else(|| Path::new("."));
        return Ok(dir.join("aurastitch.in-memory.project.json"));
    }
    Ok(std::env::current_dir()?.join("aurastitch.in-memory.project.json"))
}

pub(crate) fn default_cache_dir(args: &StitchArgs, project_path: &Path) -> PathBuf {
    args.cache_dir.clone().unwrap_or_else(|| {
        project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch-cache")
    })
}

/// Stable checkpoint/resume key over everything that changes final output
/// bytes: project JSON, output dims, and the effective GPU mode (a GPU tile and
/// a CPU tile must never be mixed into one resumed output).
pub(crate) fn checkpoint_job_key(
    kind: &str,
    project: &aurastitch_project::AuraProjectV1,
    w: u32,
    h: u32,
    gpu_on: bool,
) -> anyhow::Result<String> {
    use sha2::Digest as _;
    let mut p = project.clone();
    p.normalize_for_save();
    let mut hasher = sha2::Sha256::new();
    hasher.update(aurastitch_pipeline::RENDER_TILE_COMPATIBILITY.as_bytes());
    hasher.update(kind.as_bytes());
    hasher.update(&serde_json::to_vec(&p)?);
    hasher.update(w.to_le_bytes());
    hasher.update(h.to_le_bytes());
    hasher.update([u8::from(gpu_on)]);
    Ok(hex::encode(hasher.finalize()))
}

pub(crate) fn parse_gpu_selection(arg: &str) -> anyhow::Result<(bool, Option<String>)> {
    aurastitch_engine::parse::gpu_selection(arg)
}

pub(crate) fn resolve_project_path(project_dir: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        project_dir.join(p)
    }
}

pub(crate) fn abs_path_from_cwd(p: &Path) -> anyhow::Result<PathBuf> {
    let cwd = std::env::current_dir().context("current_dir")?;
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    Ok(std::fs::canonicalize(&abs).unwrap_or(abs))
}

pub(crate) fn diff_paths(path: &Path, base: &Path) -> Option<PathBuf> {
    use std::path::Component;

    if path.is_absolute() != base.is_absolute() {
        return None;
    }

    let path_c: Vec<Component<'_>> = path.components().collect();
    let base_c: Vec<Component<'_>> = base.components().collect();

    // If absolute, ensure we share the same prefix/root.
    if path.is_absolute() {
        let head_a: Vec<Component<'_>> = path_c
            .iter()
            .copied()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .collect();
        let head_b: Vec<Component<'_>> = base_c
            .iter()
            .copied()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .collect();
        if head_a != head_b {
            return None;
        }
    }

    let mut common = 0usize;
    while common < path_c.len() && common < base_c.len() && path_c[common] == base_c[common] {
        common += 1;
    }

    let mut out = PathBuf::new();
    for c in base_c.iter().skip(common) {
        if matches!(c, Component::Normal(_)) {
            out.push("..");
        }
    }
    for c in path_c.iter().skip(common) {
        match c {
            Component::Normal(os) => out.push(os),
            Component::CurDir => {}
            Component::ParentDir => out.push(".."),
            Component::Prefix(_) | Component::RootDir => {}
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    Some(out)
}

pub(crate) fn project_rel_path(project_dir: &Path, p: &Path) -> anyhow::Result<PathBuf> {
    // Interpret relative paths relative to current working directory, then store a path that can be
    // resolved relative to `project_dir`.
    let project_dir_abs = abs_path_from_cwd(project_dir)?;
    let target_abs = abs_path_from_cwd(p)?;
    Ok(diff_paths(&target_abs, &project_dir_abs).unwrap_or(target_abs))
}

pub(crate) fn normalize_engine_output_format(fmt: &str) -> Option<&'static str> {
    match fmt.trim().to_ascii_lowercase().as_str() {
        "png" => Some("png"),
        "png16" => Some("png16"),
        "jpg" | "jpeg" => Some("jpeg"),
        "tif" | "tiff" | "tiff16" => Some("tiff16"),
        "jxl" => Some("jxl"),
        "jxl16" => Some("jxl16"),
        "jp2" | "j2k" => Some("jp2"),
        _ => None,
    }
}

pub(crate) fn global_camera_sensor_db_path() -> anyhow::Result<PathBuf> {
    aurastitch_project::default_camera_sensor_db_path()
}

pub(crate) fn global_lens_db_path() -> anyhow::Result<PathBuf> {
    aurastitch_project::default_lens_db_path()
}

pub(crate) fn load_global_camera_sensor_db() -> anyhow::Result<aurastitch_project::CameraSensorDbV1>
{
    aurastitch_project::load_or_create_global_camera_sensor_db(None)
}

pub(crate) fn load_global_lens_db() -> anyhow::Result<aurastitch_project::LensDatabaseV1> {
    aurastitch_project::load_or_create_global_lens_db(None)
}

/// Validate the `--source` filter shared by the `lens-db list` and
/// `camera-db list` subcommands.
pub(crate) fn db_source_filter(source: &str) -> anyhow::Result<&'static str> {
    match source {
        "all" => Ok("all"),
        "user" => Ok("user"),
        "factory" => Ok("factory"),
        other => anyhow::bail!("invalid --source '{other}' (expected all|user|factory)"),
    }
}

pub(crate) fn parse_cache_compression(
    s: &str,
) -> anyhow::Result<aurastitch_cache::CacheCompression> {
    match s.trim().to_ascii_lowercase().as_str() {
        "none" | "off" => Ok(aurastitch_cache::CacheCompression::None),
        "deflate" => Ok(aurastitch_cache::CacheCompression::Deflate),
        other => {
            anyhow::bail!("unsupported --cache-compression '{other}' (supported: none|deflate)")
        }
    }
}

pub(crate) fn parse_cache_verify_mode(
    s: &str,
) -> anyhow::Result<aurastitch_cache::CacheVerifyMode> {
    match s.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => Ok(aurastitch_cache::CacheVerifyMode::Off),
        "len" | "lenonly" | "length" => Ok(aurastitch_cache::CacheVerifyMode::LenOnly),
        "sha256" | "full" => Ok(aurastitch_cache::CacheVerifyMode::Sha256),
        other => anyhow::bail!("unsupported --cache-verify '{other}' (supported: off|len|sha256)"),
    }
}

pub(crate) fn configure_pipeline_cache(
    pipeline: &mut aurastitch_pipeline::Pipeline,
    compression: aurastitch_cache::CacheCompression,
    verify: aurastitch_cache::CacheVerifyMode,
    shared: bool,
) {
    pipeline.cache.set_compression(compression);
    pipeline.cache.set_verify_mode(verify);
    if shared {
        pipeline.cache.enable_shared_cache_mode();
    }
}

pub(crate) fn parse_ba_backend(s: &str) -> anyhow::Result<aurastitch_core::ba_backend::BaBackend> {
    aurastitch_engine::parse::ba_backend(s)
}

pub(crate) fn sha256_file_hex(path: &Path) -> anyhow::Result<String> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut h = sha2::Sha256::new();
    let mut buf = [0u8; 1024 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

pub(crate) fn validate_external_editor_approval(
    editor: &aurastitch_project::external_tools::ExternalEditorV1,
) -> anyhow::Result<()> {
    // Shared invariant (aurastitch-project::external_tools) so the CLI/handoff
    // path and the desktop direct-launch path enforce identical approved +
    // absolute-existing-file + stored-fingerprint-matches semantics.
    aurastitch_project::external_tools::validate_editor_launch_approval(editor)
}

pub(crate) fn link_or_copy_file(src: &Path, dst: &Path) -> anyhow::Result<()> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if dst.exists() {
        let _ = std::fs::remove_file(dst);
    }
    if std::fs::hard_link(src, dst).is_ok() {
        return Ok(());
    }
    std::fs::copy(src, dst)
        .with_context(|| format!("copy {} -> {}", src.display(), dst.display()))?;
    Ok(())
}

pub(crate) fn common_parent_dir(inputs: &[PathBuf]) -> Option<PathBuf> {
    let mut it = inputs.iter();
    let first = it.next()?;
    let parent = first.parent()?.to_path_buf();
    for p in it {
        if p.parent().map(|x| x.to_path_buf()) != Some(parent.clone()) {
            return None;
        }
    }
    Some(parent)
}

pub(crate) fn init_tracing(log_format: &str) {
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    let ring = LOG_CAPTURE
        .get_or_init(|| Arc::new(Mutex::new(LogRing::new(2000))))
        .clone();
    let make_writer = TeeMakeWriter { ring };
    if log_format.trim().eq_ignore_ascii_case("json") {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(make_writer)
            .json()
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(make_writer)
            .init();
    }
}
