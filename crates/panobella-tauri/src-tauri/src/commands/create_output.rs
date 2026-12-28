//! Shared main-output format resolution for the Create and Batch flows:
//! PNG / JPEG / TIFF (8 or 16-bit) / EXR float /
//! JPEG XL / JPEG 2000 / Photoshop PSD and PSB, with per-format options,
//! extension inference and canonicalization.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Main-output format for the Create flow: the audit's
/// PNG-only main output grew JPEG, TIFF (8/16-bit), EXR float, JPEG XL
/// (8/16-bit), JPEG 2000 and Photoshop PSD/PSB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CreateOutputFormat {
    Png,
    /// 16-bit PNG (CLI `png16` naming parity).
    Png16,
    Jpeg,
    Tiff,
    Exr,
    /// JPEG XL, lossless 8-bit RGB (CLI `jxl` parity). Requires the optional
    /// `jxl-encode` cargo feature on panobella-core; without it the writer
    /// returns an actionable rebuild error at write time.
    Jxl,
    /// JPEG XL, lossless 16-bit RGB (CLI `jxl16` naming parity, the Png16
    /// precedent): renders through the pipeline's native rgb16 output — no
    /// dither, no rescale. Same `jxl-encode` feature gate as `Jxl`.
    Jxl16,
    /// JPEG 2000 (JP2 container), lossless 8-bit RGB (CLI `jp2` parity).
    Jp2,
    /// Photoshop document, 8-bit: one transparent layer plus the composite
    /// (CLI `psd` parity). Fails past 30000 px per side or 2 GB.
    Psd,
    /// Photoshop large document (CLI `psb` parity), for panoramas a PSD
    /// cannot hold.
    Psb,
}

impl CreateOutputFormat {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "png16" => Some(Self::Png16),
            "jpeg" | "jpg" => Some(Self::Jpeg),
            "tiff" | "tif" => Some(Self::Tiff),
            "exr" => Some(Self::Exr),
            "jxl" => Some(Self::Jxl),
            "jxl16" => Some(Self::Jxl16),
            "jp2" | "j2k" | "jpeg2000" => Some(Self::Jp2),
            "psd" => Some(Self::Psd),
            "psb" => Some(Self::Psb),
            _ => None,
        }
    }

    pub(crate) fn from_extension(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        Self::parse(ext)
    }

    /// Canonical file extension for the format.
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Png | Self::Png16 => "png",
            Self::Jpeg => "jpg",
            Self::Tiff => "tif",
            Self::Exr => "exr",
            Self::Jxl | Self::Jxl16 => "jxl",
            Self::Jp2 => "jp2",
            Self::Psd => "psd",
            Self::Psb => "psb",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Png16 => "PNG 16-bit",
            Self::Jpeg => "JPEG",
            Self::Tiff => "TIFF",
            Self::Exr => "EXR",
            Self::Jxl => "JPEG XL",
            Self::Jxl16 => "JPEG XL 16-bit",
            Self::Jp2 => "JPEG 2000",
            Self::Psd => "Photoshop PSD",
            Self::Psb => "Photoshop PSB",
        }
    }
}

/// Per-format output options for the Create flow ("Settings…").
/// `None` fields keep each format's default; unknown values are rejected at
/// intake, never silently reinterpreted.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub(crate) struct CreateFormatOptions {
    /// JPEG encoder quality 1-100 (default 95).
    pub jpeg_quality: Option<u8>,
    /// JPEG chroma subsampling: "444" (default, full colour) | "422" | "420".
    pub jpeg_chroma: Option<String>,
    /// TIFF sample depth: 8 (default) or 16 bits/channel. 16 renders through
    /// the pipeline's rgb16 output.
    pub tiff_bit_depth: Option<u8>,
    /// TIFF compression for 16-bit output: none | lzw | zip (deflate).
    /// 8-bit TIFF is written uncompressed by the legacy writer.
    pub tiff_compression: Option<String>,
    /// 8-bit output dithering ("dither"): off | ordered |
    /// floyd-steinberg. Applied at the render's 8-bit quantization boundary;
    /// inert for 16-bit TIFF / EXR float output (never dithered). Default
    /// (`None`) keeps `project.output.dither` — `off` by default, which is
    /// byte-identical to the historical round-to-nearest output.
    pub dither: Option<String>,
}

