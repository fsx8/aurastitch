use exr::prelude::*;

use crate::export::options::{ExrCompression, ExrOptions};

fn exr_encoding_for_options(opts: ExrOptions) -> Encoding {
    match opts.compression {
        ExrCompression::None => Encoding::UNCOMPRESSED,
        ExrCompression::Rle => Encoding::FAST_LOSSLESS,
        ExrCompression::Zip => Encoding::SMALL_LOSSLESS,
        ExrCompression::Piz => Encoding::SMALL_FAST_LOSSLESS,
        ExrCompression::Dwaa => Encoding {
            compression: Compression::DWAA(Some(45.0)),
            blocks: Blocks::ScanLines,
            line_order: LineOrder::Increasing,
        },
        ExrCompression::Htj2k256 => Encoding {
            compression: Compression::HTJ2K256,
            blocks: Blocks::ScanLines,
            line_order: LineOrder::Increasing,
        },
    }
}

fn temp_output_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut tmp = path.to_path_buf();
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!("{ext}.tmp"))
        .unwrap_or_else(|| "tmp".to_string());
    tmp.set_extension(ext);
    tmp
}

pub fn validate_exr_header(
    path: &std::path::Path,
    expected_w: u32,
    expected_h: u32,
) -> anyhow::Result<MetaData> {
    let meta = MetaData::read_from_file(path, true)?;
    anyhow::ensure!(meta.headers.len() == 1, "expected a single EXR header");
    let header = &meta.headers[0];
    anyhow::ensure!(
        header.layer_size == Vec2(expected_w as usize, expected_h as usize),
        "EXR header size mismatch: got {}x{} expected {}x{}",
        header.layer_size.width(),
        header.layer_size.height(),
        expected_w,
        expected_h
    );
    Ok(meta)
}

pub fn write_rgb32f_exr(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: ExrOptions,
) -> anyhow::Result<()> {
    write_rgb32f_exr_with_primaries(
        path,
        w,
        h,
        rgb32f,
        opts,
        crate::color::OutputPrimaries::Bt709,
    )
}

pub fn write_rgb32f_exr_with_primaries(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: ExrOptions,
    primaries: crate::color::OutputPrimaries,
) -> anyhow::Result<()> {
    write_rgb32f_exr_with_primaries_and_xmp(path, w, h, rgb32f, opts, primaries, None)
}

