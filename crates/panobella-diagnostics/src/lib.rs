#![forbid(unsafe_code)]
//! Shared diagnostics utilities: stable error codes + user-facing guidance,
//! plus the shared bundle-entry redaction (`redact`).

pub mod crash;
pub mod redact;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    // IO
    IoRead,
    IoWrite,
    // Images
    ImageDecode,
    ImageUnsupportedFormat,
    // Project/config
    ProjectInvalid,
    InputsNotEnough,
    // Alignment
    AlignInsufficientImages,
    AlignFeatureDetection,
    AlignPairMatching,
    AlignDisconnectedGraph,
    AlignOptimization,
    AlignDualFisheye,
    AlignInvalidControlPoints,
    // Calibration
    CalibInsufficientCoverage,
    CalibLowTexture,
    CalibInconsistentExif,
    // Render/export
    RenderFailed,
    ExportFailed,
    // GPU
    GpuUnavailable,
    // Generic
    Cancelled,
    Internal,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::IoRead => "AS-IO-READ",
            ErrorCode::IoWrite => "AS-IO-WRITE",
            ErrorCode::ImageDecode => "AS-IMG-DECODE",
            ErrorCode::ImageUnsupportedFormat => "AS-IMG-FORMAT",
            ErrorCode::ProjectInvalid => "AS-PROJECT-INVALID",
            ErrorCode::InputsNotEnough => "AS-INPUTS-NOT-ENOUGH",
            ErrorCode::AlignInsufficientImages => "AS-ALIGN-INSUFFICIENT-IMAGES",
            ErrorCode::AlignFeatureDetection => "AS-ALIGN-FEATURE-DETECT",
            ErrorCode::AlignPairMatching => "AS-ALIGN-PAIR-MATCH",
            ErrorCode::AlignDisconnectedGraph => "AS-ALIGN-DISCONNECTED",
            ErrorCode::AlignOptimization => "AS-ALIGN-OPTIMIZATION",
            ErrorCode::AlignDualFisheye => "AS-ALIGN-DUAL-FISHEYE",
            ErrorCode::AlignInvalidControlPoints => "AS-ALIGN-INVALID-CPS",
            ErrorCode::CalibInsufficientCoverage => "AS-CALIB-COVERAGE",
            ErrorCode::CalibLowTexture => "AS-CALIB-LOW-TEXTURE",
            ErrorCode::CalibInconsistentExif => "AS-CALIB-INCONSISTENT-EXIF",
            ErrorCode::RenderFailed => "AS-RENDER-FAILED",
            ErrorCode::ExportFailed => "AS-EXPORT-FAILED",
            ErrorCode::GpuUnavailable => "AS-GPU-UNAVAILABLE",
            ErrorCode::Cancelled => "AS-CANCELLED",
            ErrorCode::Internal => "AS-INTERNAL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guidance {
    pub what_happened: String,
    #[serde(default)]
    pub likely_causes: Vec<String>,
    #[serde(default)]
    pub next_steps: Vec<String>,
}

