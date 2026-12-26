//! PTGui mask bitmaps for project write-back.
//!
//! PTGui stores a source mask as an `image/png` asset (top-level `assets`
//! array: `id`, `contenttype`, `size`, `encodedsize`, `data` in that order,
//! `id` = MD5 hex of the PNG bytes, `data` = base64) referenced from the image
//! group's `maskbitmap` by that MD5. The PNG is 2-bit indexed with a
//! three-entry palette {black, red, green}: red excludes, green prefers. Our
//! masks use the same red/green convention.

use std::io::Write as _;

/// Mask class per pixel: 0 neutral, 1 exclude (red), 2 prefer (green).
pub fn classify_rgb(r: u8, g: u8) -> u8 {
    match (r >= 128, g >= 128) {
        (true, false) => 1,
        (false, true) => 2,
        _ => 0,
    }
}

/// The PTGui mask PNG for `classes` (`w * h` values in 0..=2), or `None`
/// when the mask is clear (PTGui writes `null` then).
pub fn mask_png(w: u32, h: u32, classes: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
    anyhow::ensure!(
        classes.len() == w as usize * h as usize,
        "mask class buffer length mismatch"
    );
    if classes.iter().all(|&c| c == 0) {
        return Ok(None);
    }
    let row_bytes = (w as usize).div_ceil(4);
    let mut raw = Vec::with_capacity((row_bytes + 1) * h as usize);
    for row in classes.chunks(w as usize) {
        raw.push(0); // filter: none
        for quad in row.chunks(4) {
            let mut byte = 0u8;
            for (k, &c) in quad.iter().enumerate() {
                byte |= (c.min(2) & 3) << (6 - 2 * k);
            }
            raw.push(byte);
        }
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&raw)?;
    let idat = z.finish()?;
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([2, 3, 0, 0, 0]); // bit depth 2, indexed colour
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [
        (b"IHDR", ihdr.as_slice()),
        (b"PLTE", &[0, 0, 0, 255, 0, 0, 0, 255, 0][..]),
        (b"IDAT", idat.as_slice()),
        (b"IEND", &[][..]),
    ] {
        png.extend((data.len() as u32).to_be_bytes());
        png.extend(kind);
        png.extend(data);
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        png.extend(crc.sum().to_be_bytes());
    }
    Ok(Some(png))
}

/// One PTGui asset (`assets` array entry).
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiAsset {
    /// MD5 hex of `bytes`: the value a `maskbitmap` refers to.
    pub id: String,
    pub contenttype: String,
    pub bytes: Vec<u8>,
}

impl PtGuiAsset {
    pub fn new(contenttype: &str, bytes: Vec<u8>) -> Self {
        Self {
            id: md5_hex(&bytes),
            contenttype: contenttype.to_string(),
            bytes,
        }
    }

    /// The entry as JSON with PTGui's key order (`id`, `contenttype`,
    /// `size`, `encodedsize`, `data`; its reader requires `encodedsize`
    /// before `data`). Written by hand: `serde_json` maps sort their keys.
    pub fn to_json_text(&self) -> String {
        let data = base64(&self.bytes);
        format!(
            "{{\"id\": {}, \"contenttype\": {}, \"size\": {}, \"encodedsize\": {}, \"data\": {}}}",
            serde_json::Value::from(self.id.as_str()),
            serde_json::Value::from(self.contenttype.as_str()),
            self.bytes.len(),
            data.len(),
            serde_json::Value::from(data),
        )
    }
}

/// Appends `"assets": [...]` as the document's last key (after `project`,
/// where PTGui writes it) to a serialized JSON object.
pub fn append_assets(document: &str, assets: &[PtGuiAsset]) -> anyhow::Result<String> {
    if assets.is_empty() {
        return Ok(document.to_string());
    }
    let body = document.trim_end();
    let body = body
        .strip_suffix('}')
        .ok_or_else(|| anyhow::anyhow!("document is not a JSON object"))?
        .trim_end();
    let entries: Vec<String> = assets
        .iter()
        .map(|a| format!("    {}", a.to_json_text()))
        .collect();
    Ok(format!(
        "{body},\n  \"assets\": [\n{}\n  ]\n}}\n",
        entries.join(",\n")
    ))
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// MD5 (RFC 1321) as lowercase hex: PTGui's asset identifier.
pub fn md5_hex(bytes: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32)
        .collect();
    let mut msg = bytes.to_vec();
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend(bit_len.to_le_bytes());
    let mut st = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for block in msg.chunks(64) {
        let m: Vec<u32> = block
            .chunks(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let [mut a, mut b, mut c, mut d] = st;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        for (s, v) in st.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
    st.iter()
        .flat_map(|w| w.to_le_bytes())
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_and_base64_match_the_rfc_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"
            ),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
        for (input, want) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input), want);
        }
    }

    #[test]
    fn mask_png_decodes_to_the_three_classes() {
        let (w, h) = (7u32, 3u32);
        let classes: Vec<u8> = (0..w * h).map(|i| (i % 3) as u8).collect();
        let png = mask_png(w, h, &classes).unwrap().unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        for (i, p) in img.pixels().enumerate() {
            let want = match classes[i] {
                1 => [255, 0, 0],
                2 => [0, 255, 0],
                _ => [0, 0, 0],
            };
            assert_eq!(p.0, want, "pixel {i}");
        }
        assert_eq!(png[24], 2, "bit depth 2");
        assert_eq!(png[25], 3, "indexed colour");
        assert!(mask_png(2, 2, &[0; 4]).unwrap().is_none(), "clear mask");
    }
}