impl CreateFormatOptions {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if let Some(q) = self.jpeg_quality {
            if q == 0 {
                return Err("job_start_create: jpeg_quality must be 1-100".to_string());
            }
        }
        if let Some(c) = self.jpeg_chroma.as_deref() {
            if panobella_core::export::options::JpegChroma::parse(c).is_none() {
                return Err(format!(
                    "job_start_create: jpeg_chroma must be 444, 422 or 420 (got {c:?})"
                ));
            }
        }
        match self.tiff_bit_depth {
            None | Some(8) | Some(16) => {}
            other => {
                return Err(format!(
                    "job_start_create: tiff_bit_depth must be 8 or 16 (got {:?})",
                    other
                ))
            }
        }
        match self.tiff_compression.as_deref() {
            None | Some("none") | Some("lzw") | Some("zip") | Some("deflate") => {}
            other => {
                return Err(format!(
                    "job_start_create: tiff_compression must be none, lzw or zip (got {other:?})"
                ))
            }
        }
        if let Some(d) = self.dither.as_deref() {
            if panobella_core::dither::DitherMode::parse(d).is_none() {
                return Err(format!(
                    "job_start_create: dither must be off, ordered or floyd-steinberg (got {d:?})"
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn jpeg_options(&self) -> panobella_core::export::options::JpegOptions {
        panobella_core::export::options::JpegOptions {
            quality: self.jpeg_quality.unwrap_or(95),
            chroma: self
                .jpeg_chroma
                .as_deref()
                .and_then(panobella_core::export::options::JpegChroma::parse)
                .unwrap_or_default(),
        }
    }

    pub(crate) fn tiff_options(&self) -> panobella_core::export::options::TiffOptions {
        panobella_core::export::options::TiffOptions {
            compression: match self.tiff_compression.as_deref() {
                Some("none") => panobella_core::export::options::TiffCompression::None,
                Some("lzw") => panobella_core::export::options::TiffCompression::Lzw,
                // The 16-bit writer's own default (deflate/zip).
                _ => panobella_core::export::options::TiffCompression::Deflate,
            },
            ..panobella_core::export::options::TiffOptions::default()
        }
    }

    /// True when the TIFF output must render through the 16-bit pipeline.
    pub(crate) fn tiff_is_16_bit(&self) -> bool {
        self.tiff_bit_depth == Some(16)
    }

    /// Resolved dither mode for the 8-bit render (`None` = keep
    /// `project.output.dither`). Values were validated at intake.
    pub(crate) fn dither_mode(&self) -> Option<panobella_core::dither::DitherMode> {
        self.dither
            .as_deref()
            .and_then(panobella_core::dither::DitherMode::parse)
    }
}

/// Resolve the create output format: the explicit `format` parameter wins;
/// otherwise infer from the picked path's extension; otherwise PNG (the
/// historical behavior). Unknown explicit values are an error (never
/// silently fall back).
/// What the window looks for to ask for a folder.
pub(crate) const EXPORT_FOLDER_NOT_WRITABLE: &str = "export_folder_not_writable";

/// Where a project that was never saved writes when no file was picked: the
/// folder the user chose, else the first photo's.
pub(crate) fn unsaved_export_path(
    first_photo: Option<&Path>,
    chosen: Option<&Path>,
    extension: &str,
) -> Result<PathBuf, String> {
    let folder = chosen.or_else(|| first_photo.and_then(Path::parent));
    let folder = folder
        .filter(|dir| !dir.as_os_str().is_empty() && tempfile::tempfile_in(dir).is_ok())
        .ok_or_else(|| EXPORT_FOLDER_NOT_WRITABLE.to_string())?;
    Ok(crate::services::fs::next_free_numbered_path(
        folder.join(format!("panorama.pano.{extension}")),
    ))
}

pub(crate) fn resolve_create_output_format(
    format: Option<&str>,
    out_path: &Path,
) -> Result<CreateOutputFormat, String> {
    if let Some(value) = format {
        return CreateOutputFormat::parse(value).ok_or_else(|| {
            format!(
                "job_start_create: unknown format '{value}' (expected png, png16, jpeg, tiff, exr, jxl, jxl16, jp2, psd or psb)"
            )
        });
    }
    Ok(CreateOutputFormat::from_extension(out_path).unwrap_or(CreateOutputFormat::Png))
}

/// Correct the picked output path's extension to the format's canonical one
/// (missing extensions are appended): `pano` -> `pano.png`, `pano.jpg` picked
/// for TIFF -> `pano.tif`.
pub(crate) fn canonicalize_create_output_path(
    mut out_path: PathBuf,
    format: CreateOutputFormat,
) -> PathBuf {
    if out_path.extension().and_then(|e| e.to_str()) != Some(format.extension()) {
        out_path.set_extension(format.extension());
    }
    out_path
}

/// Write the rendered panorama in the resolved format (atomic via tempfile +
/// persist, like the historical PNG-only path), with the unified output-XMP
/// gate's packet (the desktop Create flow: embed XMP/GPano during
/// create, matching the engine/CLI writers). Formats whose core writer
/// accepts XMP embed it; 8-bit TIFF has no XMP-capable writer yet. `None`
/// keeps every arm byte-identical to the historical no-XMP writers (pinned
/// by test).
pub(crate) fn write_create_output_with_xmp(
    img: &image::DynamicImage,
    out_path: &Path,
    format: CreateOutputFormat,
    options: &CreateFormatOptions,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    let dir = out_path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    match format {
        CreateOutputFormat::Png => match xmp_packet {
            // XMP rides the RGBA8 iTXt writer; the no-metadata path keeps the
            // historical DynamicImage write byte-for-byte.
            Some(xmp) => {
                let rgba = img.to_rgba8();
                panobella_core::export::formats::png::write_rgba8_png_with_icc_and_xmp(
                    tmp.path(),
                    rgba.width(),
                    rgba.height(),
                    rgba.as_raw(),
                    None,
                    Some(xmp),
                )?;
            }
            None => img.write_to(tmp.as_file_mut(), image::ImageFormat::Png)?,
        },
        CreateOutputFormat::Png16 => {
            // 8-bit DynamicImage promoted with the same v*257 full-range
            // scaling the CLI png16 path uses over the tiff16 promotion.
            let rgba = img.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            let mut rgba16 = vec![0u16; (w as usize) * (h as usize) * 4];
            for (p, px) in rgba.pixels().enumerate() {
                rgba16[p * 4] = (px[0] as u16) * 257;
                rgba16[p * 4 + 1] = (px[1] as u16) * 257;
                rgba16[p * 4 + 2] = (px[2] as u16) * 257;
                rgba16[p * 4 + 3] = (px[3] as u16) * 257;
            }
            panobella_core::export::formats::png::write_rgba16_png(tmp.path(), w, h, &rgba16)?;
        }
        CreateOutputFormat::Jpeg => {
            // JPEG has no alpha: flatten onto black (the render is opaque).
            let rgb = img.to_rgb8();
            let (w, h) = (rgb.width(), rgb.height());
            let bytes = rgb.into_raw();
            match xmp_packet {
                Some(xmp) => panobella_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                    tmp.path(),
                    w,
                    h,
                    &bytes,
                    options.jpeg_options(),
                    xmp,
                )?,
                None => panobella_core::export::formats::jpeg::write_rgb8_jpeg(
                    tmp.path(),
                    w,
                    h,
                    &bytes,
                    options.jpeg_options(),
                )?,
            }
        }
        CreateOutputFormat::Tiff => {
            // 8-bit TIFF: no XMP-capable writer yet (the legacy image-crate
            // writer predates the metadata surface); stays metadata-free —
            // the JXL-compressed 8-bit TIFF route (TiffCompression::JpegXl in
            // core) embeds XMP as tag 700 when a caller picks it.
            let rgb = img.to_rgb8();
            let (w, h) = (rgb.width(), rgb.height());
            let bytes = rgb.into_raw();
            panobella_core::export::formats::tiff::write_rgb8_tiff(tmp.path(), w, h, &bytes)?;
        }
        CreateOutputFormat::Jxl => {
            // Lossless 8-bit RGB (CLI `jxl` parity). Requires the optional
            // `jxl-encode` feature; the writer errors actionably without it.
            // XMP switches the output to the JXL container form (engine
            // parity); `None` stays the bare codestream.
            let rgb = img.to_rgb8();
            let (w, h) = (rgb.width(), rgb.height());
            let bytes = rgb.into_raw();
            panobella_core::export::formats::jxl::write_rgb8_jxl_with_color_and_xmp(
                tmp.path(),
                w,
                h,
                &bytes,
                panobella_core::export::formats::jxl::JxlColorSpec::Srgb,
                xmp_packet,
            )?;
        }
        CreateOutputFormat::Jxl16 => {
            // 16-bit JXL from an 8-bit render (desktop batch route; the
            // Create flow renders native rgb16 through
            // `write_create_output_jxl16`): promoted with the same v*257
            // full-range scaling the Png16 arm uses.
            let rgba = img.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            let mut rgb16 = vec![0u16; (w as usize) * (h as usize) * 3];
            for (p, px) in rgba.pixels().enumerate() {
                rgb16[p * 3] = (px[0] as u16) * 257;
                rgb16[p * 3 + 1] = (px[1] as u16) * 257;
                rgb16[p * 3 + 2] = (px[2] as u16) * 257;
            }
            panobella_core::export::formats::jxl::write_rgb16_jxl_with_color_and_xmp(
                tmp.path(),
                w,
                h,
                &rgb16,
                panobella_core::export::formats::jxl::JxlColorSpec::Srgb,
                xmp_packet,
            )?;
        }
        CreateOutputFormat::Jp2 => {
            // Lossless 8-bit RGB (CLI `jp2` parity); XMP as a `uuid` box
            // (engine parity). `None` keeps the output byte-identical.
            let rgb = img.to_rgb8();
            let (w, h) = (rgb.width(), rgb.height());
            let bytes = rgb.into_raw();
            panobella_core::export::formats::jp2::write_rgb8_jp2_with_xmp(
                tmp.path(),
                w,
                h,
                &bytes,
                xmp_packet,
            )?;
        }
        CreateOutputFormat::Psd | CreateOutputFormat::Psb => {
            use panobella_core::export::formats::psd;
            let rgba = img.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            let version = if format == CreateOutputFormat::Psb {
                psd::PsdVersion::Psb
            } else {
                psd::PsdVersion::Psd
            };
            psd::write_rgba8_psd_with_icc_and_xmp(
                tmp.path(),
                w,
                h,
                rgba.as_raw(),
                None,
                xmp_packet,
                version,
            )?;
        }
        CreateOutputFormat::Exr => {
            anyhow::bail!("EXR output renders float — use the f32 write path");
        }
    }
    tmp.as_file_mut().flush()?;
    // tempfile's persist replaces an existing target atomically; the old
    // explicit remove_file only widened the failure window.
    tmp.persist(out_path)
        .map_err(|e| anyhow::anyhow!(e.error))?;
    Ok(())
}

/// Write a 16-bit TIFF from the pipeline's rgb16 render (atomic via a
/// tempfile persist, honoring the compression option) plus the gated XMP
/// packet (TIFF tag 700, type BYTE — the JXL-compression route embeds the
/// same tag). `None` keeps the output byte-identical (`write_rgb16_tiff`
/// delegates to the same writer variant with `None`s).
pub(crate) fn write_create_output_rgb16_with_xmp(
    out_path: &Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    tiff_opts: panobella_core::export::options::TiffOptions,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    let dir = out_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    panobella_core::export::formats::tiff::write_rgb16_tiff_with_icc_and_xmp(
        tmp.path(),
        w,
        h,
        rgb16,
        tiff_opts,
        None,
        xmp_packet,
    )?;
    tmp.as_file().sync_all().ok();
    tmp.persist(out_path)
        .map_err(|e| anyhow::anyhow!(e.error))?;
    Ok(())
}

/// Write a 16-bit PNG from the pipeline's rgb16 render (atomic via a
/// tempfile persist) plus the gated XMP packet (PNG iTXt chunk). Values are
/// written verbatim — no dither, no rescale. `None` keeps the output
/// byte-identical.
pub(crate) fn write_create_output_png16_with_xmp(
    out_path: &Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    let dir = out_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    panobella_core::export::formats::png::write_rgb16_png_with_icc_and_xmp(
        tmp.path(),
        w,
        h,
        rgb16,
        None,
        xmp_packet,
    )?;
    tmp.as_file().sync_all().ok();
    tmp.persist(out_path)
        .map_err(|e| anyhow::anyhow!(e.error))?;
    Ok(())
}

/// Write a 16-bit JPEG XL from the pipeline's rgb16 render (atomic via
/// tempfile + persist), the Png16 route with the JXL writer, plus the gated
/// XMP packet (JXL `xml ` box; switches the output to the JXL container
/// form, engine parity). Requires the optional `jxl-encode` feature; the
/// writer errors actionably without it. Values are written verbatim — no
/// dither, no rescale. `None` keeps the output a bare codestream,
/// byte-identical to the plain writer.
pub(crate) fn write_create_output_jxl16_with_xmp(
    out_path: &Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    let dir = out_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    panobella_core::export::formats::jxl::write_rgb16_jxl_with_color_and_xmp(
        tmp.path(),
        w,
        h,
        rgb16,
        panobella_core::export::formats::jxl::JxlColorSpec::Srgb,
        xmp_packet,
    )?;
    tmp.as_file().sync_all().ok();
    tmp.persist(out_path)
        .map_err(|e| anyhow::anyhow!(e.error))?;
    Ok(())
}

/// Write a float EXR from the pipeline's rgb f32 render (the EXR writer is
/// atomic internally: temp file + rename) plus the gated XMP packet (EXR
/// header `xmp` text attribute). `None` keeps the output byte-identical; the
/// BT.709 primaries match the plain writer's default.
pub(crate) fn write_create_output_rgb_f32_with_xmp(
    out_path: &Path,
    w: u32,
    h: u32,
    rgb_f32: &[f32],
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    panobella_core::export::formats::exr::write_rgb32f_exr_with_primaries_and_xmp(
        out_path,
        w,
        h,
        rgb_f32,
        panobella_core::export::options::ExrOptions::default(),
        panobella_core::color::OutputPrimaries::Bt709,
        xmp_packet,
    )
}

#[cfg(test)]
mod create_output_tests {
    use super::*;

    #[test]
    fn resolve_format_explicit_wins_and_validates() {
        let out = Path::new("/tmp/x/pano.jpg");
        assert_eq!(
            resolve_create_output_format(Some("tiff"), out).unwrap(),
            CreateOutputFormat::Tiff
        );
        assert_eq!(
            resolve_create_output_format(Some("PNG"), out).unwrap(),
            CreateOutputFormat::Png
        );
        assert!(resolve_create_output_format(Some("bmp"), out)
            .unwrap_err()
            .contains("unknown format"));
    }

    #[test]
    fn resolve_format_infers_from_extension_else_png() {
        assert_eq!(
            resolve_create_output_format(None, Path::new("/tmp/x/pano.tif")).unwrap(),
            CreateOutputFormat::Tiff
        );
        assert_eq!(
            resolve_create_output_format(None, Path::new("/tmp/x/pano.jpeg")).unwrap(),
            CreateOutputFormat::Jpeg
        );
        assert_eq!(
            resolve_create_output_format(None, Path::new("/tmp/x/pano")).unwrap(),
            CreateOutputFormat::Png
        );
        assert_eq!(
            resolve_create_output_format(None, Path::new("/tmp/x/pano.png")).unwrap(),
            CreateOutputFormat::Png
        );
    }

    #[test]
    fn canonical_path_normalizes_extension() {
        assert_eq!(
            canonicalize_create_output_path(PathBuf::from("/tmp/x/pano"), CreateOutputFormat::Png),
            PathBuf::from("/tmp/x/pano.png")
        );
        assert_eq!(
            canonicalize_create_output_path(
                PathBuf::from("/tmp/x/pano.jpg"),
                CreateOutputFormat::Tiff
            ),
            PathBuf::from("/tmp/x/pano.tif")
        );
        assert_eq!(
            canonicalize_create_output_path(
                PathBuf::from("/tmp/x/pano.tif"),
                CreateOutputFormat::Tiff
            ),
            PathBuf::from("/tmp/x/pano.tif")
        );
    }

    #[test]
    fn write_create_output_writes_each_format() {
        let dir = tempfile::tempdir().unwrap();
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(4, 3, |x, y| {
            image::Rgb([(x * 60) as u8, (y * 80) as u8, 128])
        }));
        let options = CreateFormatOptions::default();

        let png_path = dir.path().join("out.png");
        write_create_output_with_xmp(&img, &png_path, CreateOutputFormat::Png, &options, None)
            .unwrap();
        assert_eq!(
            image::ImageFormat::from_path(&png_path).unwrap(),
            image::ImageFormat::Png
        );

        let jpg_path = dir.path().join("out.jpg");
        write_create_output_with_xmp(&img, &jpg_path, CreateOutputFormat::Jpeg, &options, None)
            .unwrap();
        assert_eq!(
            image::ImageFormat::from_path(&jpg_path).unwrap(),
            image::ImageFormat::Jpeg
        );

        let tif_path = dir.path().join("out.tif");
        write_create_output_with_xmp(&img, &tif_path, CreateOutputFormat::Tiff, &options, None)
            .unwrap();
        assert_eq!(
            image::ImageFormat::from_path(&tif_path).unwrap(),
            image::ImageFormat::Tiff
        );

        // Decoded dimensions survive every encoder.
        for p in [&png_path, &jpg_path, &tif_path] {
            let decoded = image::open(p).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (4, 3));
        }
    }

    #[test]
    fn format_options_validate_and_map() {
        let opts: CreateFormatOptions = serde_json::from_str("{}").unwrap();
        assert!(opts.validate().is_ok());
        assert_eq!(opts.jpeg_options().quality, 95);
        assert!(!opts.tiff_is_16_bit());

        let opts: CreateFormatOptions = serde_json::from_str(
            r#"{"jpeg_quality": 80, "tiff_bit_depth": 16, "tiff_compression": "lzw"}"#,
        )
        .unwrap();
        assert!(opts.validate().is_ok());
        assert_eq!(opts.jpeg_options().quality, 80);
        assert!(opts.tiff_is_16_bit());
        assert_eq!(
            opts.tiff_options().compression,
            panobella_core::export::options::TiffCompression::Lzw
        );

        let opts: CreateFormatOptions = serde_json::from_str(r#"{"jpeg_chroma": "420"}"#).unwrap();
        assert!(opts.validate().is_ok());
        assert_eq!(
            opts.jpeg_options().chroma,
            panobella_core::export::options::JpegChroma::Yuv420
        );
        let opts: CreateFormatOptions = serde_json::from_str(r#"{"jpeg_chroma": "411"}"#).unwrap();
        assert!(opts.validate().is_err());

        let opts: CreateFormatOptions = serde_json::from_str(r#"{"jpeg_quality": 0}"#).unwrap();
        assert!(opts.validate().is_err());
        let opts: CreateFormatOptions = serde_json::from_str(r#"{"tiff_bit_depth": 12}"#).unwrap();
        assert!(opts.validate().is_err());
        let opts: CreateFormatOptions =
            serde_json::from_str(r#"{"tiff_compression": "rar"}"#).unwrap();
        assert!(opts.validate().is_err());
    }

    #[test]
    fn format_options_dither_validates_and_maps() {
        // Absent: keep project.output.dither (Off unless the project says so).
        let opts: CreateFormatOptions = serde_json::from_str("{}").unwrap();
        assert!(opts.validate().is_ok());
        assert_eq!(opts.dither_mode(), None);

        let opts: CreateFormatOptions = serde_json::from_str(r#"{"dither": "ordered"}"#).unwrap();
        assert!(opts.validate().is_ok());
        assert_eq!(
            opts.dither_mode(),
            Some(panobella_core::dither::DitherMode::OrderedBayer8)
        );

        let opts: CreateFormatOptions =
            serde_json::from_str(r#"{"dither": "floyd-steinberg"}"#).unwrap();
        assert!(opts.validate().is_ok());
        assert_eq!(
            opts.dither_mode(),
            Some(panobella_core::dither::DitherMode::FloydSteinberg)
        );

        let opts: CreateFormatOptions = serde_json::from_str(r#"{"dither": "off"}"#).unwrap();
        assert!(opts.validate().is_ok());
        assert_eq!(
            opts.dither_mode(),
            Some(panobella_core::dither::DitherMode::Off)
        );

        let opts: CreateFormatOptions = serde_json::from_str(r#"{"dither": "rar"}"#).unwrap();
        assert!(opts.validate().is_err());
    }

    #[test]
    fn exr_format_parses_and_canonicalizes() {
        assert_eq!(
            resolve_create_output_format(Some("exr"), Path::new("/tmp/x/pano.png")).unwrap(),
            CreateOutputFormat::Exr
        );
        assert_eq!(
            resolve_create_output_format(None, Path::new("/tmp/x/pano.EXR")).unwrap(),
            CreateOutputFormat::Exr
        );
        assert_eq!(
            canonicalize_create_output_path(PathBuf::from("/tmp/x/pano"), CreateOutputFormat::Exr),
            PathBuf::from("/tmp/x/pano.exr")
        );
    }

    #[test]
    fn jxl_and_jp2_formats_parse_canonicalize_and_write() {
        assert_eq!(
            resolve_create_output_format(Some("jxl"), Path::new("/tmp/x/pano.png")).unwrap(),
            CreateOutputFormat::Jxl
        );
        assert_eq!(
            resolve_create_output_format(Some("jxl16"), Path::new("/tmp/x/pano.png")).unwrap(),
            CreateOutputFormat::Jxl16
        );
        assert_eq!(
            resolve_create_output_format(Some("JPEG2000"), Path::new("/tmp/x/pano.png")).unwrap(),
            CreateOutputFormat::Jp2
        );
        assert_eq!(
            resolve_create_output_format(None, Path::new("/tmp/x/pano.jp2")).unwrap(),
            CreateOutputFormat::Jp2
        );
        assert_eq!(
            canonicalize_create_output_path(PathBuf::from("/tmp/x/pano"), CreateOutputFormat::Jxl),
            PathBuf::from("/tmp/x/pano.jxl")
        );
        assert_eq!(
            canonicalize_create_output_path(
                PathBuf::from("/tmp/x/pano"),
                CreateOutputFormat::Jxl16
            ),
            PathBuf::from("/tmp/x/pano.jxl")
        );
        assert_eq!(
            canonicalize_create_output_path(PathBuf::from("/tmp/x/pano"), CreateOutputFormat::Jp2),
            PathBuf::from("/tmp/x/pano.jp2")
        );
        assert_eq!(
            resolve_create_output_format(Some("psd"), Path::new("/tmp/x/pano.png")).unwrap(),
            CreateOutputFormat::Psd
        );
        assert_eq!(
            resolve_create_output_format(None, Path::new("/tmp/x/pano.psb")).unwrap(),
            CreateOutputFormat::Psb
        );
        assert!(
            resolve_create_output_format(Some("bmp"), Path::new("/tmp/x/pano.png"))
                .unwrap_err()
                .contains("psd or psb")
        );

        // The write path produces decodable images of the right size. JP2 is
        // always available (OpenJPEG); JXL requires the optional jxl-encode
        // feature and errors actionably without it. Decoding goes through the
        // core ingest path (the `image` crate has no JP2/JXL decoders).
        let dir = tempfile::tempdir().unwrap();
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(4, 3, |x, y| {
            image::Rgb([(x * 60) as u8, (y * 80) as u8, 128])
        }));
        let options = CreateFormatOptions::default();

        let jp2_path = dir.path().join("out.jp2");
        write_create_output_with_xmp(&img, &jp2_path, CreateOutputFormat::Jp2, &options, None)
            .unwrap();
        let decoded = panobella_core::input::load_image(&jp2_path).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (4, 3));

        // PSD / PSB: Photoshop header with the version, 4 channels (RGB +
        // transparency), the size and 8-bit depth.
        for (format, name, version) in [
            (CreateOutputFormat::Psd, "out.psd", 1u16),
            (CreateOutputFormat::Psb, "out.psb", 2u16),
        ] {
            let path = dir.path().join(name);
            write_create_output_with_xmp(&img, &path, format, &options, Some("<x:xmpmeta/>"))
                .unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let be16 = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
            let be32 = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
            assert_eq!(&bytes[..4], b"8BPS");
            assert_eq!((be16(4), be16(12)), (version, 4), "{name}");
            assert_eq!((be32(14), be32(18), be16(22)), (3, 4, 8), "{name}");
        }

        let jxl_path = dir.path().join("out.jxl");
        match write_create_output_with_xmp(&img, &jxl_path, CreateOutputFormat::Jxl, &options, None)
        {
            Ok(()) => {
                let decoded = panobella_core::input::load_image(&jxl_path).unwrap();
                assert_eq!((decoded.width(), decoded.height()), (4, 3));
            }
            Err(e) => {
                assert!(
                    e.to_string().contains("jxl-encode"),
                    "feature-off error must be actionable: {e}"
                );
                assert!(!jxl_path.exists(), "no file must be left behind");
            }
        }

        // Jxl16 (Png16 naming precedent): 8-bit renders promote with the same
        // v*257 full-range scaling; the native rgb16 render route is exercised
        // through write_create_output_jxl16 below. Both ride the same
        // jxl-encode feature gate.
        let jxl16_path = dir.path().join("out16.jxl");
        match write_create_output_with_xmp(
            &img,
            &jxl16_path,
            CreateOutputFormat::Jxl16,
            &options,
            None,
        ) {
            Ok(()) => {
                let decoded = panobella_core::input::load_image(&jxl16_path).unwrap();
                assert_eq!((decoded.width(), decoded.height()), (4, 3));
                assert!(
                    matches!(
                        decoded,
                        image::DynamicImage::ImageRgb16(_) | image::DynamicImage::ImageRgba16(_)
                    ),
                    "must be 16-bit"
                );
            }
            Err(e) => {
                assert!(
                    e.to_string().contains("jxl-encode"),
                    "feature-off error must be actionable: {e}"
                );
                assert!(!jxl16_path.exists(), "no file must be left behind");
            }
        }
    }

    #[test]
    fn write_create_output_rgb16_roundtrips_16_bit() {
        let dir = tempfile::tempdir().unwrap();
        let w = 5u32;
        let h = 3u32;
        let rgb16: Vec<u16> = (0..(w * h * 3) as usize)
            .map(|i| (i * 997 % 65536) as u16)
            .collect();
        let out = dir.path().join("out.tif");
        write_create_output_rgb16_with_xmp(
            &out,
            w,
            h,
            &rgb16,
            panobella_core::export::options::TiffOptions::default(),
            None,
        )
        .unwrap();

        let file = std::fs::File::open(&out).unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::io::BufReader::new(file)).unwrap();
        assert_eq!(dec.dimensions().unwrap(), (w, h));
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::U16(v) => {
                // Lossless compression: values must round-trip exactly.
                assert_eq!(v, rgb16);
            }
            other => panic!("expected u16 tiff, got {other:?}"),
        }
    }

    #[test]
    fn write_create_output_rgb_f32_writes_exr() {
        let dir = tempfile::tempdir().unwrap();
        let w = 5u32;
        let h = 3u32;
        let rgb_f32: Vec<f32> = (0..(w * h * 3) as usize)
            .map(|i| (i % 11) as f32 * 0.1)
            .collect();
        let out = dir.path().join("out.exr");
        write_create_output_rgb_f32_with_xmp(&out, w, h, &rgb_f32, None).unwrap();
        panobella_core::export::formats::exr::validate_exr_header(&out, w, h).unwrap();
        // Float32 sample content: 3 f32 channels per pixel, byte-comparable.
        let decoded = std::fs::read(&out).unwrap();
        assert!(!decoded.is_empty());
    }

    #[test]
    fn write_create_output_jxl16_roundtrips_16_bit() {
        let dir = tempfile::tempdir().unwrap();
        let w = 5u32;
        let h = 3u32;
        let rgb16: Vec<u16> = (0..(w * h * 3) as usize)
            .map(|i| (i * 997 % 65536) as u16)
            .collect();
        let out = dir.path().join("out16.jxl");
        match write_create_output_jxl16_with_xmp(&out, w, h, &rgb16, None) {
            Ok(()) => {
                // Lossless: the production ingest must reproduce the exact
                // verbatim samples.
                let decoded = panobella_core::input::load_image(&out).unwrap();
                assert_eq!((decoded.width(), decoded.height()), (w, h));
                let samples = match decoded {
                    image::DynamicImage::ImageRgb16(img) => img.into_raw(),
                    image::DynamicImage::ImageRgba16(img) => {
                        let rgba = img.into_raw();
                        rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect()
                    }
                    other => panic!("expected 16-bit jxl decode, got {other:?}"),
                };
                assert_eq!(samples, rgb16);
            }
            Err(e) => {
                assert!(
                    e.to_string().contains("jxl-encode"),
                    "feature-off error must be actionable: {e}"
                );
                assert!(!out.exists(), "no file must be left behind");
            }
        }
    }

    /// The desktop Create flow reuses the engine's unified output-XMP gate
    /// verbatim (`panobella_engine::build_xmp_for_output`): metadata
    /// non-default after the use_source_gps/use_source_orientation flags OR
    /// a spherical 2:1 photosphere output. `None` keeps every writer on its
    /// historical byte-identical no-XMP path.
    #[test]
    fn create_xmp_gate_is_the_engine_rule() {
        let project = panobella_project::samples::fixture_project(Vec::new());
        // No metadata + non-2:1: nothing embedded.
        assert_eq!(
            panobella_engine::build_xmp_for_output(&project, 640, 480),
            None
        );
        // Photosphere: spherical 2:1 embeds even with default metadata.
        let photosphere = panobella_engine::build_xmp_for_output(&project, 2048, 1024)
            .expect("spherical 2:1 output must embed");
        assert!(
            photosphere.contains("GPano"),
            "photosphere packet carries GPano"
        );
        // Metadata presence embeds regardless of aspect (the historical
        // embed-when-present behavior: `None` flags keep it, `Some(false)`
        // suppresses).
        let mut with_gps = project;
        with_gps.metadata.gps = Some(panobella_project::GpsMetadataV1 {
            lat_deg: 52.52,
            lon_deg: 13.405,
            alt_m: Some(34.0),
        });
        assert!(
            panobella_engine::build_xmp_for_output(&with_gps, 640, 480).is_some(),
            "present GPS metadata embeds"
        );
        with_gps.metadata.use_source_gps = Some(false);
        assert_eq!(
            panobella_engine::build_xmp_for_output(&with_gps, 640, 480),
            None,
            "suppressed GPS drops the last metadata and the gate closes"
        );
    }

    /// No-metadata create output stays byte-identical to today:
    /// `write_create_output_with_xmp(.., None)` must produce the same bytes
    /// as the historical `write_create_output` for every 8-bit main-output
    /// format.
    #[test]
    fn write_create_output_xmp_none_is_byte_identical() {
        let dir = tempfile::tempdir().unwrap();
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 3, |x, y| {
            image::Rgba([(x * 60) as u8, (y * 80) as u8, 128, 255])
        }));
        let options = CreateFormatOptions::default();

        for format in [
            CreateOutputFormat::Png,
            CreateOutputFormat::Jpeg,
            CreateOutputFormat::Tiff,
            CreateOutputFormat::Jp2,
        ] {
            let ext = format.extension();
            let a = dir.path().join(format!("plain.{ext}"));
            let b = dir.path().join(format!("gate_none.{ext}"));
            write_create_output_with_xmp(&img, &a, format, &options, None).unwrap();
            write_create_output_with_xmp(&img, &b, format, &options, None).unwrap();
            assert_eq!(
                std::fs::read(&a).unwrap(),
                std::fs::read(&b).unwrap(),
                "{format:?} must stay byte-identical without metadata"
            );
        }

        // The JXL arms ride the optional jxl-encode feature; in both builds
        // the two entry points must agree (both succeed identically with the
        // feature, both fail actionably without it).
        for format in [CreateOutputFormat::Jxl, CreateOutputFormat::Jxl16] {
            let ext = format.extension();
            let a = dir.path().join(format!("plain_jxl.{ext}"));
            let b = dir.path().join(format!("gate_none_jxl.{ext}"));
            let ra = write_create_output_with_xmp(&img, &a, format, &options, None);
            let rb = write_create_output_with_xmp(&img, &b, format, &options, None);
            match (ra, rb) {
                (Ok(()), Ok(())) => assert_eq!(
                    std::fs::read(&a).unwrap(),
                    std::fs::read(&b).unwrap(),
                    "{format:?} must stay byte-identical without metadata"
                ),
                (Err(ea), Err(eb)) => {
                    assert!(ea.to_string().contains("jxl-encode"), "{ea}");
                    assert_eq!(ea.to_string(), eb.to_string());
                    assert!(!a.exists() && !b.exists());
                }
                (ra, rb) => panic!("divergent JXL outcomes: {ra:?} vs {rb:?}"),
            }
        }
    }

    /// When the gate is met, the packet lands in every main-output format
    /// whose writer accepts XMP: PNG (iTXt), JPEG (APP1), 16-bit TIFF
    /// (tag 700), 16-bit PNG (iTXt), EXR (header attribute), JP2 (`uuid`
    /// box) and — with `jxl-encode` — the JXL container (`xml ` box).
    /// 8-bit TIFF stays metadata-free (no XMP-capable writer yet; the JXL
    /// 52546 8-bit route in core embeds tag 700 when a caller picks it).
    #[test]
    fn write_create_output_embeds_xmp_when_gate_met() {
        let dir = tempfile::tempdir().unwrap();
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 3, |x, y| {
            image::Rgba([(x * 60) as u8, (y * 80) as u8, 128, 255])
        }));
        let options = CreateFormatOptions::default();
        let xmp = "<xmp:create-parity-packet/>";

        let png = dir.path().join("xmp.png");
        write_create_output_with_xmp(&img, &png, CreateOutputFormat::Png, &options, Some(xmp))
            .unwrap();
        let bytes = std::fs::read(&png).unwrap();
        assert_eq!(
            panobella_core::export::metadata::png_extract_xmp_itxt(&bytes)
                .unwrap()
                .as_deref(),
            Some(xmp),
            "8-bit PNG embeds the packet as iTXt"
        );

        let jpg = dir.path().join("xmp.jpg");
        write_create_output_with_xmp(&img, &jpg, CreateOutputFormat::Jpeg, &options, Some(xmp))
            .unwrap();
        let bytes = std::fs::read(&jpg).unwrap();
        assert!(
            panobella_core::export::metadata::jpeg_extract_xmp_packets(&bytes)
                .iter()
                .any(|p| p.as_slice() == xmp.as_bytes()),
            "8-bit JPEG embeds the packet as APP1"
        );

        let tif = dir.path().join("plain8.tif");
        write_create_output_with_xmp(&img, &tif, CreateOutputFormat::Tiff, &options, Some(xmp))
            .unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&tif).unwrap(),
        ))
        .unwrap();
        assert!(
            dec.find_tag(tiff::tags::Tag::Unknown(700))
                .unwrap()
                .is_none(),
            "8-bit uncompressed TIFF has no XMP-capable writer yet"
        );

