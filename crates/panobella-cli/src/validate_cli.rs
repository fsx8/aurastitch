use anyhow::Context as _;
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValidationSeverityPolicy {
    /// Missing optional metadata/profile tags are warnings.
    #[default]
    Permissive,
    /// Missing expected metadata/profile tags are errors.
    PanobellaExport,
}

#[derive(Args, Debug, Clone, Default)]
pub struct ValidateArgs {
    /// Input file(s) or folder(s) to validate.
    #[arg(long, required = true)]
    pub input: Vec<PathBuf>,

    /// Recurse into subdirectories when validating a folder (default: true).
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    pub recursive: bool,

    /// Validation policy (default: permissive).
    #[arg(long, value_enum, default_value_t = ValidationSeverityPolicy::Permissive)]
    pub policy: ValidationSeverityPolicy,

    /// Require Photo Sphere / GPano tags when validating JPEG/TIFF.
    #[arg(long, default_value_t = false)]
    pub expect_photosphere: bool,

    /// Require ICC profile tags when validating JPEG/PNG/TIFF/DNG.
    #[arg(long, default_value_t = false)]
    pub expect_icc: bool,

    /// Output JSON report path (default: print to stdout).
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// Optional created_at timestamp to include in the JSON report.
    #[arg(long)]
    pub created_at: Option<String>,

