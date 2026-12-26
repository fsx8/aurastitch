use std::path::{Path, PathBuf};

use crate::v1::{Error, Result};

/// Output format for [`ExportFromTilesConfig`] (the v1 stable enumeration of
/// the engine's tile-export formats).
///
/// All variants are plain except the JPEG XL ones: `Jxl`/`Jxl16` route through
/// the core writers, which return an actionable "rebuild with
/// `--features jxl-encode`" error at export time when the build lacks the
/// optional feature. `Png16`/`Jp2` are always available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// 8-bit PNG (the engine tile store's quantized rgb8 route).
    Png,
    /// 16-bit PNG (`png16` naming precedent): the tile store's native rgb16
    /// samples verbatim — no dither, no rescale.
    Png16,
    /// 8-bit JPEG (quality 92, matching the engine batch path).
    Jpeg,
    /// 16-bit TIFF honoring [`ExportFromTilesConfig::tiff_opts`].
    Tiff16,
    /// 8-bit lossless JPEG XL (feature-gated; see the type docs).
    Jxl,
    /// 16-bit lossless JPEG XL (feature-gated; see the type docs).
    Jxl16,
    /// 8-bit lossless JPEG 2000 (JP2 container; XMP embedded under the same
    /// rule as the engine's other formats).
    Jp2,
}

impl OutputFormat {
    /// Canonical file extension for the format (consistent with the Create
    /// flow's extension inference: `jpeg` -> `jpg`, `png16` -> `png`).
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png | Self::Png16 => "png",
            Self::Jpeg => "jpg",
            Self::Tiff16 => "tif",
            Self::Jxl | Self::Jxl16 => "jxl",
            Self::Jp2 => "jp2",
        }
    }
}

impl std::fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Png => "png",
            Self::Png16 => "png16",
            Self::Jpeg => "jpeg",
            Self::Tiff16 => "tiff16",
            Self::Jxl => "jxl",
            Self::Jxl16 => "jxl16",
            Self::Jp2 => "jp2",
        };
        f.write_str(name)
    }
}

impl From<OutputFormat> for String {
    fn from(format: OutputFormat) -> Self {
        format.to_string()
    }
}

/// Export configuration for a tile store produced by `aurastitch-engine`.
#[derive(Debug, Clone)]
pub struct ExportFromTilesConfig {
    /// Engine output directory that contains `.aurastitch-tiles-rgb16`.
    pub out_dir: PathBuf,
    /// Destination image path.
    pub output_path: PathBuf,
    /// Output format: `png`, `png16`, `jpeg`, `tiff16`, `jxl`, `jxl16`, `jp2`
    /// (the string form of [`OutputFormat`]; see [`OutputFormat`] for the
    /// typed enumeration and feature-gating notes).
    pub format: String,
    /// TIFF options (used for `tiff16`).
    pub tiff_opts: aurastitch_core::export::options::TiffOptions,
    /// Optional project JSON path for XMP metadata.
    pub project_path: Option<PathBuf>,
}

impl ExportFromTilesConfig {
    pub fn new(out_dir: impl AsRef<Path>, output_path: impl AsRef<Path>, format: &str) -> Self {
        Self {
            out_dir: out_dir.as_ref().to_path_buf(),
            output_path: output_path.as_ref().to_path_buf(),
            format: format.to_string(),
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            project_path: None,
        }
    }

    /// Typed-format constructor: `ExportFromTilesConfig::new(..).with_format(OutputFormat::Png16)`.
    pub fn with_format(mut self, format: OutputFormat) -> Self {
        self.format = format.to_string();
        self
    }

    pub fn with_project_path(mut self, project_path: impl AsRef<Path>) -> Self {
        self.project_path = Some(project_path.as_ref().to_path_buf());
        self
    }
}

/// Export report.
#[derive(Debug, Clone)]
pub struct ExportFromTilesReport {
    pub output_sha256: String,
}

