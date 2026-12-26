use anyhow::Context as _;

/// Insert an ICC profile into a PNG byte stream via an iCCP chunk.
///
/// This post-processes encoded PNG bytes (from `image` crate) to avoid depending on a separate PNG encoder.
pub fn png_insert_iccp(
    png_bytes: &[u8],
    profile_name: &str,
    icc_profile: &[u8],
) -> anyhow::Result<Vec<u8>> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    anyhow::ensure!(
        png_bytes.len() >= 8 && &png_bytes[0..8] == SIG,
        "invalid PNG signature"
    );

    let name = profile_name.trim();
    anyhow::ensure!(!name.is_empty(), "profile_name must be non-empty");
    anyhow::ensure!(name.len() <= 79, "profile_name too long for iCCP");

    // Build iCCP data: profile name (null-terminated), compression method (0), zlib-compressed ICC bytes.
    let mut comp = Vec::new();
    {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        let mut enc = ZlibEncoder::new(&mut comp, Compression::default());
        std::io::Write::write_all(&mut enc, icc_profile)?;
        enc.finish()?;
    }

    let mut iccp_data = Vec::with_capacity(name.len() + 2 + comp.len());
    iccp_data.extend_from_slice(name.as_bytes());
    iccp_data.push(0);
    iccp_data.push(0); // compression method = 0 (zlib)
    iccp_data.extend_from_slice(&comp);

    fn u32be(x: u32) -> [u8; 4] {
        x.to_be_bytes()
    }
    fn read_u32be(buf: &[u8], at: usize) -> anyhow::Result<u32> {
        let b: [u8; 4] = buf
            .get(at..at + 4)
            .ok_or_else(|| anyhow::anyhow!("truncated PNG"))?
            .try_into()
            .unwrap();
        Ok(u32::from_be_bytes(b))
    }
    fn crc_chunk(typ: &[u8; 4], data: &[u8]) -> u32 {
        let mut h = crc32fast::Hasher::new();
        h.update(typ);
        h.update(data);
        h.finalize()
    }

    let mut out = Vec::with_capacity(png_bytes.len() + iccp_data.len() + 64);
    out.extend_from_slice(SIG);

    let mut inserted = false;
    let mut i = 8usize;
    while i + 12 <= png_bytes.len() {
        let len = read_u32be(png_bytes, i)? as usize;
        let typ: [u8; 4] = png_bytes
            .get(i + 4..i + 8)
            .ok_or_else(|| anyhow::anyhow!("truncated PNG"))?
            .try_into()
            .unwrap();
        let data_start = i + 8;
        let data_end = data_start + len;
        let crc_end = data_end + 4;
        anyhow::ensure!(crc_end <= png_bytes.len(), "truncated PNG chunk");

        let data = &png_bytes[data_start..data_end];

        // Drop any existing iCCP chunk for deterministic replacement.
        if &typ == b"iCCP" {
            i = crc_end;
            continue;
        }

        // Copy chunk through.
        out.extend_from_slice(&u32be(len as u32));
        out.extend_from_slice(&typ);
        out.extend_from_slice(data);
        // Preserve original CRC.
        out.extend_from_slice(&png_bytes[data_end..crc_end]);

        // Insert our iCCP chunk immediately after IHDR, as recommended.
        if !inserted && &typ == b"IHDR" {
            let iccp_type: [u8; 4] = *b"iCCP";
            out.extend_from_slice(&u32be(iccp_data.len() as u32));
            out.extend_from_slice(&iccp_type);
            out.extend_from_slice(&iccp_data);
            out.extend_from_slice(&u32be(crc_chunk(&iccp_type, &iccp_data)));
            inserted = true;
        }

        i = crc_end;

        if &typ == b"IEND" {
            break;
        }
    }

    anyhow::ensure!(inserted, "PNG missing IHDR chunk; cannot insert iCCP");
    Ok(out)
}

pub fn png_extract_iccp(png_bytes: &[u8]) -> anyhow::Result<Option<(String, Vec<u8>)>> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if png_bytes.len() < 8 || &png_bytes[0..8] != SIG {
        return Ok(None);
    }
    fn read_u32be(buf: &[u8], at: usize) -> anyhow::Result<u32> {
        let b: [u8; 4] = buf
            .get(at..at + 4)
            .ok_or_else(|| anyhow::anyhow!("truncated PNG"))?
            .try_into()
            .unwrap();
        Ok(u32::from_be_bytes(b))
    }
    let mut i = 8usize;
    while i + 12 <= png_bytes.len() {
        let len = read_u32be(png_bytes, i)? as usize;
        let typ: [u8; 4] = png_bytes
            .get(i + 4..i + 8)
            .ok_or_else(|| anyhow::anyhow!("truncated PNG"))?
            .try_into()
            .unwrap();
        let data_start = i + 8;
        let data_end = data_start + len;
        let crc_end = data_end + 4;
        anyhow::ensure!(crc_end <= png_bytes.len(), "truncated PNG chunk");
        let data = &png_bytes[data_start..data_end];

        if &typ == b"iCCP" {
            let nul = data
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| anyhow::anyhow!("invalid iCCP: missing name terminator"))?;
            let name = std::str::from_utf8(&data[..nul])
                .context("invalid iCCP profile name")?
                .to_string();
            anyhow::ensure!(data.len() >= nul + 2, "invalid iCCP: truncated header");
            anyhow::ensure!(data[nul + 1] == 0, "invalid iCCP: unsupported compression");
            let comp = &data[(nul + 2)..];
            let mut out = Vec::new();
            {
                use flate2::read::ZlibDecoder;
                let mut dec = ZlibDecoder::new(comp);
                std::io::Read::read_to_end(&mut dec, &mut out)?;
            }
            return Ok(Some((name, out)));
        }

        i = crc_end;
        if &typ == b"IEND" {
            break;
        }
    }
    Ok(None)
}