    /// Exit non-zero when warnings are present.
    #[arg(long, default_value_t = false)]
    pub fail_on_warning: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationReportV1 {
    pub schema_version: u32,
    pub app_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub summary: ValidationSummaryV1,
    pub files: Vec<ValidationFileReportV1>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ValidationSummaryV1 {
    pub files_total: u32,
    pub files_ok: u32,
    pub errors: u32,
    pub warnings: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationFileReportV1 {
    pub path: String,
    pub kind: String,
    pub bytes: u64,
    pub ok: bool,
    #[serde(default)]
    pub issues: Vec<ValidationIssueV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<ValidationDetailsV1>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationIssueV1 {
    pub severity: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ValidationDetailsV1 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageDetailsV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiff: Option<TiffDetailsV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xmp: Option<XmpDetailsV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icc: Option<IccDetailsV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exr: Option<ExrDetailsV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panotools: Option<PanoToolsDetailsV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectDetailsV1>,
}

/// Project-level validation details (ADR-0032): the seam-constraint
/// sidecar is solve-affecting project state, so a missing or corrupt layer is
/// reported instead of the render path's silent clean recovery.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectDetailsV1 {
    pub images: usize,
    pub seam_constraints_present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seam_constraint_canvas: Option<(u32, u32)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seam_constraint_pins: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImageDetailsV1 {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct TiffDetailsV1 {
    pub flavor: String,
    pub storage: String,
    pub fully_decoded: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct XmpDetailsV1 {
    pub photosphere_equirect: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpano_projection_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpano_full_width_pixels: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpano_full_height_pixels: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IccDetailsV1 {
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_len: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExrDetailsV1 {
    pub headers: u32,
    pub has_chromaticities: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanoToolsDetailsV1 {
    pub images: u32,
    pub control_points: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pano_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pano_height: Option<u32>,
}

pub fn run_validate(args: ValidateArgs) -> anyhow::Result<()> {
    let report = validate_to_report(&args)?;
    let summary = report.summary.clone();
    if summary.errors > 0 || (args.fail_on_warning && summary.warnings > 0) {
        // Still print the report; caller decides what to do with it.
        write_report(&report, args.out.as_ref())?;
        // Exit code 3 distinguishes "found issues" from a crash (exit 1) so
        // scripts can react differently.
        return Err(crate::ExitCodeError::new(
            3,
            format!(
                "validation failed: {} error(s), {} warning(s)",
                summary.errors, summary.warnings
            ),
        )
        .into());
    }
    write_report(&report, args.out.as_ref())?;
    Ok(())
}

pub fn validate_to_report(args: &ValidateArgs) -> anyhow::Result<ValidationReportV1> {
    let inputs = collect_input_files(&args.input, args.recursive)?;
    if inputs.media.is_empty() && inputs.projects.is_empty() {
        // An input glob that matched nothing supported must not report a
        // vacuous success (CI gates silently passed on a bad glob).
        anyhow::bail!(
            "no supported files found in {} input(s); a validation run needs at least one file",
            args.input.len()
        );
    }

    let mut reports = Vec::with_capacity(inputs.media.len() + inputs.projects.len());
    let mut summary = ValidationSummaryV1::default();
    for path in inputs.media {
        // A file that cannot even be parsed is exactly what this report
        // exists to surface: record it as an error issue and keep going, so
        // one corrupt PNG no longer aborts the batch (no report, remaining
        // files unchecked, exit 1 instead of the documented exit 3).
        let r = match validate_one(&path, args) {
            Ok(r) => r,
            Err(e) => {
                summary.files_total = summary.files_total.saturating_add(1);
                summary.errors = summary.errors.saturating_add(1);
                reports.push(ValidationFileReportV1 {
                    path: path.display().to_string(),
                    kind: path
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase(),
                    bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    ok: false,
                    issues: vec![ValidationIssueV1 {
                        severity: "error".to_string(),
                        code: "decode_failed".to_string(),
                        message: format!("file could not be validated: {e:#}"),
                    }],
                    details: None,
                });
                continue;
            }
        };
        summary.files_total = summary.files_total.saturating_add(1);
        if r.ok {
            summary.files_ok = summary.files_ok.saturating_add(1);
        }
        for issue in &r.issues {
            match issue.severity.as_str() {
                "error" => summary.errors = summary.errors.saturating_add(1),
                "warning" => summary.warnings = summary.warnings.saturating_add(1),
                _ => {}
            }
        }
        reports.push(r);
    }

    // Native and recognized legacy projects receive seam-constraint checks.
    for path in inputs.projects {
        let r = validate_project_seam_constraints(&path, args);
        summary.files_total = summary.files_total.saturating_add(1);
        if r.ok {
            summary.files_ok = summary.files_ok.saturating_add(1);
        }
        for issue in &r.issues {
            match issue.severity.as_str() {
                "error" => summary.errors = summary.errors.saturating_add(1),
                "warning" => summary.warnings = summary.warnings.saturating_add(1),
                _ => {}
            }
        }
        reports.push(r);
    }

    Ok(ValidationReportV1 {
        schema_version: 1,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        created_at: args.created_at.clone(),
        summary,
        files: reports,
    })
}

fn is_native_project_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            // The `aurastitch` endings are the old name's (ADR-0066).
            [
                "panobella",
                "panobella-project",
                "aurastitch",
                "aurastitch-project",
            ]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// Validate a project's seam-constraint layer: the sidecar must exist, decode,
/// and match its declared dimensions + content hash. The renderer drops a
/// missing sidecar cleanly, but the user should hear about it —
/// solve-affecting edits silently vanishing is the ADR-0006 hazard.
fn validate_project_seam_constraints(path: &Path, args: &ValidateArgs) -> ValidationFileReportV1 {
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut issues: Vec<ValidationIssueV1> = Vec::new();
    let mut details = ProjectDetailsV1 {
        images: 0,
        seam_constraints_present: false,
        seam_constraint_canvas: None,
        seam_constraint_pins: None,
    };

    match panobella_project::PanobellaProjectV1::load_json(path) {
        Ok(project) => {
            details.images = project.images.len();
            if let Some(sc) = project.seam_constraints.as_ref() {
                details.seam_constraints_present = true;
                details.seam_constraint_canvas = Some((sc.canvas_width, sc.canvas_height));
                let project_dir = path.parent().unwrap_or_else(|| Path::new("."));
                let sidecar = project_dir.join(&sc.layer.path);
                if !sidecar.is_file() {
                    issues.push(ValidationIssueV1 {
                        severity: severity_for_missing(args.policy).to_string(),
                        code: "seam_constraints.sidecar_missing".to_string(),
                        message: format!(
                            "seam constraint sidecar {} is missing (constraints drop at render)",
                            sc.layer.path.display()
                        ),
                    });
                } else {
                    match panobella_project::read_seam_constraint_asset_png(project_dir, sc) {
                        Ok(raster) => {
                            details.seam_constraint_pins =
                                Some(raster.pins.iter().filter(|v| **v != 0).count());
                        }
                        Err(e) => {
                            issues.push(ValidationIssueV1 {
                                severity: "error".to_string(),
                                code: "seam_constraints.corrupt".to_string(),
                                message: format!("seam constraint sidecar unreadable: {e}"),
                            });
                        }
                    }
                }
            }
        }
        Err(e) => {
            // Dedicated project extensions establish intent even for corrupt files.
            issues.push(ValidationIssueV1 {
                severity: "error".to_string(),
                code: "project.unreadable".to_string(),
                message: format!("project JSON unreadable: {e}"),
            });
        }
    }

    let ok = !issues.iter().any(|i| i.severity == "error");
    ValidationFileReportV1 {
        path: norm_path(path),
        kind: "project".to_string(),
        bytes,
        ok,
        issues,
        details: Some(ValidationDetailsV1 {
            project: Some(details),
            ..Default::default()
        }),
    }
}

fn write_report(report: &ValidationReportV1, out: Option<&PathBuf>) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(report)?;
    if let Some(p) = out {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(p, &bytes)
            .with_context(|| format!("write validation report {}", p.display()))?;
    } else {
        println!("{}", String::from_utf8_lossy(&bytes));
    }
    Ok(())
}

#[derive(Default)]
struct ValidationInputs {
    media: Vec<PathBuf>,
    projects: Vec<PathBuf>,
}

impl ValidationInputs {
    fn collect_file(&mut self, path: &Path) {
        if is_native_project_path(path) {
            self.projects.push(path.to_path_buf());
        } else if is_supported_validation_path(path) {
            self.media.push(path.to_path_buf());
        }
    }

    fn collect_legacy_project(&mut self, path: &Path) {
        if panobella_project::PanobellaProjectV1::load_json(path).is_ok() {
            self.projects.push(path.to_path_buf());
        }
    }
}

fn collect_input_files(inputs: &[PathBuf], recursive: bool) -> anyhow::Result<ValidationInputs> {
    let mut out = ValidationInputs::default();
    for p in inputs {
        if p.is_file() {
            if p.extension().and_then(|e| e.to_str()) == Some("json") {
                out.collect_legacy_project(p);
            } else {
                out.collect_file(p);
            }
            continue;
        }
        if p.is_dir() {
            let root = p.join("project.json");
            if root.is_file() {
                out.collect_legacy_project(&root);
            }
            // A non-recursive pass must not even traverse subdirectories
            // (deep output trees were walked to exhaustion just to filter
            // them out afterwards).
            let max_depth = if recursive { usize::MAX } else { 1 };
            let walker = WalkDir::new(p).follow_links(false).max_depth(max_depth);
            for entry in walker {
                let entry = entry?;
                if !entry.file_type().is_file() {
                    continue;
                }
                out.collect_file(entry.path());
            }
            continue;
        }
        anyhow::bail!("input path not found: {}", p.display());
    }
    out.media.sort();
    out.media.dedup();
    out.projects.sort();
    out.projects.dedup();
    Ok(out)
}

fn is_supported_validation_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "tif" | "tiff" | "dng" | "exr" | "pto" | "pts"
    )
}

fn norm_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn severity_for_missing(policy: ValidationSeverityPolicy) -> &'static str {
    match policy {
        ValidationSeverityPolicy::Permissive => "warning",
        ValidationSeverityPolicy::PanobellaExport => "error",
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn read_tiff_u16(bytes: &[u8], off: usize, le: bool) -> anyhow::Result<u16> {
    let b = bytes
        .get(off..off + 2)
        .ok_or_else(|| anyhow::anyhow!("unexpected EOF reading TIFF u16"))?;
    Ok(if le {
        u16::from_le_bytes([b[0], b[1]])
    } else {
        u16::from_be_bytes([b[0], b[1]])
    })
}

fn read_tiff_u32(bytes: &[u8], off: usize, le: bool) -> anyhow::Result<u32> {
    let b = bytes
        .get(off..off + 4)
        .ok_or_else(|| anyhow::anyhow!("unexpected EOF reading TIFF u32"))?;
    Ok(if le {
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    } else {
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    })
}

fn read_tiff_u64(bytes: &[u8], off: usize, le: bool) -> anyhow::Result<u64> {
    let b = bytes
        .get(off..off + 8)
        .ok_or_else(|| anyhow::anyhow!("unexpected EOF reading TIFF u64"))?;
    Ok(if le {
        u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    } else {
        u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    })
}

fn inspect_tiff_container(path: &Path) -> anyhow::Result<(TiffDetailsV1, Vec<ValidationIssueV1>)> {
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("read TIFF container {}", path.display()))?;
    let file_len = file.metadata()?.len();
    let mut bytes = [0u8; 16];
    file.read_exact(&mut bytes[..8])?;
    if bytes[2..4] == [43, 0] || bytes[2..4] == [0, 43] {
        file.read_exact(&mut bytes[8..])?;
    }
    let order = bytes
        .get(0..2)
        .ok_or_else(|| anyhow::anyhow!("TIFF header too short"))?;
    let le = match order {
        b"II" => true,
        b"MM" => false,
        _ => anyhow::bail!("invalid TIFF byte order marker"),
    };

    let magic = read_tiff_u16(&bytes, 2, le)?;
    let (flavor, ifd0_off, entry_count_bytes, entry_size) = match magic {
        42 => (
            "classic".to_string(),
            read_tiff_u32(&bytes, 4, le)? as u64,
            2usize,
            12usize,
        ),
        43 => {
            let offset_size = read_tiff_u16(&bytes, 4, le)?;
            let reserved = read_tiff_u16(&bytes, 6, le)?;
            if offset_size != 8 || reserved != 0 {
                anyhow::bail!("unsupported BigTIFF header layout");
            }
            (
                "big".to_string(),
                read_tiff_u64(&bytes, 8, le)?,
                8usize,
                20usize,
            )
        }
        other => anyhow::bail!("unsupported TIFF magic {other}"),
    };

    let ifd0_off: usize = ifd0_off
        .try_into()
        .map_err(|_| anyhow::anyhow!("TIFF IFD offset overflow"))?;
    if ifd0_off as u64 >= file_len {
        anyhow::bail!("TIFF first IFD points past end of file");
    }
    file.seek(SeekFrom::Start(ifd0_off as u64))?;
    let mut count_bytes = [0u8; 8];
    file.read_exact(&mut count_bytes[..entry_count_bytes])?;
    let entry_count = if entry_count_bytes == 2 {
        read_tiff_u16(&count_bytes, 0, le)? as u64
    } else {
        read_tiff_u64(&count_bytes, 0, le)?
    };
    let entries_start = ifd0_off + entry_count_bytes;
    let entries_len = (entry_count as usize)
        .checked_mul(entry_size)
        .ok_or_else(|| anyhow::anyhow!("TIFF entry table overflow"))?;
    let entries_end = entries_start
        .checked_add(entries_len)
        .ok_or_else(|| anyhow::anyhow!("TIFF entry range overflow"))?;
    if entries_end as u64 > file_len {
        anyhow::bail!("TIFF entry table extends past end of file");
    }

    let mut has_tile_layout = false;
    let mut has_tile_offsets = false;
    let mut has_tile_counts = false;
    let mut has_strip_layout = false;
    let mut has_strip_offsets = false;
    let mut has_strip_counts = false;
    for _ in 0..entry_count as usize {
        let mut entry = [0u8; 20];
        file.read_exact(&mut entry[..entry_size])?;
        let tag = read_tiff_u16(&entry, 0, le)?;
        match tag {
            273 => {
                has_strip_layout = true;
                has_strip_offsets = true;
            }
            279 => {
                has_strip_layout = true;
                has_strip_counts = true;
            }
            322..=324 => {
                has_tile_layout = true;
                if tag == 324 {
                    has_tile_offsets = true;
                }
            }
            325 => {
                has_tile_layout = true;
                has_tile_counts = true;
            }
            _ => {}
        }
    }

    let storage = match (has_tile_layout, has_strip_layout) {
        (true, true) => "mixed",
        (true, false) => "tiled",
        (false, true) => "stripped",
        (false, false) => "unknown",
    }
    .to_string();

    let mut issues = Vec::new();
    if storage == "mixed" {
        issues.push(ValidationIssueV1 {
            severity: "error".to_string(),
            code: "tiff.storage_mixed".to_string(),
            message: "TIFF mixes strip and tile bookkeeping tags".to_string(),
        });
    }
    if storage == "tiled" && (!has_tile_offsets || !has_tile_counts) {
        issues.push(ValidationIssueV1 {
            severity: "error".to_string(),
            code: "tiff.tile_tags_incomplete".to_string(),
            message: "TIFF tiled storage is missing tile offsets or byte counts".to_string(),
        });
    }
    if storage == "stripped" && (!has_strip_offsets || !has_strip_counts) {
        issues.push(ValidationIssueV1 {
            severity: "error".to_string(),
            code: "tiff.strip_tags_incomplete".to_string(),
            message: "TIFF stripped storage is missing strip offsets or byte counts".to_string(),
        });
    }

    Ok((
        TiffDetailsV1 {
            flavor,
            storage,
            fully_decoded: false,
        },
        issues,
    ))
}

// Decode every raster chunk while retaining the decoder's per-chunk limits.
fn decode_tiff_chunks(path: &Path) -> anyhow::Result<(u32, u32)> {
    decode_tiff_chunks_with_limits(path, tiff::decoder::Limits::default())
}

fn decode_tiff_chunks_with_limits(
    path: &Path,
    limits: tiff::decoder::Limits,
) -> anyhow::Result<(u32, u32)> {
    use tiff::decoder::{ChunkType, Decoder};
    use tiff::tags::Tag;
    let file = std::fs::File::open(path)?;
    let mut decoder = Decoder::new(std::io::BufReader::new(file))?.with_limits(limits);
    let mut dimensions = decoder.dimensions()?;
    anyhow::ensure!(dimensions.0 > 0 && dimensions.1 > 0, "empty TIFF image");
    if matches!(
        decoder.find_tag_unsigned::<u16>(Tag::Orientation)?,
        Some(5..=8)
    ) {
        dimensions = (dimensions.1, dimensions.0);
    }
    // The tiff crate documents planar chunk decoding as incomplete. Never
    // claim full validation for a file whose planes cannot be verified.
    if let Some(planar) = decoder.find_tag_unsigned::<u16>(Tag::PlanarConfiguration)? {
        anyhow::ensure!(planar == 1, "planar TIFF validation is unsupported");
    }
    let count = match decoder.get_chunk_type() {
        ChunkType::Strip => decoder.strip_count()?,
        ChunkType::Tile => decoder.tile_count()?,
    };
    anyhow::ensure!(count > 0, "TIFF contains no image chunks");
    for index in 0..count {
        decoder
            .read_chunk(index)
            .with_context(|| format!("decode TIFF chunk {index}"))?;
    }
    Ok(dimensions)
}

fn validate_one(path: &Path, args: &ValidateArgs) -> anyhow::Result<ValidationFileReportV1> {
    let bytes = std::fs::metadata(path)
        .with_context(|| format!("stat {}", path.display()))?
        .len();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut issues: Vec<ValidationIssueV1> = Vec::new();
    let mut details = ValidationDetailsV1::default();

    let kind = match ext.as_str() {
        "jpg" | "jpeg" => "jpeg",
        "png" => "png",
        "tif" | "tiff" => "tiff",
        "dng" => "dng",
        "exr" => "exr",
        "pto" => "pto",
        "pts" => "pts",
        other => other,
    }
    .to_string();

    // Structural decode / parse.
    match kind.as_str() {
        "pto" | "pts" => {
            let s = std::fs::read_to_string(path)
                .with_context(|| format!("read panotools text {}", path.display()))?;
            let doc = panobella_core::interop::pto::parse_pto(&s)
                .with_context(|| format!("parse panotools {}", path.display()))?;
            details.panotools = Some(PanoToolsDetailsV1 {
                images: doc.images.len() as u32,
                control_points: doc.control_points.len() as u32,
                pano_width: doc.panorama.width,
                pano_height: doc.panorama.height,
            });
        }
        "tiff" | "dng" => {
            let (mut tiff, tiff_issues) = inspect_tiff_container(path)?;
            issues.extend(tiff_issues);
            let (width, height) = if kind == "dng" {
                // DNG Bayer/CFA payloads require the RAW decoder.
                let img = panobella_core::input::load_any_image(path, None, None)
                    .with_context(|| format!("fully decode DNG {}", path.display()))?;
                (img.width(), img.height())
            } else {
                decode_tiff_chunks(path)
                    .with_context(|| format!("fully decode TIFF {}", path.display()))?
            };
            tiff.fully_decoded = true;
            details.tiff = Some(tiff);
            details.image = Some(ImageDetailsV1 { width, height });
        }
        _ => {
            // Validate that the file is decodable as an image (this exercises format structure).
            let (w, h) = panobella_core::input::load_image_dimensions(path)
                .with_context(|| format!("decode image header {}", path.display()))?;
            details.image = Some(ImageDetailsV1 {
                width: w,
                height: h,
            });
        }
    }

    // Metadata checks.
    if matches!(kind.as_str(), "jpeg" | "tiff" | "dng") {
        let meta = panobella_core::export::metadata::read_embedded_metadata(path)
            .with_context(|| format!("read embedded XMP {}", path.display()))?;
        if meta.format.is_some() {
            details.xmp = Some(XmpDetailsV1 {
                photosphere_equirect: meta.photosphere_equirect(),
                gpano_projection_type: meta.gpano.projection_type.clone(),
                gpano_full_width_pixels: meta.gpano.full_width_pixels,
                gpano_full_height_pixels: meta.gpano.full_height_pixels,
            });
        }

        if args.expect_photosphere && !meta.photosphere_equirect() {
            issues.push(ValidationIssueV1 {
                severity: severity_for_missing(args.policy).to_string(),
                code: "xmp.photosphere_missing".to_string(),
                message: "expected Photo Sphere / GPano tags (equirectangular)".to_string(),
            });
        }

        // If Photo Sphere tags are present, ensure dimensions are consistent.
        if meta.photosphere_equirect() {
            if let (Some(w), Some(h)) = (meta.image_width, meta.image_height) {
                let ok_dims = meta.gpano.full_width_pixels == Some(w)
                    && meta.gpano.full_height_pixels == Some(h)
                    && meta.gpano.cropped_area_image_width_pixels == Some(w)
                    && meta.gpano.cropped_area_image_height_pixels == Some(h)
                    && meta.gpano.cropped_area_left_pixels == Some(0)
                    && meta.gpano.cropped_area_top_pixels == Some(0);
                if !ok_dims {
                    issues.push(ValidationIssueV1 {
                        severity: "error".to_string(),
                        code: "xmp.gpano_dimension_mismatch".to_string(),
                        message: "GPano dimension tags do not match actual image dimensions"
                            .to_string(),
                    });
                }
            }
        }
    }

    // Profile tag checks.
    if matches!(kind.as_str(), "jpeg" | "png" | "tiff" | "dng") {
        let (profile_name, icc_bytes) = match kind.as_str() {
            "jpeg" => {
                let bytes = std::fs::read(path)?;
                (
                    None,
                    panobella_core::export::color_profile::jpeg_extract_icc(&bytes)?,
                )
            }
            "png" => {
                let bytes = std::fs::read(path)?;
                match panobella_core::export::color_profile::png_extract_iccp(&bytes)? {
                    Some((name, b)) => (Some(name), Some(b)),
                    None => (None, None),
                }
            }
            "tiff" | "dng" => (
                None,
                panobella_core::export::color_profile::tiff_extract_icc(path)?,
            ),
            _ => (None, None),
        };

        let present = icc_bytes.is_some();
        details.icc = Some(IccDetailsV1 {
            present,
            profile_name,
            bytes_len: icc_bytes.as_ref().map(|b| b.len() as u64),
            sha256: icc_bytes.as_ref().map(|b| sha256_hex(b)),
        });

        if args.expect_icc && !present {
            issues.push(ValidationIssueV1 {
                severity: severity_for_missing(args.policy).to_string(),
                code: "icc.missing".to_string(),
                message: "expected an embedded ICC profile".to_string(),
            });
        }
    }

    // EXR chromaticities validation.
    if kind == "exr" {
        let (w, h) = image::image_dimensions(path)
            .with_context(|| format!("decode EXR dimensions {}", path.display()))?;
        let meta = panobella_core::export::formats::exr::validate_exr_header(path, w, h)
            .with_context(|| format!("validate EXR header {}", path.display()))?;
        let headers = meta.headers.len() as u32;
        let has_chromaticities = meta
            .headers
            .first()
            .and_then(|hdr| hdr.shared_attributes.chromaticities)
            .is_some();
        details.exr = Some(ExrDetailsV1 {
            headers,
            has_chromaticities,
        });
        if headers != 1 {
            issues.push(ValidationIssueV1 {
                severity: "error".to_string(),
                code: "exr.headers".to_string(),
                message: format!("expected a single EXR header, got {headers}"),
            });
        }
        if !has_chromaticities {
            issues.push(ValidationIssueV1 {
                severity: severity_for_missing(args.policy).to_string(),
                code: "exr.chromaticities_missing".to_string(),
                message: "expected EXR chromaticities metadata".to_string(),
            });
        }
    }

    let ok = !issues.iter().any(|i| i.severity == "error");
    Ok(ValidationFileReportV1 {
        path: norm_path(path),
        kind,
        bytes,
        ok,
        issues,
        details: Some(details),
    })
}

#[cfg(test)]
mod seam_constraints_tests {
    use super::*;

    #[test]
    fn tiff_validation_decodes_all_strips_with_bounded_memory() {
        use tiff::encoder::{colortype, Compression, TiffEncoder};
        use tiff::tags::Tag;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("strips.tif");
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut encoder = TiffEncoder::new(file)
                .unwrap()
                .with_compression(Compression::Deflate(Default::default()));
            let mut image = encoder.new_image::<colortype::RGB16>(256, 8).unwrap();
            image.rows_per_strip(1).unwrap();
            image.encoder().write_tag(Tag::Orientation, 6u16).unwrap();
            image.write_data(&vec![42u16; 256 * 3 * 8]).unwrap();
        }
        let mut limits = tiff::decoder::Limits::default();
        limits.decoding_buffer_size = 2048;
        let file = std::fs::File::open(&path).unwrap();
        let mut whole = tiff::decoder::Decoder::new(file)
            .unwrap()
            .with_limits(limits.clone());
        assert!(whole.read_image().is_err());
        assert_eq!(
            decode_tiff_chunks_with_limits(&path, limits.clone()).unwrap(),
            (8, 256)
        );
        let mut d = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let offsets = d
            .find_tag_unsigned_vec::<u64>(Tag::StripOffsets)
            .unwrap()
            .unwrap();
        drop(d);
        let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        use std::io::Write;
        f.seek(SeekFrom::Start(*offsets.last().unwrap())).unwrap();
        f.write_all(&[0xff; 16]).unwrap();
        drop(f);
        assert!(
            decode_tiff_chunks_with_limits(&path, limits).is_err(),
            "last strip corruption must be detected"
        );
    }

    #[test]
    fn project_only_validation_is_not_vacuous() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project.json");
        std::fs::write(&project, r#"{"version": 1, "images": []}"#).unwrap();
        let args = ValidateArgs {
            input: vec![project],
            ..Default::default()
        };
        let report = validate_to_report(&args).unwrap();
        assert_eq!(report.summary.files_total, 1);
        assert_eq!(report.files[0].kind, "project");
        let unrelated = dir.path().join("other.json");
        std::fs::write(&unrelated, r#"{"unrelated": true}"#).unwrap();
        assert!(validate_to_report(&ValidateArgs {
            input: vec![unrelated],
            ..Default::default()
        })
        .is_err());
    }

    fn project_json_with_constraints(sidecar_name: &str) -> String {
        format!(
            r#"{{
                "version": 1,
                "images": [],
                "seam_constraints": {{
                    "canvas_width": 4,
                    "canvas_height": 2,
                    "layer": {{
                        "path": "assets/{sidecar_name}",
                        "content_hash": "placeholder",
                        "width": 4,
                        "height": 2
                    }}
                }}
            }}"#
        )
    }

    fn write_sidecar(dir: &Path, name: &str) {
        let raster = panobella_project::SeamConstraintRasterV1 {
            canvas_width: 4,
            canvas_height: 2,
            pins: vec![0, 1, 0, 0, 0, 0, 2, 0],
        };
        let sc = panobella_project::write_seam_constraint_asset_png(dir, &raster).unwrap();
        std::fs::rename(dir.join(&sc.layer.path), dir.join("assets").join(name)).unwrap();
    }

    #[test]
    fn missing_sidecar_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        std::fs::write(
            dir.path().join("project.json"),
            project_json_with_constraints("seam_constraints_gone.png"),
        )
        .unwrap();
        let report = validate_project_seam_constraints(
            &dir.path().join("project.json"),
            &ValidateArgs {
                policy: ValidationSeverityPolicy::PanobellaExport,
                ..Default::default()
            },
        );
        assert!(!report.ok);
        assert!(report
            .issues
            .iter()
            .any(|i| i.code == "seam_constraints.sidecar_missing"));
        let details = report.details.unwrap().project.unwrap();
        assert!(details.seam_constraints_present);
        assert_eq!(details.seam_constraint_canvas, Some((4, 2)));
    }

    #[test]
    fn corrupt_sidecar_hash_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        write_sidecar(dir.path(), "layer.png");
        std::fs::write(
            dir.path().join("project.json"),
            project_json_with_constraints("layer.png"),
        )
        .unwrap();
        let report = validate_project_seam_constraints(
            &dir.path().join("project.json"),
            &ValidateArgs {
                policy: ValidationSeverityPolicy::PanobellaExport,
                ..Default::default()
            },
        );
        assert!(!report.ok);
        assert!(report
            .issues
            .iter()
            .any(|i| i.code == "seam_constraints.corrupt"));
    }

    #[test]
    fn intact_sidecar_passes_with_pin_count() {
        let dir = tempfile::tempdir().unwrap();
        let raster = panobella_project::SeamConstraintRasterV1 {
            canvas_width: 4,
            canvas_height: 2,
            pins: vec![0, 1, 0, 0, 0, 0, 2, 0],
        };
        let sc = panobella_project::write_seam_constraint_asset_png(dir.path(), &raster).unwrap();
        let name = sc
            .layer
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let project = format!(
            r#"{{"version": 1, "images": [], "seam_constraints": {{
                "canvas_width": 4, "canvas_height": 2,
                "layer": {{"path": "assets/{name}", "content_hash": "{}", "width": 4, "height": 2}}
            }}}}"#,
            sc.layer.content_hash.as_deref().unwrap_or("")
        );
        std::fs::write(dir.path().join("project.json"), project).unwrap();
        let report = validate_project_seam_constraints(
            &dir.path().join("project.json"),
            &ValidateArgs {
                policy: ValidationSeverityPolicy::PanobellaExport,
                ..Default::default()
            },
        );
        assert!(report.ok, "{:?}", report.issues);
        let details = report.details.unwrap().project.unwrap();
        assert_eq!(details.seam_constraint_pins, Some(2));
    }

    #[test]
    fn constraint_free_project_is_ok_and_non_project_json_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("project.json"),
            r#"{"version": 1, "images": []}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("other.json"), r#"{"unrelated": true}"#).unwrap();
        let inputs = collect_input_files(&[dir.path().to_path_buf()], false)
            .unwrap()
            .projects;
        assert_eq!(inputs, vec![dir.path().join("project.json")]);
        let report = validate_project_seam_constraints(
            &dir.path().join("project.json"),
            &ValidateArgs {
                policy: ValidationSeverityPolicy::PanobellaExport,
                ..Default::default()
            },
        );
        assert!(report.ok);
        let details = report.details.unwrap().project.unwrap();
        assert!(!details.seam_constraints_present);
    }
}
