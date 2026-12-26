//! JPEG XL (JXL) output support.
//!
//! Decoding lives in `crate::input` (`jxl-oxide`, pure Rust, always built).
//! Encoding links the system libjxl (>= 0.12.0) through `jpegxl-rs` and is
//! gated behind the optional `jxl-encode` cargo feature: without the feature
//! the writer entry points still exist (so callers need no `cfg`) and return
//! an actionable rebuild error.
//!
//! Determinism: the encode parameters are fixed (see [`JXL_ENCODE_POLICY`])
//! and no parallel runner is installed, so libjxl encodes on the calling
//! thread only — identical pixels produce an identical file for a given
//! libjxl version, independent of host CPU count.

/// Deterministic JPEG XL encode settings (the encode-side counterpart of
/// `crate::input::JXL_DECODE_POLICY`).
///
/// AuraStitch writes lossless JXL (effort 7 = the libjxl "Squirrel" default,
/// `uses_original_profile` set so no XYB color transform is applied), with a
/// single thread (no parallel runner — also immune to thread-count
/// nondeterminism), 8/16-bit interleaved RGB samples, structured color
/// encoding derived from the resolved output profile, and an optional XMP
/// metadata box (which switches the output to the JXL container form; without
/// XMP the output is a bare codestream).
pub const JXL_ENCODE_POLICY: &str =
    "lossless, effort 7 (Squirrel), uses_original_profile=true (no XYB), \
     single-threaded, structured color encoding, optional XMP box (container mode)";

/// Structured color encoding for JXL output, mapped from the resolved output
/// profile ([`crate::color::OutputPrimaries`] x
/// [`crate::color::OutputEncoding`]). JXL conveys color as a structured
/// description rather than an ICC blob, so the writer takes the resolved
/// chromaticities instead of profile bytes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JxlColorSpec {
    /// BT.709 primaries with the sRGB transfer function.
    Srgb,
    /// BT.709 primaries with the linear transfer function.
    LinearSrgb,
    /// Explicit CIE xy chromaticities with either the sRGB or the linear
    /// transfer function (used for Display P3 / Rec.2020 / ACES).
    Custom {
        white_point_xy: [f64; 2],
        red_xy: [f64; 2],
        green_xy: [f64; 2],
        blue_xy: [f64; 2],
        /// true = sRGB transfer, false = linear transfer.
        srgb_transfer: bool,
    },
}

impl JxlColorSpec {
    /// Map the resolved output profile to the JXL color description.
    /// Chromaticities come from the shared `chromaticities_d65` table (which,
    /// despite the historical name, returns each space's native white point:
    /// D65 for BT.709/P3/Rec.2020, the ACES white for the ACES variants).
    pub fn from_output(
        primaries: crate::color::OutputPrimaries,
        encoding: crate::color::OutputEncoding,
    ) -> Self {
        let srgb_transfer = match encoding {
            crate::color::OutputEncoding::SRGB => true,
            crate::color::OutputEncoding::Linear => false,
        };
        match primaries {
            crate::color::OutputPrimaries::Bt709 if srgb_transfer => Self::Srgb,
            crate::color::OutputPrimaries::Bt709 => Self::LinearSrgb,
            other => {
                let c = crate::color::chromaticities_d65(other);
                Self::Custom {
                    white_point_xy: [c.white.0, c.white.1],
                    red_xy: [c.red.0, c.red.1],
                    green_xy: [c.green.0, c.green.1],
                    blue_xy: [c.blue.0, c.blue.1],
                    srgb_transfer,
                }
            }
        }
    }
}

#[cfg(not(feature = "jxl-encode"))]
fn jxl_feature_error() -> anyhow::Error {
    anyhow::anyhow!(
        "JPEG XL output is unavailable in this build: rebuild with `--features jxl-encode` \
         (aurastitch-core/aurastitch-cli) against a system libjxl >= 0.12 \
         (macOS: `brew install jpeg-xl`); PNG/TIFF/EXR outputs are unaffected ({JXL_ENCODE_POLICY})"
    )
}