/// `write_rgb32f_exr_with_primaries` plus an optional XMP packet, stored as a
/// custom `xmp` text attribute in the EXR header (OpenEXR headers carry
/// arbitrary string attributes; no standard XMP name exists). `None` keeps
/// the output byte-identical.
pub fn write_rgb32f_exr_with_primaries_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb32f: &[f32],
    opts: ExrOptions,
    primaries: crate::color::OutputPrimaries,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb32f.len() {
        anyhow::bail!("rgb32f buffer length mismatch for {w}x{h}");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp_path = temp_output_path(path);
    if tmp_path.exists() {
        let _ = std::fs::remove_file(&tmp_path);
    }

    // Write an EXR with scene-linear pixels and explicit chromaticities metadata.
    // The internal working space for AuraStitch is currently linear sRGB / BT.709 primaries.
    let size = Vec2(w as usize, h as usize);
    let mut layer_attributes = LayerAttributes::named("aurastitch rgb");
    layer_attributes.software_name = Some(Text::from("AuraStitch"));
    layer_attributes.comments = Some(Text::from(
        "scene-linear RGB (linear-srgb); view transforms are not baked into HDR exports",
    ));

    // Provide a deterministic, standards-based colorspace hint via chromaticities.
    let c = crate::color::chromaticities_d65(primaries);
    let chroma = exr::meta::attribute::Chromaticities {
        red: Vec2(c.red.0 as f32, c.red.1 as f32),
        green: Vec2(c.green.0 as f32, c.green.1 as f32),
        blue: Vec2(c.blue.0 as f32, c.blue.1 as f32),
        white: Vec2(c.white.0 as f32, c.white.1 as f32),
    };

    let layer = Layer::new(
        size,
        layer_attributes,
        exr_encoding_for_options(opts),
        SpecificChannels::rgb(|pos: Vec2<usize>| {
            let x = pos.x();
            let y = pos.y();
            let p = y * (w as usize) + x;
            let i = p * 3;
            (rgb32f[i], rgb32f[i + 1], rgb32f[i + 2])
        }),
    );
    let mut image = Image::from_layer(layer);
    image.attributes.chromaticities = Some(chroma);
    if let Some(xmp) = xmp_packet {
        // EXR text attributes are byte strings; the XMP packet is UTF-8 XML
        // without NUL bytes, so it passes through unchanged.
        image.attributes.other.insert(
            Text::new_or_panic("xmp"),
            AttributeValue::Text(Text::from_bytes_unchecked(xmp.as_bytes().to_vec().into())),
        );
    }
    image.write().to_file(&tmp_path)?;
    validate_exr_header(&tmp_path, w, h)?;
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;
    use image::GenericImageView as _;

    #[test]
    fn exr_roundtrips_dimensions_and_hdr_values() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out.exr");

        let w = 4;
        let h = 3;
        let mut rgb32f = vec![0.0f32; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                rgb32f[p * 3] = 1.5 + (x as f32) * 0.01;
                rgb32f[p * 3 + 1] = 2.0 + (y as f32) * 0.01;
                rgb32f[p * 3 + 2] = 3.0;
            }
        }

        write_rgb32f_exr(&path, w, h, &rgb32f, ExrOptions::default()).unwrap();

        // Verify embedded chromaticities metadata.
        let meta = MetaData::read_from_file(&path, true).unwrap();
        assert_eq!(meta.headers.len(), 1);
        let chroma = meta.headers[0]
            .shared_attributes
            .chromaticities
            .expect("expected chromaticities");
        assert_relative_eq!(chroma.red.x(), 0.64, epsilon = 1e-6);
        assert_relative_eq!(chroma.red.y(), 0.33, epsilon = 1e-6);
        assert_relative_eq!(chroma.white.x(), 0.3127, epsilon = 1e-4);
        assert_relative_eq!(chroma.white.y(), 0.3290, epsilon = 1e-4);

        let loaded = image::open(&path).unwrap();
        assert_eq!(loaded.dimensions(), (w, h));
        let loaded = loaded.to_rgb32f();
        let p00 = loaded.get_pixel(0, 0).0;
        assert!(p00[0] > 1.4);
        assert!(p00[1] > 1.9);
        assert!(p00[2] > 2.9);
    }

    #[test]
    fn exr_writer_embeds_xmp_header_attribute() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("xmp.exr");

        let xmp = crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata {
                heading_deg: Some(15.0),
                ..Default::default()
            },
            2,
            1,
            true,
        );
        write_rgb32f_exr_with_primaries_and_xmp(
            &path,
            2,
            1,
            &[0.5f32, 1.0, 1.5, 2.0, 2.5, 3.0],
            ExrOptions::default(),
            crate::color::OutputPrimaries::Bt709,
            Some(&xmp),
        )
        .unwrap();

        let meta = MetaData::read_from_file(&path, true).unwrap();
        let header = &meta.headers[0];
        // The writer stores image-level custom attributes in the header's own
        // (layer) attribute section; check both sections for robustness
        // against third-party writers.
        let embedded = header
            .own_attributes
            .other
            .get(&Text::new_or_panic("xmp"))
            .or_else(|| {
                header
                    .shared_attributes
                    .other
                    .get(&Text::new_or_panic("xmp"))
            })
            .expect("expected xmp header attribute");
        match embedded {
            AttributeValue::Text(text) => {
                assert_eq!(String::from_utf8_lossy(text.as_slice()), xmp);
            }
            other => panic!("unexpected exr attribute value: {other:?}"),
        }
        let loaded = image::open(&path).unwrap();
        assert_eq!(loaded.dimensions(), (2, 1));
    }

    #[test]
    fn exr_writer_without_xmp_omits_header_attribute() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("no_xmp.exr");

        write_rgb32f_exr(&path, 1, 1, &[0.5f32, 1.0, 1.5], ExrOptions::default()).unwrap();
        let meta = MetaData::read_from_file(&path, true).unwrap();
        let xmp_key = Text::new_or_panic("xmp");
        assert!(
            !meta.headers[0].own_attributes.other.contains_key(&xmp_key)
                && !meta.headers[0]
                    .shared_attributes
                    .other
                    .contains_key(&xmp_key)
        );
    }

    #[test]
    fn exr_writer_honors_selected_compression() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("compressed.exr");

        let rgb32f = vec![0.25f32, 1.0, 4.0, 0.5, 2.0, 8.0];
        write_rgb32f_exr(
            &path,
            2,
            1,
            &rgb32f,
            ExrOptions {
                compression: ExrCompression::Piz,
            },
        )
        .unwrap();

        let meta = validate_exr_header(&path, 2, 1).unwrap();
        assert_eq!(meta.headers[0].compression, Compression::PIZ);
    }

    #[test]
    fn exr_writer_embeds_selected_primaries() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("p3.exr");

        let rgb32f = vec![0.25f32, 0.5, 1.0];
        write_rgb32f_exr_with_primaries(
            &path,
            1,
            1,
            &rgb32f,
            ExrOptions::default(),
            crate::color::OutputPrimaries::DisplayP3,
        )
        .unwrap();

        let meta = MetaData::read_from_file(&path, true).unwrap();
        let chroma = meta.headers[0]
            .shared_attributes
            .chromaticities
            .expect("expected chromaticities");
        assert_relative_eq!(chroma.red.x(), 0.68, epsilon = 1e-6);
        assert_relative_eq!(chroma.red.y(), 0.32, epsilon = 1e-6);
    }

    #[test]
    fn exr_writer_embeds_aces_chromaticities() {
        // AP1 (ACEScg, Academy S-2014-004) and AP0 (ACES2065-1, Academy
        // S-2013-001) round-trip their published chromaticities and the ACES
        // white point through the EXR header.
        let cases = [
            (
                crate::color::OutputPrimaries::AcesCg,
                (0.713, 0.293),
                (0.165, 0.830),
                (0.128, 0.044),
            ),
            (
                crate::color::OutputPrimaries::Aces2065_1,
                (0.7347, 0.2653),
                (0.0, 1.0),
                (0.0001, -0.0770),
            ),
        ];
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        let rgb32f = vec![0.25f32, 0.5, 1.0];
        for (idx, (primaries, red, green, blue)) in cases.iter().enumerate() {
            let path = dir.path().join(format!("aces_{idx}.exr"));
            write_rgb32f_exr_with_primaries(
                &path,
                1,
                1,
                &rgb32f,
                ExrOptions::default(),
                *primaries,
            )
            .unwrap();

            let meta = MetaData::read_from_file(&path, true).unwrap();
            let chroma = meta.headers[0]
                .shared_attributes
                .chromaticities
                .expect("expected chromaticities");
            assert_relative_eq!(chroma.red.x(), red.0, epsilon = 1e-6);
            assert_relative_eq!(chroma.red.y(), red.1, epsilon = 1e-6);
            assert_relative_eq!(chroma.green.x(), green.0, epsilon = 1e-6);
            assert_relative_eq!(chroma.green.y(), green.1, epsilon = 1e-6);
            assert_relative_eq!(chroma.blue.x(), blue.0, epsilon = 1e-6);
            assert_relative_eq!(chroma.blue.y(), blue.1, epsilon = 1e-6);
            // ACES white (~D60) — distinct from the D65 white of the LDR spaces.
            assert_relative_eq!(chroma.white.x(), 0.32168, epsilon = 1e-6);
            assert_relative_eq!(chroma.white.y(), 0.33767, epsilon = 1e-6);
        }
    }
}
