//! Main-output format wiring for the standalone batch runner
//! (`aurastitch-batch run`).
//!
//! `BatchJob.format` was recorded by the batch builder but historically
//! ignored by this runner (PNG-only). This module resolves the format against
//! the same rules as the desktop Create flow (png | png16 | jpeg | tiff |
//! jpx/jp2 | jxl | jxl16, TIFF 8-bit by default) plus the engine's `tiff16`
//! spelling, and writes through `aurastitch-core`'s export writers. `None`
//! keeps the historical PNG behavior byte-identically.
//!
//! Feature note: the JPEG XL variants route through the core writers, which
//! return an actionable "rebuild with `--features jxl-encode`" error when the
//! build lacks the optional feature; PNG/TIFF/JPEG/JP2 are always available.

use std::path::Path;

use anyhow::Context as _;
use aurastitch_core::export::options::{JpegOptions, TiffOptions};

/// Main-output format for a batch job's panorama file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchOutputFormat {
    Png,
    /// 16-bit PNG (`png16` naming precedent): the rendered samples promoted
    /// with the same v*257 full-range scaling as `Tiff16`.
    Png16,
    Jpeg,
    /// 8-bit RGB TIFF (the Create flow's default TIFF flavor).
    Tiff8,
    /// 16-bit RGB TIFF.
    Tiff16,
    /// 8-bit lossless JPEG 2000 (JP2 container; `jpx`/`jp2`/`j2k` aliases).
    Jp2,
    /// 8-bit lossless JPEG XL (feature-gated; see the module docs).
    Jxl,
    /// 16-bit lossless JPEG XL (feature-gated; see the module docs).
    Jxl16,
    /// 8-bit Photoshop document (layer + composite, RLE).
    Psd,
    /// 16-bit Photoshop document.
    Psd16,
    /// 8-bit Photoshop large document (past PSD's 30000 px / 2 GB caps).
    Psb,
    /// 16-bit Photoshop large document.
    Psb16,
}

impl BatchOutputFormat {
    /// Parse a `BatchJob.format` value. Unknown values are an error (never
    /// silently reinterpreted), matching the Create flow's intake rules.
    pub fn parse(value: &str) -> anyhow::Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "png" => Ok(Self::Png),
            "png16" => Ok(Self::Png16),
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            "tif" | "tiff" | "tiff8" => Ok(Self::Tiff8),
            "tiff16" => Ok(Self::Tiff16),
            "jpx" | "jp2" | "j2k" | "jpeg2000" => Ok(Self::Jp2),
            "jxl" => Ok(Self::Jxl),
            "jxl16" => Ok(Self::Jxl16),
            "psd" => Ok(Self::Psd),
            "psd16" => Ok(Self::Psd16),
            "psb" => Ok(Self::Psb),
            "psb16" => Ok(Self::Psb16),
            other => anyhow::bail!(
                "unsupported batch output format '{other}' (supported: \
                 png|png16|jpg|jpeg|tif|tiff|tiff8|tiff16|jpx|jp2|j2k|jpeg2000|jxl|jxl16|\
                 psd|psd16|psb|psb16)"
            ),
        }
    }

    /// Canonical file extension, consistent with the Create flow's extension
    /// inference (`jpeg` -> `jpg`, `tiff` -> `tif`, `png16` -> `png`).
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png | Self::Png16 => "png",
            Self::Jpeg => "jpg",
            Self::Tiff8 | Self::Tiff16 => "tif",
            Self::Jp2 => "jp2",
            Self::Jxl | Self::Jxl16 => "jxl",
            Self::Psd | Self::Psd16 => "psd",
            Self::Psb | Self::Psb16 => "psb",
        }
    }

    /// Canonical name recorded in reports/logs.
    pub fn canonical_name(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Png16 => "png16",
            Self::Jpeg => "jpeg",
            Self::Tiff8 => "tiff",
            Self::Tiff16 => "tiff16",
            Self::Jp2 => "jp2",
            Self::Jxl => "jxl",
            Self::Jxl16 => "jxl16",
            Self::Psd => "psd",
            Self::Psd16 => "psd16",
            Self::Psb => "psb",
            Self::Psb16 => "psb16",
        }
    }
}

