use std::{
    io::{BufReader, Cursor},
    path::Path,
};

use image::{DynamicImage, ImageDecoder as _, ImageReader};

use crate::{input_guard, raw::RawProcessor, Error};

#[cfg(target_os = "macos")]
#[path = "input_heif_macos.rs"]
mod heif_macos;

const HEIF_EXTENSIONS: &[&str] = &["heic", "heif"];

/// Whether the current platform can import the given lowercase extension.
pub fn is_heif_extension(ext: &str) -> bool {
    cfg!(target_os = "macos") && HEIF_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

const JPEG2000_EXTENSIONS: &[&str] = &["jp2", "j2k", "j2c", "jpc", "jpx"];
const JPEG2000_SIGNATURE: &[u8] = b"\x00\x00\x00\x0cjP  \r\n\x87\n";
const JPEG2000_CODESTREAM_SIGNATURE: &[u8] = b"\xff\x4f\xff\x51";
const TIFF_XMP_TAG: tiff::tags::Tag = tiff::tags::Tag::Unknown(700);
/// XMP UUID box identifier for JPEG 2000 (Adobe XMP Part 3). `pub(crate)` so
/// the JP2 write path (`export::formats::jp2`) splices boxes the read path
/// below recognizes — one shared definition, no drift.
pub(crate) const JPEG2000_XMP_UUID: [u8; 16] = [
    0xbe, 0x7a, 0xcf, 0xcb, 0x97, 0xa9, 0x42, 0xe8, 0x9c, 0x71, 0x99, 0x94, 0x91, 0xe3, 0xaf, 0xac,
];
const JXL_EXTENSIONS: &[&str] = &["jxl"];
/// Raw JXL codestream signature (0xFF 0x0A).
const JXL_CODESTREAM_SIGNATURE: &[u8] = &[0xff, 0x0a];
/// JXL ISOBMFF container signature (ftyp box with the JXL brand).
const JXL_CONTAINER_SIGNATURE: &[u8] = b"\x00\x00\x00\x0cJXL \r\n\x87\n";

/// Deterministic JPEG 2000 decode settings used for fixtures and production ingest.
///
/// Panobella always decodes the full codestream (`reduce=0`, `layers=0`, full image area),
/// disables progressive/truncated decode acceptance (`strict=true`), and applies no extra color
/// transforms beyond the decoder's pixel conversion.
pub const JPEG2000_DECODE_POLICY: &str =
    "full resolution, all quality layers, whole image, strict codestream validation";

/// Deterministic JPEG XL decode settings used for fixtures and production ingest.
///
/// Panobella decodes the first frame of the codestream at full resolution via
/// `jxl-oxide` (pure Rust, no libjxl), lets the renderer apply the JXL
/// orientation, and maps samples to 8-bit or 16-bit RGBA per the codestream's
/// declared bit depth.
pub const JXL_DECODE_POLICY: &str =
    "full resolution first frame, orientation applied, bit-depth-preserving RGBA output";

pub fn summarize_input_metadata(
    path: &Path,
) -> Result<
    (
        Option<crate::exif::ExifSummary>,
        Option<crate::raw::EmbeddedLensProfile>,
    ),
    Error,
> {
    if RawProcessor::is_raw(path) {
        let (summary, lens_profile) = RawProcessor::extract_metadata(path)?;
        Ok((Some(summary), lens_profile))
    } else {
        let exif = crate::exif::read_exif_summary(path)?;
        let xmp = summarize_xmp_metadata(path)?;
        Ok((merge_metadata_summaries(exif, xmp), None))
    }
}

pub fn load_any_image(
    path: &Path,
    raw_preprocess: Option<&crate::raw::RawPreprocessParams>,
    lens_profile: Option<&crate::raw::EmbeddedLensProfile>,
) -> Result<DynamicImage, Error> {
    Ok(load_any_image_developed(path, raw_preprocess, lens_profile)?.0)
}

/// [`load_any_image`] plus the per-image sensor clip levels: `Some([...])`
/// for RAW decodes (post-WB sensor clip per channel — see
/// `RawProcessor::process_to_f32_developed`), `None` for every non-RAW
/// source (rasters decode into a [0,1] range; HDR/EXR radiance has no
/// sensor clip metadata).
pub fn load_any_image_developed(
    path: &Path,
    raw_preprocess: Option<&crate::raw::RawPreprocessParams>,
    lens_profile: Option<&crate::raw::EmbeddedLensProfile>,
) -> Result<(DynamicImage, Option<[f64; 3]>), Error> {
    if RawProcessor::is_raw(path) {
        let default_params;
        let params = if let Some(params) = raw_preprocess {
            params
        } else {
            default_params = crate::raw::RawPreprocessParams::default();
            &default_params
        };
        let developed = RawProcessor::process_to_f32_developed(path, params, lens_profile)?;
        Ok((developed.image, Some(developed.sensor_clip_levels)))
    } else {
        Ok((load_color_raster(path)?, None))
    }
}

/// Decode any supported input into display-ready pixels for previews and
/// thumbnails. Tagged RGB rasters are converted to sRGB during decode.
/// Scene-linear float decodes receive the sRGB transfer here for display.
pub fn load_display_image(path: &Path) -> Result<DynamicImage, Error> {
    let img = load_any_image(path, None, None)?;
    Ok(match img {
        image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_) => {
            encode_linear_f32_to_srgb8(&img)
        }
        other => other,
    })
}

fn encode_linear_f32_to_srgb8(img: &DynamicImage) -> DynamicImage {
    let encode = |v: f32| -> u8 { (crate::color::transfer::linear_f32_to_srgb_u16(v) >> 8) as u8 };
    match img {
        image::DynamicImage::ImageRgb32F(rgb) => {
            let mut out = image::RgbImage::new(rgb.width(), rgb.height());
            for (dst, src) in out.pixels_mut().zip(rgb.pixels()) {
                let p = src.0;
                *dst = image::Rgb([encode(p[0]), encode(p[1]), encode(p[2])]);
            }
            DynamicImage::ImageRgb8(out)
        }
        image::DynamicImage::ImageRgba32F(rgba) => {
            let mut out = image::RgbaImage::new(rgba.width(), rgba.height());
            for (dst, src) in out.pixels_mut().zip(rgba.pixels()) {
                let p = src.0;
                *dst = image::Rgba([
                    encode(p[0]),
                    encode(p[1]),
                    encode(p[2]),
                    encode(p[3].clamp(0.0, 1.0)),
                ]);
            }
            DynamicImage::ImageRgba8(out)
        }
        _ => img.clone(),
    }
}

pub fn load_image(path: &Path) -> Result<DynamicImage, Error> {
    // Read the file once and route through the bytes-based decoders so the
    // XMP-orientation fallback reuses the same buffer instead of re-reading
    // the file from disk after decode.
    let bytes = read_all_from_path(path)?;
    decode_raster_bytes(path, &bytes, false)
}

/// Decode a photographic raster into the pipeline's sRGB input encoding.
/// Numeric assets such as masks should use [`load_image`] instead.
pub fn load_color_raster(path: &Path) -> Result<DynamicImage, Error> {
    let bytes = read_all_from_path(path)?;
    decode_raster_bytes(path, &bytes, true)
}

/// Image dimensions for any supported input, including RAW/DNG.
///
/// `image::image_dimensions` sniffs the format from the file EXTENSION and
/// rejects `.dng`/`.arw`/... outright ("file extension was not recognized as
/// an image format") — every caller that sees user source images must go
/// through this helper instead. RAW dimensions are read from the TIFF IFD
/// (all supported RAW containers are TIFF-based) without decoding the pixel
/// data, falling back to a full RAW decode for exotic containers.
pub fn load_image_dimensions(path: &Path) -> Result<(u32, u32), Error> {
    if RawProcessor::is_raw(path) {
        return match crate::raw::decode_raw_metadata(path) {
            Ok(raw) => {
                let (mut w, mut h) = (raw.width as u64, raw.height as u64);
                if raw.orientation.swaps_axes() {
                    std::mem::swap(&mut w, &mut h);
                }
                u32::try_from(w)
                    .ok()
                    .zip(u32::try_from(h).ok())
                    .ok_or_else(|| {
                        decode_error_with_message(
                            path,
                            format!("RAW dimensions {w}x{h} exceed the 32-bit image limits"),
                        )
                    })
            }
            Err(e) => {
                let is_dng = path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"));
                let message = if is_dng {
                    format!(
                        "RAW metadata is unreadable ({e}); re-export the file as 16-bit TIFF from your RAW developer if the camera is unsupported"
                    )
                } else {
                    format!(
                        "RAW metadata is unreadable ({e}); if this camera model or RAW compression mode is not yet supported, convert the file to DNG first (for example with Adobe DNG Converter) or re-export as 16-bit TIFF"
                    )
                };
                Err(decode_error_with_message(path, message))
            }
        };
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if HEIF_EXTENSIONS.contains(&extension.as_str()) {
        #[cfg(target_os = "macos")]
        return heif_macos::dimensions(path);
        #[cfg(not(target_os = "macos"))]
        return Err(decode_error_with_message(
            path,
            "HEIC/HEIF import currently requires macOS ImageIO".into(),
        ));
    }
    if JPEG2000_EXTENSIONS.contains(&extension.as_str())
        || JXL_EXTENSIONS.contains(&extension.as_str())
    {
        use image::GenericImageView;
        return load_image(path).map(|image| image.dimensions());
    }
    let (w, h) = if crate::insp::is_insp_path(path) {
        input_guard::open_regular_file(path)
            .map(|file| ImageReader::new(std::io::BufReader::new(file)))
            .map_err(|source| Error::ReadFile {
                path: path.to_path_buf(),
                source,
            })?
            .with_guessed_format()
            .map_err(|source| Error::DecodeImage {
                path: path.to_path_buf(),
                source: image::ImageError::IoError(source),
            })?
            .into_dimensions()
    } else {
        input_guard::image_reader(path).and_then(|reader| reader.into_dimensions())
    }
    .map_err(|source| Error::DecodeImage {
        path: path.to_path_buf(),
        source,
    })?;
    // EXIF and XMP orientation 5–8 exchange width and height.
    let orientation = summarize_input_metadata(path)?
        .0
        .and_then(|m| m.orientation);
    if matches!(orientation, Some(5..=8)) {
        Ok((h, w))
    } else {
        Ok((w, h))
    }
}

#[cfg(test)]
fn load_image_from_reader<R: std::io::Read>(path: &Path, reader: R) -> Result<DynamicImage, Error> {
    let bytes = read_all_from_reader(path, reader)?;
    decode_raster_bytes(path, &bytes, false)
}

#[cfg(test)]
fn read_all_from_reader<R: std::io::Read>(path: &Path, mut reader: R) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|source| Error::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(bytes)
}

fn read_all_from_path(path: &Path) -> Result<Vec<u8>, Error> {
    input_guard::read_regular_file(path).map_err(|source| Error::ReadFile {
        path: path.to_path_buf(),
        source,
    })
}