#[cfg(feature = "jxl-encode")]
fn write_bytes(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(feature = "jxl-encode")]
mod encoder {
    use super::{JxlColorSpec, JXL_ENCODE_POLICY};
    use jpegxl_rs::encode::{encoder_builder, ColorEncoding, EncoderSpeed, Metadata};
    use jpegxl_sys::color::color_encoding::{
        JxlColorEncoding, JxlColorSpace, JxlPrimaries, JxlRenderingIntent, JxlTransferFunction,
        JxlWhitePoint,
    };

    fn to_color_encoding(spec: JxlColorSpec) -> ColorEncoding {
        match spec {
            JxlColorSpec::Srgb => ColorEncoding::Srgb,
            JxlColorSpec::LinearSrgb => ColorEncoding::LinearSrgb,
            JxlColorSpec::Custom {
                white_point_xy,
                red_xy,
                green_xy,
                blue_xy,
                srgb_transfer,
            } => ColorEncoding::Custom(JxlColorEncoding {
                color_space: JxlColorSpace::Rgb,
                white_point: JxlWhitePoint::Custom,
                white_point_xy,
                primaries: JxlPrimaries::Custom,
                primaries_red_xy: red_xy,
                primaries_green_xy: green_xy,
                primaries_blue_xy: blue_xy,
                transfer_function: if srgb_transfer {
                    JxlTransferFunction::SRGB
                } else {
                    JxlTransferFunction::Linear
                },
                gamma: 0.0,
                rendering_intent: JxlRenderingIntent::Relative,
            }),
        }
    }

    pub(super) fn fail(e: jpegxl_rs::EncodeError) -> anyhow::Error {
        anyhow::anyhow!("JPEG XL encode failed ({JXL_ENCODE_POLICY}): {e}")
    }

    pub(super) fn encode_rgb8(
        w: u32,
        h: u32,
        rgb: &[u8],
        spec: JxlColorSpec,
        xmp: Option<&str>,
    ) -> anyhow::Result<Vec<u8>> {
        if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb.len() {
            anyhow::bail!("rgb8 buffer length mismatch for {w}x{h}");
        }
        let mut enc = encoder_builder()
            .lossless(true)
            .uses_original_profile(true)
            .speed(EncoderSpeed::Squirrel)
            .color_encoding(to_color_encoding(spec))
            .use_container(xmp.is_some())
            .build()
            .map_err(fail)?;
        if let Some(xmp) = xmp {
            enc.add_metadata(&Metadata::Xmp(xmp.as_bytes()), false);
        }
        enc.encode(rgb, w, h).map_err(fail)
    }

    pub(super) fn encode_rgb16(
        w: u32,
        h: u32,
        rgb16: &[u16],
        spec: JxlColorSpec,
        xmp: Option<&str>,
    ) -> anyhow::Result<Vec<u8>> {
        if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb16.len() {
            anyhow::bail!("rgb16 buffer length mismatch for {w}x{h}");
        }
        let mut enc = encoder_builder()
            .lossless(true)
            .uses_original_profile(true)
            .speed(EncoderSpeed::Squirrel)
            .color_encoding(to_color_encoding(spec))
            .use_container(xmp.is_some())
            .build()
            .map_err(fail)?;
        if let Some(xmp) = xmp {
            enc.add_metadata(&Metadata::Xmp(xmp.as_bytes()), false);
        }
        enc.encode(rgb16, w, h).map_err(fail)
    }
}

/// Write an 8-bit RGB JPEG XL file (lossless, sRGB color encoding) — the
/// engine/desktop entry point. See [`JXL_ENCODE_POLICY`].
pub fn write_rgb8_jxl(path: &std::path::Path, w: u32, h: u32, rgb: &[u8]) -> anyhow::Result<()> {
    write_rgb8_jxl_with_color(path, w, h, rgb, JxlColorSpec::Srgb)
}