pub(crate) fn export_from_tiles(cfg: ExportFromTilesConfig) -> Result<ExportFromTilesReport> {
    let project = if let Some(p) = cfg.project_path.as_ref() {
        Some(aurastitch_project::AuraProjectV1::load_json(p)?)
    } else {
        None
    };
    let sha = aurastitch_engine::export_from_engine_out_dir_tiles_rgb16(
        &cfg.out_dir,
        &cfg.output_path,
        cfg.format.as_str(),
        cfg.tiff_opts,
        project.as_ref(),
    )
    .map_err(Error::Anyhow)?;
    Ok(ExportFromTilesReport { output_sha256: sha })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v1::project::Project;
    use crate::v1::render::RenderConfig;
    use crate::v1::Sdk;

    /// Render the rig-preview fixture once and export every plain format via
    /// the typed [`OutputFormat`] enum: the enum's string form must round-trip
    /// through the engine's format normalization, and the extension inference
    /// must match the written files. JXL variants are feature-gated: with the
    /// feature they must succeed (16-bit decode), without it they must fail
    /// with the actionable rebuild error.
    #[test]
    fn output_format_enum_round_trips_through_export() {
        let cache = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("aurastitch-tests/datasets/rig-preview-2x2");
        let project = Project::open(fixture_dir.join("project.json")).unwrap();
        let sdk = Sdk::new(cache.path().to_path_buf());
        let report = sdk
            .render(&project, RenderConfig::default().out_dir(out.path()))
            .unwrap();
        assert!(report.output_sha256.is_some());

        // Enum -> string round trip.
        for format in [
            OutputFormat::Png,
            OutputFormat::Png16,
            OutputFormat::Jpeg,
            OutputFormat::Tiff16,
            OutputFormat::Jxl,
            OutputFormat::Jxl16,
            OutputFormat::Jp2,
        ] {
            assert_eq!(String::from(format), format.to_string());
            let cfg = ExportFromTilesConfig::new(
                out.path(),
                out.path().join(format!("pano.{}", format.extension())),
                "png",
            )
            .with_format(format);
            assert_eq!(cfg.format, format.to_string());
        }

        // Plain formats: always available. `png16` is verified 16-bit via the
        // PNG IHDR bit-depth byte (the SDK surface deliberately avoids
        // depending on the image crate); the verbatim-rgb16 samples are then
        // cross-checked against the JXL 16-bit export below.
        let mut png16_samples: Option<Vec<u16>> = None;
        for format in [
            OutputFormat::Png,
            OutputFormat::Png16,
            OutputFormat::Jpeg,
            OutputFormat::Jp2,
        ] {
            let path = out.path().join(format!("plain.{}", format.extension()));
            sdk.export_from_tiles(
                ExportFromTilesConfig::new(out.path(), &path, "png").with_format(format),
            )
            .unwrap_or_else(|e| panic!("{format} export failed: {e}"));
            assert!(path.exists(), "{format} must be written");
            if format == OutputFormat::Png16 {
                let bytes = std::fs::read(&path).unwrap();
                // signature(8) + len(4) + "IHDR" + width(4) + height(4)
                assert_eq!(bytes[24], 16, "png16 must carry 16-bit samples");
            }
            let img = aurastitch_core::input::load_image(&path).unwrap();
            assert!(
                (img.width(), img.height()) != (0, 0),
                "{format} must decode"
            );
            if format == OutputFormat::Png16 {
                png16_samples = Some(img.to_rgb16().into_raw());
            }
        }

        // Feature-gated formats: with jxl-encode they write decodable 16-bit
        // files whose samples match the verbatim png16 export; without it the
        // error is the actionable rebuild message.
        for format in [OutputFormat::Jxl, OutputFormat::Jxl16] {
            let path = out.path().join(format!("gated.{}", format.extension()));
            match sdk.export_from_tiles(
                ExportFromTilesConfig::new(out.path(), &path, "png").with_format(format),
            ) {
                Ok(_) => {
                    assert!(path.exists());
                    let img = aurastitch_core::input::load_image(&path).unwrap();
                    assert_eq!(
                        img.to_rgb16().into_raw(),
                        png16_samples.clone().unwrap(),
                        "16-bit exports must carry the same verbatim samples"
                    );
                }
                Err(e) => {
                    let msg = e.to_string();
                    assert!(msg.contains("jxl-encode"), "actionable message: {msg}");
                    assert!(msg.contains("--features"), "actionable message: {msg}");
                    assert!(!path.exists(), "no file must be left behind");
                }
            }
        }
    }
}