pub fn jpeg_insert_icc(jpeg_bytes: &[u8], icc_profile: &[u8]) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(jpeg_bytes.starts_with(&[0xFF, 0xD8]), "invalid JPEG");

    // Parse existing segments until SOS, removing any APP2 ICC segments.
    let mut out = Vec::with_capacity(jpeg_bytes.len() + icc_profile.len() + 1024);
    out.extend_from_slice(&jpeg_bytes[0..2]);

    let mut i = 2usize;
    let mut inserted = false;

    // Prepare ICC APP2 segments.
    const ICC_ID: &[u8] = b"ICC_PROFILE\0";
    let max_payload = 65533usize; // length includes the two length bytes; payload max = 65535-2
    let max_chunk = max_payload - (ICC_ID.len() + 2);
    let count = icc_profile.len().div_ceil(max_chunk);
    anyhow::ensure!(
        (1..=255).contains(&count),
        "ICC profile too large for JPEG embedding"
    );
    let mut icc_segments = Vec::new();
    for seq in 0..count {
        let start = seq * max_chunk;
        let end = (start + max_chunk).min(icc_profile.len());
        let chunk = &icc_profile[start..end];
        let mut payload = Vec::with_capacity(ICC_ID.len() + 2 + chunk.len());
        payload.extend_from_slice(ICC_ID);
        payload.push((seq + 1) as u8);
        payload.push(count as u8);
        payload.extend_from_slice(chunk);
        icc_segments.push(payload);
    }

    while i + 4 <= jpeg_bytes.len() {
        if jpeg_bytes[i] != 0xFF {
            anyhow::bail!("invalid JPEG marker at offset {i}");
        }
        // Skip fill bytes 0xFF.
        let mut j = i;
        while j < jpeg_bytes.len() && jpeg_bytes[j] == 0xFF {
            j += 1;
        }
        anyhow::ensure!(j < jpeg_bytes.len(), "truncated JPEG");
        let marker = jpeg_bytes[j];
        i = j + 1;

        // SOS: copy remainder and stop.
        if marker == 0xDA {
            if !inserted {
                for payload in &icc_segments {
                    out.extend_from_slice(&[0xFF, 0xE2]);
                    let len = (payload.len() + 2) as u16;
                    out.extend_from_slice(&len.to_be_bytes());
                    out.extend_from_slice(payload);
                }
            }
            out.extend_from_slice(&[0xFF, 0xDA]);
            out.extend_from_slice(&jpeg_bytes[i..]);
            return Ok(out);
        }

        // Markers without length.
        if marker == 0xD9
            || marker == 0xD0
            || marker == 0xD1
            || marker == 0xD2
            || marker == 0xD3
            || marker == 0xD4
            || marker == 0xD5
            || marker == 0xD6
            || marker == 0xD7
            || marker == 0x01
        {
            out.extend_from_slice(&[0xFF, marker]);
            continue;
        }

        anyhow::ensure!(i + 2 <= jpeg_bytes.len(), "truncated JPEG segment length");
        let seg_len = u16::from_be_bytes([jpeg_bytes[i], jpeg_bytes[i + 1]]) as usize;
        anyhow::ensure!(seg_len >= 2, "invalid JPEG segment length");
        let seg_start = i + 2;
        let seg_end = seg_start + (seg_len - 2);
        anyhow::ensure!(seg_end <= jpeg_bytes.len(), "truncated JPEG segment");
        let payload = &jpeg_bytes[seg_start..seg_end];
        i = seg_end;

        let is_app2 = marker == 0xE2;
        let is_icc_app2 = is_app2 && payload.starts_with(ICC_ID);
        if is_icc_app2 {
            // Drop existing ICC.
            continue;
        }

        // Insert ICC segments after APP0/APP1 (JFIF/EXIF) for compatibility.
        if !inserted && marker != 0xE0 && marker != 0xE1 {
            for p in &icc_segments {
                out.extend_from_slice(&[0xFF, 0xE2]);
                let len = (p.len() + 2) as u16;
                out.extend_from_slice(&len.to_be_bytes());
                out.extend_from_slice(p);
            }
            inserted = true;
        }

        out.extend_from_slice(&[0xFF, marker]);
        out.extend_from_slice(&(seg_len as u16).to_be_bytes());
        out.extend_from_slice(payload);
    }

    anyhow::bail!("truncated JPEG (missing SOS)")
}

