use std::io::Write as _;

use half::f16;

use crate::export::options::{BigTiffMode, HdrSampleFormat, TiffCompression, TiffOptions};

const BIGTIFF_SIZE_THRESHOLD: u64 = 4 * 1024 * 1024 * 1024;
const CLASSIC_DNG_SAFETY_LIMIT: u64 = (u32::MAX as u64) - (1024 * 1024);
pub const HDR_FLOAT16_MAX_FINITE: f32 = 65_504.0;

/// Raw TIFF tag id of the XMP metadata packet (tag 700, type BYTE).
/// Spec-legal in DNG too; shared with the JPEG XL TIFF writer.
pub(crate) const TIFF_XMP_TAG_ID: u16 = 700;
/// XMP metadata packet (TIFF tag 700, type BYTE). Spec-legal in DNG too.
const TIFF_XMP_TAG: tiff::tags::Tag = tiff::tags::Tag::Unknown(TIFF_XMP_TAG_ID);
/// DNG UniqueCameraModel (50708): lets color apps key camera profiles to this
/// writer instead of inventing per-file profiles.
const DNG_TAG_UNIQUE_CAMERA_MODEL: tiff::tags::Tag = tiff::tags::Tag::Unknown(50708);
/// DNG BaselineExposure (50731, type SRATIONAL, units of EV): the anchor for
/// the half-float HDR workaround below.
const DNG_TAG_BASELINE_EXPOSURE: tiff::tags::Tag = tiff::tags::Tag::Unknown(50731);

/// Upper bound for the data-dependent half-float DNG BaselineExposure shift.
/// Samples are clamped to the f16 range before scaling, so the shifted-down
/// maximum never exceeds 65504 / 2^15 < 1; k = 16 (2^16 > 65504) therefore
/// always suffices for any finite input.
pub const DNG_F16_BASELINE_EXPOSURE_MAX_SHIFT: u8 = 16;

fn write_xmp_tag<W: std::io::Write + std::io::Seek, K: tiff::encoder::TiffKind>(
    encoder: &mut tiff::encoder::DirectoryEncoder<'_, W, K>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(packet) = xmp_packet {
        encoder.write_tag(TIFF_XMP_TAG, packet.as_bytes())?;
    }
    Ok(())
}

struct Rgb16Float;

impl tiff::encoder::colortype::ColorType for Rgb16Float {
    type Inner = u16;
    const TIFF_VALUE: tiff::tags::PhotometricInterpretation =
        tiff::tags::PhotometricInterpretation::RGB;
    const BITS_PER_SAMPLE: &'static [u16] = &[16, 16, 16];
    const SAMPLE_FORMAT: &'static [tiff::tags::SampleFormat] =
        &[tiff::tags::SampleFormat::IEEEFP; 3];

    fn horizontal_predict(_: &[Self::Inner], _: &mut Vec<Self::Inner>) {
        unreachable!()
    }
}

fn use_bigtiff(mode: BigTiffMode, estimated_size_bytes: u64) -> bool {
    match mode {
        BigTiffMode::On => true,
        BigTiffMode::Off => false,
        BigTiffMode::Auto => estimated_size_bytes > BIGTIFF_SIZE_THRESHOLD,
    }
}

fn estimated_rgb_bytes(w: u32, h: u32, bytes_per_sample: u64) -> u64 {
    (w as u64)
        .saturating_mul(h as u64)
        .saturating_mul(3)
        .saturating_mul(bytes_per_sample)
}

fn native_tiff_compression(
    compression: TiffCompression,
    format_label: &str,
) -> anyhow::Result<tiff::encoder::Compression> {
    Ok(match compression {
        TiffCompression::None => tiff::encoder::Compression::Uncompressed,
        TiffCompression::Deflate => {
            tiff::encoder::Compression::Deflate(tiff::encoder::DeflateLevel::default())
        }
        TiffCompression::Lzw => tiff::encoder::Compression::Lzw,
        // Backstop: every writer entry routes `TiffCompression::JpegXl` to
        // `super::tiff_jxl` before reaching this function (feature-on: the
        // 52546 strip writer; feature-off: the actionable rebuild error).
        TiffCompression::JpegXl => anyhow::bail!(
            "{format_label} {}",
            super::tiff_jxl::jxl_unavailable_error()
        ),
    })
}

fn float16_word_from_f32(value: f32) -> u16 {
    let finite = if value.is_nan() {
        0.0
    } else if value.is_infinite() {
        if value.is_sign_positive() {
            HDR_FLOAT16_MAX_FINITE
        } else {
            -HDR_FLOAT16_MAX_FINITE
        }
    } else {
        value.clamp(-HDR_FLOAT16_MAX_FINITE, HDR_FLOAT16_MAX_FINITE)
    };
    f16::from_f32(finite).to_bits()
}

/// Clamped (no exposure shift) half-float encode of f32 samples: NaN → 0,
/// ±inf/overshoot → ±65504. Shared with the JPEG XL TIFF writer (whose f16
/// strips carry the same clamped bit patterns).
pub(crate) fn encode_rgb_f16(rgb32f: &[f32]) -> Vec<u16> {
    rgb32f
        .iter()
        .map(|&sample| float16_word_from_f32(sample))
        .collect()
}

/// Half-float HDR DNG BaselineExposure workaround. Scene-linear values above
/// 1.0 sit outside what LDR-referenced color pipelines expect and get clipped;
/// storing `sample * 2^-k` keeps every sample in range, and recording `+k` EV
/// in the DNG BaselineExposure tag (50731) lets BaselineExposure-honoring
/// readers reconstruct the original value exactly (linear = stored *
/// 2^BaselineExposure).
///
/// `k` policy (`opts.dng_f16_baseline_exposure_shift`): `None` = auto —
/// `k = ceil(log2(max sample))` computed on samples after the f16 clamp, so
/// `k` is the smallest shift that brings the data fully in range (and `0`,
/// leaving the output byte-identical, when the data already is); `Some(0)` =
/// off; `Some(k)` = fixed shift. The auto shift is capped at
/// [`DNG_F16_BASELINE_EXPOSURE_MAX_SHIFT`] (16), which is always sufficient
/// for clamped f16-range data. Float32 DNG and plain TIFF are never shifted.
///
pub fn dng_f16_baseline_exposure_shift(samples: &[f32], fixed: Option<u8>) -> u8 {
    match fixed {
        Some(k) => k.min(DNG_F16_BASELINE_EXPOSURE_MAX_SHIFT),
        None => {
            let max = samples.iter().fold(0.0f32, |m, &v| {
                let v = if v.is_nan() {
                    0.0
                } else {
                    v.clamp(-HDR_FLOAT16_MAX_FINITE, HDR_FLOAT16_MAX_FINITE)
                };
                m.max(v)
            });
            if max <= 1.0 {
                0
            } else {
                let k = max.log2().ceil();
                // max <= 65504 < 2^16 after the clamp, so ceil(log2(max)) <= 16;
                // the clamp is defensive against float noise in log2.
                (k as i32).clamp(0, i32::from(DNG_F16_BASELINE_EXPOSURE_MAX_SHIFT)) as u8
            }
        }
    }
}

/// Encode half-float samples with the optional BaselineExposure shift applied
/// (samples scaled by 2^-k). Returns the f16 words plus the shift `k` that
/// was applied (0 = no scaling, byte-identical to the historical writer).
/// Shared with the JPEG XL (52546) DNG writer.
pub(crate) fn encode_rgb_f16_with_exposure_shift(
    rgb32f: &[f32],
    fixed_shift: Option<u8>,
) -> (Vec<u16>, u8) {
    let shift = dng_f16_baseline_exposure_shift(rgb32f, fixed_shift);
    if shift == 0 {
        return (encode_rgb_f16(rgb32f), 0);
    }
    let scale = 2.0f32.powi(-i32::from(shift));
    let words = rgb32f
        .iter()
        .map(|&sample| float16_word_from_f32(sample * scale))
        .collect();
    (words, shift)
}

fn rational(value_n: u32, value_d: u32) -> tiff::encoder::Rational {
    tiff::encoder::Rational {
        n: value_n,
        d: value_d,
    }
}

/// Signed rational for values that may legitimately be negative (e.g. DNG
/// ColorMatrix1 RGB→XYZ(D50) coefficients, whose spec type is SRATIONAL).
/// Returns the raw `(n, d)` pair (TIFF serializes n then d, little-endian).
fn srational_from_f64(v: f64, denom: i32) -> (i32, i32) {
    let n = (v * (denom as f64)).round();
    let n = n.clamp(i32::MIN as f64, i32::MAX as f64) as i32;
    (n, denom)
}