pub fn guidance_for(code: ErrorCode) -> Guidance {
    match code {
        ErrorCode::IoRead => Guidance {
            what_happened: "A required file could not be read.".to_string(),
            likely_causes: vec![
                "The file path is wrong or the file was moved.".to_string(),
                "Insufficient permissions to read the file.".to_string(),
            ],
            next_steps: vec![
                "Verify the file exists and is readable.".to_string(),
                "If this is a project, relink the missing input(s) and save.".to_string(),
            ],
        },
        ErrorCode::IoWrite => Guidance {
            what_happened: "A file could not be written.".to_string(),
            likely_causes: vec![
                "The output directory does not exist.".to_string(),
                "Insufficient permissions or the disk is full.".to_string(),
            ],
            next_steps: vec![
                "Ensure the output directory exists and is writable.".to_string(),
                "Free disk space and try again.".to_string(),
            ],
        },
        ErrorCode::ImageDecode => Guidance {
            what_happened: "An image could not be decoded.".to_string(),
            likely_causes: vec![
                "The file is corrupted or incomplete.".to_string(),
                "The image format is not supported by this build.".to_string(),
            ],
            next_steps: vec![
                "Try re-exporting the source image (PNG/JPEG/TIFF).".to_string(),
                "Verify the file opens in another viewer.".to_string(),
            ],
        },
        ErrorCode::ImageUnsupportedFormat => Guidance {
            what_happened: "The image format is not supported.".to_string(),
            likely_causes: vec!["Unsupported extension/codec.".to_string()],
            next_steps: vec!["Convert inputs to PNG/JPEG/TIFF and retry.".to_string()],
        },
        ErrorCode::ProjectInvalid => Guidance {
            what_happened: "The project file is invalid or cannot be parsed.".to_string(),
            likely_causes: vec![
                "The JSON is malformed.".to_string(),
                "The project was produced by an incompatible version.".to_string(),
            ],
            next_steps: vec![
                "Validate the JSON file and fix syntax errors.".to_string(),
                "Try opening the project in the version that created it.".to_string(),
            ],
        },
        ErrorCode::InputsNotEnough => Guidance {
            what_happened: "Not enough inputs to run the operation.".to_string(),
            likely_causes: vec!["Only one image is enabled/available.".to_string()],
            next_steps: vec![
                "Add at least 2 images (or enable additional images) and retry.".to_string(),
            ],
        },
        ErrorCode::AlignInsufficientImages => Guidance {
            what_happened: "Alignment needs at least 2 images.".to_string(),
            likely_causes: vec!["Too few enabled images.".to_string()],
            next_steps: vec!["Enable more images and retry alignment.".to_string()],
        },
        ErrorCode::AlignFeatureDetection => Guidance {
            what_happened: "Feature detection failed during alignment.".to_string(),
            likely_causes: vec![
                "Images are extremely blurred/low-texture.".to_string(),
                "Out-of-memory or decode issues during feature extraction.".to_string(),
            ],
            next_steps: vec![
                "Try higher-resolution inputs or a different detector preset.".to_string(),
                "Add manual control points for difficult images.".to_string(),
            ],
        },
        ErrorCode::AlignPairMatching => Guidance {
            what_happened: "Pair matching failed during alignment.".to_string(),
            likely_causes: vec![
                "Insufficient overlap between adjacent images.".to_string(),
                "Large exposure differences reduce matching quality.".to_string(),
            ],
            next_steps: vec![
                "Check capture overlap; consider adding intermediate images.".to_string(),
                "Add manual control points across weak pairs.".to_string(),
            ],
        },
        ErrorCode::AlignDisconnectedGraph => Guidance {
            what_happened: "The match graph is disconnected; some images do not connect."
                .to_string(),
            likely_causes: vec![
                "A subset of images has no overlap with the rest.".to_string(),
                "Control points do not connect all images.".to_string(),
            ],
            next_steps: vec![
                "Add control points between the disconnected groups.".to_string(),
                "Disable/remove images that do not belong to this pano.".to_string(),
            ],
        },
        ErrorCode::AlignOptimization => Guidance {
            what_happened: "The optimizer failed to converge.".to_string(),
            likely_causes: vec![
                "Too many outliers or conflicting constraints.".to_string(),
                "Strong parallax or moving objects.".to_string(),
            ],
            next_steps: vec![
                "Inspect worst residuals and disable bad control points.".to_string(),
                "Try a different optimizer preset.".to_string(),
            ],
        },
        ErrorCode::AlignDualFisheye => Guidance {
            what_happened: "Dual-fisheye import/processing failed.".to_string(),
            likely_causes: vec!["Unsupported fisheye model or corrupted input.".to_string()],
            next_steps: vec!["Try a different dual-fisheye model preset.".to_string()],
        },
        ErrorCode::AlignInvalidControlPoints => Guidance {
            what_happened: "Control points are invalid.".to_string(),
            likely_causes: vec![
                "Control points reference missing images.".to_string(),
                "Control points contain non-finite coordinates.".to_string(),
            ],
            next_steps: vec![
                "Remove or fix invalid control points.".to_string(),
                "Re-run alignment.".to_string(),
            ],
        },
        ErrorCode::CalibInsufficientCoverage => Guidance {
            what_happened: "Calibration failed due to insufficient image coverage.".to_string(),
            likely_causes: vec![
                "Control points are concentrated in a small region (often near the center)."
                    .to_string(),
                "Too little overlap or too few frames for the intended calibration.".to_string(),
            ],
            next_steps: vec![
                "Capture a wider sweep with more overlap (include edges/corners).".to_string(),
                "Add manual control points across the frame, especially near edges.".to_string(),
            ],
        },
        ErrorCode::CalibLowTexture => Guidance {
            what_happened: "Calibration failed because there are too few reliable observations."
                .to_string(),
            likely_causes: vec![
                "Inputs have low texture / motion blur, reducing matchable features.".to_string(),
                "Too few images or too little overlap.".to_string(),
            ],
            next_steps: vec![
                "Use sharper images with more texture and consistent exposure.".to_string(),
                "Increase overlap and/or add manual control points.".to_string(),
            ],
        },
        ErrorCode::CalibInconsistentExif => Guidance {
            what_happened:
                "Calibration failed because EXIF metadata is inconsistent across inputs."
                    .to_string(),
            likely_causes: vec![
                "Mixed focal lengths / zoom changes during capture.".to_string(),
                "Images come from different lenses or camera bodies.".to_string(),
            ],
            next_steps: vec![
                "Re-capture with fixed focal length and the same lens.".to_string(),
                "Split the dataset by lens/focal length and calibrate separately.".to_string(),
            ],
        },
        ErrorCode::RenderFailed => Guidance {
            what_happened: "Rendering failed.".to_string(),
            likely_causes: vec![
                "Insufficient memory for the selected output size.".to_string(),
                "Invalid project settings or cached artifacts.".to_string(),
            ],
            next_steps: vec![
                "Try a smaller output size or preview render.".to_string(),
                "Clear cache for this project and retry.".to_string(),
            ],
        },
        ErrorCode::ExportFailed => Guidance {
            what_happened: "Export failed.".to_string(),
            likely_causes: vec![
                "Output format options are incompatible.".to_string(),
                "Disk permissions or space issues.".to_string(),
            ],
            next_steps: vec![
                "Try exporting as PNG/JPEG first.".to_string(),
                "Verify output path permissions and disk space.".to_string(),
            ],
        },
        ErrorCode::GpuUnavailable => Guidance {
            what_happened: "GPU acceleration is unavailable.".to_string(),
            likely_causes: vec![
                "No compatible GPU adapter found.".to_string(),
                "Driver issues or running in a headless environment.".to_string(),
            ],
            next_steps: vec![
                "Disable GPU mode and retry.".to_string(),
                "Update GPU drivers.".to_string(),
            ],
        },
        ErrorCode::Cancelled => Guidance {
            what_happened: "The operation was cancelled.".to_string(),
            likely_causes: Vec::new(),
            next_steps: vec!["Retry the operation.".to_string()],
        },
        ErrorCode::Internal => Guidance {
            what_happened: "An unexpected internal error occurred.".to_string(),
            likely_causes: vec!["Bug or unsupported input edge case.".to_string()],
            next_steps: vec![
                "Export a support bundle and include it with your bug report.".to_string(),
            ],
        },
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticInfo {
    pub code: String,
    #[serde(default)]
    pub stage: Option<String>,
    pub message: String,
    #[serde(default)]
    pub likely_causes: Vec<String>,
    #[serde(default)]
    pub next_steps: Vec<String>,
    #[serde(default)]
    pub identifiers: BTreeMap<String, String>,
}

impl DiagnosticInfo {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let g = guidance_for(code);
        Self {
            code: code.as_str().to_string(),
            stage: None,
            message: message.into(),
            likely_causes: g.likely_causes,
            next_steps: g.next_steps,
            identifiers: BTreeMap::new(),
        }
    }

    pub fn with_stage(mut self, stage: impl Into<String>) -> Self {
        self.stage = Some(stage.into());
        self
    }

    pub fn with_identifier(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.identifiers.insert(k.into(), v.into());
        self
    }

    pub fn format_user_message(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("{}: {}\n", self.code, self.message));
        if let Some(stage) = &self.stage {
            out.push_str(&format!("stage: {}\n", stage));
        }
        if !self.identifiers.is_empty() {
            out.push_str("identifiers:\n");
            for (k, v) in &self.identifiers {
                out.push_str(&format!("  {}: {}\n", k, v));
            }
        }
        if !self.likely_causes.is_empty() {
            out.push_str("likely causes:\n");
            for c in &self.likely_causes {
                out.push_str(&format!("  - {}\n", c));
            }
        }
        if !self.next_steps.is_empty() {
            out.push_str("next steps:\n");
            for s in &self.next_steps {
                out.push_str(&format!("  - {}\n", s));
            }
        }
        out.trim_end().to_string()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
pub struct DiagnosticError {
    pub code: String,
    pub message: String,
    #[source]
    pub source: Option<anyhow::Error>,
    pub info: DiagnosticInfo,
}

impl DiagnosticError {
    pub fn new(info: DiagnosticInfo) -> Self {
        let code = info.code.clone();
        let message = info.message.clone();
        Self {
            code,
            message,
            source: None,
            info,
        }
    }

    pub fn with_source(mut self, source: anyhow::Error) -> Self {
        self.source = Some(source);
        self
    }

    pub fn info(&self) -> &DiagnosticInfo {
        &self.info
    }
}

/// Best-effort conversion from an [`anyhow::Error`] into a stable diagnostic.
///
/// Callers can optionally provide a stage hint (pipeline stage name).
pub fn diagnose_anyhow(err: &anyhow::Error, stage_hint: Option<&str>) -> DiagnosticInfo {
    // Prefer typed, stable errors.
    for cause in err.chain() {
        if let Some(e) = cause.downcast_ref::<DiagnosticError>() {
            return e.info.clone();
        }
        if let Some(e) = cause.downcast_ref::<panobella_core::Error>() {
            return diagnose_core_error(e, stage_hint);
        }
        if let Some(e) = cause.downcast_ref::<panobella_core::alignment::AlignmentError>() {
            return diagnose_alignment_error(e, stage_hint);
        }
        if let Some(e) = cause.downcast_ref::<panobella_core::calibration::CalibrationError>() {
            return diagnose_calibration_error(e, stage_hint);
        }
        if let Some(e) = cause.downcast_ref::<std::io::Error>() {
            let code = match e.kind() {
                std::io::ErrorKind::NotFound
                | std::io::ErrorKind::PermissionDenied
                | std::io::ErrorKind::UnexpectedEof => ErrorCode::IoRead,
                _ => ErrorCode::IoRead,
            };
            let mut info = DiagnosticInfo::new(code, err.to_string());
            if let Some(stage) = stage_hint {
                info.stage = Some(stage.to_string());
            }
            return info;
        }
        if let Some(_e) = cause.downcast_ref::<image::ImageError>() {
            let mut info = DiagnosticInfo::new(ErrorCode::ImageDecode, err.to_string());
            if let Some(stage) = stage_hint {
                info.stage = Some(stage.to_string());
            }
            return info;
        }
        if let Some(_e) = cause.downcast_ref::<serde_json::Error>() {
            let mut info = DiagnosticInfo::new(ErrorCode::ProjectInvalid, err.to_string());
            if let Some(stage) = stage_hint {
                info.stage = Some(stage.to_string());
            }
            return info;
        }
    }

    // Heuristic fallback.
    let msg = err.to_string();
    let msg_lc = msg.to_ascii_lowercase();
    let code = if msg_lc.contains("cancel") {
        ErrorCode::Cancelled
    } else if msg_lc.contains("wgpu") || msg_lc.contains("adapter") {
        ErrorCode::GpuUnavailable
    } else if msg_lc.contains("export") {
        ErrorCode::ExportFailed
    } else if msg_lc.contains("render") {
        ErrorCode::RenderFailed
    } else {
        ErrorCode::Internal
    };

    let mut info = DiagnosticInfo::new(code, msg);
    if let Some(stage) = stage_hint {
        info.stage = Some(stage.to_string());
    }
    info
}

fn diagnose_calibration_error(
    e: &panobella_core::calibration::CalibrationError,
    stage_hint: Option<&str>,
) -> DiagnosticInfo {
    let mut info = match e {
        panobella_core::calibration::CalibrationError::InsufficientCoverage {
            min_coverage,
            required_min_coverage,
        } => DiagnosticInfo::new(ErrorCode::CalibInsufficientCoverage, e.to_string())
            .with_identifier("min_coverage", format!("{min_coverage:.4}"))
            .with_identifier(
                "required_min_coverage",
                format!("{required_min_coverage:.4}"),
            ),
        panobella_core::calibration::CalibrationError::InsufficientObservations {
            tracks,
            required_tracks,
        } => DiagnosticInfo::new(ErrorCode::CalibLowTexture, e.to_string())
            .with_identifier("tracks", tracks.to_string())
            .with_identifier("required_tracks", required_tracks.to_string()),
        panobella_core::calibration::CalibrationError::InconsistentExifFocalLength {
            min_mm,
            max_mm,
            tol_frac,
        } => DiagnosticInfo::new(ErrorCode::CalibInconsistentExif, e.to_string())
            .with_identifier("min_mm", format!("{min_mm:.3}"))
            .with_identifier("max_mm", format!("{max_mm:.3}"))
            .with_identifier("tol_frac", format!("{tol_frac:.3}")),
        panobella_core::calibration::CalibrationError::InconsistentExifLensModel { a, b } => {
            DiagnosticInfo::new(ErrorCode::CalibInconsistentExif, e.to_string())
                .with_identifier("lens_model_a", a.clone())
                .with_identifier("lens_model_b", b.clone())
        }
    };
    if let Some(stage) = stage_hint {
        info.stage = Some(stage.to_string());
    }
    info
}

fn is_non_dng_raw(path: &std::path::Path) -> bool {
    panobella_core::raw::RawProcessor::is_raw(path)
        && !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
}

fn apply_non_dng_raw_guidance(info: &mut DiagnosticInfo) {
    info.likely_causes = vec![
        "The camera model or proprietary RAW compression mode (such as Canon C-RAW or Nikon High Efficiency NEF) is not yet supported.".to_string(),
        "The RAW file is corrupted or incomplete.".to_string(),
    ];
    info.next_steps = vec![
        "Convert the RAW file to DNG first (for example with Adobe DNG Converter) and retry."
            .to_string(),
        "Alternatively, export as 16-bit TIFF from your RAW developer and retry.".to_string(),
    ];
}

fn diagnose_core_error(e: &panobella_core::Error, stage_hint: Option<&str>) -> DiagnosticInfo {
    let mut info = match e {
        panobella_core::Error::NotEnoughInputs => {
            DiagnosticInfo::new(ErrorCode::InputsNotEnough, e.to_string())
        }
        panobella_core::Error::ReadFile { path, .. } => DiagnosticInfo::new(
            ErrorCode::IoRead,
            format!("failed to read file: {}", path.display()),
        )
        .with_identifier("path", path.display().to_string()),
        panobella_core::Error::DecodeImage { path, .. } => {
            let mut d = DiagnosticInfo::new(
                ErrorCode::ImageDecode,
                format!("failed to decode image: {}", path.display()),
            )
            .with_identifier("path", path.display().to_string());
            if is_non_dng_raw(path) {
                apply_non_dng_raw_guidance(&mut d);
            }
            d
        }
        panobella_core::Error::WriteFile { path, .. } => DiagnosticInfo::new(
            ErrorCode::IoWrite,
            format!("failed to write file: {}", path.display()),
        )
        .with_identifier("path", path.display().to_string()),
        panobella_core::Error::UnsupportedFormat { path } => DiagnosticInfo::new(
            ErrorCode::ImageUnsupportedFormat,
            format!("unsupported image format: {}", path.display()),
        )
        .with_identifier("path", path.display().to_string()),
        panobella_core::Error::InvalidControlPoints { message } => {
            DiagnosticInfo::new(ErrorCode::AlignInvalidControlPoints, message.clone())
        }
        panobella_core::Error::InvalidProjectFile { message } => {
            DiagnosticInfo::new(ErrorCode::ProjectInvalid, message.clone())
        }
        panobella_core::Error::LensHeuristicsBlocked { warnings } => {
            let mut d = DiagnosticInfo::new(ErrorCode::ProjectInvalid, e.to_string());
            if !warnings.is_empty() {
                d.likely_causes.extend(warnings.clone());
            }
            d
        }
        panobella_core::Error::InvalidRawData { path, message } => {
            let mut d = DiagnosticInfo::new(
                ErrorCode::ImageDecode,
                format!("invalid RAW data in {}: {message}", path.display()),
            )
            .with_identifier("path", path.display().to_string());
            if is_non_dng_raw(path) {
                apply_non_dng_raw_guidance(&mut d);
            }
            d
        }
        panobella_core::Error::InvalidHdrBracket { message }
        | panobella_core::Error::InvalidLensConfig { message } => {
            DiagnosticInfo::new(ErrorCode::ProjectInvalid, message.clone())
        }
        panobella_core::Error::Cancelled => {
            DiagnosticInfo::new(ErrorCode::Cancelled, "cancelled".to_string())
        }
        // Catch-all keeps this match exhaustive regardless of which optional
        // (feature-gated) variants panobella_core::Error exposes.
        _ => DiagnosticInfo::new(ErrorCode::Internal, e.to_string()),
    };

    if let Some(stage) = stage_hint {
        info.stage = Some(stage.to_string());
    }
    info
}

fn diagnose_alignment_error(
    e: &panobella_core::alignment::AlignmentError,
    stage_hint: Option<&str>,
) -> DiagnosticInfo {
    let mut info = match e {
        panobella_core::alignment::AlignmentError::InsufficientImages(_) => {
            DiagnosticInfo::new(ErrorCode::AlignInsufficientImages, e.to_string())
        }
        panobella_core::alignment::AlignmentError::FeatureDetection(_) => {
            DiagnosticInfo::new(ErrorCode::AlignFeatureDetection, e.to_string())
        }
        panobella_core::alignment::AlignmentError::PairMatching(_) => {
            DiagnosticInfo::new(ErrorCode::AlignPairMatching, e.to_string())
        }
        panobella_core::alignment::AlignmentError::DisconnectedGraph(_) => {
            DiagnosticInfo::new(ErrorCode::AlignDisconnectedGraph, e.to_string())
        }
        panobella_core::alignment::AlignmentError::Optimization(_) => {
            DiagnosticInfo::new(ErrorCode::AlignOptimization, e.to_string())
        }
        panobella_core::alignment::AlignmentError::DualFisheye(_) => {
            DiagnosticInfo::new(ErrorCode::AlignDualFisheye, e.to_string())
        }
        panobella_core::alignment::AlignmentError::Cancelled => {
            DiagnosticInfo::new(ErrorCode::Cancelled, e.to_string())
        }
        panobella_core::alignment::AlignmentError::Io(_) => {
            DiagnosticInfo::new(ErrorCode::IoRead, e.to_string())
        }
    };

    if let Some(stage) = stage_hint {
        info.stage = Some(stage.to_string());
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_are_stable_and_unique() {
        let mut codes = Vec::new();
        for c in [
            ErrorCode::IoRead,
            ErrorCode::IoWrite,
            ErrorCode::ImageDecode,
            ErrorCode::ImageUnsupportedFormat,
            ErrorCode::ProjectInvalid,
            ErrorCode::InputsNotEnough,
            ErrorCode::AlignInsufficientImages,
            ErrorCode::AlignFeatureDetection,
            ErrorCode::AlignPairMatching,
            ErrorCode::AlignDisconnectedGraph,
            ErrorCode::AlignOptimization,
            ErrorCode::AlignDualFisheye,
            ErrorCode::AlignInvalidControlPoints,
            ErrorCode::CalibInsufficientCoverage,
            ErrorCode::CalibLowTexture,
            ErrorCode::CalibInconsistentExif,
            ErrorCode::RenderFailed,
            ErrorCode::ExportFailed,
            ErrorCode::GpuUnavailable,
            ErrorCode::Cancelled,
            ErrorCode::Internal,
        ] {
            codes.push(c.as_str().to_string());
        }
        let mut sorted = codes.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), codes.len(), "duplicate error codes");
        assert!(sorted.iter().all(|s| s.starts_with("AS-")));
    }

    #[test]
    fn diagnose_core_read_file_includes_path_identifier() {
        let e = panobella_core::Error::ReadFile {
            path: "missing.jpg".into(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "not found"),
        };
        let a = anyhow::Error::new(e);
        let d = diagnose_anyhow(&a, Some("load_images"));
        assert_eq!(d.code, ErrorCode::IoRead.as_str());
        assert_eq!(d.stage.as_deref(), Some("load_images"));
        assert!(d.identifiers.contains_key("path"));
    }

    #[test]
    fn guidance_has_what_happened_and_next_steps() {
        let g = guidance_for(ErrorCode::AlignDisconnectedGraph);
        assert!(!g.what_happened.trim().is_empty());
        assert!(!g.next_steps.is_empty());
    }

    #[test]
    fn diagnostic_user_message_is_deterministic_for_fixed_input() {
        let d = DiagnosticInfo::new(ErrorCode::ProjectInvalid, "bad json")
            .with_stage("parse_project")
            .with_identifier("path", "project.json");
        let s = d.format_user_message();
        assert!(s.contains("AS-PROJECT-INVALID"));
        assert!(s.contains("stage: parse_project"));
        assert!(s.contains("path: project.json"));
    }

    #[test]
    fn diagnose_alignment_error_maps_to_stable_code() {
        let e = panobella_core::alignment::AlignmentError::DisconnectedGraph("no edges".into());
        let a = anyhow::Error::new(e);
        let d = diagnose_anyhow(&a, Some("align"));
        assert_eq!(d.code, ErrorCode::AlignDisconnectedGraph.as_str());
    }

    #[test]
    fn diagnose_calibration_errors_map_to_stable_codes() {
        let e = panobella_core::calibration::CalibrationError::InsufficientCoverage {
            min_coverage: 0.1,
            required_min_coverage: 0.2,
        };
        let d = diagnose_anyhow(&anyhow::Error::new(e), Some("calibration"));
        assert_eq!(d.code, ErrorCode::CalibInsufficientCoverage.as_str());

        let e = panobella_core::calibration::CalibrationError::InsufficientObservations {
            tracks: 10,
            required_tracks: 80,
        };
        let d = diagnose_anyhow(&anyhow::Error::new(e), Some("calibration"));
        assert_eq!(d.code, ErrorCode::CalibLowTexture.as_str());

        let e = panobella_core::calibration::CalibrationError::InconsistentExifFocalLength {
            min_mm: 20.0,
            max_mm: 35.0,
            tol_frac: 0.02,
        };
        let d = diagnose_anyhow(&anyhow::Error::new(e), Some("calibration"));
        assert_eq!(d.code, ErrorCode::CalibInconsistentExif.as_str());
    }

    #[test]
    fn diagnose_heuristic_gpu() {
        let a = anyhow::anyhow!("wgpu adapter not found");
        let d = diagnose_anyhow(&a, None);
        assert_eq!(d.code, ErrorCode::GpuUnavailable.as_str());
    }

    #[test]
    fn diagnostic_serializes_to_json() {
        let d = DiagnosticInfo::new(ErrorCode::Internal, "oops");
        let s = serde_json::to_string(&d).unwrap();
        assert!(s.contains("AS-INTERNAL"));
    }

    #[test]
    fn diagnose_non_dng_raw_decode_guides_dng_conversion() {
        let e = panobella_core::Error::InvalidRawData {
            path: "photo.cr3".into(),
            message: "unsupported compression".into(),
        };
        let d = diagnose_anyhow(&anyhow::Error::new(e), Some("load_images"));
        assert_eq!(d.code, ErrorCode::ImageDecode.as_str());
        assert!(
            d.next_steps
                .iter()
                .any(|s| s.contains("Convert the RAW file to DNG first")
                    && s.contains("Adobe DNG Converter")),
            "unexpected next_steps: {:?}",
            d.next_steps
        );
    }
}