fn decode_raster_bytes(
    path: &Path,
    bytes: &[u8],
    color_manage: bool,
) -> Result<DynamicImage, Error> {
    match detect_raster_format(path, bytes) {
        RasterFormat::Heif => decode_heif_bytes(path, bytes),
        RasterFormat::Tiff => decode_tiff_bytes(path, bytes, color_manage),
        RasterFormat::Jpeg2000 => decode_jpeg2000_bytes(path, bytes),
        RasterFormat::Jxl => decode_jxl_bytes(path, bytes),
        RasterFormat::Standard => decode_standard_bytes(path, bytes, color_manage),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RasterFormat {
    Standard,
    Heif,
    Tiff,
    Jpeg2000,
    Jxl,
}

fn detect_raster_format(path: &Path, bytes: &[u8]) -> RasterFormat {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    if HEIF_EXTENSIONS.contains(&ext.as_str()) {
        RasterFormat::Heif
    } else if bytes.starts_with(JXL_CODESTREAM_SIGNATURE)
        || bytes.starts_with(JXL_CONTAINER_SIGNATURE)
        || JXL_EXTENSIONS.contains(&ext.as_str())
    {
        RasterFormat::Jxl
    } else if bytes.starts_with(JPEG2000_SIGNATURE)
        || bytes.starts_with(JPEG2000_CODESTREAM_SIGNATURE)
        || JPEG2000_EXTENSIONS.contains(&ext.as_str())
    {
        RasterFormat::Jpeg2000
    } else if is_tiff_header(bytes) || matches!(ext.as_str(), "tif" | "tiff") {
        RasterFormat::Tiff
    } else {
        RasterFormat::Standard
    }
}

fn decode_heif_bytes(path: &Path, bytes: &[u8]) -> Result<DynamicImage, Error> {
    #[cfg(target_os = "macos")]
    {
        heif_macos::decode(path, bytes)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bytes;
        Err(decode_error_with_message(
            path,
            "HEIC/HEIF import currently requires macOS ImageIO".into(),
        ))
    }
}

fn is_tiff_header(bytes: &[u8]) -> bool {
    matches!(
        bytes,
        [0x49, 0x49, 42, 0, ..]
            | [0x4d, 0x4d, 0, 42, ..]
            | [0x49, 0x49, 43, 0, ..]
            | [0x4d, 0x4d, 0, 43, ..]
    )
}

fn read_icc(decoder: &mut impl image::ImageDecoder, path: &Path, enabled: bool) -> Option<Vec<u8>> {
    if !enabled {
        return None;
    }
    match decoder.icc_profile() {
        Ok(profile) => profile,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "could not read the embedded color profile");
            None
        }
    }
}

fn apply_input_icc(image: &mut DynamicImage, profile: Option<Vec<u8>>, path: &Path) {
    if let Some(profile) = profile {
        if let Err(error) = crate::color::icc::apply_input_profile(image, &profile) {
            tracing::warn!(%error, path = %path.display(), "could not apply the embedded color profile");
        }
    }
}

fn decode_standard_bytes(
    path: &Path,
    bytes: &[u8],
    color_manage: bool,
) -> Result<DynamicImage, Error> {
    let mut reader = ImageReader::new(Cursor::new(bytes));
    reader = reader
        .with_guessed_format()
        .map_err(|source| Error::DecodeImage {
            path: path.to_path_buf(),
            source: image::ImageError::IoError(source),
        })?;

    let mut decoder = reader.into_decoder().map_err(|source| Error::DecodeImage {
        path: path.to_path_buf(),
        source,
    })?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let profile = read_icc(&mut decoder, path, color_manage);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|source| Error::DecodeImage {
        path: path.to_path_buf(),
        source,
    })?;
    apply_orientation(
        &mut img,
        orientation,
        xmp_orientation_from_bytes(path, bytes),
    );
    apply_input_icc(&mut img, profile, path);
    Ok(img)
}

fn decode_tiff_bytes(path: &Path, bytes: &[u8], color_manage: bool) -> Result<DynamicImage, Error> {
    let mut decoder = image::codecs::tiff::TiffDecoder::new(BufReader::new(Cursor::new(bytes)))
        .map_err(|source| diagnose_tiff_decode_error(path, bytes, Some(source)))?;
    // TIFF's tag reader also uses its pixel decoding buffer limit. Read the
    // profile under the codec's default metadata limits before sizing that
    // buffer to the raster, which can be smaller than the profile itself.
    let profile = read_icc(&mut decoder, path, color_manage);
    // Direct construction bypasses ImageReader's raster allocation policy and
    // leaves the lower TIFF codec default in place. Apply the same bounded
    // policy as the other raster decoders before allocating the image buffer.
    let limits = image::Limits::default();
    limits
        .clone()
        .reserve(decoder.total_bytes())
        .and_then(|()| decoder.set_limits(limits))
        .map_err(|source| Error::DecodeImage {
            path: path.to_path_buf(),
            source,
        })?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)
        .map_err(|source| diagnose_tiff_decode_error(path, bytes, Some(source)))?;
    apply_orientation(
        &mut img,
        orientation,
        xmp_orientation_from_bytes(path, bytes),
    );
    apply_input_icc(&mut img, profile, path);
    Ok(img)
}

/// Reads the size from the codestream header (which allocates no samples) and
/// checks it against the file.
fn check_jpeg2000_size(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let header = jpeg2k::DumpImage::from_bytes(bytes).map_err(|err| {
        decode_error_with_message(
            path,
            format!("JPEG 2000 decode failed ({JPEG2000_DECODE_POLICY}): {err}"),
        )
    })?;
    input_guard::check_announced_size(
        header.img.orig_width().into(),
        header.img.orig_height().into(),
        header.img.num_components().into(),
        bytes.len(),
    )
    .map(|_| ())
    .map_err(|err| decode_error_with_message(path, format!("JPEG 2000: {err}")))
}

fn decode_jpeg2000_bytes(path: &Path, bytes: &[u8]) -> Result<DynamicImage, Error> {
    check_jpeg2000_size(path, bytes)?;
    let params = jpeg2k::DecodeParameters::new()
        .reduce(0)
        .layers(0)
        .decode_area(None)
        .strict(true);
    let jp2 = jpeg2k::Image::from_bytes_with(bytes, params).map_err(|err| {
        decode_error_with_message(
            path,
            format!("JPEG 2000 decode failed ({JPEG2000_DECODE_POLICY}): {err}"),
        )
    })?;
    DynamicImage::try_from(&jp2).map_err(|err| {
        decode_error_with_message(path, format!("JPEG 2000 pixel conversion failed: {err}"))
    })
}

/// Memory the JPEG XL decoder may use besides the image's own planes.
const JXL_BASE_BYTES: usize = 1 << 30;
/// Memory per announced sample: the decoder keeps several planes of four-byte
/// samples at once. A frame can be larger than the image that shows it, so the
/// announced size alone does not bound the memory.
const JXL_BYTES_PER_SAMPLE: u64 = 32;

/// The JPEG XL image once its header is read, usually from the first bytes.
fn read_jxl_header(bytes: &[u8]) -> jxl_oxide::Result<jxl_oxide::JxlImage> {
    let tracker = jxl_oxide::AllocTracker::with_limit(JXL_BASE_BYTES);
    let mut image = jxl_oxide::JxlImage::builder()
        .alloc_tracker(tracker)
        .build_uninit();
    let (mut at, mut step) = (0, 4096);
    loop {
        let end = bytes.len().min(at + step);
        at += image.feed_bytes(&bytes[at..end])?;
        match image.try_init()? {
            jxl_oxide::InitializeResult::Initialized(image) => return Ok(image),
            jxl_oxide::InitializeResult::NeedMoreData(_) if end == bytes.len() => {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
            }
            jxl_oxide::InitializeResult::NeedMoreData(more) => image = more,
        }
        step *= 2;
    }
}

/// Reads a JPEG XL file after checking the size in its header; the decoder
/// gets a memory limit that fits that size.
fn read_jxl(bytes: &[u8]) -> Result<jxl_oxide::JxlImage, String> {
    let head = read_jxl_header(bytes).map_err(|err| err.to_string())?;
    let metadata = &head.image_header().metadata;
    let color = if metadata.grayscale() { 1 } else { 3 };
    let samples = input_guard::check_announced_size(
        head.width().into(),
        head.height().into(),
        color + metadata.ec_info.len() as u64,
        bytes.len(),
    )?;
    let planes = usize::try_from(samples * JXL_BYTES_PER_SAMPLE).unwrap_or(usize::MAX);
    let tracker = jxl_oxide::AllocTracker::with_limit(planes.saturating_add(JXL_BASE_BYTES));
    jxl_oxide::JxlImage::builder()
        .alloc_tracker(tracker)
        .read(Cursor::new(bytes))
        .map_err(|err| err.to_string())
}

fn decode_jxl_bytes(path: &Path, bytes: &[u8]) -> Result<DynamicImage, Error> {
    let image = read_jxl(bytes).map_err(|err| {
        decode_error_with_message(
            path,
            format!("JPEG XL decode failed ({JXL_DECODE_POLICY}): {err}"),
        )
    })?;
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 {
        return Err(decode_error_with_message(
            path,
            format!("JPEG XL image has zero dimensions ({JXL_DECODE_POLICY})"),
        ));
    }
    // jxl-oxide applies the codestream orientation during render; width() and
    // height() already reflect it.
    let render = image.render_frame(0).map_err(|err| {
        decode_error_with_message(
            path,
            format!("JPEG XL render failed ({JXL_DECODE_POLICY}): {err}"),
        )
    })?;
    let fb = render.image_all_channels();
    if fb.width() != w as usize || fb.height() != h as usize {
        return Err(decode_error_with_message(
            path,
            format!(
                "JPEG XL rendered frame {}x{} does not match header {}x{} ({JXL_DECODE_POLICY})",
                fb.width(),
                fb.height(),
                w,
                h
            ),
        ));
    }
    let bits_per_sample = image.image_header().metadata.bit_depth.bits_per_sample();
    let samples = fb.buf();
    let img = match (fb.channels(), bits_per_sample > 8) {
        (3, false) => rgb8_from_samples(samples, w, h),
        (4, false) => rgba8_from_samples(samples, w, h),
        (3, true) => rgb16_from_samples(samples, w, h),
        (4, true) => rgba16_from_samples(samples, w, h),
        (channels, _) => {
            return Err(decode_error_with_message(
                path,
                format!(
                    "JPEG XL image has unsupported channel count {channels} ({JXL_DECODE_POLICY})"
                ),
            ));
        }
    };
    Ok(img)
}

fn sample_to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn sample_to_u16(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * 65535.0).round() as u16
}

fn rgb8_from_samples(samples: &[f32], w: u32, h: u32) -> DynamicImage {
    let mut out = image::RgbImage::new(w, h);
    for (idx, dst) in out.pixels_mut().enumerate() {
        let p = idx * 3;
        *dst = image::Rgb([
            sample_to_u8(samples[p]),
            sample_to_u8(samples[p + 1]),
            sample_to_u8(samples[p + 2]),
        ]);
    }
    DynamicImage::ImageRgb8(out)
}