/// DNG ImageDescription string for the given HDR sample format / half-float
/// BaselineExposure shift. Shared verbatim by the crate-written DNGs and the
/// JPEG XL (52546) DNG writer.
pub(crate) fn dng_description_string(
    hdr_sample_format: HdrSampleFormat,
    baseline_exposure_shift: u8,
) -> String {
    match hdr_sample_format {
        HdrSampleFormat::Float16 if baseline_exposure_shift > 0 => format!(
            "AuraStitch Linear DNG (scene-linear RGB, half-float, scaled 2^-{} with \
             BaselineExposure +{} EV so highlights are not clipped)",
            baseline_exposure_shift, baseline_exposure_shift
        ),
        HdrSampleFormat::Float16 => {
            "AuraStitch Linear DNG (scene-linear RGB, half-float, clamped to +/-65504)".to_string()
        }
        HdrSampleFormat::Float32 => {
            "AuraStitch Linear DNG (scene-linear RGB, full-float)".to_string()
        }
    }
}

/// DNG ColorMatrix1 (RGB→XYZ(D50)) for the output primaries as raw SRATIONAL
/// `(n, d)` pairs with denominator 10^7. ColorMatrix1 is SRATIONAL per the
/// DNG spec; RGB→XYZ(D50) matrices contain negative coefficients that
/// unsigned rationals would clamp to 0. Shared verbatim by the crate-written
/// DNGs and the JPEG XL (52546) DNG writer.
pub(crate) fn dng_color_matrix1(primaries: crate::color::OutputPrimaries) -> [(i32, i32); 9] {
    let m = crate::color::rgb_to_xyz_d50_for_icc(primaries);
    let denom: i32 = 10_000_000;
    [
        srational_from_f64(m[0][0], denom),
        srational_from_f64(m[0][1], denom),
        srational_from_f64(m[0][2], denom),
        srational_from_f64(m[1][0], denom),
        srational_from_f64(m[1][1], denom),
        srational_from_f64(m[1][2], denom),
        srational_from_f64(m[2][0], denom),
        srational_from_f64(m[2][1], denom),
        srational_from_f64(m[2][2], denom),
    ]
}

fn write_dng_tags<W: std::io::Write + std::io::Seek, K: tiff::encoder::TiffKind>(
    encoder: &mut tiff::encoder::DirectoryEncoder<'_, W, K>,
    hdr_sample_format: HdrSampleFormat,
    primaries: crate::color::OutputPrimaries,
    unique_camera_model: Option<&str>,
    baseline_exposure_shift: u8,
) -> anyhow::Result<()> {
    const DNG_VERSION_1_4: [u8; 4] = [1, 4, 0, 0];
    let dng_color_matrix1: [tiff::encoder::SRational; 9] =
        dng_color_matrix1(primaries).map(|(n, d)| tiff::encoder::SRational { n, d });
    const DNG_TAG_COLOR_MATRIX1: tiff::tags::Tag = tiff::tags::Tag::Unknown(50721);
    const DNG_TAG_ANALOG_BALANCE: tiff::tags::Tag = tiff::tags::Tag::Unknown(50727);
    const DNG_TAG_AS_SHOT_NEUTRAL: tiff::tags::Tag = tiff::tags::Tag::Unknown(50728);
    const DNG_TAG_LINEAR_RESPONSE_LIMIT: tiff::tags::Tag = tiff::tags::Tag::Unknown(50734);
    const DNG_TAG_CALIBRATION_ILLUMINANT1: tiff::tags::Tag = tiff::tags::Tag::Unknown(50778);
    let description = dng_description_string(hdr_sample_format, baseline_exposure_shift);

    encoder.write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
    encoder.write_tag(tiff::tags::Tag::ImageDescription, description.as_str())?;
    encoder.write_tag(tiff::tags::Tag::Unknown(50706), &DNG_VERSION_1_4[..])?;
    encoder.write_tag(tiff::tags::Tag::Unknown(50707), &DNG_VERSION_1_4[..])?;
    // UniqueCameraModel: a stable per-source camera key. Source EXIF make+model
    // when the caller derived one (RAW-to-DNG stitching), else the fixed
    // AuraStitch default so color apps never invent per-file profiles.
    encoder.write_tag(
        DNG_TAG_UNIQUE_CAMERA_MODEL,
        unique_camera_model.unwrap_or("AuraStitch Linear DNG"),
    )?;
    encoder.write_tag(DNG_TAG_CALIBRATION_ILLUMINANT1, 23u16)?;
    encoder.write_tag(DNG_TAG_COLOR_MATRIX1, &dng_color_matrix1[..])?;
    encoder.write_tag(
        DNG_TAG_ANALOG_BALANCE,
        &[rational(1, 1), rational(1, 1), rational(1, 1)][..],
    )?;
    encoder.write_tag(
        DNG_TAG_AS_SHOT_NEUTRAL,
        &[rational(1, 1), rational(1, 1), rational(1, 1)][..],
    )?;
    encoder.write_tag(DNG_TAG_LINEAR_RESPONSE_LIMIT, rational(1, 1))?;
    // Half-float HDR workaround: only when samples were actually
    // scaled; a 0 shift omits the tag so in-range output stays byte-identical.
    if baseline_exposure_shift > 0 {
        encoder.write_tag(
            DNG_TAG_BASELINE_EXPOSURE,
            tiff::encoder::SRational {
                n: i32::from(baseline_exposure_shift),
                d: 1,
            },
        )?;
    }
    Ok(())
}

/// 8-bit RGB TIFF (uncompressed, no alpha) — the create flow's default TIFF
/// flavor. Goes through the `image` crate's TIFF
/// encoder; the 16/32f writers below carry the HDR/DNG surface.
pub fn write_rgb8_tiff(path: &std::path::Path, w: u32, h: u32, rgb8: &[u8]) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb8.len() {
        anyhow::bail!("rgb8 buffer length mismatch for {w}x{h}");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let img = image::RgbImage::from_raw(w, h, rgb8.to_vec())
        .ok_or_else(|| anyhow::anyhow!("rgb8 buffer length mismatch for {w}x{h}"))?;
    image::DynamicImage::ImageRgb8(img).save_with_format(path, image::ImageFormat::Tiff)?;
    Ok(())
}

/// `write_rgb8_tiff` with TIFF options (mirrors the rgb16/rgb32f writer
/// selection): `TiffCompression::JpegXl` routes to the DNG 1.7 52546 strip
/// writer (8-bit RGB, bare codestream per strip, feature-gated — the same
/// actionable rebuild error without `jxl-encode`). Native compressions and
/// BigTIFF use the same encoder/options as the higher-bit-depth writers.
pub fn write_rgb8_tiff_with_options(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb8: &[u8],
    opts: TiffOptions,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb8.len() {
        anyhow::bail!("rgb8 buffer length mismatch for {w}x{h}");
    }
    if opts.compression == TiffCompression::JpegXl {
        // DNG 1.7 JPEG XL (52546): hand-rolled strip writer, 8-bit flavor
        // (classic TIFF only; lossless bare codestream per strip, ICC/XMP as
        // TIFF tags inside the strip writer).
        super::tiff_jxl::ensure_jxl_plane_count(3)?;
        super::tiff_jxl::ensure_classic_tiff(opts.bigtiff)?;
        #[cfg(feature = "jxl-encode")]
        return super::tiff_jxl::write_rgb8_jxl_tiff_with_icc_and_xmp(path, w, h, rgb8, None, None);
        #[cfg(not(feature = "jxl-encode"))]
        return Err(super::tiff_jxl::jxl_unavailable_error());
    }
    let big = use_bigtiff(opts.bigtiff, estimated_rgb_bytes(w, h, 1));
    if opts.compression == TiffCompression::None && !big {
        return write_rgb8_tiff(path, w, h, rgb8);
    }
    let compression = native_tiff_compression(opts.compression, "TIFF")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut wtr = std::io::BufWriter::new(std::fs::File::create(path)?);
    if big {
        let mut enc = tiff::encoder::TiffEncoder::new_big(&mut wtr)?.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        enc.write_image::<tiff::encoder::colortype::RGB8>(w, h, rgb8)?;
    } else {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?.with_compression(compression);
        enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        enc.write_image::<tiff::encoder::colortype::RGB8>(w, h, rgb8)?;
    }
    wtr.flush()?;
    Ok(())
}

