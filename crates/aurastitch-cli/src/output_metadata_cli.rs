use anyhow::Context as _;
use clap::{Args, Subcommand, ValueEnum};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use aurastitch_core::export::metadata::{
    next_backup_path, read_embedded_metadata, verify_expected_metadata_subset,
    write_embedded_metadata, EmbeddedMetadata, EmbeddedMetadataFormat, GpsMetadata, OutputMetadata,
};

#[derive(Subcommand, Debug, Clone)]
pub enum OutputMetadataCommand {
    /// Inject Photo Sphere / GPano metadata into an existing JPEG or TIFF.
    Inject(InjectArgs),

    /// Repair heading/GPS/orientation metadata on an existing JPEG or TIFF.
    Repair(RepairArgs),

    /// Repair heading/GPS/orientation metadata for all supported files in a folder.
    BatchRepair(BatchRepairArgs),

    /// Read back and print supported metadata from an existing JPEG or TIFF.
    Verify(VerifyArgs),
}

#[derive(Args, Debug, Clone, Default)]
struct MetadataValueArgs {
    /// Set GPS latitude in degrees.
    #[arg(long, allow_hyphen_values = true)]
    lat_deg: Option<f64>,

    /// Set GPS longitude in degrees.
    #[arg(long, allow_hyphen_values = true)]
    lon_deg: Option<f64>,

    /// Set GPS altitude in meters.
    #[arg(long, allow_hyphen_values = true)]
    alt_m: Option<f64>,

    /// Set heading (yaw) in degrees. Normalized into [0, 360).
    #[arg(long, allow_hyphen_values = true)]
    heading_deg: Option<f64>,

    /// Set pitch in degrees.
    #[arg(long, allow_hyphen_values = true)]
    pitch_deg: Option<f64>,

    /// Set roll in degrees.
    #[arg(long, allow_hyphen_values = true)]
    roll_deg: Option<f64>,
}

#[derive(Args, Debug, Clone)]
pub struct InjectArgs {
    /// Input JPEG/TIFF path to modify in place.
    #[arg(long)]
    input: PathBuf,

    #[command(flatten)]
    values: MetadataValueArgs,

    /// Read back metadata after writing and fail if expected tags are missing (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    verify: bool,

    /// Write a `.bak` sibling backup before modifying the file (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    backup: bool,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataRepairPreset {
    InitialHeading,
    MissingGps,
    LevelOrientation,
}

#[derive(Args, Debug, Clone)]
pub struct RepairArgs {
    /// Input JPEG/TIFF path to modify in place.
    #[arg(long)]
    input: PathBuf,

    /// Apply one or more repair presets.
    #[arg(long, value_enum)]
    preset: Vec<MetadataRepairPreset>,

    #[command(flatten)]
    values: MetadataValueArgs,

    /// Ensure Photo Sphere / GPano tags are present after the repair.
    #[arg(long, default_value_t = false)]
    photosphere: bool,

    /// Read back metadata after writing and fail if expected tags are missing (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    verify: bool,

    /// Write a `.bak` sibling backup before modifying the file (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    backup: bool,
}

#[derive(Args, Debug, Clone)]
pub struct BatchRepairArgs {
    /// Folder containing JPEG/TIFF outputs to repair.
    #[arg(long)]
    input_dir: PathBuf,

    /// Recurse into subdirectories (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    recursive: bool,

    /// Apply one or more repair presets.
    #[arg(long, value_enum)]
    preset: Vec<MetadataRepairPreset>,

    #[command(flatten)]
    values: MetadataValueArgs,

    /// Ensure Photo Sphere / GPano tags are present after the repair.
    #[arg(long, default_value_t = false)]
    photosphere: bool,

    /// Read back metadata after writing and fail if expected tags are missing (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    verify: bool,

    /// Write a `.bak` sibling backup before modifying the file (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    backup: bool,
}

#[derive(Args, Debug, Clone)]
pub struct VerifyArgs {
    /// Input JPEG/TIFF path to inspect.
    #[arg(long)]
    input: PathBuf,
}

#[derive(Debug, Clone)]
struct MetadataWritePlan {
    metadata: OutputMetadata,
    photosphere: bool,
}

pub fn run_output_metadata(command: OutputMetadataCommand) -> anyhow::Result<()> {
    match command {
        OutputMetadataCommand::Inject(args) => run_inject(args),
        OutputMetadataCommand::Repair(args) => run_repair(args),
        OutputMetadataCommand::BatchRepair(args) => run_batch_repair(args),
        OutputMetadataCommand::Verify(args) => run_verify(args),
    }
}

fn run_inject(args: InjectArgs) -> anyhow::Result<()> {
    let current = read_embedded_metadata(&args.input)?;
    let mut target = current.metadata.clone();
    apply_direct_value_overrides(&mut target, &args.values)?;
    let updated = write_with_backup_and_verify(
        &args.input,
        MetadataWritePlan {
            metadata: target,
            photosphere: true,
        },
        args.backup,
        args.verify,
    )?;
    print_metadata_json(&updated)?;
    Ok(())
}