/// Write an 8-bit RGB JPEG XL file with the given structured color encoding.
pub fn write_rgb8_jxl_with_color(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb: &[u8],
    color: JxlColorSpec,
) -> anyhow::Result<()> {
    write_rgb8_jxl_with_color_and_xmp(path, w, h, rgb, color, None)
}

/// `write_rgb8_jxl_with_color` plus an optional XMP packet (JXL `xml ` box;
/// switches the output to the JXL container form). `None` keeps the output a
/// bare codestream.
pub fn write_rgb8_jxl_with_color_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb: &[u8],
    color: JxlColorSpec,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    #[cfg(feature = "jxl-encode")]
    {
        let bytes = encoder::encode_rgb8(w, h, rgb, color, xmp_packet)?;
        write_bytes(path, &bytes)?;
        Ok(())
    }
    #[cfg(not(feature = "jxl-encode"))]
    {
        let _ = (path, w, h, rgb, color, xmp_packet);
        Err(jxl_feature_error())
    }
}

/// Write a 16-bit RGB JPEG XL file (lossless, sRGB color encoding). See
/// [`JXL_ENCODE_POLICY`].
pub fn write_rgb16_jxl(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
) -> anyhow::Result<()> {
    write_rgb16_jxl_with_color_and_xmp(path, w, h, rgb16, JxlColorSpec::Srgb, None)
}

/// Write a 16-bit RGB JPEG XL file with the given structured color encoding.
pub fn write_rgb16_jxl_with_color(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    color: JxlColorSpec,
) -> anyhow::Result<()> {
    write_rgb16_jxl_with_color_and_xmp(path, w, h, rgb16, color, None)
}

/// `write_rgb16_jxl_with_color` plus an optional XMP packet (JXL `xml ` box;
/// switches the output to the JXL container form). `None` keeps the output a
/// bare codestream.
pub fn write_rgb16_jxl_with_color_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    color: JxlColorSpec,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    #[cfg(feature = "jxl-encode")]
    {
        let bytes = encoder::encode_rgb16(w, h, rgb16, color, xmp_packet)?;
        write_bytes(path, &bytes)?;
        Ok(())
    }
    #[cfg(not(feature = "jxl-encode"))]
    {
        let _ = (path, w, h, rgb16, color, xmp_packet);
        Err(jxl_feature_error())
    }
}

// ---- Crate-internal bare-codestream helpers for the TIFF/DNG 52546 writer
// (`tiff_jxl.rs`) ----
//
// TIFF/DNG JPEG XL strips carry one *bare* codestream per strip (the DNG
// 1.7.1.0 spec recommends the bare format for multi-segment images; ICC/XMP
// travel in TIFF tags instead of the codestream). Without `jxl-encode` these
// helpers return the writer's actionable "unavailable" error, so the TIFF/DNG
// JXL writers need no `cfg` of their own.