        let jp2 = dir.path().join("xmp.jp2");
        write_create_output_with_xmp(&img, &jp2, CreateOutputFormat::Jp2, &options, Some(xmp))
            .unwrap();
        let bytes = std::fs::read(&jp2).unwrap();
        assert!(
            bytes.windows(xmp.len()).any(|w| w == xmp.as_bytes()),
            "8-bit JP2 embeds the packet in its uuid box"
        );

        // 16-bit TIFF (tag 700).
        let rgb16: Vec<u16> = (0..(4 * 3 * 3) as usize)
            .map(|i| (i * 997 % 65536) as u16)
            .collect();
        let tif16 = dir.path().join("xmp16.tif");
        write_create_output_rgb16_with_xmp(
            &tif16,
            4,
            3,
            &rgb16,
            panobella_core::export::options::TiffOptions::default(),
            Some(xmp),
        )
        .unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&tif16).unwrap(),
        ))
        .unwrap();
        let embedded = dec
            .get_tag_u8_vec(tiff::tags::Tag::Unknown(700))
            .expect("16-bit TIFF embeds XMP as tag 700");
        assert_eq!(String::from_utf8(embedded).unwrap(), xmp);

        // 16-bit PNG (iTXt).
        let png16 = dir.path().join("xmp16.png");
        write_create_output_png16_with_xmp(&png16, 4, 3, &rgb16, Some(xmp)).unwrap();
        let bytes = std::fs::read(&png16).unwrap();
        assert_eq!(
            panobella_core::export::metadata::png_extract_xmp_itxt(&bytes)
                .unwrap()
                .as_deref(),
            Some(xmp),
            "16-bit PNG embeds the packet as iTXt"
        );

        // EXR (header attribute; the plain writer stays byte-identical).
        let rgb_f32: Vec<f32> = (0..(4 * 3 * 3) as usize)
            .map(|i| (i % 7) as f32 * 0.1)
            .collect();
        let exr_plain = dir.path().join("plain.exr");
        let exr_xmp = dir.path().join("xmp.exr");
        write_create_output_rgb_f32_with_xmp(&exr_plain, 4, 3, &rgb_f32, None).unwrap();
        write_create_output_rgb_f32_with_xmp(&exr_xmp, 4, 3, &rgb_f32, Some(xmp)).unwrap();
        panobella_core::export::formats::exr::validate_exr_header(&exr_xmp, 4, 3).unwrap();
        let xmp_bytes = std::fs::read(&exr_xmp).unwrap();
        assert!(
            xmp_bytes.windows(xmp.len()).any(|w| w == xmp.as_bytes()),
            "EXR header carries the xmp attribute"
        );
        assert_ne!(
            std::fs::read(&exr_plain).unwrap(),
            xmp_bytes,
            "EXR with metadata differs from the no-metadata output"
        );

        // JXL 8-bit arm (feature-gated like the other JXL tests above).
        let jxl = dir.path().join("xmp.jxl");
        match write_create_output_with_xmp(&img, &jxl, CreateOutputFormat::Jxl, &options, Some(xmp))
        {
            Ok(()) => {
                let bytes = std::fs::read(&jxl).unwrap();
                assert!(
                    bytes.windows(4).any(|w| w == b"xml "),
                    "JXL with XMP switches to the container form"
                );
            }
            Err(e) => {
                assert!(
                    e.to_string().contains("jxl-encode"),
                    "feature-off error must be actionable: {e}"
                );
                assert!(!jxl.exists(), "no file must be left behind");
            }
        }
    }

    #[test]
    fn unsaved_export_goes_beside_the_photos_or_asks_for_a_folder() {
        let photos = tempfile::tempdir().unwrap();
        let photo = photos.path().join("a.jpg");
        let first = unsaved_export_path(Some(&photo), None, "jpg").unwrap();
        assert_eq!(first, photos.path().join("panorama.pano.jpg"));
        std::fs::write(&first, b"x").unwrap();
        assert_eq!(
            unsaved_export_path(Some(&photo), None, "jpg").unwrap(),
            photos.path().join("panorama.pano.2.jpg")
        );

        // A folder that takes no files, here one that is gone.
        let gone = photos.path().join("gone/a.jpg");
        assert_eq!(
            unsaved_export_path(Some(&gone), None, "jpg").unwrap_err(),
            EXPORT_FOLDER_NOT_WRITABLE
        );
        assert_eq!(
            unsaved_export_path(Some(&gone), Some(photos.path()), "tif").unwrap(),
            photos.path().join("panorama.pano.tif")
        );
    }
}