fn run_repair(args: RepairArgs) -> anyhow::Result<()> {
    let current = read_embedded_metadata(&args.input)?;
    let plan = build_repair_plan(&current, &args.values, &args.preset, args.photosphere)?;
    if plan.metadata == current.metadata && plan.photosphere == current.photosphere_equirect() {
        anyhow::bail!("no metadata changes requested");
    }
    let updated = write_with_backup_and_verify(&args.input, plan, args.backup, args.verify)?;
    print_metadata_json(&updated)?;
    Ok(())
}

fn run_batch_repair(args: BatchRepairArgs) -> anyhow::Result<()> {
    if !args.input_dir.is_dir() {
        anyhow::bail!(
            "batch repair input directory not found: {}",
            args.input_dir.display()
        );
    }

    let mut files = Vec::new();
    let walker = WalkDir::new(&args.input_dir).follow_links(false);
    for entry in walker {
        let entry = entry?;
        if !args.recursive && entry.depth() > 1 {
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if is_supported_metadata_path(path) {
            files.push(path.to_path_buf());
        }
    }
    files.sort();
    if files.is_empty() {
        anyhow::bail!("no JPEG/TIFF files found in {}", args.input_dir.display());
    }

    let mut updated = Vec::new();
    for path in files {
        let current = read_embedded_metadata(&path)
            .with_context(|| format!("read existing metadata from {}", path.display()))?;
        let plan = build_repair_plan(&current, &args.values, &args.preset, args.photosphere)?;
        if plan.metadata == current.metadata && plan.photosphere == current.photosphere_equirect() {
            continue;
        }
        let result = write_with_backup_and_verify(&path, plan, args.backup, args.verify)
            .with_context(|| format!("repair metadata for {}", path.display()))?;
        updated.push((path, result));
    }

    if updated.is_empty() {
        anyhow::bail!("no metadata changes were necessary");
    }

    let summary = serde_json::json!({
        "updated_files": updated.len(),
        "files": updated
            .into_iter()
            .map(|(path, meta)| serde_json::json!({
                "path": path.display().to_string(),
                "metadata": metadata_to_json(&meta),
            }))
            .collect::<Vec<_>>(),
    });
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

fn run_verify(args: VerifyArgs) -> anyhow::Result<()> {
    let meta = read_embedded_metadata(&args.input)?;
    print_metadata_json(&meta)?;
    Ok(())
}

fn build_repair_plan(
    current: &EmbeddedMetadata,
    values: &MetadataValueArgs,
    presets: &[MetadataRepairPreset],
    force_photosphere: bool,
) -> anyhow::Result<MetadataWritePlan> {
    let mut target = current.metadata.clone();
    let direct_gps = parse_requested_gps(values)?;
    let has_pitch_override = values.pitch_deg.is_some();
    let has_roll_override = values.roll_deg.is_some();
    let missing_gps_requested = presets.contains(&MetadataRepairPreset::MissingGps);

    for preset in presets {
        match preset {
            MetadataRepairPreset::InitialHeading => {
                let heading = values.heading_deg.ok_or_else(|| {
                    anyhow::anyhow!("--preset initial-heading requires --heading-deg")
                })?;
                target.heading_deg = Some(normalize_heading_deg(heading)?);
            }
            MetadataRepairPreset::MissingGps => {
                if current.metadata.gps.is_none() {
                    let gps = direct_gps.clone().ok_or_else(|| {
                        anyhow::anyhow!("--preset missing-gps requires --lat-deg and --lon-deg")
                    })?;
                    target.gps = Some(gps);
                }
            }
            MetadataRepairPreset::LevelOrientation => {
                if !has_pitch_override {
                    target.pitch_deg = Some(0.0);
                }
                if !has_roll_override {
                    target.roll_deg = Some(0.0);
                }
            }
        }
    }

    if let Some(gps) = direct_gps {
        if missing_gps_requested && current.metadata.gps.is_some() {
            // Keep existing GPS when the user explicitly asked for the "missing GPS" preset.
        } else {
            target.gps = Some(gps);
        }
    }
    if let Some(heading) = values.heading_deg {
        target.heading_deg = Some(normalize_heading_deg(heading)?);
    }
    if let Some(pitch) = values.pitch_deg {
        target.pitch_deg = Some(validate_finite_angle("pitch", pitch)?);
    }
    if let Some(roll) = values.roll_deg {
        target.roll_deg = Some(validate_finite_angle("roll", roll)?);
    }

    Ok(MetadataWritePlan {
        metadata: target,
        photosphere: force_photosphere || current.photosphere_equirect(),
    })
}

fn apply_direct_value_overrides(
    target: &mut OutputMetadata,
    values: &MetadataValueArgs,
) -> anyhow::Result<()> {
    if let Some(gps) = parse_requested_gps(values)? {
        target.gps = Some(gps);
    }
    if let Some(heading) = values.heading_deg {
        target.heading_deg = Some(normalize_heading_deg(heading)?);
    }
    if let Some(pitch) = values.pitch_deg {
        target.pitch_deg = Some(validate_finite_angle("pitch", pitch)?);
    }
    if let Some(roll) = values.roll_deg {
        target.roll_deg = Some(validate_finite_angle("roll", roll)?);
    }
    Ok(())
}

fn parse_requested_gps(values: &MetadataValueArgs) -> anyhow::Result<Option<GpsMetadata>> {
    let has_lat = values.lat_deg.is_some();
    let has_lon = values.lon_deg.is_some();
    let has_alt = values.alt_m.is_some();
    if !(has_lat || has_lon || has_alt) {
        return Ok(None);
    }
    let lat = values
        .lat_deg
        .ok_or_else(|| anyhow::anyhow!("--lat-deg is required when setting GPS metadata"))?;
    let lon = values
        .lon_deg
        .ok_or_else(|| anyhow::anyhow!("--lon-deg is required when setting GPS metadata"))?;
    validate_gps(lat, lon, values.alt_m)?;
    Ok(Some(GpsMetadata {
        lat_deg: lat,
        lon_deg: lon,
        alt_m: values.alt_m,
    }))
}

fn validate_gps(lat: f64, lon: f64, alt: Option<f64>) -> anyhow::Result<()> {
    if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
        anyhow::bail!("latitude must be finite and within [-90, 90]");
    }
    if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
        anyhow::bail!("longitude must be finite and within [-180, 180]");
    }
    if let Some(alt) = alt {
        if !alt.is_finite() {
            anyhow::bail!("altitude must be finite");
        }
    }
    Ok(())
}

