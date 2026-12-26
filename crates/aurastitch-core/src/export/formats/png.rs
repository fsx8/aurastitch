use image::ImageEncoder as _;

use crate::export::metadata::png_insert_xmp_itxt;

fn encode_rgba8_png_bytes(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<Vec<u8>> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(4) != rgba.len() {
        anyhow::bail!("rgba buffer length mismatch for {w}x{h}");
    }
    let mut out = Vec::new();
    {
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        enc.write_image(rgba, w, h, image::ExtendedColorType::Rgba8)?;
    }
    Ok(out)
}

pub fn write_rgba8_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<()> {
    write_rgba8_png_with_icc(path, w, h, rgba, None)
}

pub fn write_rgba8_png_with_icc(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba: &[u8],
    icc_profile: Option<(&str, &[u8])>,
) -> anyhow::Result<()> {
    write_rgba8_png_with_icc_and_xmp(path, w, h, rgba, icc_profile, None)
}

/// `write_rgba8_png_with_icc` plus an optional XMP packet, stored as an
/// uncompressed iTXt chunk with the standard `XML:com.adobe.xmp` keyword.
/// `None` keeps the output byte-identical.
pub fn write_rgba8_png_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba: &[u8],
    icc_profile: Option<(&str, &[u8])>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = encode_rgba8_png_bytes(w, h, rgba)?;
    let bytes = if let Some((name, icc)) = icc_profile {
        crate::export::color_profile::png_insert_iccp(&bytes, name, icc)?
    } else {
        bytes
    };
    let bytes = match xmp_packet {
        Some(xmp) => png_insert_xmp_itxt(&bytes, xmp)?,
        None => bytes,
    };
    std::fs::write(path, &bytes)?;
    Ok(())
}

pub fn write_gray8_png(path: &std::path::Path, w: u32, h: u32, gray: &[u8]) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize) != gray.len() {
        anyhow::bail!("gray buffer length mismatch for {w}x{h}");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    let enc = image::codecs::png::PngEncoder::new(&mut f);
    enc.write_image(gray, w, h, image::ExtendedColorType::L8)?;
    Ok(())
}

fn encode_rgba16_png_bytes(w: u32, h: u32, rgba16: &[u16]) -> anyhow::Result<Vec<u8>> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(4) != rgba16.len() {
        anyhow::bail!("rgba16 buffer length mismatch for {w}x{h}");
    }
    let mut out = Vec::new();
    {
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        enc.write_image(
            bytemuck::cast_slice(rgba16),
            w,
            h,
            image::ExtendedColorType::Rgba16,
        )?;
    }
    Ok(out)
}

fn encode_rgb16_png_bytes(w: u32, h: u32, rgb16: &[u16]) -> anyhow::Result<Vec<u8>> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb16.len() {
        anyhow::bail!("rgb16 buffer length mismatch for {w}x{h}");
    }
    let mut out = Vec::new();
    {
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        enc.write_image(
            bytemuck::cast_slice(rgb16),
            w,
            h,
            image::ExtendedColorType::Rgb16,
        )?;
    }
    Ok(out)
}

/// 16-bit RGB PNG (no alpha; matches the pipeline's rgb16 render).
pub fn write_rgb16_png(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
) -> anyhow::Result<()> {
    write_rgb16_png_with_icc_and_xmp(path, w, h, rgb16, None, None)
}

/// `write_rgb16_png` plus optional ICC profile and XMP packet.
pub fn write_rgb16_png_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    icc_profile: Option<(&str, &[u8])>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = encode_rgb16_png_bytes(w, h, rgb16)?;
    let bytes = if let Some((name, icc)) = icc_profile {
        crate::export::color_profile::png_insert_iccp(&bytes, name, icc)?
    } else {
        bytes
    };
    let bytes = match xmp_packet {
        Some(xmp) => png_insert_xmp_itxt(&bytes, xmp)?,
        None => bytes,
    };
    std::fs::write(path, &bytes)?;
    Ok(())
}

/// 16-bit RGBA PNG (the CLI `png16`
/// output format). Pixel values are written verbatim — callers choose their
/// own scaling (the 8-bit export path uses `v * 257`).
pub fn write_rgba16_png(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba16: &[u16],
) -> anyhow::Result<()> {
    write_rgba16_png_with_icc_and_xmp(path, w, h, rgba16, None, None)
}