/// Resolve a job's output format. `None` (legacy batch lists) = PNG, the
/// historical behavior of the batch runner.
pub fn resolve_job_output_format(job_format: Option<&str>) -> anyhow::Result<BatchOutputFormat> {
    match job_format {
        None => Ok(BatchOutputFormat::Png),
        Some(value) => BatchOutputFormat::parse(value),
    }
}

fn rgba8_to_rgb8(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<Vec<u8>> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(4) != rgba.len() {
        anyhow::bail!("rgba buffer length mismatch for {w}x{h}");
    }
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    Ok(rgb)
}

fn rgba8_to_rgb16(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<Vec<u16>> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(4) != rgba.len() {
        anyhow::bail!("rgba buffer length mismatch for {w}x{h}");
    }
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for px in rgba.as_chunks::<4>().0 {
        // Exact 8 -> 16 bit scaling (v * 65535 / 255).
        for v in &px[..3] {
            rgb.push(u16::from(*v) * 257);
        }
    }
    Ok(rgb)
}

/// Write a rendered RGBA8 panorama in the requested format through
/// `aurastitch-core`'s export writers.
///
/// `jpeg_quality` is only used for JPEG (1-100; the runner's `--jpeg-quality`
/// default of 92 matches the engine batch path).
pub fn write_panorama_rgba8(
    path: &Path,
    format: BatchOutputFormat,
    w: u32,
    h: u32,
    rgba: &[u8],
    jpeg_quality: u8,
) -> anyhow::Result<()> {
    write_panorama_rgba8_with_jpeg(
        path,
        format,
        w,
        h,
        rgba,
        JpegOptions {
            quality: jpeg_quality,
            ..Default::default()
        },
    )
}

/// [`write_panorama_rgba8`] with full JPEG options (quality + chroma
/// subsampling); the options are ignored for non-JPEG formats.
pub fn write_panorama_rgba8_with_jpeg(
    path: &Path,
    format: BatchOutputFormat,
    w: u32,
    h: u32,
    rgba: &[u8],
    jpeg: JpegOptions,
) -> anyhow::Result<()> {
    let jpeg_quality = jpeg.quality;
    match format {
        BatchOutputFormat::Png => {
            aurastitch_core::export::formats::png::write_rgba8_png(path, w, h, rgba)
        }
        BatchOutputFormat::Png16 => {
            let rgb16 = rgba8_to_rgb16(w, h, rgba)?;
            aurastitch_core::export::formats::png::write_rgb16_png(path, w, h, &rgb16)
        }
        BatchOutputFormat::Jpeg => {
            anyhow::ensure!(
                (1..=100).contains(&jpeg_quality),
                "jpeg quality must be 1-100 (got {jpeg_quality})"
            );
            let rgb = rgba8_to_rgb8(w, h, rgba)?;
            aurastitch_core::export::formats::jpeg::write_rgb8_jpeg(path, w, h, &rgb, jpeg)
        }
        BatchOutputFormat::Tiff8 => {
            let rgb = rgba8_to_rgb8(w, h, rgba)?;
            aurastitch_core::export::formats::tiff::write_rgb8_tiff(path, w, h, &rgb)
        }
        BatchOutputFormat::Tiff16 => {
            let rgb16 = rgba8_to_rgb16(w, h, rgba)?;
            aurastitch_core::export::formats::tiff::write_rgb16_tiff(
                path,
                w,
                h,
                &rgb16,
                TiffOptions::default(),
            )
        }
        BatchOutputFormat::Jp2 => {
            let rgb = rgba8_to_rgb8(w, h, rgba)?;
            aurastitch_core::export::formats::jp2::write_rgb8_jp2(path, w, h, &rgb)
        }
        BatchOutputFormat::Jxl => {
            let rgb = rgba8_to_rgb8(w, h, rgba)?;
            aurastitch_core::export::formats::jxl::write_rgb8_jxl(path, w, h, &rgb)
        }
        BatchOutputFormat::Jxl16 => {
            let rgb16 = rgba8_to_rgb16(w, h, rgba)?;
            aurastitch_core::export::formats::jxl::write_rgb16_jxl(path, w, h, &rgb16)
        }
        BatchOutputFormat::Psd
        | BatchOutputFormat::Psd16
        | BatchOutputFormat::Psb
        | BatchOutputFormat::Psb16 => {
            use aurastitch_core::export::formats::psd;
            let version = match format {
                BatchOutputFormat::Psb | BatchOutputFormat::Psb16 => psd::PsdVersion::Psb,
                _ => psd::PsdVersion::Psd,
            };
            if matches!(format, BatchOutputFormat::Psd16 | BatchOutputFormat::Psb16) {
                anyhow::ensure!(
                    (w as usize) * (h as usize) * 4 == rgba.len(),
                    "rgba buffer length mismatch for {w}x{h}"
                );
                let rgba16: Vec<u16> = rgba.iter().map(|&v| u16::from(v) * 257).collect();
                psd::write_rgba16_psd_with_icc_and_xmp(path, w, h, &rgba16, None, None, version)
            } else {
                psd::write_rgba8_psd_with_icc_and_xmp(path, w, h, rgba, None, None, version)
            }
        }
    }
}