pub fn jpeg_extract_icc(jpeg_bytes: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
    if !jpeg_bytes.starts_with(&[0xFF, 0xD8]) {
        return Ok(None);
    }
    const ICC_ID: &[u8] = b"ICC_PROFILE\0";

    let mut parts: Vec<(u8, u8, Vec<u8>)> = Vec::new();
    let mut i = 2usize;
    while i + 4 <= jpeg_bytes.len() {
        if jpeg_bytes[i] != 0xFF {
            break;
        }
        let mut j = i;
        while j < jpeg_bytes.len() && jpeg_bytes[j] == 0xFF {
            j += 1;
        }
        if j >= jpeg_bytes.len() {
            break;
        }
        let marker = jpeg_bytes[j];
        i = j + 1;
        if marker == 0xDA {
            break;
        }
        if marker == 0xD9 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > jpeg_bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([jpeg_bytes[i], jpeg_bytes[i + 1]]) as usize;
        if seg_len < 2 {
            break;
        }
        let seg_start = i + 2;
        let seg_end = seg_start + (seg_len - 2);
        if seg_end > jpeg_bytes.len() {
            break;
        }
        let payload = &jpeg_bytes[seg_start..seg_end];
        i = seg_end;
        if marker == 0xE2 && payload.starts_with(ICC_ID) && payload.len() >= ICC_ID.len() + 2 {
            let seq = payload[ICC_ID.len()];
            let cnt = payload[ICC_ID.len() + 1];
            parts.push((seq, cnt, payload[(ICC_ID.len() + 2)..].to_vec()));
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let expected_cnt = parts[0].1;
    if expected_cnt == 0 {
        return Ok(None);
    }
    // Keep only segments matching the same count.
    parts.retain(|p| p.1 == expected_cnt);
    parts.sort_by_key(|p| p.0);
    if parts.len() != expected_cnt as usize {
        anyhow::bail!(
            "incomplete ICC_PROFILE segments: got {} expected {}",
            parts.len(),
            expected_cnt
        );
    }
    let mut out = Vec::new();
    for (idx, (seq, _cnt, bytes)) in parts.iter().enumerate() {
        anyhow::ensure!(
            *seq as usize == idx + 1,
            "missing ICC_PROFILE segment {}",
            idx + 1
        );
        out.extend_from_slice(bytes);
    }
    Ok(Some(out))
}

pub fn tiff_extract_icc(path: &std::path::Path) -> anyhow::Result<Option<Vec<u8>>> {
    let f = std::fs::File::open(path).with_context(|| format!("open TIFF {}", path.display()))?;
    let mut dec = tiff::decoder::Decoder::new(f)?;
    // ICCProfile tag is 34675.
    let tag = tiff::tags::Tag::Unknown(34675);
    match dec.get_tag_u8_vec(tag) {
        Ok(v) => Ok(Some(v)),
        Err(tiff::TiffError::FormatError(_)) => Ok(None),
        Err(tiff::TiffError::IoError(_)) => Ok(None),
        Err(_) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{build_output_icc_profile_bytes, OutputEncoding, OutputPrimaries};

    #[test]
    fn png_iccp_roundtrips() {
        let w = 1u32;
        let h = 1u32;
        let rgba = vec![10u8, 20, 30, 255];

        let mut bytes = Vec::new();
        {
            use image::ImageEncoder as _;
            let enc = image::codecs::png::PngEncoder::new(&mut bytes);
            enc.write_image(&rgba, w, h, image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        let icc = build_output_icc_profile_bytes(OutputPrimaries::Bt709, OutputEncoding::SRGB);
        let with = png_insert_iccp(&bytes, "AuraStitch", &icc).unwrap();
        let (_name, extracted) = png_extract_iccp(&with).unwrap().unwrap();
        assert_eq!(extracted, icc);
    }

    #[test]
    fn jpeg_icc_roundtrips() {
        let w = 2u32;
        let h = 1u32;
        let rgb = vec![255u8, 0, 0, 0, 255, 0];
        let mut jpeg = Vec::new();
        {
            use image::ImageEncoder as _;
            let mut cur = std::io::Cursor::new(&mut jpeg);
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cur, 90);
            enc.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        let icc = build_output_icc_profile_bytes(OutputPrimaries::DisplayP3, OutputEncoding::SRGB);
        let with = jpeg_insert_icc(&jpeg, &icc).unwrap();
        let extracted = jpeg_extract_icc(&with).unwrap().unwrap();
        assert_eq!(extracted, icc);
    }
}