fn rgba8_from_samples(samples: &[f32], w: u32, h: u32) -> DynamicImage {
    let mut out = image::RgbaImage::new(w, h);
    for (idx, dst) in out.pixels_mut().enumerate() {
        let p = idx * 4;
        *dst = image::Rgba([
            sample_to_u8(samples[p]),
            sample_to_u8(samples[p + 1]),
            sample_to_u8(samples[p + 2]),
            sample_to_u8(samples[p + 3]),
        ]);
    }
    DynamicImage::ImageRgba8(out)
}

fn rgb16_from_samples(samples: &[f32], w: u32, h: u32) -> DynamicImage {
    let mut out = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::new(w, h);
    for (idx, dst) in out.pixels_mut().enumerate() {
        let p = idx * 3;
        *dst = image::Rgb([
            sample_to_u16(samples[p]),
            sample_to_u16(samples[p + 1]),
            sample_to_u16(samples[p + 2]),
        ]);
    }
    DynamicImage::ImageRgb16(out)
}

fn rgba16_from_samples(samples: &[f32], w: u32, h: u32) -> DynamicImage {
    let mut out = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::new(w, h);
    for (idx, dst) in out.pixels_mut().enumerate() {
        let p = idx * 4;
        *dst = image::Rgba([
            sample_to_u16(samples[p]),
            sample_to_u16(samples[p + 1]),
            sample_to_u16(samples[p + 2]),
            sample_to_u16(samples[p + 3]),
        ]);
    }
    DynamicImage::ImageRgba16(out)
}

fn apply_orientation(
    img: &mut DynamicImage,
    decoded: image::metadata::Orientation,
    xmp_fallback: Option<image::metadata::Orientation>,
) {
    let orientation = if decoded == image::metadata::Orientation::NoTransforms {
        xmp_fallback.unwrap_or(decoded)
    } else {
        decoded
    };
    img.apply_orientation(orientation);
}

fn xmp_orientation_from_bytes(path: &Path, bytes: &[u8]) -> Option<image::metadata::Orientation> {
    // NoTransforms can mean explicit EXIF Orientation=1, not missing EXIF.
    // An XMP fallback must never override that authored identity transform.
    let explicit_exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(bytes))
        .ok()
        .is_some_and(|metadata| {
            metadata
                .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                .and_then(|field| field.value.get_uint(0))
                .is_some_and(|value| (1..=8).contains(&value))
        });
    if explicit_exif {
        return None;
    }
    extract_xmp_packet_from_bytes(path, bytes)
        .and_then(|packet| xmp_orientation_from_packet(&packet))
}

fn summarize_xmp_metadata(path: &Path) -> Result<Option<crate::exif::ExifSummary>, Error> {
    let bytes = read_all_from_path(path)?;
    Ok(extract_xmp_packet_from_bytes(path, &bytes)
        .and_then(|packet| xmp_summary_from_packet(path, &packet)))
}

fn merge_metadata_summaries(
    primary: Option<crate::exif::ExifSummary>,
    fallback: Option<crate::exif::ExifSummary>,
) -> Option<crate::exif::ExifSummary> {
    match (primary, fallback) {
        (None, None) => None,
        (Some(summary), None) | (None, Some(summary)) => Some(summary),
        (Some(mut primary), Some(fallback)) => {
            primary.has_exif |= fallback.has_exif;
            if primary.lens_model.is_none() {
                primary.lens_model = fallback.lens_model;
                if primary.lens_model.is_some() {
                    primary.provenance.lens_model = fallback.provenance.lens_model;
                }
            }
            if primary.make_name.is_none() {
                primary.make_name = fallback.make_name;
                if primary.make_name.is_some() {
                    primary.provenance.make_name = fallback.provenance.make_name;
                }
            }
            if primary.model_name.is_none() {
                primary.model_name = fallback.model_name;
                if primary.model_name.is_some() {
                    primary.provenance.model_name = fallback.provenance.model_name;
                }
            }
            if primary.focal_length_mm.is_none() {
                primary.focal_length_mm = fallback.focal_length_mm;
                if primary.focal_length_mm.is_some() {
                    primary.provenance.focal_length_mm = fallback.provenance.focal_length_mm;
                }
            }
            if primary.focal_length_35mm.is_none() {
                primary.focal_length_35mm = fallback.focal_length_35mm;
                if primary.focal_length_35mm.is_some() {
                    primary.provenance.focal_length_35mm = fallback.provenance.focal_length_35mm;
                }
            }
            if primary.sensor_width_mm.is_none() {
                primary.sensor_width_mm = fallback.sensor_width_mm;
                if primary.sensor_width_mm.is_some() {
                    primary.provenance.sensor_width_mm = fallback.provenance.sensor_width_mm;
                }
            }
            if primary.sensor_height_mm.is_none() {
                primary.sensor_height_mm = fallback.sensor_height_mm;
                if primary.sensor_height_mm.is_some() {
                    primary.provenance.sensor_height_mm = fallback.provenance.sensor_height_mm;
                }
            }
            if primary.fov_diag_deg_35mm.is_none() {
                primary.fov_diag_deg_35mm = fallback.fov_diag_deg_35mm;
            }
            if primary.fov_horiz_deg_35mm.is_none() {
                primary.fov_horiz_deg_35mm = fallback.fov_horiz_deg_35mm;
            }
            if primary.white_balance_kelvin.is_none() {
                primary.white_balance_kelvin = fallback.white_balance_kelvin;
            }
            if primary.exposure_time.is_none() {
                primary.exposure_time = fallback.exposure_time;
            }
            if primary.f_number.is_none() {
                primary.f_number = fallback.f_number;
            }
            if primary.iso.is_none() {
                primary.iso = fallback.iso;
            }
            if primary.orientation.is_none() {
                primary.orientation = fallback.orientation;
                if primary.orientation.is_some() {
                    primary.provenance.orientation = fallback.provenance.orientation;
                }
            }
            if primary.capture_time.is_none() {
                primary.capture_time = fallback.capture_time;
                if primary.capture_time.is_some() {
                    primary.provenance.capture_time = fallback.provenance.capture_time;
                }
            }
            if primary.pano.is_none() {
                primary.pano = fallback.pano;
                if primary.pano.is_some() {
                    primary.provenance.pano = fallback.provenance.pano;
                }
            }
            // Pose priors: prefer the richer summary rather than blindly
            // preferring the primary (EXIF). A yaw-only EXIF compass pose
            // must not mask a full gimbal yaw/pitch/roll XMP pose on drone
            // images that carry both; ties keep the primary (EXIF) so
            // same-strength poses stay deterministic.
            {
                let primary_pose = primary.capture_pose.take();
                let fallback_pose = fallback.capture_pose;
                let (chosen, used_fallback) = match (primary_pose, fallback_pose) {
                    (Some(p), Some(f)) => {
                        if f.confidence > p.confidence {
                            (Some(f), true)
                        } else {
                            (Some(p), false)
                        }
                    }
                    (Some(p), None) => (Some(p), false),
                    (None, f) => {
                        let used = f.is_some();
                        (f, used)
                    }
                };
                primary.capture_pose = chosen;
                if primary.capture_pose.is_some() {
                    primary.provenance.capture_pose = if used_fallback {
                        fallback.provenance.capture_pose
                    } else {
                        primary.provenance.capture_pose
                    };
                }
            }
            primary.issues.extend(fallback.issues);
            Some(primary)
        }
    }
}

fn extract_xmp_packet_from_bytes(path: &Path, bytes: &[u8]) -> Option<String> {
    match detect_raster_format(path, bytes) {
        RasterFormat::Heif => None,
        RasterFormat::Tiff => extract_tiff_xmp_packet(bytes).ok().flatten(),
        RasterFormat::Standard => extract_jpeg_xmp_packet(bytes),
        RasterFormat::Jpeg2000 => extract_jpeg2000_xmp_packet(bytes),
        RasterFormat::Jxl => extract_jxl_xmp_packet(bytes),
    }
}