/// Align-only mode ("-createproject"): solve the job's project
/// alignment and persist the solved poses without rendering. The solved copy
/// is written as `<job.output_dir>/<stem>.aligned.project.json`; the input
/// project file is left untouched. Returns the written path.
///
/// Fails when the solver's pose count does not match the project's image
/// count (HDR bracket merging merges images, so no per-image camera solution
/// exists for such projects).
pub fn write_aligned_project(
    pipeline: &mut aurastitch_pipeline::Pipeline,
    job: &crate::BatchJob,
    project: &aurastitch_project::AuraProjectV1,
    ba_backend: aurastitch_core::ba_backend::BaBackend,
) -> anyhow::Result<std::path::PathBuf> {
    std::fs::create_dir_all(&job.output_dir)
        .with_context(|| format!("create {}", job.output_dir.display()))?;
    let stem = job
        .project_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("project");

    // Reuses a stored, still-valid camera solution; otherwise runs the solver.
    let artifacts = pipeline.compute_alignment_artifacts(&job.project_path, project, ba_backend)?;
    let mut solved = artifacts.project;
    let solution = aurastitch_project::build_camera_solution(
        &solved,
        &artifacts.cameras,
        "batch:align-only",
        artifacts.ba.mean_reprojection_error,
    );
    let Some(solution) = solution else {
        anyhow::bail!(
            "align-only: solved pose count ({}) does not match the project's image count ({}); HDR bracket merging merges images, so no camera solution can be persisted for this project",
            artifacts.cameras.len(),
            solved.images.len()
        );
    };
    solved.camera_solution = Some(solution);

    let out_project = job.output_dir.join(format!("{stem}.aligned.project.json"));
    solved
        .save_json(&out_project)
        .with_context(|| format!("write {}", out_project.display()))?;
    Ok(out_project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView as _;

    #[test]
    fn parse_accepts_create_flow_and_engine_aliases() {
        assert_eq!(
            BatchOutputFormat::parse("png").unwrap(),
            BatchOutputFormat::Png
        );
        assert_eq!(
            BatchOutputFormat::parse("png16").unwrap(),
            BatchOutputFormat::Png16
        );
        assert_eq!(
            BatchOutputFormat::parse("JPEG").unwrap(),
            BatchOutputFormat::Jpeg
        );
        assert_eq!(
            BatchOutputFormat::parse("jpg").unwrap(),
            BatchOutputFormat::Jpeg
        );
        assert_eq!(
            BatchOutputFormat::parse("tif").unwrap(),
            BatchOutputFormat::Tiff8
        );
        assert_eq!(
            BatchOutputFormat::parse("tiff").unwrap(),
            BatchOutputFormat::Tiff8
        );
        assert_eq!(
            BatchOutputFormat::parse("tiff8").unwrap(),
            BatchOutputFormat::Tiff8
        );
        assert_eq!(
            BatchOutputFormat::parse("tiff16").unwrap(),
            BatchOutputFormat::Tiff16
        );
        // JP2 aliases: the Create flow's spellings plus the `jpx` extension.
        assert_eq!(
            BatchOutputFormat::parse("jpx").unwrap(),
            BatchOutputFormat::Jp2
        );
        assert_eq!(
            BatchOutputFormat::parse("jp2").unwrap(),
            BatchOutputFormat::Jp2
        );
        assert_eq!(
            BatchOutputFormat::parse("J2K").unwrap(),
            BatchOutputFormat::Jp2
        );
        assert_eq!(
            BatchOutputFormat::parse("jpeg2000").unwrap(),
            BatchOutputFormat::Jp2
        );
        assert_eq!(
            BatchOutputFormat::parse("jxl").unwrap(),
            BatchOutputFormat::Jxl
        );
        assert_eq!(
            BatchOutputFormat::parse("jxl16").unwrap(),
            BatchOutputFormat::Jxl16
        );
        // Unknown values are an error, never silently reinterpreted.
        assert!(BatchOutputFormat::parse("exr").is_err());
        assert!(BatchOutputFormat::parse("").is_err());
    }

    #[test]
    fn none_keeps_historical_png_behavior() {
        assert_eq!(
            resolve_job_output_format(None).unwrap(),
            BatchOutputFormat::Png
        );
        assert_eq!(
            resolve_job_output_format(Some("tiff16")).unwrap(),
            BatchOutputFormat::Tiff16
        );
        assert_eq!(
            resolve_job_output_format(Some("png16")).unwrap(),
            BatchOutputFormat::Png16
        );
        assert_eq!(
            resolve_job_output_format(Some("jpx")).unwrap(),
            BatchOutputFormat::Jp2
        );
    }

    #[test]
    fn extensions_match_create_flow_conventions() {
        assert_eq!(BatchOutputFormat::Png.extension(), "png");
        assert_eq!(BatchOutputFormat::Png16.extension(), "png");
        assert_eq!(BatchOutputFormat::Jpeg.extension(), "jpg");
        assert_eq!(BatchOutputFormat::Tiff8.extension(), "tif");
        assert_eq!(BatchOutputFormat::Tiff16.extension(), "tif");
        assert_eq!(BatchOutputFormat::Jp2.extension(), "jp2");
        assert_eq!(BatchOutputFormat::Jxl.extension(), "jxl");
        assert_eq!(BatchOutputFormat::Jxl16.extension(), "jxl");
        assert_eq!(BatchOutputFormat::Psd16.extension(), "psd");
        assert_eq!(BatchOutputFormat::Psb.extension(), "psb");
    }

    #[test]
    fn psd_formats_write_the_photoshop_header() {
        let rgba = vec![255u8, 0, 0, 255, 0, 255, 0, 128];
        let dir = tempfile::tempdir().unwrap();
        for (name, version, depth) in [
            ("psd", 1u16, 8u16),
            ("psd16", 1, 16),
            ("psb", 2, 8),
            ("psb16", 2, 16),
        ] {
            let format = BatchOutputFormat::parse(name).unwrap();
            assert_eq!(format.canonical_name(), name);
            let path = dir
                .path()
                .join(format!("out-{name}.{}", format.extension()));
            write_panorama_rgba8(&path, format, 2, 1, &rgba, 92).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(&bytes[..4], b"8BPS", "{name}");
            assert_eq!(u16::from_be_bytes([bytes[4], bytes[5]]), version, "{name}");
            assert_eq!(
                u16::from_be_bytes([bytes[12], bytes[13]]),
                4,
                "{name} channels"
            );
            assert_eq!(u16::from_be_bytes([bytes[22], bytes[23]]), depth, "{name}");
        }
    }

    #[test]
    fn write_panorama_roundtrips_every_format() {
        let w = 2;
        let h = 1;
        // Opaque red, opaque green.
        let rgba = vec![255u8, 0, 0, 255, 0, 255, 0, 255];

        let dir = tempfile::tempdir().unwrap();
        let cases = [
            (BatchOutputFormat::Png, "out.png"),
            (BatchOutputFormat::Png16, "out16.png"),
            (BatchOutputFormat::Jpeg, "out.jpg"),
            (BatchOutputFormat::Tiff8, "out.tif"),
            (BatchOutputFormat::Tiff16, "out16.tif"),
            (BatchOutputFormat::Jp2, "out.jp2"),
        ];
        for (format, name) in cases {
            let path = dir.path().join(name);
            write_panorama_rgba8(&path, format, w, h, &rgba, 92).unwrap();
            assert!(path.is_file(), "{name} must exist");

            let img = if format == BatchOutputFormat::Jp2 {
                // The `image` crate has no JP2 decoder; go through the core
                // ingest path.
                aurastitch_core::input::load_image(&path).unwrap()
            } else {
                image::open(&path).unwrap()
            };
            assert_eq!(img.dimensions(), (w, h), "{name} dimensions");
            let color = img.get_pixel(0, 0);
            match format {
                BatchOutputFormat::Tiff16 => {
                    assert_eq!(
                        img.color(),
                        image::ColorType::Rgb16,
                        "{name} must be 16-bit RGB"
                    );
                    // 8 -> 16 bit scaling must preserve full red.
                    let red16 = img.to_rgb16().get_pixel(0, 0)[0];
                    let expected = u32::from(u16::from(255u8) * 257);
                    assert!(
                        u32::from(red16) > expected * 9 / 10,
                        "{name} red channel scaled to 16-bit, got {red16}"
                    );
                }
                BatchOutputFormat::Jpeg => {
                    // Lossy; just check it decoded as 8-bit and is reddish.
                    assert_eq!(img.color(), image::ColorType::Rgb8);
                    assert!(color[0] > 200, "{name} red-ish, got {color:?}");
                }
                _ => {
                    assert_eq!(color[0], 255, "{name} red channel, got {color:?}");
                }
            }
        }

        // PNG16 is 16-bit on disk (IHDR bit-depth byte) with the exact v*257
        // promotion (the runner writes the rendered samples, lossless).
        let png16_bytes = std::fs::read(dir.path().join("out16.png")).unwrap();
        assert_eq!(png16_bytes[24], 16, "png16 must carry 16-bit samples");
        let png16 = image::open(dir.path().join("out16.png")).unwrap();
        assert_eq!(png16.color(), image::ColorType::Rgb16);
        let expected_red = u16::from(255u8) * 257;
        assert_eq!(png16.to_rgb16().get_pixel(0, 0)[0], expected_red);

        // Feature-gated formats: with jxl-encode both depths write decodable
        // files; without it the error is the actionable rebuild message and
        // no file is left behind.
        for (format, name) in [
            (BatchOutputFormat::Jxl, "gated.jxl"),
            (BatchOutputFormat::Jxl16, "gated16.jxl"),
        ] {
            let path = dir.path().join(name);
            match write_panorama_rgba8(&path, format, w, h, &rgba, 92) {
                Ok(()) => {
                    let img = aurastitch_core::input::load_image(&path).unwrap();
                    assert_eq!(img.dimensions(), (w, h), "{name} dimensions");
                    if format == BatchOutputFormat::Jxl16 {
                        assert_eq!(
                            png16.to_rgb16().into_raw(),
                            img.to_rgb16().into_raw(),
                            "{name} must carry the same verbatim 16-bit samples as png16"
                        );
                    }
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

    #[test]
    fn write_panorama_rejects_bad_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.png");
        assert!(write_panorama_rgba8(&path, BatchOutputFormat::Png, 2, 1, &[0, 0, 0], 92).is_err());
        let rgba = vec![0u8; 8];
        assert!(
            write_panorama_rgba8(&path, BatchOutputFormat::Jpeg, 2, 1, &rgba, 0).is_err(),
            "quality 0 must be rejected"
        );
    }
}
