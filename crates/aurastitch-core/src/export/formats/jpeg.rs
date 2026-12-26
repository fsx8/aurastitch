use image::ImageEncoder as _;

use crate::export::options::{JpegChroma, JpegOptions};

fn encode_rgb8_jpeg_bytes(
    w: u32,
    h: u32,
    rgb: &[u8],
    opts: JpegOptions,
) -> anyhow::Result<Vec<u8>> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb.len() {
        anyhow::bail!("rgb buffer length mismatch for {w}x{h}");
    }
    let mut out = Vec::new();
    let sampling = match opts.chroma {
        JpegChroma::Yuv444 => {
            // Full-resolution chroma keeps the historical encoder (byte-stable
            // output for every existing caller).
            let mut cur = std::io::Cursor::new(&mut out);
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cur, opts.quality);
            enc.write_image(rgb, w, h, image::ExtendedColorType::Rgb8)?;
            return Ok(out);
        }
        JpegChroma::Yuv422 => jpeg_encoder::SamplingFactor::R_4_2_2,
        JpegChroma::Yuv420 => jpeg_encoder::SamplingFactor::R_4_2_0,
    };
    let (Ok(w16), Ok(h16)) = (u16::try_from(w), u16::try_from(h)) else {
        anyhow::bail!("JPEG is limited to 65535 px per side (got {w}x{h})");
    };
    let mut enc = jpeg_encoder::Encoder::new(&mut out, opts.quality.clamp(1, 100));
    enc.set_sampling_factor(sampling);
    enc.encode(rgb, w16, h16, jpeg_encoder::ColorType::Rgb)?;
    Ok(out)
}

pub fn write_rgb8_jpeg(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb: &[u8],
    opts: JpegOptions,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = encode_rgb8_jpeg_bytes(w, h, rgb, opts)?;
    std::fs::write(path, &bytes)?;
    Ok(())
}

pub fn write_rgb8_jpeg_with_icc(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb: &[u8],
    opts: JpegOptions,
    icc_profile: &[u8],
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = encode_rgb8_jpeg_bytes(w, h, rgb, opts)?;
    let with = crate::export::color_profile::jpeg_insert_icc(&bytes, icc_profile)?;
    std::fs::write(path, &with)?;
    Ok(())
}

pub fn write_rgb8_jpeg_with_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb: &[u8],
    opts: JpegOptions,
    xmp_packet: &str,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = encode_rgb8_jpeg_bytes(w, h, rgb, opts)?;
    // Packets over the APP1 payload cap are dropped, not a hard error — but the
    // drop is loud, so users can tell why the GPano tags are missing.
    let with = if xmp_packet.len() > crate::export::metadata::JPEG_XMP_APP1_MAX_PACKET_BYTES {
        tracing::warn!(
            "XMP packet of {} bytes exceeds the JPEG APP1 cap of {} bytes; \
             writing the JPEG without XMP",
            xmp_packet.len(),
            crate::export::metadata::JPEG_XMP_APP1_MAX_PACKET_BYTES
        );
        bytes
    } else {
        crate::export::metadata::jpeg_insert_xmp_app1(&bytes, xmp_packet)?
    };
    std::fs::write(path, &with)?;
    Ok(())
}