/// Write one RGBA image whose fourth sample is straight (unassociated)
/// alpha. The `tiff` encoder's RGBA colour types leave out the ExtraSamples
/// tag, without which readers (Photoshop, ImageMagick, libtiff tools) treat
/// the fourth sample as an unspecified extra channel and show the image
/// opaque.
fn write_unassociated_alpha<W, C, K>(
    mut enc: tiff::encoder::TiffEncoder<W, K>,
    w: u32,
    h: u32,
    data: &[C::Inner],
) -> anyhow::Result<()>
where
    W: std::io::Write + std::io::Seek,
    C: tiff::encoder::colortype::ColorType,
    [C::Inner]: tiff::encoder::TiffValue,
    K: tiff::encoder::TiffKind,
{
    const UNASSOCIATED_ALPHA: u16 = 2;
    let mut img = enc.new_image::<C>(w, h)?;
    img.encoder()
        .write_tag(tiff::tags::Tag::ExtraSamples, UNASSOCIATED_ALPHA)?;
    img.write_data(data)?;
    Ok(())
}

/// 8-bit RGBA (rgb + alpha) TIFF writer (blend-planes output:
/// full-canvas RGBA 8-bit per plane). Mirrors
/// [`write_rgba16_tiff`]: compression comes from `opts` (LZW for the
/// blend-planes default), Horizontal predictor whenever compression is on,
/// BigTIFF auto mode. `TiffCompression::JpegXl` is rejected (4 planes
/// violates the DNG 1.7 1-or-3-plane JPEG XL rule, both builds, before any
/// file is written).
pub fn write_rgba8_tiff_with_options(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba8: &[u8],
    opts: TiffOptions,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(4) != rgba8.len() {
        anyhow::bail!("rgba8 buffer length mismatch for {w}x{h}");
    }
    if opts.compression == TiffCompression::JpegXl {
        super::tiff_jxl::ensure_jxl_plane_count(4)?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    let mut wtr = std::io::BufWriter::new(&mut f);
    let estimated = (w as u64)
        .saturating_mul(h as u64)
        .saturating_mul(4)
        .saturating_mul(1);
    let big = use_bigtiff(opts.bigtiff, estimated);
    let compression = native_tiff_compression(opts.compression, "TIFF")?;

    if big {
        let mut enc = tiff::encoder::TiffEncoder::new_big(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        write_unassociated_alpha::<_, tiff::encoder::colortype::RGBA8, _>(enc, w, h, rgba8)?;
    } else {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        write_unassociated_alpha::<_, tiff::encoder::colortype::RGBA8, _>(enc, w, h, rgba8)?;
    }
    wtr.flush()?;
    Ok(())
}

pub fn write_rgb16_tiff(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    opts: TiffOptions,
) -> anyhow::Result<()> {
    write_rgb16_tiff_with_icc(path, w, h, rgb16, opts, None)
}

pub fn write_rgb16_tiff_with_icc(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    opts: TiffOptions,
    icc_profile: Option<&[u8]>,
) -> anyhow::Result<()> {
    write_rgb16_tiff_with_icc_and_xmp(path, w, h, rgb16, opts, icc_profile, None)
}

/// `write_rgb16_tiff_with_icc` plus an optional XMP packet (TIFF tag 700,
/// type BYTE). `None` keeps the output byte-identical.
pub fn write_rgb16_tiff_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    opts: TiffOptions,
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb16.len() {
        anyhow::bail!("rgb16 buffer length mismatch for {w}x{h}");
    }
    if opts.compression == TiffCompression::JpegXl {
        // DNG 1.7 JPEG XL (52546): hand-rolled strip writer (classic TIFF
        // only; lossless bare codestream per strip, ICC/XMP as TIFF tags).
        super::tiff_jxl::ensure_jxl_plane_count(3)?;
        super::tiff_jxl::ensure_classic_tiff(opts.bigtiff)?;
        #[cfg(feature = "jxl-encode")]
        return super::tiff_jxl::write_rgb16_jxl_tiff_with_icc_and_xmp(
            path,
            w,
            h,
            rgb16,
            icc_profile,
            xmp_packet,
        );
        #[cfg(not(feature = "jxl-encode"))]
        return Err(super::tiff_jxl::jxl_unavailable_error());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    let mut wtr = std::io::BufWriter::new(&mut f);
    let estimated = estimated_rgb_bytes(w, h, 2);
    let big = use_bigtiff(opts.bigtiff, estimated);
    let compression = native_tiff_compression(opts.compression, "TIFF")?;

    // ICCProfile tag.
    let icc_tag = tiff::tags::Tag::Unknown(34675);

    if big {
        let mut enc = tiff::encoder::TiffEncoder::new_big(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        let mut img = enc.new_image::<tiff::encoder::colortype::RGB16>(w, h)?;
        img.encoder()
            .write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
        if let Some(icc) = icc_profile {
            img.encoder().write_tag(icc_tag, icc)?;
        }
        write_xmp_tag(img.encoder(), xmp_packet)?;
        img.write_data(rgb16)?;
    } else {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        let mut img = enc.new_image::<tiff::encoder::colortype::RGB16>(w, h)?;
        img.encoder()
            .write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
        if let Some(icc) = icc_profile {
            img.encoder().write_tag(icc_tag, icc)?;
        }
        write_xmp_tag(img.encoder(), xmp_packet)?;
        img.write_data(rgb16)?;
    }
    wtr.flush()?;
    Ok(())
}

pub fn write_rgb32f_tiff(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: TiffOptions,
) -> anyhow::Result<()> {
    write_rgb32f_tiff_with_icc(path, w, h, rgb32f, opts, None)
}

pub fn write_rgb32f_tiff_with_icc(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: TiffOptions,
    icc_profile: Option<&[u8]>,
) -> anyhow::Result<()> {
    write_rgb32f_tiff_with_icc_and_xmp(path, w, h, rgb32f, opts, icc_profile, None)
}

/// `write_rgb32f_tiff_with_icc` plus an optional XMP packet (TIFF tag 700,
/// type BYTE). `None` keeps the output byte-identical.
pub fn write_rgb32f_tiff_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: TiffOptions,
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb32f.len() {
        anyhow::bail!("rgb32f buffer length mismatch for {w}x{h}");
    }
    if opts.compression == TiffCompression::JpegXl {
        // DNG 1.7 JPEG XL (52546): half-float words preserve their exact f16
        // bit patterns through the lossless integer codestream (SampleFormat
        // stays IEEEFP); 32-bit float is outside the DNG 1.7 JXL data-format
        // rule and is rejected below.
        super::tiff_jxl::ensure_classic_tiff(opts.bigtiff)?;
        super::tiff_jxl::ensure_jxl_sample_format(opts.hdr_sample_format)?;
        let rgb16f = encode_rgb_f16(rgb32f);
        #[cfg(feature = "jxl-encode")]
        return super::tiff_jxl::write_rgb16f_jxl_tiff_with_icc_and_xmp(
            path,
            w,
            h,
            &rgb16f,
            icc_profile,
            xmp_packet,
        );
        #[cfg(not(feature = "jxl-encode"))]
        {
            let _ = &rgb16f;
            return Err(super::tiff_jxl::jxl_unavailable_error());
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    let mut wtr = std::io::BufWriter::new(&mut f);
    let estimated = estimated_rgb_bytes(
        w,
        h,
        match opts.hdr_sample_format {
            HdrSampleFormat::Float16 => 2,
            HdrSampleFormat::Float32 => 4,
        },
    );
    let big = use_bigtiff(opts.bigtiff, estimated);
    let compression = native_tiff_compression(opts.compression, "TIFF")?;

    let icc_tag = tiff::tags::Tag::Unknown(34675);

    match (big, opts.hdr_sample_format) {
        (true, HdrSampleFormat::Float16) => {
            let rgb16f = encode_rgb_f16(rgb32f);
            let mut enc = tiff::encoder::TiffEncoder::new_big(&mut wtr)?;
            enc = enc.with_compression(compression);
            let mut img = enc.new_image::<Rgb16Float>(w, h)?;
            img.encoder()
                .write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
            if let Some(icc) = icc_profile {
                img.encoder().write_tag(icc_tag, icc)?;
            }
            write_xmp_tag(img.encoder(), xmp_packet)?;
            img.write_data(&rgb16f)?;
        }
        (false, HdrSampleFormat::Float16) => {
            let rgb16f = encode_rgb_f16(rgb32f);
            let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?;
            enc = enc.with_compression(compression);
            let mut img = enc.new_image::<Rgb16Float>(w, h)?;
            img.encoder()
                .write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
            if let Some(icc) = icc_profile {
                img.encoder().write_tag(icc_tag, icc)?;
            }
            write_xmp_tag(img.encoder(), xmp_packet)?;
            img.write_data(&rgb16f)?;
        }
        (true, HdrSampleFormat::Float32) => {
            let mut enc = tiff::encoder::TiffEncoder::new_big(&mut wtr)?;
            enc = enc.with_compression(compression);
            let mut img = enc.new_image::<tiff::encoder::colortype::RGB32Float>(w, h)?;
            img.encoder()
                .write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
            if let Some(icc) = icc_profile {
                img.encoder().write_tag(icc_tag, icc)?;
            }
            write_xmp_tag(img.encoder(), xmp_packet)?;
            img.write_data(rgb32f)?;
        }
        (false, HdrSampleFormat::Float32) => {
            let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?;
            enc = enc.with_compression(compression);
            let mut img = enc.new_image::<tiff::encoder::colortype::RGB32Float>(w, h)?;
            img.encoder()
                .write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
            if let Some(icc) = icc_profile {
                img.encoder().write_tag(icc_tag, icc)?;
            }
            write_xmp_tag(img.encoder(), xmp_packet)?;
            img.write_data(rgb32f)?;
        }
    }
    wtr.flush()?;
    Ok(())
}

pub fn write_dng_rgb32f(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: TiffOptions,
) -> anyhow::Result<()> {
    write_dng_rgb32f_with_icc(
        path,
        w,
        h,
        rgb32f,
        opts,
        None,
        crate::color::OutputPrimaries::Bt709,
    )
}

pub fn write_dng_rgb32f_with_icc(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: TiffOptions,
    icc_profile: Option<&[u8]>,
    primaries: crate::color::OutputPrimaries,
) -> anyhow::Result<()> {
    write_dng_rgb32f_with_icc_and_model_xmp(
        path,
        w,
        h,
        rgb32f,
        opts,
        icc_profile,
        primaries,
        None,
        None,
    )
}

/// Full-featured Linear DNG writer: optional ICC profile, output primaries,
/// DNG UniqueCameraModel (derived from source EXIF
/// make+model by the caller when stitching from RAW) and an XMP packet
/// (TIFF tag 700, spec-legal inside DNG). `None`/`None` keep the historical
/// byte-identical output.
#[allow(clippy::too_many_arguments)]
pub fn write_dng_rgb32f_with_icc_and_model_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: TiffOptions,
    icc_profile: Option<&[u8]>,
    primaries: crate::color::OutputPrimaries,
    unique_camera_model: Option<&str>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb32f.len() {
        anyhow::bail!("rgb32f buffer length mismatch for {w}x{h}");
    }
    if opts.compression == TiffCompression::JpegXl {
        // DNG 1.7 JPEG XL (52546): hand-rolled strip writer; half-float only
        // (16-bit float is the sole floating-point format DNG 1.7 allows
        // under JXL) with the same BaselineExposure workaround as below, and
        // DNGVersion/BackwardVersion raised to 1.7.0.0 in the strip writer.
        super::tiff_jxl::ensure_jxl_plane_count(3)?;
        super::tiff_jxl::ensure_classic_tiff(opts.bigtiff)?;
        super::tiff_jxl::ensure_jxl_sample_format(opts.hdr_sample_format)?;
        let (rgb16f, exposure_shift) =
            encode_rgb_f16_with_exposure_shift(rgb32f, opts.dng_f16_baseline_exposure_shift);
        #[cfg(feature = "jxl-encode")]
        return super::tiff_jxl::write_dng_f16_jxl(
            path,
            w,
            h,
            &rgb16f,
            icc_profile,
            primaries,
            unique_camera_model,
            xmp_packet,
            exposure_shift,
        );
        #[cfg(not(feature = "jxl-encode"))]
        {
            let _ = (&rgb16f, exposure_shift);
            return Err(super::tiff_jxl::jxl_unavailable_error());
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let pixels_bytes = estimated_rgb_bytes(
        w,
        h,
        match opts.hdr_sample_format {
            HdrSampleFormat::Float16 => 2,
            HdrSampleFormat::Float32 => 4,
        },
    );
    if pixels_bytes > CLASSIC_DNG_SAFETY_LIMIT || matches!(opts.bigtiff, BigTiffMode::On) {
        anyhow::bail!(
            "DNG output requires classic TIFF; reduce size or use EXR/TIFF BigTIFF instead"
        );
    }

    let compression = native_tiff_compression(opts.compression, "DNG")?;
    let mut f = std::fs::File::create(path)?;
    let mut wtr = std::io::BufWriter::new(&mut f);
    let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?;
    enc = enc.with_compression(compression);

    let icc_tag = tiff::tags::Tag::Unknown(34675);

    match opts.hdr_sample_format {
        HdrSampleFormat::Float16 => {
            // Half-float HDR DNG: samples are shifted down by 2^-k and +k EV
            // is recorded in BaselineExposure so highlights survive
            // BaselineExposure-honoring color pipelines.
            let (rgb16f, exposure_shift) =
                encode_rgb_f16_with_exposure_shift(rgb32f, opts.dng_f16_baseline_exposure_shift);
            let mut image = enc.new_image::<Rgb16Float>(w, h)?;
            write_dng_tags(
                image.encoder(),
                opts.hdr_sample_format,
                primaries,
                unique_camera_model,
                exposure_shift,
            )?;
            if let Some(icc) = icc_profile {
                image.encoder().write_tag(icc_tag, icc)?;
            }
            write_xmp_tag(image.encoder(), xmp_packet)?;
            image.write_data(&rgb16f)?;
        }
        HdrSampleFormat::Float32 => {
            let mut image = enc.new_image::<tiff::encoder::colortype::RGB32Float>(w, h)?;
            write_dng_tags(
                image.encoder(),
                opts.hdr_sample_format,
                primaries,
                unique_camera_model,
                0,
            )?;
            if let Some(icc) = icc_profile {
                image.encoder().write_tag(icc_tag, icc)?;
            }
            write_xmp_tag(image.encoder(), xmp_packet)?;
            image.write_data(rgb32f)?;
        }
    }

    wtr.flush()?;
    Ok(())
}

pub fn write_rgba16_tiff(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba16: &[u16],
    opts: TiffOptions,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(4) != rgba16.len() {
        anyhow::bail!("rgba16 buffer length mismatch for {w}x{h}");
    }
    if opts.compression == TiffCompression::JpegXl {
        // RGBA is 4 planes; the DNG 1.7 rules allow JPEG XL for 1 or 3
        // planes only, so JXL output is rejected for this flavor (both
        // builds, before any file is written).
        super::tiff_jxl::ensure_jxl_plane_count(4)?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    let mut wtr = std::io::BufWriter::new(&mut f);
    let estimated = (w as u64)
        .saturating_mul(h as u64)
        .saturating_mul(4)
        .saturating_mul(2);
    let big = use_bigtiff(opts.bigtiff, estimated);
    let compression = native_tiff_compression(opts.compression, "TIFF")?;

    if big {
        let mut enc = tiff::encoder::TiffEncoder::new_big(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        write_unassociated_alpha::<_, tiff::encoder::colortype::RGBA16, _>(enc, w, h, rgba16)?;
    } else {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        write_unassociated_alpha::<_, tiff::encoder::colortype::RGBA16, _>(enc, w, h, rgba16)?;
    }
    wtr.flush()?;
    Ok(())
}

pub fn write_gray16_tiff(
    path: &std::path::Path,
    w: u32,
    h: u32,
    gray16: &[u16],
    opts: TiffOptions,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize) != gray16.len() {
        anyhow::bail!("gray16 buffer length mismatch for {w}x{h}");
    }
    if opts.compression == TiffCompression::JpegXl {
        // DNG 1.7 JPEG XL (52546): one-plane grayscale satisfies the 1-or-3
        // plane rule (BlackIsZero photometric).
        super::tiff_jxl::ensure_jxl_plane_count(1)?;
        super::tiff_jxl::ensure_classic_tiff(opts.bigtiff)?;
        #[cfg(feature = "jxl-encode")]
        return super::tiff_jxl::write_gray16_jxl_tiff(path, w, h, gray16);
        #[cfg(not(feature = "jxl-encode"))]
        return Err(super::tiff_jxl::jxl_unavailable_error());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    let mut wtr = std::io::BufWriter::new(&mut f);
    let estimated = (w as u64).saturating_mul(h as u64).saturating_mul(2);
    let big = use_bigtiff(opts.bigtiff, estimated);
    let compression = native_tiff_compression(opts.compression, "TIFF")?;

    if big {
        let mut enc = tiff::encoder::TiffEncoder::new_big(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        enc.write_image::<tiff::encoder::colortype::Gray16>(w, h, gray16)?;
    } else {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        enc.write_image::<tiff::encoder::colortype::Gray16>(w, h, gray16)?;
    }
    wtr.flush()?;
    Ok(())
}

pub fn write_rgb16_tiff_with_row_reader<R>(
    path: &std::path::Path,
    w: u32,
    h: u32,
    opts: TiffOptions,
    read_row: R,
) -> anyhow::Result<()>
where
    R: FnMut(u32, &mut [u16]) -> anyhow::Result<()>,
{
    write_rgb16_tiff_with_row_reader_and_icc(path, w, h, opts, None, read_row)
}

pub fn write_rgb16_tiff_with_row_reader_and_icc<R>(
    path: &std::path::Path,
    w: u32,
    h: u32,
    opts: TiffOptions,
    icc_profile: Option<&[u8]>,
    read_row: R,
) -> anyhow::Result<()>
where
    R: FnMut(u32, &mut [u16]) -> anyhow::Result<()>,
{
    write_rgb16_tiff_with_row_reader_icc_xmp(path, w, h, opts, icc_profile, None, read_row)
}

/// `write_rgb16_tiff_with_row_reader_and_icc` plus an optional XMP packet
/// (TIFF tag 700, type BYTE). `None` keeps the output byte-identical.
pub fn write_rgb16_tiff_with_row_reader_icc_xmp<R>(
    path: &std::path::Path,
    w: u32,
    h: u32,
    opts: TiffOptions,
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
    mut read_row: R,
) -> anyhow::Result<()>
where
    R: FnMut(u32, &mut [u16]) -> anyhow::Result<()>,
{
    if w == 0 || h == 0 {
        anyhow::bail!("invalid tiff dimensions {w}x{h}");
    }
    if opts.compression == TiffCompression::JpegXl {
        // DNG 1.7 JPEG XL (52546): streaming strip writer — rows are pulled
        // one ~1 MiB strip buffer at a time (bounded memory), like below.
        super::tiff_jxl::ensure_jxl_plane_count(3)?;
        super::tiff_jxl::ensure_classic_tiff(opts.bigtiff)?;
        #[cfg(feature = "jxl-encode")]
        return super::tiff_jxl::write_rgb16_jxl_tiff_row_reader_icc_xmp(
            path,
            w,
            h,
            icc_profile,
            xmp_packet,
            read_row,
        );
        #[cfg(not(feature = "jxl-encode"))]
        {
            let _ = (icc_profile, xmp_packet, read_row);
            return Err(super::tiff_jxl::jxl_unavailable_error());
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    let mut wtr = std::io::BufWriter::new(&mut f);
    let estimated = (w as u64)
        .saturating_mul(h as u64)
        .saturating_mul(3)
        .saturating_mul(2);
    let big = use_bigtiff(opts.bigtiff, estimated);

    let compression = native_tiff_compression(opts.compression, "TIFF")?;
    let icc_tag = tiff::tags::Tag::Unknown(34675);

    if big {
        let mut enc = tiff::encoder::TiffEncoder::new_big(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        let mut img = enc.new_image::<tiff::encoder::colortype::RGB16>(w, h)?;
        img.encoder()
            .write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
        if let Some(icc) = icc_profile {
            img.encoder().write_tag(icc_tag, icc)?;
        }
        write_xmp_tag(img.encoder(), xmp_packet)?;
        img.rows_per_strip(32)?;
        let row_samples = (w as usize) * 3;
        let mut row = vec![0u16; row_samples];
        let mut y = 0u32;
        while img.next_strip_sample_count() > 0 {
            let samples = img.next_strip_sample_count() as usize;
            let rows = samples / row_samples;
            let mut strip = vec![0u16; rows * row_samples];
            for r in 0..rows {
                row.fill(0);
                read_row(y + r as u32, &mut row)?;
                strip[(r * row_samples)..(r * row_samples + row_samples)].copy_from_slice(&row);
            }
            img.write_strip(&strip)?;
            y += rows as u32;
        }
        img.finish()?;
    } else {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut wtr)?;
        enc = enc.with_compression(compression);
        if opts.compression != TiffCompression::None {
            enc = enc.with_predictor(tiff::tags::Predictor::Horizontal);
        }
        let mut img = enc.new_image::<tiff::encoder::colortype::RGB16>(w, h)?;
        img.encoder()
            .write_tag(tiff::tags::Tag::Software, "AuraStitch")?;
        if let Some(icc) = icc_profile {
            img.encoder().write_tag(icc_tag, icc)?;
        }
        write_xmp_tag(img.encoder(), xmp_packet)?;
        img.rows_per_strip(32)?;
        let row_samples = (w as usize) * 3;
        let mut row = vec![0u16; row_samples];
        let mut y = 0u32;
        while img.next_strip_sample_count() > 0 {
            let samples = img.next_strip_sample_count() as usize;
            let rows = samples / row_samples;
            let mut strip = vec![0u16; rows * row_samples];
            for r in 0..rows {
                row.fill(0);
                read_row(y + r as u32, &mut row)?;
                strip[(r * row_samples)..(r * row_samples + row_samples)].copy_from_slice(&row);
            }
            img.write_strip(&strip)?;
            y += rows as u32;
        }
        img.finish()?;
    }
    wtr.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb8_tiff_honors_compression_and_bigtiff_and_preserves_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let (w, h) = (5, 3);
        let pixels: Vec<u8> = (0..w * h * 3).map(|i| (i * 37 % 256) as u8).collect();
        for big in [BigTiffMode::Off, BigTiffMode::On, BigTiffMode::Auto] {
            for (compression, tag) in [
                (TiffCompression::None, 1),
                (TiffCompression::Lzw, 5),
                (TiffCompression::Deflate, 8),
            ] {
                let path = dir.path().join("image.tif");
                write_rgb8_tiff_with_options(
                    &path,
                    w,
                    h,
                    &pixels,
                    TiffOptions {
                        bigtiff: big,
                        compression,
                        ..Default::default()
                    },
                )
                .unwrap();
                let bytes = std::fs::read(&path).unwrap();
                let magic = if &bytes[..2] == b"II" {
                    u16::from_le_bytes([bytes[2], bytes[3]])
                } else {
                    u16::from_be_bytes([bytes[2], bytes[3]])
                };
                assert_eq!(magic, if big == BigTiffMode::On { 43 } else { 42 });
                let mut decoder =
                    tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
                assert_eq!(
                    decoder.get_tag_u32(tiff::tags::Tag::Compression).unwrap(),
                    tag
                );
                let tiff::decoder::DecodingResult::U8(decoded) = decoder.read_image().unwrap()
                else {
                    panic!("expected RGB8 pixels");
                };
                assert_eq!(decoded, pixels);
            }
        }
    }

    #[test]
    fn tiff16_roundtrips_rgb16_values() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out.tif");

        let w = 3;
        let h = 2;
        let rgb16 = vec![
            0u16, 1, 2, 1000, 2000, 3000, 65535, 0, 10, 11, 22, 33, 44, 55, 66, 77, 88, 99,
        ];
        write_rgb16_tiff(&path, w, h, &rgb16, TiffOptions::default()).unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let img = dec.read_image().unwrap();
        match img {
            tiff::decoder::DecodingResult::U16(v) => {
                assert_eq!(v, rgb16);
            }
            other => panic!("unexpected decoded tiff type: {other:?}"),
        }
    }

    #[test]
    fn bigtiff_forced_writes_and_decodes() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_big.tif");

        let w = 1;
        let h = 1;
        let rgb16 = vec![123u16, 456, 789];
        write_rgb16_tiff(
            &path,
            w,
            h,
            &rgb16,
            TiffOptions {
                bigtiff: BigTiffMode::On,
                ..Default::default()
            },
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let img = dec.read_image().unwrap();
        match img {
            tiff::decoder::DecodingResult::U16(v) => assert_eq!(v, rgb16),
            other => panic!("unexpected decoded tiff type: {other:?}"),
        }
    }

    #[test]
    fn rgba16_roundtrips() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_rgba.tif");

        let w = 2;
        let h = 2;
        let rgba16 = vec![
            0u16, 1, 2, 3, 100, 200, 300, 400, 65535, 0, 10, 11, 22, 33, 44, 55,
        ];
        write_rgba16_tiff(&path, w, h, &rgba16, TiffOptions::default()).unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        // The fourth sample is declared as straight alpha.
        assert_eq!(
            dec.get_tag_u16_vec(tiff::tags::Tag::ExtraSamples).unwrap(),
            vec![2]
        );
        let img = dec.read_image().unwrap();
        match img {
            tiff::decoder::DecodingResult::U16(v) => assert_eq!(v, rgba16),
            other => panic!("unexpected decoded tiff type: {other:?}"),
        }
    }

    #[test]
    fn rgba8_lzw_roundtrips_blend_plane_shape() {
        // Blend-planes container shape: 8-bit RGBA, LZW,
        // alpha preserved through the round trip.
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_rgba8.tif");

        let w = 4;
        let h = 3;
        let mut rgba8 = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                rgba8[p * 4] = (x as u8) * 60;
                rgba8[p * 4 + 1] = (y as u8) * 80;
                rgba8[p * 4 + 2] = ((x + y) as u8) * 30;
                rgba8[p * 4 + 3] = if x < 2 { 255 } else { 0 };
            }
        }
        write_rgba8_tiff_with_options(
            &path,
            w,
            h,
            &rgba8,
            TiffOptions {
                compression: crate::export::options::TiffCompression::Lzw,
                ..Default::default()
            },
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(
            dec.get_tag_u16_vec(tiff::tags::Tag::ExtraSamples).unwrap(),
            vec![2]
        );
        let img = dec.read_image().unwrap();
        match img {
            tiff::decoder::DecodingResult::U8(v) => assert_eq!(v, rgba8),
            other => panic!("unexpected decoded tiff type: {other:?}"),
        }
    }

    #[test]
    fn rgba8_rejects_length_mismatch_and_jpegxl() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        assert!(write_rgba8_tiff_with_options(
            &dir.path().join("bad.tif"),
            2,
            2,
            &[0u8; 3 * 4],
            TiffOptions::default()
        )
        .is_err());
        // 4 planes always violate the DNG 1.7 JPEG XL rule.
        assert!(write_rgba8_tiff_with_options(
            &dir.path().join("jxl.tif"),
            2,
            2,
            &[0u8; 4 * 4],
            TiffOptions {
                compression: crate::export::options::TiffCompression::JpegXl,
                ..Default::default()
            },
        )
        .is_err());
    }

    #[test]
    fn compression_modes_roundtrip_rgb16() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let w = 16;
        let h = 8;
        let mut rgb16 = vec![0u16; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                rgb16[p * 3] = (x as u16) * 257;
                rgb16[p * 3 + 1] = (y as u16) * 257;
                rgb16[p * 3 + 2] = ((x + y) as u16) * 257;
            }
        }

        for (name, compression) in [
            ("none", crate::export::options::TiffCompression::None),
            ("lzw", crate::export::options::TiffCompression::Lzw),
            ("deflate", crate::export::options::TiffCompression::Deflate),
        ] {
            let path = dir.path().join(format!("out_{name}.tif"));
            write_rgb16_tiff(
                &path,
                w,
                h,
                &rgb16,
                TiffOptions {
                    compression,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
            let img = dec.read_image().unwrap();
            match img {
                tiff::decoder::DecodingResult::U16(v) => assert_eq!(v, rgb16),
                other => panic!("unexpected decoded tiff type: {other:?}"),
            }
        }
    }

    #[test]
    fn default_tiff_compression_is_deflate_zip() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("default_zip.tif");

        write_rgb16_tiff(&path, 1, 1, &[42, 43, 44], TiffOptions::default()).unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let compression = dec
            .get_tag_unsigned::<u16>(tiff::tags::Tag::Compression)
            .unwrap();
        assert_eq!(compression, tiff::tags::CompressionMethod::Deflate.to_u16());
    }

    #[test]
    fn tiff16f_roundtrips_and_clamps_hdr_values() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out16f.tif");

        let rgb32f = vec![
            0.0f32,
            1.0,
            2.0,
            HDR_FLOAT16_MAX_FINITE * 2.0,
            f32::INFINITY,
            f32::NAN,
        ];
        write_rgb32f_tiff(
            &path,
            2,
            1,
            &rgb32f,
            TiffOptions {
                hdr_sample_format: HdrSampleFormat::Float16,
                ..Default::default()
            },
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let bits = dec.get_tag_u16_vec(tiff::tags::Tag::BitsPerSample).unwrap();
        assert_eq!(bits, vec![16, 16, 16]);
        let fmt = dec.get_tag_u16_vec(tiff::tags::Tag::SampleFormat).unwrap();
        assert_eq!(fmt, vec![3, 3, 3]);
        let img = dec.read_image().unwrap();
        match img {
            tiff::decoder::DecodingResult::F16(v) => {
                assert_eq!(v.len(), rgb32f.len());
                assert_eq!(f32::from(v[0]), 0.0);
                assert!((f32::from(v[1]) - 1.0).abs() < 1e-3);
                assert!((f32::from(v[2]) - 2.0).abs() < 1e-3);
                assert_eq!(f32::from(v[3]), HDR_FLOAT16_MAX_FINITE);
                assert_eq!(f32::from(v[4]), HDR_FLOAT16_MAX_FINITE);
                assert_eq!(f32::from(v[5]), 0.0);
            }
            other => panic!("unexpected decoded tiff type: {other:?}"),
        }
    }

    #[test]
    fn tiff16_xmp_tag_roundtrips_through_tiff_reader() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("xmp_rgb16.tif");

        let xmp = crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata {
                heading_deg: Some(77.0),
                ..Default::default()
            },
            2,
            1,
            true,
        );
        write_rgb16_tiff_with_icc_and_xmp(
            &path,
            2,
            1,
            &[1u16, 2, 3, 4, 5, 6],
            TiffOptions::default(),
            None,
            Some(&xmp),
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let embedded = dec.get_tag_u8_vec(TIFF_XMP_TAG).unwrap();
        assert_eq!(String::from_utf8(embedded).unwrap(), xmp);
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::U16(v) => assert_eq!(v, vec![1u16, 2, 3, 4, 5, 6]),
            other => panic!("unexpected decoded tiff type: {other:?}"),
        }
    }

    #[test]
    fn tiff32f_xmp_tag_roundtrips_through_tiff_reader() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("xmp_rgb32f.tif");

        let xmp = "packet-for-32f";
        write_rgb32f_tiff_with_icc_and_xmp(
            &path,
            1,
            1,
            &[0.5f32, 1.5, 2.5],
            TiffOptions::default(),
            None,
            Some(xmp),
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let embedded = dec.get_tag_u8_vec(TIFF_XMP_TAG).unwrap();
        assert_eq!(String::from_utf8(embedded).unwrap(), xmp);
    }

    #[test]
    fn tiff16_without_xmp_omits_tag_700() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("no_xmp_rgb16.tif");

        write_rgb16_tiff_with_icc_and_xmp(
            &path,
            1,
            1,
            &[1u16, 2, 3],
            TiffOptions::default(),
            None,
            None,
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let tags = dec
            .tag_iter()
            .map(|entry| entry.unwrap().0)
            .collect::<Vec<_>>();
        assert!(!tags.contains(&TIFF_XMP_TAG), "tag 700 must be absent");
    }

    /// DNG output honors the shared TIFF compression option (Deflate or
    /// LZW) and stays decodable.
    #[test]
    fn dng_compression_options_roundtrip() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let rgb32f = vec![0.25f32, 0.5, 0.75, 1.0, 1.25, 1.5];

        for (name, compression, expected) in [
            (
                "deflate",
                TiffCompression::Deflate,
                tiff::tags::CompressionMethod::Deflate,
            ),
            (
                "lzw",
                TiffCompression::Lzw,
                tiff::tags::CompressionMethod::LZW,
            ),
            (
                "none",
                TiffCompression::None,
                tiff::tags::CompressionMethod::None,
            ),
        ] {
            let path = dir.path().join(format!("dng_{name}.dng"));
            write_dng_rgb32f(
                &path,
                2,
                1,
                &rgb32f,
                TiffOptions {
                    compression,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
            assert_eq!(
                dec.get_tag_unsigned::<u16>(tiff::tags::Tag::Compression)
                    .unwrap(),
                expected.to_u16(),
                "compression {name}"
            );
            match dec.read_image().unwrap() {
                tiff::decoder::DecodingResult::F32(v) => assert_eq!(v, rgb32f),
                other => panic!("unexpected decoded dng type for {name}: {other:?}"),
            }
        }
    }

    /// DNG UniqueCameraModel (50708) honors the caller-derived camera model
    /// string and falls back to the fixed default.
    #[test]
    fn dng_unique_camera_model_embeds_derived_string() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        let custom = dir.path().join("dng_custom_model.dng");
        write_dng_rgb32f_with_icc_and_model_xmp(
            &custom,
            1,
            1,
            &[0.1f32, 0.2, 0.3],
            TiffOptions::default(),
            None,
            crate::color::OutputPrimaries::Bt709,
            Some("FujiFilm X-T5 (stitched)"),
            None,
        )
        .unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&custom).unwrap()).unwrap();
        assert_eq!(
            dec.get_tag_ascii_string(DNG_TAG_UNIQUE_CAMERA_MODEL)
                .unwrap(),
            "FujiFilm X-T5 (stitched)"
        );

        let default = dir.path().join("dng_default_model.dng");
        write_dng_rgb32f(&default, 1, 1, &[0.1f32, 0.2, 0.3], TiffOptions::default()).unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&default).unwrap()).unwrap();
        assert_eq!(
            dec.get_tag_ascii_string(DNG_TAG_UNIQUE_CAMERA_MODEL)
                .unwrap(),
            "AuraStitch Linear DNG"
        );
    }

    /// DNG XMP (TIFF tag 700) round-trips and the pixels stay decodable
    /// (XMP is spec-legal inside DNG).
    #[test]
    fn dng_xmp_tag_roundtrips_through_tiff_reader() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("xmp.dng");

        let xmp = crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata::default(),
            2,
            1,
            true,
        );
        write_dng_rgb32f_with_icc_and_model_xmp(
            &path,
            2,
            1,
            &[0.5f32, 0.25, 0.125, 1.0, 2.0, 4.0],
            TiffOptions::default(),
            None,
            crate::color::OutputPrimaries::Bt709,
            None,
            Some(&xmp),
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let embedded = dec.get_tag_u8_vec(TIFF_XMP_TAG).unwrap();
        assert_eq!(String::from_utf8(embedded).unwrap(), xmp);
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F32(v) => {
                assert_eq!(v, vec![0.5f32, 0.25, 0.125, 1.0, 2.0, 4.0])
            }
            other => panic!("unexpected decoded dng type: {other:?}"),
        }
    }

    /// Half-float HDR DNG: values survive the DNG writer's f16
    /// encode + clamp within half-precision tolerance. Out-of-range data is
    /// written scaled with the BaselineExposure workaround, so the reader
    /// cancels the exposure before comparing.
    #[test]
    fn dng_half_float_roundtrips_sample_values() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("half_values.dng");

        let rgb32f = vec![0.0f32, 0.25, 0.5, 1.0, 2.0, 4.0, 100.0, 1000.0, 65504.0];
        write_dng_rgb32f(
            &path,
            3,
            1,
            &rgb32f,
            TiffOptions {
                hdr_sample_format: HdrSampleFormat::Float16,
                ..Default::default()
            },
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let fmt = dec.get_tag_u16_vec(tiff::tags::Tag::SampleFormat).unwrap();
        assert_eq!(fmt, vec![3, 3, 3]);
        let scale_back = match read_baseline_exposure(&mut dec) {
            Some((n, 1)) => 2.0f32.powi(n),
            Some(other) => panic!("unexpected BaselineExposure value: {other:?}"),
            None => 1.0,
        };
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F16(v) => {
                for (decoded, expected) in v.iter().zip(rgb32f.iter()) {
                    let stored: f32 = (*decoded).into();
                    let f = stored * scale_back;
                    let tolerance = expected.abs() * 1e-3 + 1e-6;
                    assert!(
                        (f - expected).abs() <= tolerance,
                        "decoded {f} != expected {expected}"
                    );
                }
            }
            other => panic!("unexpected decoded dng type: {other:?}"),
        }
    }

    /// Reads the DNG BaselineExposure tag (SRATIONAL EV), if present.
    fn read_baseline_exposure(
        dec: &mut tiff::decoder::Decoder<std::fs::File>,
    ) -> Option<(i32, i32)> {
        match dec.find_tag(DNG_TAG_BASELINE_EXPOSURE).unwrap() {
            Some(tiff::decoder::ifd::Value::SRational(n, d)) => Some((n, d)),
            Some(other) => panic!("unexpected BaselineExposure value type: {other:?}"),
            None => None,
        }
    }

    /// HDR DNG BaselineExposure workaround (auto policy): samples above 1.0 are
    /// scaled by 2^-k, BaselineExposure records +k EV, and a
    /// BaselineExposure-honoring reader reconstructs the original values
    /// (scale then exposure-cancel). Stored samples stay in [0, 1] — the
    /// invariant LDR-referenced apps rely on.
    #[test]
    fn dng_f16_baseline_exposure_reconstructs_original_values() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("hdr_workaround.dng");

        let rgb32f = vec![0.25f32, 0.5, 1.0, 2.0, 4.0, 65504.0];
        write_dng_rgb32f(
            &path,
            2,
            1,
            &rgb32f,
            TiffOptions {
                hdr_sample_format: HdrSampleFormat::Float16,
                ..Default::default()
            },
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let (n, d) = read_baseline_exposure(&mut dec)
            .expect("out-of-range f16 DNG must carry BaselineExposure");
        assert_eq!(d, 1);
        let k = n;
        let k = u8::try_from(k).unwrap();
        assert_eq!(k, 16, "max 65504 needs the capped shift 2^16");
        let scale_back = 2.0f32.powi(i32::from(k));
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F16(v) => {
                let mut stored_max = 0.0f32;
                for (decoded, expected) in v.iter().zip(rgb32f.iter()) {
                    let stored: f32 = (*decoded).into();
                    stored_max = stored_max.max(stored);
                    let reconstructed = stored * scale_back;
                    let tolerance = expected.abs() * 1e-3 + 1e-5;
                    assert!(
                        (reconstructed - expected).abs() <= tolerance,
                        "reconstructed {reconstructed} != expected {expected} (k={k})"
                    );
                }
                assert!(
                    stored_max <= 1.0,
                    "stored samples must be in LDR range, got {stored_max}"
                );
            }
            other => panic!("unexpected decoded dng type: {other:?}"),
        }
    }

    /// In-range f16 DNG data is left untouched: no BaselineExposure tag and
    /// raw (unscaled) f16 words, so such output stays byte-identical to the
    /// historical writer.
    #[test]
    fn dng_f16_in_range_data_stays_unscaled() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("in_range.dng");

        let rgb32f = vec![0.0f32, 0.25, 0.5, 0.75, 1.0, 0.125];
        write_dng_rgb32f(
            &path,
            2,
            1,
            &rgb32f,
            TiffOptions {
                hdr_sample_format: HdrSampleFormat::Float16,
                ..Default::default()
            },
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert!(
            read_baseline_exposure(&mut dec).is_none(),
            "in-range data must not gain a BaselineExposure tag"
        );
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F16(v) => {
                for (decoded, expected) in v.iter().zip(rgb32f.iter()) {
                    assert_eq!(f32::from(*decoded), *expected);
                }
            }
            other => panic!("unexpected decoded dng type: {other:?}"),
        }
    }

    /// The shift is an option: `Some(k)` forces a fixed shift (even when the
    /// auto policy would pick 0), `Some(0)` turns the workaround off entirely.
    #[test]
    fn dng_f16_fixed_shift_and_off_option() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        // Fixed shift k=2 on in-range data: stored = v/4, tag = +2 EV.
        let fixed_path = dir.path().join("fixed_shift.dng");
        let rgb32f = vec![0.5f32, 1.0, 2.0];
        write_dng_rgb32f(
            &fixed_path,
            1,
            1,
            &rgb32f,
            TiffOptions {
                hdr_sample_format: HdrSampleFormat::Float16,
                dng_f16_baseline_exposure_shift: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
        let mut dec =
            tiff::decoder::Decoder::new(std::fs::File::open(&fixed_path).unwrap()).unwrap();
        assert_eq!(read_baseline_exposure(&mut dec), Some((2, 1)));
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F16(v) => {
                let stored: f32 = v[0].into();
                assert!(
                    (stored - 0.125).abs() < 1e-6,
                    "0.5 / 4 = 0.125, got {stored}"
                );
            }
            other => panic!("unexpected decoded dng type: {other:?}"),
        }

        // Some(0) = off: values above 1.0 stay clamped/unscaled, no tag.
        let off_path = dir.path().join("shift_off.dng");
        let rgb32f = vec![2.5f32, 0.5, 1.0];
        write_dng_rgb32f(
            &off_path,
            1,
            1,
            &rgb32f,
            TiffOptions {
                hdr_sample_format: HdrSampleFormat::Float16,
                dng_f16_baseline_exposure_shift: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&off_path).unwrap()).unwrap();
        assert!(read_baseline_exposure(&mut dec).is_none());
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F16(v) => {
                assert_eq!(f32::from(v[0]), 2.5, "off means raw (unshifted) samples");
            }
            other => panic!("unexpected decoded dng type: {other:?}"),
        }
    }

    /// The auto shift chooser: smallest k with max/2^k <= 1 on f16-clamped
    /// samples, 0 for in-range data, capped at 16.
    #[test]
    fn dng_f16_shift_chooser_policy() {
        use super::dng_f16_baseline_exposure_shift as chooser;
        // In range: no shift.
        assert_eq!(chooser(&[], None), 0);
        assert_eq!(chooser(&[0.0f32, 0.5, 1.0], None), 0);
        assert_eq!(chooser(&[-3.0f32, 0.25], None), 0);
        // Data-dependent: ceil(log2(max)).
        assert_eq!(chooser(&[4.0f32], None), 2);
        assert_eq!(chooser(&[4.5f32], None), 3);
        assert_eq!(chooser(&[1.5f32], None), 1);
        assert_eq!(chooser(&[1000.0f32], None), 10);
        // f16-range safety: clamped finite max < 2^16 => shift 16 suffices;
        // inf clamps to 65504, NaN contributes nothing.
        assert_eq!(chooser(&[HDR_FLOAT16_MAX_FINITE], None), 16);
        assert_eq!(chooser(&[f32::INFINITY], None), 16);
        assert_eq!(chooser(&[f32::NAN, 2.0], None), 1);
        // Fixed values override the data; the cap applies to them too.
        assert_eq!(chooser(&[0.5f32], Some(3)), 3);
        assert_eq!(chooser(&[0.5f32], Some(0)), 0);
        assert_eq!(
            chooser(&[1.0f32], Some(200)),
            DNG_F16_BASELINE_EXPOSURE_MAX_SHIFT
        );
    }

    /// Float32 DNG never gains the workaround: values above 1.0 stay
    /// unshifted and no BaselineExposure tag is written.
    #[test]
    fn dng_f32_never_shifted() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("f32_no_shift.dng");

        let rgb32f = vec![1.0f32, 2.5, 1000.0];
        write_dng_rgb32f(
            &path,
            1,
            1,
            &rgb32f,
            TiffOptions {
                hdr_sample_format: HdrSampleFormat::Float32,
                ..Default::default()
            },
        )
        .unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert!(read_baseline_exposure(&mut dec).is_none());
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F32(v) => assert_eq!(v, rgb32f),
            other => panic!("unexpected decoded dng type: {other:?}"),
        }
    }

    #[test]
    fn dng_half_float_is_readable_and_compressed() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_half.dng");

        let rgb32f = vec![0.0f32, 0.5, 1.0, 32.0, 64.0, 128.0];
        write_dng_rgb32f(
            &path,
            2,
            1,
            &rgb32f,
            TiffOptions {
                hdr_sample_format: HdrSampleFormat::Float16,
                ..Default::default()
            },
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(
            dec.get_tag_unsigned::<u16>(tiff::tags::Tag::Compression)
                .unwrap(),
            tiff::tags::CompressionMethod::Deflate.to_u16()
        );
        assert_eq!(
            dec.get_tag_u16_vec(tiff::tags::Tag::BitsPerSample).unwrap(),
            vec![16, 16, 16]
        );
        assert_eq!(
            dec.get_tag_ascii_string(tiff::tags::Tag::Unknown(50708))
                .unwrap(),
            "AuraStitch Linear DNG"
        );
        assert_eq!(
            dec.get_tag_unsigned::<u16>(tiff::tags::Tag::Unknown(50778))
                .unwrap(),
            23
        );
        let tags = dec
            .tag_iter()
            .map(|entry| entry.unwrap().0)
            .collect::<Vec<_>>();
        assert!(
            tags.contains(&tiff::tags::Tag::Unknown(50721)),
            "expected ColorMatrix1 tag"
        );
        assert!(
            tags.contains(&tiff::tags::Tag::Unknown(50728)),
            "expected AsShotNeutral tag"
        );
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F16(v) => assert_eq!(v.len(), rgb32f.len()),
            other => panic!("unexpected decoded dng type: {other:?}"),
        }
    }

    /// Feature-off builds only: JXL requests fail with the actionable
    /// rebuild error (with `--features jxl-encode` the same call writes a
    /// real 52546 file and is covered by `tiff_jxl.rs` instead).
    #[cfg(not(feature = "jxl-encode"))]
    #[test]
    fn jxl_requests_fail_with_clear_message() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_jxl.tif");

        let err = write_rgb16_tiff(
            &path,
            1,
            1,
            &[1, 2, 3],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err
            .to_string()
            .contains("JPEG XL compression is unavailable"));
    }

    #[test]
    fn dng_output_is_readable_as_tiff() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out.dng");

        let w = 2;
        let h = 2;
        let rgb32f = vec![
            0.0f32, 0.5, 1.0, 0.1, 0.2, 0.3, 0.9, 0.8, 0.7, 0.4, 0.5, 0.6,
        ];
        write_dng_rgb32f(&path, w, h, &rgb32f, TiffOptions::default()).unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let img = dec.read_image().unwrap();
        match img {
            tiff::decoder::DecodingResult::F32(v) => {
                assert_eq!(v, rgb32f);
            }
            other => panic!("unexpected decoded tiff type: {other:?}"),
        }
    }

    #[test]
    fn tiff32f_roundtrips_rgb32f_values() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out32f.tif");

        let w = 2;
        let h = 2;
        let rgb32f = vec![
            0.0f32, 0.5, 1.0, //
            1.25, 2.5, 3.75, //
            10.0, 11.0, 12.0, //
            0.1, 0.2, 0.3,
        ];
        write_rgb32f_tiff(&path, w, h, &rgb32f, TiffOptions::default()).unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let img = dec.read_image().unwrap();
        match img {
            tiff::decoder::DecodingResult::F32(v) => {
                assert_eq!(v.len(), rgb32f.len());
                for (a, b) in v.iter().zip(rgb32f.iter()) {
                    assert!((a - b).abs() <= 1e-6);
                }
            }
            other => panic!("unexpected decoded tiff type: {other:?}"),
        }
    }

    #[test]
    fn tiff32f_embeds_expected_hdr_tags() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("hdr_tags.tif");

        let w = 1;
        let h = 1;
        let rgb32f = vec![1.25f32, 2.5, 10.0];
        write_rgb32f_tiff(&path, w, h, &rgb32f, TiffOptions::default()).unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        // BitsPerSample = 32, SampleFormat = IEEEFP (3)
        let bits = dec.get_tag_u16_vec(tiff::tags::Tag::BitsPerSample).unwrap();
        assert_eq!(bits, vec![32, 32, 32]);
        let fmt = dec.get_tag_u16_vec(tiff::tags::Tag::SampleFormat).unwrap();
        assert_eq!(fmt, vec![3, 3, 3]);
    }

    #[test]
    fn tiff16_embeds_icc_profile_tag_when_provided() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("icc_rgb16.tif");

        let icc = crate::color::build_output_icc_profile_bytes(
            crate::color::OutputPrimaries::Bt709,
            crate::color::OutputEncoding::SRGB,
        );
        write_rgb16_tiff_with_icc(
            &path,
            1,
            1,
            &[1u16, 2, 3],
            TiffOptions::default(),
            Some(&icc),
        )
        .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let embedded = dec.get_tag_u8_vec(tiff::tags::Tag::Unknown(34675)).unwrap();
        assert_eq!(embedded, icc);
    }

    #[test]
    fn tiff32f_embeds_icc_profile_tag_when_provided() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("icc_rgb32f.tif");

        let icc = crate::color::build_output_icc_profile_bytes(
            crate::color::OutputPrimaries::Rec2020,
            crate::color::OutputEncoding::Linear,
        );
        let rgb32f = vec![0.1f32, 0.2, 0.3];
        write_rgb32f_tiff_with_icc(&path, 1, 1, &rgb32f, TiffOptions::default(), Some(&icc))
            .unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        let embedded = dec.get_tag_u8_vec(tiff::tags::Tag::Unknown(34675)).unwrap();
        assert_eq!(embedded, icc);
    }
}