fn validate_finite_angle(label: &str, value: f64) -> anyhow::Result<f64> {
    if !value.is_finite() {
        anyhow::bail!("{label} must be finite");
    }
    Ok(value)
}

fn normalize_heading_deg(value: f64) -> anyhow::Result<f64> {
    let value = validate_finite_angle("heading", value)?;
    let normalized = value.rem_euclid(360.0);
    if normalized == 360.0 {
        Ok(0.0)
    } else {
        Ok(normalized)
    }
}

fn is_supported_metadata_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "tif" | "tiff"
            )
        })
        .unwrap_or(false)
}

fn write_with_backup_and_verify(
    path: &Path,
    plan: MetadataWritePlan,
    backup: bool,
    verify: bool,
) -> anyhow::Result<EmbeddedMetadata> {
    if backup {
        let backup_path = next_backup_path(path);
        std::fs::copy(path, &backup_path).with_context(|| {
            format!(
                "write backup {} before metadata update",
                backup_path.display()
            )
        })?;
    }

    let updated = write_embedded_metadata(path, &plan.metadata, plan.photosphere)?;
    if verify {
        verify_expected_metadata_subset(&updated, &plan.metadata, plan.photosphere)?;
    }
    Ok(updated)
}

fn metadata_to_json(meta: &EmbeddedMetadata) -> serde_json::Value {
    serde_json::json!({
        "format": match meta.format {
            Some(EmbeddedMetadataFormat::Jpeg) => "jpeg",
            Some(EmbeddedMetadataFormat::Tiff) => "tiff",
            None => "unknown",
        },
        "image_width": meta.image_width,
        "image_height": meta.image_height,
        "photosphere_equirect": meta.photosphere_equirect(),
        "metadata": {
            "gps": meta.metadata.gps.as_ref().map(|gps| serde_json::json!({
                "lat_deg": gps.lat_deg,
                "lon_deg": gps.lon_deg,
                "alt_m": gps.alt_m,
            })),
            "heading_deg": meta.metadata.heading_deg,
            "pitch_deg": meta.metadata.pitch_deg,
            "roll_deg": meta.metadata.roll_deg,
        },
        "gpano": {
            "projection_type": meta.gpano.projection_type.clone(),
            "use_panorama_viewer": meta.gpano.use_panorama_viewer,
            "full_width_pixels": meta.gpano.full_width_pixels,
            "full_height_pixels": meta.gpano.full_height_pixels,
            "cropped_area_image_width_pixels": meta.gpano.cropped_area_image_width_pixels,
            "cropped_area_image_height_pixels": meta.gpano.cropped_area_image_height_pixels,
            "cropped_area_left_pixels": meta.gpano.cropped_area_left_pixels,
            "cropped_area_top_pixels": meta.gpano.cropped_area_top_pixels,
            "stitching_software": meta.gpano.stitching_software.clone(),
        }
    })
}

fn print_metadata_json(meta: &EmbeddedMetadata) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(&metadata_to_json(meta))?);
    Ok(())
}