/// Extract the bare JXL codestream from the ISOBMFF container form libjxl
/// emits whenever the codestream is not level 5 — which includes every
/// 16-bit-per-sample encode (`bits > 12` clears
/// `modular_16_bit_buffer_sufficient`, forcing codestream level 10, and
/// level 10 only exists inside the container; see libjxl 0.12
/// `MustUseContainer`). DNG 1.7 strips carry the bare codestream per
/// segment, so the `jxlc` payload (or the `jxlp` partial payloads, minus
/// their 4-byte indices) is reassembled. A bare codestream passes through
/// unchanged. Deterministic: pure structural rewriting of the encoder's
/// own output.
#[cfg(feature = "jxl-encode")]
fn bare_codestream(bytes: Vec<u8>) -> anyhow::Result<Vec<u8>> {
    const CODESTREAM_SIG: [u8; 2] = [0xFF, 0x0A];
    if bytes.starts_with(&CODESTREAM_SIG) {
        return Ok(bytes);
    }
    let mut codestream = Vec::with_capacity(bytes.len());
    let mut at = 0usize;
    while at < bytes.len() {
        if at + 8 > bytes.len() {
            anyhow::bail!("truncated JXL container box header at byte {at}");
        }
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let ty = &bytes[at + 4..at + 8];
        let (header_len, payload) = if size >= 8 && at + size <= bytes.len() {
            (8usize, &bytes[at + 8..at + size])
        } else if size == 1 {
            // 64-bit extended size in the next 8 bytes.
            if at + 16 > bytes.len() {
                anyhow::bail!("truncated JXL container box header at byte {at}");
            }
            let size64 = u64::from_be_bytes(bytes[at + 8..at + 16].try_into().unwrap()) as usize;
            if size64 < 16 || at + size64 > bytes.len() {
                anyhow::bail!("invalid extended JXL container box size {size64} at byte {at}");
            }
            (16usize, &bytes[at + 16..at + size64])
        } else {
            anyhow::bail!("invalid JXL container box size {size} at byte {at}");
        };
        match ty {
            b"jxlc" => codestream.extend_from_slice(payload),
            // jxlp boxes prefix their codestream part with a 4-byte partial
            // index (high bit set on the last part); the index is not part
            // of the codestream.
            b"jxlp" => {
                if payload.len() < 4 {
                    anyhow::bail!("jxlp box payload shorter than its index at byte {at}");
                }
                codestream.extend_from_slice(&payload[4..]);
            }
            _ => {}
        }
        at += header_len + payload.len();
    }
    if !codestream.starts_with(&CODESTREAM_SIG) {
        anyhow::bail!("JXL container carried no codestream (jxlc/jxlp) boxes");
    }
    Ok(codestream)
}

/// Lossless bare-codestream encode of one 8-bit RGB strip (JPEG XL
/// compression 52546, DNG 1.7 layout). 8-bit encodes stay at codestream level
/// 5 (`bits <= 12` keeps `modular_16_bit_buffer_sufficient`), so libjxl emits
/// a bare codestream natively and [`bare_codestream`] passes it through
/// unchanged — the container unwrap is a no-op kept for defense against
/// future libjxl layout changes (see ADR-0025's `MustUseContainer` note).
#[cfg(feature = "jxl-encode")]
pub(crate) fn encode_codestream_rgb8(
    w: u32,
    h: u32,
    rgb8: &[u8],
    color: JxlColorSpec,
) -> anyhow::Result<Vec<u8>> {
    bare_codestream(encoder::encode_rgb8(w, h, rgb8, color, None)?)
}

// Feature-off stub: never called (the TIFF writer routing returns the
// actionable rebuild error before encode), kept for API parity so callers
// need no `cfg`.
#[cfg(not(feature = "jxl-encode"))]
#[allow(dead_code)]
pub(crate) fn encode_codestream_rgb8(
    w: u32,
    h: u32,
    rgb8: &[u8],
    color: JxlColorSpec,
) -> anyhow::Result<Vec<u8>> {
    let _ = (w, h, rgb8, color);
    Err(crate::export::formats::tiff_jxl::jxl_unavailable_error())
}

/// Lossless bare-codestream encode of one 16-bit RGB strip (JPEG XL
/// compression 52546, DNG 1.7 layout). Also used for half-float strips: the
/// f16 bit patterns are handed over as `u16` and preserved exactly by the
/// lossless integer path (`uses_original_profile`, no XYB).
#[cfg(feature = "jxl-encode")]
pub(crate) fn encode_codestream_rgb16(
    w: u32,
    h: u32,
    rgb16: &[u16],
    color: JxlColorSpec,
) -> anyhow::Result<Vec<u8>> {
    bare_codestream(encoder::encode_rgb16(w, h, rgb16, color, None)?)
}