pub fn write_rgb8_jpeg_with_xmp_and_icc(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb: &[u8],
    opts: JpegOptions,
    xmp_packet: &str,
    icc_profile: &[u8],
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = encode_rgb8_jpeg_bytes(w, h, rgb, opts)?;
    // Same APP1-cap skip as write_rgb8_jpeg_with_xmp (loud, see there); ICC
    // still embeds.
    let with_xmp = if xmp_packet.len() > crate::export::metadata::JPEG_XMP_APP1_MAX_PACKET_BYTES {
        tracing::warn!(
            "XMP packet of {} bytes exceeds the JPEG APP1 cap of {} bytes; \
             writing the JPEG without XMP",
            xmp_packet.len(),
            crate::export::metadata::JPEG_XMP_APP1_MAX_PACKET_BYTES
        );
        bytes
    } else {
        crate::export::metadata::jpeg_insert_xmp_app1(&bytes, xmp_packet)?
    };
    let with_both = crate::export::color_profile::jpeg_insert_icc(&with_xmp, icc_profile)?;
    std::fs::write(path, &with_both)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::metadata::{jpeg_extract_xmp_packets, jpeg_insert_xmp_app1};

    #[test]
    fn jpeg_writes_and_decodes() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out.jpg");

        let w = 2;
        let h = 2;
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        write_rgb8_jpeg(
            &path,
            w,
            h,
            &rgb,
            JpegOptions {
                quality: 90,
                ..Default::default()
            },
        )
        .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (w, h));
    }

    #[test]
    fn jpeg_xmp_writer_embeds_app1() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_xmp.jpg");

        let w = 2;
        let h = 2;
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        let xmp = crate::export::metadata::build_xmp_packet(&Default::default(), w, h, false);
        write_rgb8_jpeg_with_xmp(
            &path,
            w,
            h,
            &rgb,
            JpegOptions {
                quality: 90,
                ..Default::default()
            },
            &xmp,
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let packets = jpeg_extract_xmp_packets(&bytes);
        assert_eq!(packets.len(), 1);
    }

    /// Oversized XMP packets are skipped ("XMP data not saved to
    /// jpeg file"): the write succeeds and the JPEG carries no XMP segment.
    #[test]
    fn jpeg_xmp_writer_skips_packets_over_the_app1_cap() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_xmp_oversized.jpg");

        let w = 2;
        let h = 2;
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        let oversized = " ".repeat(crate::export::metadata::JPEG_XMP_APP1_MAX_PACKET_BYTES + 1);
        write_rgb8_jpeg_with_xmp(
            &path,
            w,
            h,
            &rgb,
            JpegOptions {
                quality: 90,
                ..Default::default()
            },
            &oversized,
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert!(jpeg_extract_xmp_packets(&bytes).is_empty());
        let img = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (w, h));
    }

    /// Reads the per-component (h, v) sampling factors from the SOF0 marker.
    fn sof_sampling(bytes: &[u8]) -> Vec<(u8, u8)> {
        let mut i = 2;
        while i + 4 < bytes.len() {
            let marker = bytes[i + 1];
            let len = usize::from(u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]));
            if (0xC0..=0xC2).contains(&marker) {
                let n = usize::from(bytes[i + 9]);
                return (0..n)
                    .map(|c| {
                        let f = bytes[i + 11 + c * 3];
                        (f >> 4, f & 0x0f)
                    })
                    .collect();
            }
            i += 2 + len;
        }
        Vec::new()
    }

    #[test]
    fn chroma_option_sets_the_sampling_factors() {
        let (w, h) = (64u32, 48u32);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 251) as u8).collect();
        let encode = |chroma| {
            encode_rgb8_jpeg_bytes(
                w,
                h,
                &rgb,
                JpegOptions {
                    quality: 90,
                    chroma,
                },
            )
            .unwrap()
        };
        let full = encode(JpegChroma::Yuv444);
        let half = encode(JpegChroma::Yuv422);
        let quarter = encode(JpegChroma::Yuv420);
        assert_eq!(sof_sampling(&full), vec![(1, 1), (1, 1), (1, 1)]);
        assert_eq!(sof_sampling(&half), vec![(2, 1), (1, 1), (1, 1)]);
        assert_eq!(sof_sampling(&quarter), vec![(2, 2), (1, 1), (1, 1)]);
        for bytes in [&half, &quarter] {
            let img = image::load_from_memory(bytes).unwrap().to_rgb8();
            assert_eq!(img.dimensions(), (w, h));
        }
        assert_eq!(JpegChroma::parse("4:2:0"), Some(JpegChroma::Yuv420));
        assert_eq!(JpegChroma::parse("422"), Some(JpegChroma::Yuv422));
        assert_eq!(JpegChroma::parse("411"), None);
    }

    #[test]
    fn jpeg_xmp_insert_is_idempotent_for_decoding() {
        let w = 2;
        let h = 2;
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        let bytes = encode_rgb8_jpeg_bytes(
            w,
            h,
            &rgb,
            JpegOptions {
                quality: 90,
                ..Default::default()
            },
        )
        .unwrap();
        let xmp = crate::export::metadata::build_xmp_packet(&Default::default(), w, h, false);
        let with = jpeg_insert_xmp_app1(&bytes, &xmp).unwrap();
        let img = image::load_from_memory(&with).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (w, h));
    }

    #[test]
    fn jpeg_icc_writer_embeds_app2_segments() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_icc.jpg");

        let w = 2;
        let h = 1;
        let rgb = vec![255u8, 0, 0, 0, 255, 0];
        let icc = crate::color::build_output_icc_profile_bytes(
            crate::color::OutputPrimaries::DisplayP3,
            crate::color::OutputEncoding::SRGB,
        );
        write_rgb8_jpeg_with_icc(
            &path,
            w,
            h,
            &rgb,
            JpegOptions {
                quality: 90,
                ..Default::default()
            },
            &icc,
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let extracted = crate::export::color_profile::jpeg_extract_icc(&bytes)
            .unwrap()
            .unwrap();
        assert_eq!(extracted, icc);
    }
}