fn extract_jxl_xmp_packet(bytes: &[u8]) -> Option<String> {
    let image = read_jxl(bytes).ok()?;
    match image.aux_boxes().first_xml() {
        jxl_oxide::AuxBoxData::Data(payload) => {
            let packet = String::from_utf8(payload.to_vec()).ok()?;
            let trimmed = packet.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        _ => None,
    }
}

fn extract_tiff_xmp_packet(bytes: &[u8]) -> Result<Option<String>, tiff::TiffError> {
    let mut decoder = tiff::decoder::Decoder::new(Cursor::new(bytes))?;
    let packet = decoder.find_tag(TIFF_XMP_TAG)?;
    let Some(packet) = packet else {
        return Ok(None);
    };
    match packet.into_u8_vec() {
        Ok(raw) => Ok(String::from_utf8(raw).ok()),
        Err(_) => Ok(None),
    }
}

fn extract_jpeg_xmp_packet(bytes: &[u8]) -> Option<String> {
    // Keep JPEG XMP extraction logic shared with the writer/repair tooling.
    // This also avoids subtle segment-walk drift between independent implementations.
    crate::export::metadata::jpeg_extract_xmp_packets(bytes)
        .into_iter()
        .next()
        .and_then(|packet| String::from_utf8(packet).ok())
}

/// Extract the raw XMP packet from a JPEG 2000 container (`xml ` box or an
/// XMP `uuid` box). `pub(crate)` so the JP2 write path's tests can use the
/// production extraction as their round-trip oracle.
pub(crate) fn extract_jpeg2000_xmp_packet(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(JPEG2000_CODESTREAM_SIGNATURE) {
        return None;
    }
    let mut offset = 0usize;
    while offset + 8 <= bytes.len() {
        let box_len = u32::from_be_bytes(bytes[offset..offset + 4].try_into().ok()?) as usize;
        let box_type = &bytes[offset + 4..offset + 8];
        let (header_len, total_len) = if box_len == 1 {
            if offset + 16 > bytes.len() {
                return None;
            }
            let large =
                u64::from_be_bytes(bytes[offset + 8..offset + 16].try_into().ok()?) as usize;
            (16usize, large)
        } else if box_len == 0 {
            (8usize, bytes.len().saturating_sub(offset))
        } else {
            (8usize, box_len)
        };
        // `None` also when the box claims to be shorter than its header.
        let payload = input_guard::slice_at(bytes, offset, total_len)?.get(header_len..)?;
        if box_type == b"xml " {
            if let Ok(packet) = std::str::from_utf8(payload) {
                return Some(packet.to_string());
            }
        } else if box_type == b"uuid"
            && payload.len() > JPEG2000_XMP_UUID.len()
            && payload[..JPEG2000_XMP_UUID.len()] == JPEG2000_XMP_UUID
        {
            // The Panobella JP2 writer (`export::formats::jp2`) 0-pads the
            // packet to a 16-byte payload alignment (ISO 15444-1 XDR box
            // layout); strip the trailing padding so the original packet is
            // recovered byte-for-byte.
            if let Ok(packet) = std::str::from_utf8(&payload[JPEG2000_XMP_UUID.len()..]) {
                return Some(packet.trim_end_matches('\0').to_string());
            }
        }
        offset += total_len;
    }
    None
}

fn xmp_orientation_from_packet(packet: &str) -> Option<image::metadata::Orientation> {
    ["tiff:Orientation", "exif:Orientation"]
        .into_iter()
        .find_map(|name| extract_xml_attr(packet, name))
        .and_then(|value| value.trim().parse::<u8>().ok())
        .and_then(image::metadata::Orientation::from_exif)
}

#[allow(clippy::field_reassign_with_default)] // each field is followed by a conditional provenance update; a literal init would duplicate every parse call
fn xmp_summary_from_packet(path: &Path, packet: &str) -> Option<crate::exif::ExifSummary> {
    let mut summary = crate::exif::ExifSummary::default();
    summary.make_name = xmp_first_value(packet, &["tiff:Make", "exif:Make"])
        .map(crate::exif::normalize_camera_make);
    if summary.make_name.is_some() {
        summary.provenance.make_name = crate::exif::MetadataValueSource::Xmp;
    }
    summary.model_name = xmp_first_value(packet, &["tiff:Model", "exif:Model"])
        .map(crate::exif::normalize_camera_model);
    if summary.model_name.is_some() {
        summary.provenance.model_name = crate::exif::MetadataValueSource::Xmp;
    }
    summary.lens_model =
        xmp_first_value(packet, &["aux:Lens", "aux:LensModel", "exifEX:LensModel"])
            .map(crate::exif::normalize_lens_model);
    if summary.lens_model.is_some() {
        summary.provenance.lens_model = crate::exif::MetadataValueSource::Xmp;
    }
    summary.focal_length_mm = parse_xmp_number_field(
        path,
        packet,
        &["exif:FocalLength"],
        "focal_length_mm",
        &mut summary.issues,
    );
    if summary.focal_length_mm.is_some() {
        summary.provenance.focal_length_mm = crate::exif::MetadataValueSource::Xmp;
    }
    summary.focal_length_35mm = parse_xmp_number_field(
        path,
        packet,
        &["exif:FocalLengthIn35mmFilm"],
        "focal_length_35mm",
        &mut summary.issues,
    );
    if summary.focal_length_35mm.is_some() {
        summary.provenance.focal_length_35mm = crate::exif::MetadataValueSource::Xmp;
    }
    if let Some(capture_time) = xmp_first_value(
        packet,
        &[
            "exif:DateTimeOriginal",
            "photoshop:DateCreated",
            "xmp:CreateDate",
        ],
    ) {
        summary.capture_time = crate::exif::normalize_capture_time(
            path,
            "capture_time",
            &capture_time,
            crate::exif::MetadataValueSource::Xmp,
            &mut summary.issues,
        );
        if summary.capture_time.is_some() {
            summary.provenance.capture_time = crate::exif::MetadataValueSource::Xmp;
        }
    }
    summary.orientation = xmp_first_value(packet, &["tiff:Orientation", "exif:Orientation"])
        .and_then(|value| match value.trim().parse::<u8>() {
            Ok(v) if (1..=8).contains(&v) => Some(v),
            _ => {
                summary.issues.push(crate::exif::MetadataIssue {
                    path: path.display().to_string(),
                    field: "orientation".to_string(),
                    source: crate::exif::MetadataValueSource::Xmp,
                    message: format!(
                        "{}: malformed orientation; expected an XMP orientation value in 1..=8",
                        path.display()
                    ),
                });
                None
            }
        });
    if summary.orientation.is_some() {
        summary.provenance.orientation = crate::exif::MetadataValueSource::Xmp;
    }
    summary.pano = xmp_pano_summary(path, packet, &mut summary.issues);
    if summary.pano.is_some() {
        summary.provenance.pano = crate::exif::MetadataValueSource::Xmp;
    }
    summary.capture_pose = xmp_capture_pose_summary(path, packet, &mut summary.issues);
    if summary.capture_pose.is_some() {
        summary.provenance.capture_pose = crate::exif::MetadataValueSource::Xmp;
    }
    if let Some(f35) = summary
        .focal_length_35mm
        .filter(|f| f.is_finite() && *f > 0.0)
    {
        let sensor_diag_mm = (36.0_f64 * 36.0 + 24.0_f64 * 24.0).sqrt();
        summary.fov_diag_deg_35mm = Some(fov_deg(sensor_diag_mm, f35));
        summary.fov_horiz_deg_35mm = Some(fov_deg(36.0, f35));
    }

    if summary.lens_model.is_none()
        && summary.make_name.is_none()
        && summary.model_name.is_none()
        && summary.focal_length_mm.is_none()
        && summary.focal_length_35mm.is_none()
        && summary.orientation.is_none()
        && summary.capture_time.is_none()
        && summary.pano.is_none()
        && summary.capture_pose.is_none()
        && summary.issues.is_empty()
    {
        None
    } else {
        Some(summary)
    }
}

fn parse_xmp_number_field(
    path: &Path,
    packet: &str,
    names: &[&str],
    field_name: &str,
    issues: &mut Vec<crate::exif::MetadataIssue>,
) -> Option<f64> {
    let raw = xmp_first_value(packet, names)?;
    match parse_xmp_number(&raw) {
        Some(value) if value.is_finite() && value > 0.0 => Some(value),
        _ => {
            issues.push(crate::exif::MetadataIssue {
                path: path.display().to_string(),
                field: field_name.to_string(),
                source: crate::exif::MetadataValueSource::Xmp,
                message: format!(
                    "{}: malformed {field_name}; could not parse '{raw}' as a positive number",
                    path.display()
                ),
            });
            None
        }
    }
}

fn parse_xmp_u32_field(packet: &str, names: &[&str]) -> Option<u32> {
    xmp_first_value(packet, names)?.trim().parse::<u32>().ok()
}

fn xmp_capture_pose_summary(
    path: &Path,
    packet: &str,
    issues: &mut Vec<crate::exif::MetadataIssue>,
) -> Option<crate::exif::CapturePoseSummary> {
    let yaw = parse_pose_axis(
        path,
        packet,
        "capture_pose.yaw_deg",
        &[
            "drone-dji:GimbalYawDegree",
            "drone-dji:FlightYawDegree",
            "GPano:PoseHeadingDegrees",
            "Camera:MotionHeading",
            "apple-fi:PoseHeadingDegrees",
            "xmpDM:cameraYaw",
            "exif:GPSImgDirection",
        ],
        issues,
    );
    let pitch = parse_pose_axis(
        path,
        packet,
        "capture_pose.pitch_deg",
        &[
            "drone-dji:GimbalPitchDegree",
            "GPano:PosePitchDegrees",
            "Camera:MotionPitch",
            "apple-fi:PosePitchDegrees",
            "xmpDM:cameraPitch",
        ],
        issues,
    );
    let roll = parse_pose_axis(
        path,
        packet,
        "capture_pose.roll_deg",
        &[
            "drone-dji:GimbalRollDegree",
            "GPano:PoseRollDegrees",
            "Camera:MotionRoll",
            "apple-fi:PoseRollDegrees",
            "xmpDM:cameraRoll",
        ],
        issues,
    );

    let mut tags_used = Vec::new();
    let yaw_deg = yaw.as_ref().map(|axis| {
        tags_used.extend(axis.tags_used.iter().cloned());
        axis.value_deg
    });
    let pitch_deg = pitch.as_ref().map(|axis| {
        tags_used.extend(axis.tags_used.iter().cloned());
        axis.value_deg
    });
    let roll_deg = roll.as_ref().map(|axis| {
        tags_used.extend(axis.tags_used.iter().cloned());
        axis.value_deg
    });

    if yaw_deg.is_none() && pitch_deg.is_none() && roll_deg.is_none() {
        return None;
    }

    tags_used.sort();
    tags_used.dedup();
    let source_kind = capture_pose_source_kind(&tags_used);
    let axis_count = [yaw_deg, pitch_deg, roll_deg]
        .into_iter()
        .filter(|value| value.is_some())
        .count();
    let base_confidence: f32 = match source_kind {
        crate::exif::CapturePoseSourceKind::Drone => 0.95,
        crate::exif::CapturePoseSourceKind::PhoneImu => 0.85,
        crate::exif::CapturePoseSourceKind::PanoXmp => 0.8,
        crate::exif::CapturePoseSourceKind::Compass => 0.55,
        crate::exif::CapturePoseSourceKind::Generic => 0.7,
    };
    let axis_penalty: f32 = match axis_count {
        3 => 0.0,
        2 => 0.1,
        1 => 0.25,
        _ => 1.0,
    };

    Some(crate::exif::CapturePoseSummary {
        yaw_deg,
        pitch_deg,
        roll_deg,
        confidence: (base_confidence - axis_penalty).clamp(0.0, 1.0),
        source_kind,
        tags_used,
    })
}

#[derive(Debug, Clone)]
struct PoseAxisSummary {
    value_deg: f64,
    tags_used: Vec<String>,
}

fn parse_pose_axis(
    path: &Path,
    packet: &str,
    field_name: &str,
    tag_names: &[&str],
    issues: &mut Vec<crate::exif::MetadataIssue>,
) -> Option<PoseAxisSummary> {
    let mut parsed = Vec::new();
    for &tag_name in tag_names {
        let Some(raw) = xmp_first_value(packet, &[tag_name]) else {
            continue;
        };
        let Some(value_deg) = parse_xmp_number(&raw).map(normalize_angle_deg) else {
            issues.push(crate::exif::MetadataIssue {
                path: path.display().to_string(),
                field: field_name.to_string(),
                source: crate::exif::MetadataValueSource::Xmp,
                message: format!(
                    "{}: malformed {field_name}; could not parse {tag_name}='{raw}' as degrees",
                    path.display()
                ),
            });
            continue;
        };
        parsed.push((tag_name.to_string(), value_deg));
    }

    if parsed.is_empty() {
        return None;
    }

    let baseline = parsed[0].1;
    if parsed
        .iter()
        .any(|(_, value)| angular_distance_deg(*value, baseline) > 5.0)
    {
        let tags = parsed
            .iter()
            .map(|(tag, value)| format!("{tag}={value:.3}"))
            .collect::<Vec<_>>()
            .join(", ");
        issues.push(crate::exif::MetadataIssue {
            path: path.display().to_string(),
            field: field_name.to_string(),
            source: crate::exif::MetadataValueSource::Xmp,
            message: format!(
                "{}: inconsistent {field_name}; falling back because tags disagree ({tags})",
                path.display()
            ),
        });
        return None;
    }

    let value_deg = baseline;
    let tags_used = parsed.into_iter().map(|(tag, _)| tag).collect();
    Some(PoseAxisSummary {
        value_deg,
        tags_used,
    })
}

fn capture_pose_source_kind(tags_used: &[String]) -> crate::exif::CapturePoseSourceKind {
    if tags_used.iter().any(|tag| tag.starts_with("drone-dji:")) {
        crate::exif::CapturePoseSourceKind::Drone
    } else if tags_used
        .iter()
        .any(|tag| tag.starts_with("Camera:Motion") || tag.starts_with("apple-fi:"))
    {
        crate::exif::CapturePoseSourceKind::PhoneImu
    } else if tags_used.iter().any(|tag| tag.starts_with("GPano:")) {
        crate::exif::CapturePoseSourceKind::PanoXmp
    } else if tags_used.iter().any(|tag| tag == "exif:GPSImgDirection") {
        crate::exif::CapturePoseSourceKind::Compass
    } else {
        crate::exif::CapturePoseSourceKind::Generic
    }
}

fn normalize_angle_deg(value: f64) -> f64 {
    let wrapped = (value + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped == -180.0 {
        180.0
    } else {
        wrapped
    }
}

fn angular_distance_deg(a: f64, b: f64) -> f64 {
    normalize_angle_deg(a - b).abs()
}

fn xmp_pano_summary(
    path: &Path,
    packet: &str,
    issues: &mut Vec<crate::exif::MetadataIssue>,
) -> Option<crate::exif::PanoMetadataSummary> {
    let projection_type = xmp_first_value(packet, &["GPano:ProjectionType"]);
    let full_width_pixels = parse_xmp_u32_field(packet, &["GPano:FullPanoWidthPixels"]);
    let full_height_pixels = parse_xmp_u32_field(packet, &["GPano:FullPanoHeightPixels"]);
    let cropped_left_pixels = parse_xmp_u32_field(packet, &["GPano:CroppedAreaLeftPixels"]);
    let cropped_top_pixels = parse_xmp_u32_field(packet, &["GPano:CroppedAreaTopPixels"]);
    let cropped_width_pixels = parse_xmp_u32_field(packet, &["GPano:CroppedAreaImageWidthPixels"]);
    let cropped_height_pixels =
        parse_xmp_u32_field(packet, &["GPano:CroppedAreaImageHeightPixels"]);

    for (field_name, raw_name, value) in [
        (
            "full_width_pixels",
            "GPano:FullPanoWidthPixels",
            full_width_pixels,
        ),
        (
            "full_height_pixels",
            "GPano:FullPanoHeightPixels",
            full_height_pixels,
        ),
        (
            "cropped_left_pixels",
            "GPano:CroppedAreaLeftPixels",
            cropped_left_pixels,
        ),
        (
            "cropped_top_pixels",
            "GPano:CroppedAreaTopPixels",
            cropped_top_pixels,
        ),
        (
            "cropped_width_pixels",
            "GPano:CroppedAreaImageWidthPixels",
            cropped_width_pixels,
        ),
        (
            "cropped_height_pixels",
            "GPano:CroppedAreaImageHeightPixels",
            cropped_height_pixels,
        ),
    ] {
        if value.is_none() && xmp_first_value(packet, &[raw_name]).is_some() {
            issues.push(crate::exif::MetadataIssue {
                path: path.display().to_string(),
                field: field_name.to_string(),
                source: crate::exif::MetadataValueSource::Xmp,
                message: format!(
                    "{}: malformed {field_name}; could not parse {raw_name}",
                    path.display()
                ),
            });
        }
    }

    if projection_type.is_none()
        && full_width_pixels.is_none()
        && full_height_pixels.is_none()
        && cropped_left_pixels.is_none()
        && cropped_top_pixels.is_none()
        && cropped_width_pixels.is_none()
        && cropped_height_pixels.is_none()
    {
        None
    } else {
        Some(crate::exif::PanoMetadataSummary {
            projection_type,
            full_width_pixels,
            full_height_pixels,
            cropped_left_pixels,
            cropped_top_pixels,
            cropped_width_pixels,
            cropped_height_pixels,
        })
    }
}

fn xmp_first_value(packet: &str, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| extract_xml_attr(packet, name).or_else(|| extract_xml_text(packet, name)))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn extract_xml_attr(packet: &str, attr_name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{attr_name}={quote}");
        if let Some(start) = packet.find(&needle) {
            let rest = &packet[start + needle.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn extract_xml_text(packet: &str, tag_name: &str) -> Option<String> {
    let start = format!("<{tag_name}>");
    let end = format!("</{tag_name}>");
    let start_idx = packet.find(&start)? + start.len();
    let rest = &packet[start_idx..];
    let end_idx = rest.find(&end)?;
    Some(rest[..end_idx].to_string())
}

fn parse_xmp_number(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if let Some((num, den)) = trimmed.split_once('/') {
        let numerator = num.trim().parse::<f64>().ok()?;
        let denominator = den.trim().parse::<f64>().ok()?;
        if denominator.abs() <= f64::EPSILON {
            None
        } else {
            Some(numerator / denominator)
        }
    } else {
        trimmed.parse::<f64>().ok()
    }
}

fn fov_deg(sensor_size_mm: f64, focal_length_mm: f64) -> f64 {
    2.0 * ((sensor_size_mm / (2.0 * focal_length_mm))
        .atan()
        .to_degrees())
}

fn diagnose_tiff_decode_error(
    path: &Path,
    bytes: &[u8],
    fallback: Option<image::ImageError>,
) -> Error {
    let diagnosed = match tiff::decoder::Decoder::new(Cursor::new(bytes)) {
        Ok(mut decoder) => decoder.read_image().err().map(format_tiff_error),
        Err(err) => Some(format_tiff_error(err)),
    };
    let message = diagnosed.unwrap_or_else(|| match fallback {
        Some(source) => source.to_string(),
        None => "TIFF decode failed".to_string(),
    });
    decode_error_with_message(path, message)
}

fn format_tiff_error(err: tiff::TiffError) -> String {
    match err {
        tiff::TiffError::FormatError(tiff::TiffFormatError::RequiredTagNotFound(tag)) => {
            format!(
                "TIFF is missing required tag `{tag:?}`; re-save the file with complete strip/tile metadata"
            )
        }
        tiff::TiffError::FormatError(tiff::TiffFormatError::InvalidTagValueType(tag)) => {
            format!(
                "TIFF tag `{tag:?}` has an unexpected type; the file's metadata is inconsistent"
            )
        }
        tiff::TiffError::FormatError(tiff::TiffFormatError::StripTileTagConflict) => {
            "TIFF mixes strip and tile bookkeeping tags; re-save as a standard tiled or stripped TIFF"
                .to_string()
        }
        tiff::TiffError::FormatError(tiff::TiffFormatError::CompressedDataCorrupt(message)) => {
            format!("TIFF compressed payload is corrupt: {message}")
        }
        tiff::TiffError::UnsupportedError(tiff::TiffUnsupportedError::UnsupportedCompressionMethod(
            method,
        )) => format!(
            "TIFF compression method `{method:?}` is unsupported by this build; re-save as uncompressed, Deflate, LZW, or baseline JPEG-in-TIFF"
        ),
        tiff::TiffError::UnsupportedError(tiff::TiffUnsupportedError::UnknownCompressionMethod) => {
            "TIFF compression method is unknown; re-save with a common TIFF compression setting"
                .to_string()
        }
        other => format!("TIFF decode failed: {other}"),
    }
}

fn decode_error_with_message(path: &Path, message: String) -> Error {
    Error::DecodeImage {
        path: path.to_path_buf(),
        source: image::ImageError::Decoding(image::error::DecodingError::new(
            image::error::ImageFormatHint::Unknown,
            message,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView as _, ImageBuffer, ImageEncoder as _, Rgb};
    use std::io;

    const JPEG_XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

    #[test]
    fn photographic_tiff_applies_embedded_rgb_profile_at_native_depth() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("adobe-rgb.tif");
        let profile = moxcms::ColorProfile::new_adobe_rgb().encode().unwrap();
        let source = [
            30_000u16, 40_000, 50_000, 12_345, 40_000, 40_000, 40_000, 65_535,
        ];
        let mut encoder =
            tiff::encoder::TiffEncoder::new(std::fs::File::create(&path).unwrap()).unwrap();
        let mut tiff = encoder
            .new_image::<tiff::encoder::colortype::RGBA16>(2, 1)
            .unwrap();
        tiff.encoder()
            .write_tag(tiff::tags::Tag::Unknown(34675), profile.as_slice())
            .unwrap();
        tiff.write_data(&source).unwrap();

        let decoded = load_color_raster(&path).unwrap().into_rgba16();
        // Adobe RGB's R/B primaries differ from sRGB while green is shared.
        // Compare to the Adobe RGB D65 → sRGB D65 matrix and sRGB transfer.
        let [r, g, b] =
            [30_000, 40_000, 50_000].map(|code| (code as f64 / 65_535.0).powf(563.0 / 256.0));
        for (channel, linear) in [1.39836 * r - 0.39836 * g, g, 1.04293 * b - 0.04293 * g]
            .into_iter()
            .enumerate()
        {
            let expected = ((1.055 * linear.powf(1.0 / 2.4) - 0.055) * 65_535.0).round() as u16;
            let actual = decoded.get_pixel(0, 0)[channel];
            assert!(
                actual.abs_diff(expected) < 45,
                "channel {channel}: {actual}, expected {expected}"
            );
        }
        let numeric_asset = load_image(&path).unwrap();
        assert_eq!(numeric_asset.into_rgba16().into_raw(), source);
        assert_eq!(decoded.get_pixel(0, 0)[3], 12_345);
        assert_eq!(decoded.get_pixel(1, 0)[3], 65_535);
    }

    #[test]
    fn embedded_profile_rgb16_converts_each_interleaved_pixel_independently() {
        let profile = moxcms::ColorProfile::new_adobe_rgb().encode().unwrap();
        let source = ImageBuffer::from_fn(257, 3, |x, y| {
            let i = 1 + x + 257 * y;
            Rgb([(i * 1_391) as u16, (i * 4_197) as u16, (i * 11_583) as u16])
        });
        let mut decoded = DynamicImage::ImageRgb16(source.clone());
        crate::color::icc::apply_input_profile(&mut decoded, &profile).unwrap();
        for (index, (expected, actual)) in source
            .pixels()
            .zip(decoded.into_rgb16().pixels())
            .enumerate()
        {
            let [r, g, b] = expected
                .0
                .map(|code| (f64::from(code) / 65_535.0).powf(563.0 / 256.0));
            let linear = [1.39836 * r - 0.39836 * g, g, 1.04293 * b - 0.04293 * g];
            for (value, expected_linear) in actual.0.into_iter().zip(linear) {
                let expected_code = if expected_linear <= 0.003_130_8 {
                    12.92 * expected_linear
                } else {
                    1.055 * expected_linear.powf(1.0 / 2.4) - 0.055
                };
                let expected = (65_535.0 * expected_code.clamp(0.0, 1.0)).round() as u16;
                assert!(
                    value.abs_diff(expected) < 160,
                    "pixel {index}: {value}, expected {expected}"
                );
            }
        }
    }

    fn fixture_path(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("input_formats")
            .join(name)
    }

    fn write_png(path: &Path, colors: &[[u8; 3]], width: u32, height: u32) {
        let mut pixels = Vec::with_capacity(colors.len() * 3);
        for color in colors {
            pixels.extend_from_slice(color);
        }
        let img = ImageBuffer::<Rgb<u8>, _>::from_vec(width, height, pixels).unwrap();
        img.save(path).unwrap();
    }

    fn make_tiled_rgb_tiff_bytes() -> Vec<u8> {
        let pixel_data = [255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        let ifd_offset = 8u32;
        let entry_count = 11u16;
        let ifd_bytes = 2 + (entry_count as usize * 12) + 4;
        let bits_offset = ifd_offset as usize + ifd_bytes;
        let data_offset = bits_offset + 6;
        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&ifd_offset.to_le_bytes());
        out.extend_from_slice(&entry_count.to_le_bytes());

        let entries = [
            (256u16, 4u16, 1u32, 2u32),
            (257u16, 4u16, 1u32, 2u32),
            (258u16, 3u16, 3u32, bits_offset as u32),
            (259u16, 3u16, 1u32, 1u32),
            (262u16, 3u16, 1u32, 2u32),
            (277u16, 3u16, 1u32, 3u32),
            (284u16, 3u16, 1u32, 1u32),
            (322u16, 4u16, 1u32, 2u32),
            (323u16, 4u16, 1u32, 2u32),
            (324u16, 4u16, 1u32, data_offset as u32),
            (325u16, 4u16, 1u32, pixel_data.len() as u32),
        ];
        for (tag, typ, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(
            &[8u16.to_le_bytes(), 8u16.to_le_bytes(), 8u16.to_le_bytes()].concat(),
        );
        out.extend_from_slice(&pixel_data);
        out
    }

    fn make_jpeg_with_xmp(orientation: u8) -> Vec<u8> {
        let mut jpeg = Vec::new();
        let img = ImageBuffer::<Rgb<u8>, _>::from_vec(2, 1, vec![255, 0, 0, 0, 255, 0]).unwrap();
        {
            let mut cursor = Cursor::new(&mut jpeg);
            let encoder = image::codecs::jpeg::JpegEncoder::new(&mut cursor);
            encoder
                .write_image(img.as_raw(), 2, 1, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        let packet = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Orientation="{orientation}" /></rdf:RDF></x:xmpmeta>"#
        );
        let payload_len = JPEG_XMP_ID.len() + packet.len() + 2;
        let mut segment = Vec::with_capacity(payload_len + 2);
        segment.extend_from_slice(&[0xff, 0xe1]);
        segment.extend_from_slice(&(payload_len as u16).to_be_bytes());
        segment.extend_from_slice(JPEG_XMP_ID);
        segment.extend_from_slice(packet.as_bytes());

        let mut with_xmp = Vec::with_capacity(jpeg.len() + segment.len());
        with_xmp.extend_from_slice(&jpeg[..2]);
        with_xmp.extend_from_slice(&segment);
        with_xmp.extend_from_slice(&jpeg[2..]);
        with_xmp
    }

    struct ChunkedReader {
        data: Vec<u8>,
        offset: usize,
        max_chunk: usize,
        stop_after: Option<usize>,
    }

    impl std::io::Read for ChunkedReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if let Some(stop_after) = self.stop_after {
                if self.offset >= stop_after {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "simulated short read",
                    ));
                }
            }
            if self.offset >= self.data.len() {
                return Ok(0);
            }
            let limit = self.max_chunk.min(buf.len());
            let remaining = self.data.len() - self.offset;
            let allowed = self
                .stop_after
                .map(|stop_after| stop_after.saturating_sub(self.offset))
                .unwrap_or(remaining);
            let count = remaining.min(limit).min(allowed);
            buf[..count].copy_from_slice(&self.data[self.offset..self.offset + count]);
            self.offset += count;
            Ok(count)
        }
    }

    #[test]
    fn load_image_decodes_jpeg2000_fixture() {
        let img = load_image(&fixture_path("file6.jp2")).unwrap();
        assert!(img.width() > 0);
        assert!(img.height() > 0);
    }

    /// Lossless 4x3 RGB JXL raw codestream produced once with
    /// `cjxl 0.12 --distance 0 --effort 1` from pixel (x, y) =
    /// (x*60 % 256, y*80 % 256, 128). Embedding the artifact keeps the test
    /// self-contained (no fixture checkout, no libjxl dependency).
    const CJXL_LOSSLESS_4X3_CODESTREAM: &[u8] = &[
        0xff, 0x0a, 0x10, 0x30, 0x10, 0x09, 0x08, 0x02, 0x01, 0x00, 0x5c, 0x03, 0x4b, 0x18, 0x9b,
        0x9c, 0x71, 0x84, 0x03, 0x38, 0x80, 0x03, 0x38, 0x20, 0x4a, 0xc0, 0x39, 0x05, 0x01, 0x00,
        0x20, 0x44, 0x80, 0x08, 0x10, 0x01, 0x22, 0x40, 0xe4, 0xf9, 0xf7, 0xef, 0xf9, 0xef, 0xa1,
        0xb1, 0xe6, 0x5a, 0xeb, 0xde, 0x7b, 0x77, 0x92, 0x24, 0x09, 0x01, 0x55, 0x55, 0x55, 0x55,
        0x55, 0xd5, 0xff, 0xff, 0xff, 0x73, 0xef, 0xeb, 0xee, 0xee, 0xee, 0x86, 0xff, 0xf7, 0xef,
        0xf9, 0xef, 0xa1, 0x31, 0xe7, 0x9c, 0x6b, 0xed, 0x73, 0x6f, 0x92, 0x24, 0x09, 0x01, 0x55,
        0x55, 0x55, 0x55, 0x55, 0xd5, 0xff, 0xff, 0xff, 0x73, 0xef, 0xeb, 0xee, 0xee, 0xee, 0x86,
        0xff, 0xf7, 0xef, 0xf9, 0xef, 0xa1, 0x31, 0xe7, 0x9c, 0x6b, 0xed, 0x73, 0x6f, 0x92, 0x24,
        0x09, 0x01, 0x55, 0x55, 0x55, 0x55, 0x55, 0xd5, 0xff, 0xff, 0xff, 0x73, 0xef, 0xeb, 0xee,
        0xee, 0xee, 0x86, 0xff, 0xf7, 0xef, 0xf9, 0xef, 0xa1, 0x31, 0xe7, 0x9c, 0x6b, 0xed, 0x73,
        0x6f, 0x92, 0x24, 0x09, 0x01, 0x55, 0x55, 0x55, 0x55, 0x55, 0xd5, 0xff, 0xff, 0xff, 0x73,
        0xef, 0xeb, 0xee, 0xee, 0xee, 0xbe, 0x40, 0x34, 0x00, 0xdc, 0xf1, 0x3b, 0xfe, 0x78, 0x3f,
        0xd1, 0x1e, 0xef, 0x3b, 0xfe, 0x78, 0x3f, 0xd1, 0x1e, 0xef, 0x3b, 0x7e, 0xc7, 0xb9, 0xdf,
        0xf7, 0xfb, 0x01, 0x7a, 0x9e, 0x3d, 0x40, 0xf7, 0xe7, 0x09, 0xf4, 0x38, 0x3e, 0x90, 0x6e,
        0xc7, 0x13, 0x00, 0x0f, 0x10, 0xb7, 0x7f, 0x07, 0x6f, 0x1f, 0x33, 0x0b, 0x31, 0x58, 0x28,
        0x82, 0x19,
    ];

    fn write_jxl_fixture(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn expected_jxl_pixel(x: u32, y: u32) -> [u8; 3] {
        [(x * 60 % 256) as u8, (y * 80 % 256) as u8, 128]
    }

    #[test]
    fn load_image_decodes_lossless_jxl_codestream_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_jxl_fixture(dir.path(), "lossless.jxl", CJXL_LOSSLESS_4X3_CODESTREAM);

        let img = load_image(&path).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (4, 3));
        for y in 0..3 {
            for x in 0..4 {
                assert_eq!(
                    img.get_pixel(x, y).0,
                    expected_jxl_pixel(x, y),
                    "pixel ({x},{y})"
                );
            }
        }
    }

    /// The ISOBMFF container signature routes through the JXL decoder too.
    #[test]
    fn load_image_decodes_jxl_container_signature() {
        fn be_box(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(8 + payload.len());
            out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
            out.extend_from_slice(typ);
            out.extend_from_slice(payload);
            out
        }
        let mut container = Vec::new();
        container.extend_from_slice(JXL_CONTAINER_SIGNATURE);
        container.extend_from_slice(&be_box(b"ftyp", b"jxl \x00\x00\x00\x00jxl "));
        container.extend_from_slice(&be_box(b"jxlc", CJXL_LOSSLESS_4X3_CODESTREAM));
        let dir = tempfile::tempdir().unwrap();
        let path = write_jxl_fixture(dir.path(), "container.jxl", &container);

        let img = load_image(&path).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (4, 3));
        assert_eq!(img.get_pixel(2, 2).0, expected_jxl_pixel(2, 2));
    }

    #[test]
    fn load_image_reports_actionable_jxl_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.jxl");
        std::fs::write(&path, [0xff, 0x0a, 0x00, 0x01]).unwrap();

        let detail = match load_image(&path).unwrap_err() {
            Error::DecodeImage { source, .. } => source.to_string(),
            other => other.to_string(),
        };
        assert!(detail.contains("JPEG XL decode failed"), "{detail}");
        assert!(detail.contains(JXL_DECODE_POLICY), "{detail}");
    }

    /// XMP stored in the JXL container's `xml ` box feeds the input metadata
    /// summary (same channel as EXIF/XMP for the other raster formats).
    #[test]
    fn summarize_input_metadata_reads_jxl_xmp_summary() {
        let xmp_packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description tiff:Model="PanobellaCam 9000"/></rdf:RDF></x:xmpmeta>"#;
        let mut container = Vec::new();
        container.extend_from_slice(JXL_CONTAINER_SIGNATURE);
        fn be_box(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(8 + payload.len());
            out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
            out.extend_from_slice(typ);
            out.extend_from_slice(payload);
            out
        }
        container.extend_from_slice(&be_box(b"ftyp", b"jxl \x00\x00\x00\x00jxl "));
        container.extend_from_slice(&be_box(b"xml ", xmp_packet.as_bytes()));
        container.extend_from_slice(&be_box(b"jxlc", CJXL_LOSSLESS_4X3_CODESTREAM));

        let dir = tempfile::tempdir().unwrap();
        let path = write_jxl_fixture(dir.path(), "meta.jxl", &container);

        let (summary, lens) = summarize_input_metadata(&path).unwrap();
        let summary = summary.expect("expected xmp-derived summary");
        assert!(lens.is_none());
        assert_eq!(summary.model_name.as_deref(), Some("PanobellaCam 9000"));
    }

    #[test]
    fn load_image_dimensions_reads_tiff() {
        let (w, h) = load_image_dimensions(&fixture_path("tiled-jpeg-rgb-u8.tif")).unwrap();
        assert_eq!((w, h), (374, 499));
    }

    /// RAW-named files route through the RAW dimensions path: a TIFF container
    /// named `.dng` gets its dimensions from the IFD without a raw decode.
    #[test]
    fn load_image_dimensions_rejects_a_preview_tiff_disguised_as_dng() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manual.dng");
        std::fs::write(&path, make_tiled_rgb_tiff_bytes()).unwrap();
        assert!(RawProcessor::is_raw(&path));
        // A TIFF thumbnail is not a decodable camera RAW. Trusting its
        // dimensions previously masked this unsupported-input failure.
        assert!(load_image_dimensions(&path).is_err());
    }

    /// A corrupt RAW-named file produces the actionable RAW-specific error.
    #[test]
    fn load_image_dimensions_reports_actionable_raw_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.dng");
        std::fs::write(&path, b"not a tiff at all").unwrap();
        let detail = match load_image_dimensions(&path).unwrap_err() {
            Error::DecodeImage { source, .. } => source.to_string(),
            other => other.to_string(),
        };
        assert!(detail.contains("RAW metadata is unreadable"), "{detail}");
    }

    #[test]
    fn load_image_reports_actionable_jpeg2000_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.jp2");
        std::fs::write(
            &path,
            [0, 0, 0, 12, b'j', b'P', b' ', b' ', 13, 10, 135, 10],
        )
        .unwrap();

        let detail = match load_image(&path).unwrap_err() {
            Error::DecodeImage { source, .. } => source.to_string(),
            other => other.to_string(),
        };
        assert!(detail.contains("JPEG 2000 decode failed"), "{detail}");
        assert!(detail.contains(JPEG2000_DECODE_POLICY), "{detail}");
    }

    #[test]
    fn load_image_decodes_tiled_jpeg_tiff_fixture() {
        let img = load_image(&fixture_path("tiled-jpeg-rgb-u8.tif")).unwrap();
        assert_eq!(img.dimensions(), (374, 499));
        assert_eq!(img.color(), image::ColorType::Rgb8);
    }

    #[test]
    fn load_image_decodes_manual_tiled_tiff() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manual-tiled.tif");
        std::fs::write(&path, make_tiled_rgb_tiff_bytes()).unwrap();

        let img = load_image(&path).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (2, 2));
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0]);
        assert_eq!(img.get_pixel(0, 1).0, [0, 0, 255]);
        assert_eq!(img.get_pixel(1, 1).0, [255, 255, 0]);
    }

    #[test]
    fn load_image_reports_actionable_missing_tiff_tag_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken-tile.tif");
        let bytes = [
            73, 73, 42, 0, 8, 0, 0, 0, 8, 0, 0, 1, 4, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 40, 1, 0,
            0, 0, 158, 0, 0, 251, 3, 1, 3, 0, 1, 0, 0, 0, 1, 0, 0, 39, 6, 1, 3, 0, 1, 0, 0, 0, 0,
            0, 0, 0, 17, 1, 4, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 3, 0, 1, 0, 0, 0, 158, 0, 0, 251,
            67, 1, 3, 0, 1, 0, 0, 0, 40, 0, 0, 0, 66, 1, 4, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 48,
            178, 178, 178, 178, 178, 178, 178,
        ];
        std::fs::write(&path, bytes).unwrap();

        let err = load_image(&path).unwrap_err();
        let detail = match err {
            Error::DecodeImage { source, .. } => source.to_string(),
            other => other.to_string(),
        };
        assert!(
            detail.contains("required tag")
                || detail.contains("strip and tile")
                || detail.contains("missing required tag"),
            "{detail}"
        );
    }

    #[test]
    fn load_image_applies_xmp_orientation_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("xmp-oriented.jpg");
        std::fs::write(&path, make_jpeg_with_xmp(6)).unwrap();

        let img = load_image(&path).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (1, 2));
        assert_eq!(load_image_dimensions(&path).unwrap(), img.dimensions());
        let top = img.get_pixel(0, 0).0;
        let bottom = img.get_pixel(0, 1).0;
        assert!(top[0] > 200 && top[1] < 20 && top[2] < 20, "top={top:?}");
        assert!(
            bottom[1] > 200 && bottom[0] < 20 && bottom[2] < 20,
            "bottom={bottom:?}"
        );
    }

    #[test]
    fn explicit_exif_identity_wins_over_conflicting_xmp_orientation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conflicting.jpg");
        let jpeg = make_jpeg_with_xmp(6);
        // Little-endian TIFF with a single Orientation SHORT=1 in IFD0.
        let mut payload =
            b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x01\0\0\0\0\0\0\0".to_vec();
        let mut with_exif = jpeg[..2].to_vec();
        with_exif.extend_from_slice(&[0xff, 0xe1]);
        with_exif.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        with_exif.append(&mut payload);
        with_exif.extend_from_slice(&jpeg[2..]);
        std::fs::write(&path, with_exif).unwrap();
        use image::GenericImageView;
        let image = load_image(&path).unwrap();
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(load_image_dimensions(&path).unwrap(), image.dimensions());
    }

    #[test]
    fn load_image_ignores_corrupt_xmp_packets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corrupt-xmp.jpg");
        let mut jpeg = make_jpeg_with_xmp(6);
        let marker = jpeg
            .windows(JPEG_XMP_ID.len())
            .position(|window| window == JPEG_XMP_ID)
            .unwrap();
        let payload_start = marker + JPEG_XMP_ID.len();
        for byte in &mut jpeg[payload_start + 12..payload_start + 20] {
            *byte = 0xff;
        }
        std::fs::write(&path, jpeg).unwrap();

        let img = load_image(&path).unwrap();
        assert_eq!(img.dimensions(), (2, 1));
    }

    #[test]
    fn load_image_from_reader_handles_chunked_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chunked.png");
        write_png(&path, &[[255, 0, 0], [0, 255, 0]], 2, 1);
        let data = std::fs::read(&path).unwrap();
        let img = load_image_from_reader(
            &path,
            ChunkedReader {
                data,
                offset: 0,
                max_chunk: 3,
                stop_after: None,
            },
        )
        .unwrap();
        assert_eq!(img.dimensions(), (2, 1));
    }

    #[test]
    fn load_image_from_reader_reports_partial_read_decode_failures() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("partial.png");
        write_png(&path, &[[255, 0, 0], [0, 255, 0]], 2, 1);
        let data = std::fs::read(&path).unwrap();
        let err = load_image_from_reader(
            &path,
            ChunkedReader {
                data,
                offset: 0,
                max_chunk: 4,
                stop_after: Some(12),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("failed to read file") || err.contains("failed to decode image"),
            "{err}"
        );
    }

    #[test]
    fn summarize_input_metadata_uses_raw_path_detection() {
        let err = summarize_input_metadata(Path::new("missing.CR3")).unwrap_err();
        assert!(err.to_string().contains("failed to read file"));
    }

    fn make_jp2_with_xmp_packet(packet: &str) -> Vec<u8> {
        let signature = [0, 0, 0, 12, b'j', b'P', b' ', b' ', 13, 10, 135, 10];
        let payload = packet.as_bytes();
        let total_len = 8 + payload.len();
        let mut out = Vec::with_capacity(signature.len() + total_len);
        out.extend_from_slice(&signature);
        out.extend_from_slice(&(total_len as u32).to_be_bytes());
        out.extend_from_slice(b"xml ");
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn jpeg2000_box_lengths_cannot_overflow() {
        // A box after the signature with a 64-bit length.
        for length in [u64::MAX, u64::MAX - 11, u64::MAX - 3, 15, 0] {
            let mut bytes = JPEG2000_SIGNATURE.to_vec();
            bytes.extend_from_slice(&1u32.to_be_bytes());
            bytes.extend_from_slice(b"xml ");
            bytes.extend_from_slice(&length.to_be_bytes());
            bytes.extend_from_slice(&[b' '; 32]);
            assert_eq!(extract_jpeg2000_xmp_packet(&bytes), None);
            assert!(crate::export::formats::jp2::jp2_insert_xmp_uuid_box(&bytes, "x").is_err());
        }
    }

    /// The codestream header of a JPEG 2000 image, without any tile.
    fn jpeg2000_header(side: u32, components: u16) -> Vec<u8> {
        let mut b = JPEG2000_CODESTREAM_SIGNATURE.to_vec();
        b.extend_from_slice(&(38 + 3 * components).to_be_bytes());
        b.extend_from_slice(&0u16.to_be_bytes());
        for v in [side, side, 0, 0, side, side, 0, 0] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&components.to_be_bytes());
        for _ in 0..components {
            b.extend_from_slice(&[7, 1, 1]);
        }
        // Coding style and quantization: the smallest reversible settings.
        b.extend_from_slice(&[0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1]);
        b.extend_from_slice(&[0xff, 0x5c, 0, 4, 0x40, 0x40]);
        // One empty tile part and the end marker.
        b.extend_from_slice(&[0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 14, 0, 1, 0xff, 0x93]);
        b.extend_from_slice(&[0xff, 0xd9]);
        b
    }

    #[test]
    fn jpeg2000_sizes_the_file_cannot_hold_are_refused() {
        let path = Path::new("huge.j2k");
        let err = decode_jpeg2000_bytes(path, &jpeg2000_header(100_000, 3)).unwrap_err();
        let err = format!("{:#}", anyhow::Error::from(err));
        assert!(err.contains("too many for a file"), "{err}");
        assert!(check_jpeg2000_size(path, &jpeg2000_header(64, 3)).is_ok());
    }

    /// Writes the bits of a JPEG XL header, lowest bit first.
    fn pack_bits(fields: &[(u32, u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut at = 0;
        for &(value, bits) in fields {
            for bit in 0..bits {
                if at % 8 == 0 {
                    bytes.push(0);
                }
                *bytes.last_mut().unwrap() |= (((value >> bit) & 1) as u8) << (at % 8);
                at += 1;
            }
        }
        bytes
    }

    #[test]
    fn jpeg_xl_sizes_the_file_cannot_hold_are_refused() {
        // Size header: not small, height and width as 30-bit values, then the
        // default metadata; the rest is padding.
        let header = |side: u32| {
            let mut b = JXL_CODESTREAM_SIGNATURE.to_vec();
            b.extend(pack_bits(&[
                (0, 1),
                (3, 2),
                (side - 1, 30),
                (0, 3),
                (3, 2),
                (side - 1, 30),
                (1, 1),
                (1, 1),
            ]));
            b.extend([0; 64]);
            b
        };
        let head = read_jxl_header(&header(30_000)).unwrap();
        assert_eq!((head.width(), head.height()), (30_000, 30_000));
        let err = read_jxl(&header(30_000)).unwrap_err();
        assert!(err.contains("too many for a file"), "{err}");
        assert!(read_jxl(&JXL_CODESTREAM_SIGNATURE[..1]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_device_is_not_an_image() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["zero.jpg", "zero.dng", "zero.tif"] {
            let path = dir.path().join(name);
            std::os::unix::fs::symlink("/dev/zero", &path).unwrap();
            assert!(load_image(&path).is_err());
            assert!(crate::raw::decode_raw_metadata(&path).is_err());
            assert!(crate::exif::read_exif_summary(&path).is_err());
            assert!(crate::dng_opcodes::extract_opcode_lists(&path).is_none());
        }
    }

    #[test]
    fn summarize_input_metadata_reads_jpeg2000_xmp_summary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta.jp2");
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" xmlns:exif="http://ns.adobe.com/exif/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description tiff:Model="PanobellaCam 9000" exif:FocalLength="24/1" exif:FocalLengthIn35mmFilm="24" exif:DateTimeOriginal="2026-03-08T10:11:12Z"/></rdf:RDF></x:xmpmeta>"#;
        std::fs::write(&path, make_jp2_with_xmp_packet(packet)).unwrap();

        let (summary, lens) = summarize_input_metadata(&path).unwrap();
        let summary = summary.expect("expected xmp-derived summary");
        assert!(lens.is_none());
        assert_eq!(summary.model_name.as_deref(), Some("PanobellaCam 9000"));
        assert_eq!(summary.focal_length_mm, Some(24.0));
        assert_eq!(summary.focal_length_35mm, Some(24.0));
        assert_eq!(
            summary.capture_time.as_deref(),
            Some("2026-03-08T10:11:12Z")
        );
        assert!(summary.fov_diag_deg_35mm.unwrap() > 80.0);
    }

    #[test]
    fn summarize_input_metadata_reads_jpeg_xmp_summary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta.jpg");

        // Write a minimal JPEG.
        let mut img = image::RgbImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        img.put_pixel(1, 0, image::Rgb([0, 255, 0]));
        img.put_pixel(0, 1, image::Rgb([0, 0, 255]));
        img.put_pixel(1, 1, image::Rgb([255, 255, 0]));
        img.save(&path).unwrap();

        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" xmlns:exif="http://ns.adobe.com/exif/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description tiff:Model="PanobellaCam 9000" exif:DateTimeOriginal="2026-03-08T10:11:12Z"/></rdf:RDF></x:xmpmeta>"#;
        let bytes = std::fs::read(&path).unwrap();
        let with_xmp = crate::export::metadata::jpeg_insert_xmp_app1(&bytes, packet).unwrap();
        std::fs::write(&path, with_xmp).unwrap();

        let (summary, lens) = summarize_input_metadata(&path).unwrap();
        let summary = summary.expect("expected xmp-derived summary");
        assert!(lens.is_none());
        assert_eq!(summary.model_name.as_deref(), Some("PanobellaCam 9000"));
        assert_eq!(
            summary.capture_time.as_deref(),
            Some("2026-03-08T10:11:12Z")
        );
    }

    #[test]
    fn xmp_summary_parses_drone_capture_pose() {
        let path = Path::new("/tmp/drone.jpg");
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:drone-dji="http://www.dji.com/drone-dji/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description drone-dji:GimbalYawDegree="45" drone-dji:GimbalPitchDegree="-10.5" drone-dji:GimbalRollDegree="2"/></rdf:RDF></x:xmpmeta>"#;
        let summary = xmp_summary_from_packet(path, packet).expect("expected pose summary");
        let pose = summary.capture_pose.expect("expected capture pose");
        assert_eq!(pose.yaw_deg, Some(45.0));
        assert_eq!(pose.pitch_deg, Some(-10.5));
        assert_eq!(pose.roll_deg, Some(2.0));
        assert_eq!(pose.source_kind, crate::exif::CapturePoseSourceKind::Drone);
        assert!(pose.confidence > 0.8);
        assert!(pose
            .tags_used
            .contains(&"drone-dji:GimbalYawDegree".to_string()));
    }

    #[test]
    fn xmp_summary_rejects_inconsistent_capture_pose_tags() {
        let path = Path::new("/tmp/conflict.jpg");
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:GPano="http://ns.google.com/photos/1.0/panorama/" xmlns:exif="http://ns.adobe.com/exif/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description GPano:PoseHeadingDegrees="5" exif:GPSImgDirection="120"/></rdf:RDF></x:xmpmeta>"#;
        let summary = xmp_summary_from_packet(path, packet).expect("expected xmp summary");
        assert!(summary.capture_pose.is_none());
        assert!(summary
            .issues
            .iter()
            .any(|issue| issue.field == "capture_pose.yaw_deg"
                && issue.message.contains("inconsistent")));
    }

    #[test]
    fn merge_metadata_summaries_keeps_capture_pose_from_xmp_fallback() {
        let primary = Some(crate::exif::ExifSummary::default());
        let fallback = Some(crate::exif::ExifSummary {
            capture_pose: Some(crate::exif::CapturePoseSummary {
                yaw_deg: Some(90.0),
                pitch_deg: Some(1.0),
                roll_deg: Some(-2.0),
                confidence: 0.75,
                source_kind: crate::exif::CapturePoseSourceKind::PhoneImu,
                tags_used: vec!["Camera:MotionHeading".to_string()],
            }),
            provenance: crate::exif::ExifSummaryProvenance {
                capture_pose: crate::exif::MetadataValueSource::Xmp,
                ..Default::default()
            },
            ..Default::default()
        });

        let merged = merge_metadata_summaries(primary, fallback).expect("expected merged summary");
        assert_eq!(
            merged.capture_pose.as_ref().and_then(|pose| pose.yaw_deg),
            Some(90.0)
        );
        assert_eq!(
            merged.provenance.capture_pose,
            crate::exif::MetadataValueSource::Xmp
        );
    }

    #[test]
    fn merge_metadata_summaries_prefers_apple_accel_pose_over_compass() {
        // EXIF-native Apple AccelerationVector pose (pitch/roll, confidence
        // 0.75) must beat a yaw-only compass pose (0.55) from the XMP side;
        // ADR-0017's higher-confidence rule, which covers the iPhone
        // accelerometer channel.
        let primary = Some(crate::exif::ExifSummary {
            capture_pose: Some(crate::exif::CapturePoseSummary {
                yaw_deg: None,
                pitch_deg: Some(0.0),
                roll_deg: Some(2.5),
                confidence: 0.75,
                source_kind: crate::exif::CapturePoseSourceKind::PhoneImu,
                tags_used: vec!["apple-mn:AccelerationVector".to_string()],
            }),
            provenance: crate::exif::ExifSummaryProvenance {
                capture_pose: crate::exif::MetadataValueSource::Exif,
                ..Default::default()
            },
            ..Default::default()
        });
        let fallback = Some(crate::exif::ExifSummary {
            capture_pose: Some(crate::exif::CapturePoseSummary {
                yaw_deg: Some(90.0),
                pitch_deg: None,
                roll_deg: None,
                confidence: 0.55,
                source_kind: crate::exif::CapturePoseSourceKind::Compass,
                tags_used: vec!["GPano:PoseHeadingDegrees".to_string()],
            }),
            provenance: crate::exif::ExifSummaryProvenance {
                capture_pose: crate::exif::MetadataValueSource::Xmp,
                ..Default::default()
            },
            ..Default::default()
        });

        let merged = merge_metadata_summaries(primary, fallback).expect("expected merged summary");
        let pose = merged.capture_pose.expect("expected capture pose");
        assert_eq!(pose.yaw_deg, None);
        assert_eq!(pose.pitch_deg, Some(0.0));
        assert_eq!(pose.roll_deg, Some(2.5));
        assert_eq!(
            pose.tags_used,
            vec!["apple-mn:AccelerationVector".to_string()]
        );
        assert_eq!(
            merged.provenance.capture_pose,
            crate::exif::MetadataValueSource::Exif
        );
    }

    #[test]
    fn merge_metadata_summaries_full_xmp_pose_beats_apple_accel() {
        // A full apple-fi XMP pose (3 axes, 0.85) still outranks the
        // EXIF-native Apple AccelerationVector (2 axes, 0.75).
        let primary = Some(crate::exif::ExifSummary {
            capture_pose: Some(crate::exif::CapturePoseSummary {
                yaw_deg: None,
                pitch_deg: Some(0.0),
                roll_deg: Some(2.5),
                confidence: 0.75,
                source_kind: crate::exif::CapturePoseSourceKind::PhoneImu,
                tags_used: vec!["apple-mn:AccelerationVector".to_string()],
            }),
            provenance: crate::exif::ExifSummaryProvenance {
                capture_pose: crate::exif::MetadataValueSource::Exif,
                ..Default::default()
            },
            ..Default::default()
        });
        let fallback = Some(crate::exif::ExifSummary {
            capture_pose: Some(crate::exif::CapturePoseSummary {
                yaw_deg: Some(120.0),
                pitch_deg: Some(-1.5),
                roll_deg: Some(-2.0),
                confidence: 0.85,
                source_kind: crate::exif::CapturePoseSourceKind::PhoneImu,
                tags_used: vec![
                    "apple-fi:PoseHeadingDegrees".to_string(),
                    "apple-fi:PosePitchDegrees".to_string(),
                    "apple-fi:PoseRollDegrees".to_string(),
                ],
            }),
            provenance: crate::exif::ExifSummaryProvenance {
                capture_pose: crate::exif::MetadataValueSource::Xmp,
                ..Default::default()
            },
            ..Default::default()
        });

        let merged = merge_metadata_summaries(primary, fallback).expect("expected merged summary");
        let pose = merged.capture_pose.expect("expected capture pose");
        assert_eq!(pose.yaw_deg, Some(120.0));
        assert_eq!(pose.pitch_deg, Some(-1.5));
        assert_eq!(
            merged.provenance.capture_pose,
            crate::exif::MetadataValueSource::Xmp
        );
    }

    /// `.insp` (Insta360 360-photo) is a JPEG with a vendor extension: it
    /// must decode and report dimensions through the same ingest helpers, and
    /// the classification channel must see the 2:1 dual-fisheye geometry.
    #[test]
    fn load_image_accepts_insp_jpeg_extension() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("IMG_0001.insp");
        let img = image::RgbImage::from_fn(40, 20, |x, y| {
            image::Rgb([(x * 7 % 256) as u8, (y * 13 % 256) as u8, 128])
        });
        image::DynamicImage::ImageRgb8(img)
            .save_with_format(&path, image::ImageFormat::Jpeg)
            .unwrap();

        let (w, h) = load_image_dimensions(&path).unwrap();
        assert_eq!((w, h), (40, 20));
        let decoded = load_image(&path).unwrap();
        assert_eq!(decoded.dimensions(), (40, 20));

        let classification = crate::insp::classify_insp_image(&path).unwrap();
        assert_eq!(
            classification.variant,
            crate::insp::InspImageVariant::DualFisheyeSideBySide
        );
    }

    /// A corrupt `.insp` reports the standard actionable decode error rather
    /// than an extension-specific rejection.
    #[test]
    fn load_image_reports_actionable_insp_decode_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.insp");
        std::fs::write(&path, b"not a jpeg at all").unwrap();
        let err = load_image(&path).unwrap_err().to_string();
        assert!(err.contains("failed to decode image"), "{err}");
    }
}