// Feature-off stub: never called (the TIFF writer routing returns the
// actionable rebuild error before encode), kept for API parity so callers
// need no `cfg`.
#[cfg(not(feature = "jxl-encode"))]
#[allow(dead_code)]
pub(crate) fn encode_codestream_rgb16(
    w: u32,
    h: u32,
    rgb16: &[u16],
    color: JxlColorSpec,
) -> anyhow::Result<Vec<u8>> {
    let _ = (w, h, rgb16, color);
    Err(crate::export::formats::tiff_jxl::jxl_unavailable_error())
}

/// Lossless bare-codestream encode of one 16-bit grayscale strip (sRGB luma
/// color encoding, one color channel per the DNG 1.7 one-plane JXL rule).
#[cfg(feature = "jxl-encode")]
pub(crate) fn encode_codestream_gray16(w: u32, h: u32, gray16: &[u16]) -> anyhow::Result<Vec<u8>> {
    if (w as usize).saturating_mul(h as usize) != gray16.len() {
        anyhow::bail!("gray16 buffer length mismatch for {w}x{h}");
    }
    let mut enc = jpegxl_rs::encode::encoder_builder()
        .lossless(true)
        .uses_original_profile(true)
        .speed(jpegxl_rs::encode::EncoderSpeed::Squirrel)
        .color_encoding(jpegxl_rs::encode::ColorEncoding::SrgbLuma)
        .build()
        .map_err(encoder::fail)?;
    let bytes = enc
        .encode_frame(
            &jpegxl_rs::encode::EncoderFrame::new(gray16).num_channels(1),
            w,
            h,
        )
        .map_err(encoder::fail)?;
    bare_codestream(bytes)
}
// Feature-off stub: never called (see `encode_codestream_rgb16` above).
#[cfg(not(feature = "jxl-encode"))]
#[allow(dead_code)]
pub(crate) fn encode_codestream_gray16(w: u32, h: u32, gray16: &[u16]) -> anyhow::Result<Vec<u8>> {
    let _ = (w, h, gray16);
    Err(crate::export::formats::tiff_jxl::jxl_unavailable_error())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "jxl-encode"))]
    #[test]
    fn jxl_writers_error_actionably_without_feature() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        let path8 = dir.path().join("out.jxl");
        let err = write_rgb8_jxl(&path8, 1, 1, &[1, 2, 3]).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("jxl-encode"), "actionable message: {msg}");
        assert!(msg.contains("--features"), "actionable message: {msg}");
        assert!(!path8.exists(), "no file must be written");

        let path16 = dir.path().join("out16.jxl");
        let err = write_rgb16_jxl(&path16, 1, 1, &[1, 2, 3]).unwrap_err();
        assert!(err.to_string().contains("jxl-encode"));
        assert!(!path16.exists());
    }

    #[cfg(feature = "jxl-encode")]
    fn test_dir(name: &str) -> tempfile::TempDir {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        std::fs::create_dir_all(dir.path().join(name)).unwrap();
        dir
    }

    /// Lossless round-trip through the production JXL decode path
    /// (`load_image`, the `jxl-oxide` decoder): exact pixel equality.
    #[cfg(feature = "jxl-encode")]
    #[test]
    fn jxl_rgb8_roundtrips_through_decoder() {
        let dir = test_dir("jxl_rgb8");
        let path = dir.path().join("rgb8.jxl");
        let w = 7u32;
        let h = 5u32;
        let rgb: Vec<u8> = (0..(w * h * 3) as usize)
            .map(|i| (i * 37 % 256) as u8)
            .collect();
        write_rgb8_jxl(&path, w, h, &rgb).unwrap();

        let img = crate::input::load_image(&path).unwrap().to_rgb8();
        assert_eq!((img.width(), img.height()), (w, h));
        assert_eq!(img.into_raw(), rgb);
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn jxl_rgb16_roundtrips_through_decoder() {
        let dir = test_dir("jxl_rgb16");
        let path = dir.path().join("rgb16.jxl");
        let w = 5u32;
        let h = 3u32;
        let rgb16: Vec<u16> = (0..(w * h * 3) as usize)
            .map(|i| (i * 997 % 65536) as u16)
            .collect();
        write_rgb16_jxl(&path, w, h, &rgb16).unwrap();

        let img = crate::input::load_image(&path).unwrap();
        let decoded = match img {
            image::DynamicImage::ImageRgb16(img) => img.into_raw(),
            image::DynamicImage::ImageRgba16(img) => {
                let rgba = img.into_raw();
                rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect()
            }
            other => panic!("unexpected decode type for 16-bit jxl: {other:?}"),
        };
        assert_eq!(decoded, rgb16);
    }

    /// XMP switches the output to the container form; pixels must still
    /// decode losslessly and the `xml ` metadata box must be present.
    #[cfg(feature = "jxl-encode")]
    #[test]
    fn jxl_with_xmp_roundtrips_and_embeds_packet() {
        let dir = test_dir("jxl_xmp");
        let path = dir.path().join("xmp.jxl");
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255, 9, 99, 199];
        let xmp = crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata {
                heading_deg: Some(12.5),
                ..Default::default()
            },
            2,
            2,
            true,
        );
        write_rgb8_jxl_with_color_and_xmp(&path, 2, 2, &rgb, JxlColorSpec::Srgb, Some(&xmp))
            .unwrap();

        let img = crate::input::load_image(&path).unwrap().to_rgb8();
        assert_eq!(img.into_raw(), rgb);

        let bytes = std::fs::read(&path).unwrap();
        assert!(
            bytes.windows(4).any(|w| w == b"xml "),
            "JXL container must carry the xml metadata box"
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn jxl_encoding_is_deterministic() {
        let dir = test_dir("jxl_determinism");
        let w = 9u32;
        let h = 4u32;
        let rgb: Vec<u8> = (0..(w * h * 3) as usize)
            .map(|i| (i * 13 % 251) as u8)
            .collect();

        let a = dir.path().join("a.jxl");
        let b = dir.path().join("b.jxl");
        write_rgb8_jxl(&a, w, h, &rgb).unwrap();
        write_rgb8_jxl(&b, w, h, &rgb).unwrap();
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "same pixels must produce byte-identical JXL output"
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn jxl_color_spec_maps_output_profiles() {
        use crate::color::{OutputEncoding, OutputPrimaries};
        // BT.709 collapses to the built-in variants; everything else carries
        // the space's own white point and primaries.
        assert_eq!(
            JxlColorSpec::from_output(OutputPrimaries::Bt709, OutputEncoding::SRGB),
            JxlColorSpec::Srgb
        );
        assert_eq!(
            JxlColorSpec::from_output(OutputPrimaries::Bt709, OutputEncoding::Linear),
            JxlColorSpec::LinearSrgb
        );
        let p3 = JxlColorSpec::from_output(OutputPrimaries::DisplayP3, OutputEncoding::SRGB);
        match p3 {
            JxlColorSpec::Custom {
                white_point_xy,
                red_xy,
                blue_xy,
                srgb_transfer,
                ..
            } => {
                assert_eq!(white_point_xy, [0.3127, 0.3290]);
                assert_eq!(red_xy, [0.68, 0.32]);
                assert_eq!(blue_xy, [0.150, 0.060]);
                assert!(srgb_transfer);
            }
            other => panic!("expected Custom spec for Display P3, got {other:?}"),
        }
        let aces = JxlColorSpec::from_output(OutputPrimaries::Aces2065_1, OutputEncoding::Linear);
        match aces {
            JxlColorSpec::Custom {
                white_point_xy,
                srgb_transfer,
                ..
            } => {
                // ACES white (~D60), per the shared chromaticities table.
                assert_eq!(white_point_xy, [0.32168, 0.33767]);
                assert!(!srgb_transfer);
            }
            other => panic!("expected Custom spec for ACES2065-1, got {other:?}"),
        }
    }
}