/// `write_rgba16_png` plus optional ICC profile and XMP packet.
pub fn write_rgba16_png_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba16: &[u16],
    icc_profile: Option<(&str, &[u8])>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = encode_rgba16_png_bytes(w, h, rgba16)?;
    let bytes = if let Some((name, icc)) = icc_profile {
        crate::export::color_profile::png_insert_iccp(&bytes, name, icc)?
    } else {
        bytes
    };
    let bytes = match xmp_packet {
        Some(xmp) => png_insert_xmp_itxt(&bytes, xmp)?,
        None => bytes,
    };
    std::fs::write(path, &bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::metadata::png_extract_xmp_itxt;

    #[test]
    fn png_roundtrips_rgba8() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out.png");

        let w = 3;
        let h = 2;
        let rgba = vec![
            0u8, 1, 2, 255, 10, 11, 12, 255, 20, 21, 22, 255, 30, 31, 32, 255, 40, 41, 42, 255, 50,
            51, 52, 255,
        ];
        write_rgba8_png(&path, w, h, &rgba).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (w, h));
        assert_eq!(img.into_raw(), rgba);
    }

    #[test]
    fn png16_roundtrips_rgba16_values() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out16.png");

        let w = 3;
        let h = 2;
        let rgba16 = vec![
            0u16, 1, 2, 3, 1000, 2000, 3000, 4000, 65535, 0, 10, 11, 22, 33, 44, 55, 66, 77, 88,
            99, 111, 222, 244, 255,
        ];
        write_rgba16_png(&path, w, h, &rgba16).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba16();
        assert_eq!(img.dimensions(), (w, h));
        assert_eq!(img.into_raw(), rgba16);
    }

    #[test]
    fn png16_with_icc_and_xmp_roundtrips() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out16_meta.png");

        let rgba16 = vec![0u16, 65535, 0, 255, 65535, 0, 65535, 255];
        let icc = crate::color::build_output_icc_profile_bytes(
            crate::color::OutputPrimaries::Bt709,
            crate::color::OutputEncoding::SRGB,
        );
        let xmp = crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata {
                heading_deg: Some(12.5),
                ..Default::default()
            },
            2,
            1,
            true,
        );
        write_rgba16_png_with_icc_and_xmp(
            &path,
            2,
            1,
            &rgba16,
            Some(("AuraStitch", &icc)),
            Some(&xmp),
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let (_name, extracted_icc) = crate::export::color_profile::png_extract_iccp(&bytes)
            .unwrap()
            .unwrap();
        assert_eq!(extracted_icc, icc);
        let extracted_xmp = png_extract_xmp_itxt(&bytes).unwrap().unwrap();
        assert_eq!(extracted_xmp, xmp);
        let img = image::load_from_memory(&bytes).unwrap().to_rgba16();
        assert_eq!(img.into_raw(), rgba16);
    }

    #[test]
    fn png8_xmp_itxt_roundtrips_and_decode_survives() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out8_xmp.png");

        let rgba = vec![1u8, 2, 3, 255, 4, 5, 6, 255];
        let xmp = crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata::default(),
            2,
            1,
            false,
        );
        write_rgba8_png_with_icc_and_xmp(&path, 2, 1, &rgba, None, Some(&xmp)).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let extracted = png_extract_xmp_itxt(&bytes).unwrap().unwrap();
        assert_eq!(extracted, xmp);
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(img.into_raw(), rgba);
    }

    #[test]
    fn png_embeds_icc_profile_when_requested() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out_icc.png");

        let w = 1;
        let h = 1;
        let rgba = vec![1u8, 2, 3, 255];
        let icc = crate::color::build_output_icc_profile_bytes(
            crate::color::OutputPrimaries::Bt709,
            crate::color::OutputEncoding::SRGB,
        );
        write_rgba8_png_with_icc(&path, w, h, &rgba, Some(("AuraStitch", &icc))).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let (_name, extracted) = crate::export::color_profile::png_extract_iccp(&bytes)
            .unwrap()
            .unwrap();
        assert_eq!(extracted, icc);
    }
}
