use anyhow::Context as _;
use std::collections::BTreeMap;
use std::path::Path;

use crate::input_guard::slice_at;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpsMetadata {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub alt_m: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutputMetadata {
    pub gps: Option<GpsMetadata>,
    pub heading_deg: Option<f64>,
    pub pitch_deg: Option<f64>,
    pub roll_deg: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddedMetadataFormat {
    Jpeg,
    Tiff,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpanoMetadata {
    pub projection_type: Option<String>,
    pub use_panorama_viewer: Option<bool>,
    pub full_width_pixels: Option<u32>,
    pub full_height_pixels: Option<u32>,
    pub cropped_area_image_width_pixels: Option<u32>,
    pub cropped_area_image_height_pixels: Option<u32>,
    pub cropped_area_left_pixels: Option<u32>,
    pub cropped_area_top_pixels: Option<u32>,
    pub stitching_software: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmbeddedMetadata {
    pub format: Option<EmbeddedMetadataFormat>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub metadata: OutputMetadata,
    pub gpano: GpanoMetadata,
}

impl EmbeddedMetadata {
    pub fn photosphere_equirect(&self) -> bool {
        matches!(
            self.gpano.projection_type.as_deref(),
            Some(v) if v.eq_ignore_ascii_case("equirectangular")
        )
    }
}

fn xml_escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn xml_unescape_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

fn fmt_f64(v: f64) -> String {
    let s = format!("{v:.8}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn parse_f64_attr(value: Option<&str>) -> Option<f64> {
    value.and_then(|v| xml_unescape_attr(v).parse::<f64>().ok())
}

fn parse_u32_attr(value: Option<&str>) -> Option<u32> {
    value.and_then(|v| xml_unescape_attr(v).parse::<u32>().ok())
}

fn parse_bool_attr(value: Option<&str>) -> Option<bool> {
    value.and_then(
        |v| match xml_unescape_attr(v).to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
    )
}

const DESCRIPTION_TAG: &str = "<rdf:Description";
const SUPPORTED_XMP_ATTRS: &[&str] = &[
    "GPano:CroppedAreaImageHeightPixels",
    "GPano:CroppedAreaImageWidthPixels",
    "GPano:CroppedAreaLeftPixels",
    "GPano:CroppedAreaTopPixels",
    "GPano:FullPanoHeightPixels",
    "GPano:FullPanoWidthPixels",
    "GPano:InitialViewHeadingDegrees",
    "GPano:InitialViewPitchDegrees",
    "GPano:InitialViewRollDegrees",
    "GPano:PoseHeadingDegrees",
    "GPano:PosePitchDegrees",
    "GPano:PoseRollDegrees",
    "GPano:ProjectionType",
    "GPano:StitchingSoftware",
    "GPano:UsePanoramaViewer",
    "exif:GPSAltitude",
    "exif:GPSImgDirection",
    "exif:GPSImgDirectionRef",
    "exif:GPSLatitude",
    "exif:GPSLongitude",
    "xmp:CreatorTool",
];

/// GPano full-panorama extent for a photosphere-flagged output canvas.
///
/// A full 2:1 equirectangular output IS the full pano (`(w, h)`; the historical
/// behavior, byte-identical). When photosphere tags are forced onto a partial
/// canvas (the `output-metadata inject/repair --photosphere` path), claiming
/// the crop as the entire sphere would make viewers stretch the image across
/// 360x180 degrees. Instead the full-pano extent is derived so the crop is
/// centered inside it:
///
/// - canvas at least 2:1 wide (`h * 2 <= w`): assumed horizontally full —
///   `FullPano = (w, ceil(w / 2))`, crop centered vertically;
/// - otherwise: assumed vertically full — `FullPano = (2 * h, h)`, crop
///   centered horizontally.
///
/// Without output-FOV information these are documented heuristics, but both
/// keep the GPano invariant `cropped_area + offsets <= full_pano`, which the
/// old `full == cropped` values violated for every partial canvas.
pub fn gpano_full_dims_for(image_width: u32, image_height: u32) -> (u32, u32) {
    if image_height.saturating_mul(2) <= image_width {
        (image_width, image_width.div_ceil(2))
    } else {
        (image_height.saturating_mul(2), image_height)
    }
}

fn gpano_crop_offsets_for(image_width: u32, image_height: u32) -> (u32, u32) {
    let (full_w, full_h) = gpano_full_dims_for(image_width, image_height);
    if image_height.saturating_mul(2) <= image_width {
        (0, (full_h - image_height) / 2)
    } else {
        ((full_w - image_width) / 2, 0)
    }
}

fn desired_xmp_attrs(
    meta: &OutputMetadata,
    image_width: u32,
    image_height: u32,
    photosphere_equirect: bool,
) -> BTreeMap<String, String> {
    let mut attrs: BTreeMap<String, String> = BTreeMap::new();
    attrs.insert("xmp:CreatorTool".to_string(), xml_escape_attr("AuraStitch"));

    if let Some(gps) = meta.gps.as_ref() {
        attrs.insert(
            "exif:GPSLatitude".to_string(),
            xml_escape_attr(&fmt_f64(gps.lat_deg)),
        );
        attrs.insert(
            "exif:GPSLongitude".to_string(),
            xml_escape_attr(&fmt_f64(gps.lon_deg)),
        );
        if let Some(alt) = gps.alt_m {
            attrs.insert(
                "exif:GPSAltitude".to_string(),
                xml_escape_attr(&fmt_f64(alt)),
            );
        }
    }
    if let Some(h) = meta.heading_deg {
        attrs.insert("exif:GPSImgDirectionRef".to_string(), xml_escape_attr("T"));
        attrs.insert(
            "exif:GPSImgDirection".to_string(),
            xml_escape_attr(&fmt_f64(h)),
        );
    }

    if photosphere_equirect {
        let (full_pano_width, full_pano_height) = gpano_full_dims_for(image_width, image_height);
        let (cropped_left, cropped_top) = gpano_crop_offsets_for(image_width, image_height);
        attrs.insert(
            "GPano:ProjectionType".to_string(),
            xml_escape_attr("equirectangular"),
        );
        attrs.insert(
            "GPano:UsePanoramaViewer".to_string(),
            xml_escape_attr("True"),
        );
        attrs.insert(
            "GPano:FullPanoWidthPixels".to_string(),
            xml_escape_attr(&full_pano_width.to_string()),
        );
        attrs.insert(
            "GPano:FullPanoHeightPixels".to_string(),
            xml_escape_attr(&full_pano_height.to_string()),
        );
        attrs.insert(
            "GPano:CroppedAreaImageWidthPixels".to_string(),
            xml_escape_attr(&image_width.to_string()),
        );
        attrs.insert(
            "GPano:CroppedAreaImageHeightPixels".to_string(),
            xml_escape_attr(&image_height.to_string()),
        );
        attrs.insert(
            "GPano:CroppedAreaLeftPixels".to_string(),
            xml_escape_attr(&cropped_left.to_string()),
        );
        attrs.insert(
            "GPano:CroppedAreaTopPixels".to_string(),
            xml_escape_attr(&cropped_top.to_string()),
        );
        attrs.insert(
            "GPano:StitchingSoftware".to_string(),
            xml_escape_attr("AuraStitch"),
        );
        if let Some(h) = meta.heading_deg {
            attrs.insert(
                "GPano:PoseHeadingDegrees".to_string(),
                xml_escape_attr(&fmt_f64(h)),
            );
            // The viewer's initial heading is corrected to face
            // the equirectangular seam (180 degrees), independent of the
            // capture pose heading. InitialViewPitch/Roll = 0 put the
            // initial view on the horizon without roll.
            attrs.insert(
                "GPano:InitialViewHeadingDegrees".to_string(),
                xml_escape_attr("180"),
            );
            attrs.insert(
                "GPano:InitialViewPitchDegrees".to_string(),
                xml_escape_attr("0"),
            );
            attrs.insert(
                "GPano:InitialViewRollDegrees".to_string(),
                xml_escape_attr("0"),
            );
        }
        if let Some(p) = meta.pitch_deg {
            attrs.insert(
                "GPano:PosePitchDegrees".to_string(),
                xml_escape_attr(&fmt_f64(p)),
            );
        }
        if let Some(r) = meta.roll_deg {
            attrs.insert(
                "GPano:PoseRollDegrees".to_string(),
                xml_escape_attr(&fmt_f64(r)),
            );
        }
    }

    attrs
}

fn build_xmp_packet_from_attrs(attrs: &BTreeMap<String, String>) -> String {
    let mut attr_str = String::new();
    for (k, v) in attrs {
        attr_str.push(' ');
        attr_str.push_str(k);
        attr_str.push_str("=\"");
        attr_str.push_str(v);
        attr_str.push('"');
    }

    format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="AuraStitch">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:exif="http://ns.adobe.com/exif/1.0/" xmlns:GPano="http://ns.google.com/photos/1.0/panorama/" xmlns:xmp="http://ns.adobe.com/xap/1.0/"{attr_str}/>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>
"#
    )
}

fn find_start_tag_end(xml: &str, start: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (idx, ch) in xml[start..].char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some(start + idx + 1),
            None => {}
        }
    }
    None
}

fn parse_start_tag_attributes(tag: &str) -> anyhow::Result<(BTreeMap<String, String>, bool)> {
    if !tag.starts_with('<') || !tag.ends_with('>') {
        anyhow::bail!("invalid XML start tag");
    }
    let mut body = &tag[1..tag.len() - 1];
    let mut self_closing = false;
    body = body.trim();
    if let Some(stripped) = body.strip_suffix('/') {
        body = stripped.trim_end();
        self_closing = true;
    }
    let Some(space_idx) = body.find(char::is_whitespace) else {
        return Ok((BTreeMap::new(), self_closing));
    };
    let mut rest = body[space_idx..].trim();
    let mut attrs = BTreeMap::new();
    while !rest.is_empty() {
        let eq_idx = rest
            .find('=')
            .ok_or_else(|| anyhow::anyhow!("malformed XML attribute list"))?;
        let key = rest[..eq_idx].trim();
        if key.is_empty() {
            anyhow::bail!("empty XML attribute name");
        }
        rest = rest[eq_idx + 1..].trim_start();
        let quote = rest
            .chars()
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing XML attribute value"))?;
        if quote != '"' && quote != '\'' {
            anyhow::bail!("XML attribute values must be quoted");
        }
        rest = &rest[quote.len_utf8()..];
        let end_idx = rest
            .find(quote)
            .ok_or_else(|| anyhow::anyhow!("unterminated XML attribute value"))?;
        let value = &rest[..end_idx];
        attrs.insert(key.to_string(), value.to_string());
        rest = rest[end_idx + quote.len_utf8()..].trim_start();
    }
    Ok((attrs, self_closing))
}

fn build_description_start_tag(attrs: &BTreeMap<String, String>, self_closing: bool) -> String {
    let mut out = String::from("<rdf:Description");
    for (k, v) in attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        out.push_str(v);
        out.push('"');
    }
    if self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
    }
    out
}

fn merge_or_build_xmp_packet(
    existing_packet: Option<&str>,
    meta: &OutputMetadata,
    image_width: u32,
    image_height: u32,
    photosphere_equirect: bool,
) -> anyhow::Result<String> {
    let desired = desired_xmp_attrs(meta, image_width, image_height, photosphere_equirect);
    let Some(packet) = existing_packet else {
        return Ok(build_xmp_packet_from_attrs(&desired));
    };

    let Some(desc_start) = packet.find(DESCRIPTION_TAG) else {
        if let Some(rdf_end) = packet.find("</rdf:RDF>") {
            let mut attrs = desired.clone();
            attrs
                .entry("xmlns:exif".to_string())
                .or_insert_with(|| xml_escape_attr("http://ns.adobe.com/exif/1.0/"));
            attrs
                .entry("xmlns:GPano".to_string())
                .or_insert_with(|| xml_escape_attr("http://ns.google.com/photos/1.0/panorama/"));
            attrs
                .entry("xmlns:xmp".to_string())
                .or_insert_with(|| xml_escape_attr("http://ns.adobe.com/xap/1.0/"));
            let desc = build_description_start_tag(&attrs, true);
            let mut out = String::with_capacity(packet.len() + desc.len() + 3);
            out.push_str(&packet[..rdf_end]);
            out.push_str("  ");
            out.push_str(&desc);
            out.push('\n');
            out.push_str(&packet[rdf_end..]);
            return Ok(out);
        }
        return Ok(build_xmp_packet_from_attrs(&desired));
    };

    let desc_end = find_start_tag_end(packet, desc_start)
        .ok_or_else(|| anyhow::anyhow!("unterminated rdf:Description tag in XMP packet"))?;
    let tag = &packet[desc_start..desc_end];
    let (mut attrs, self_closing) = parse_start_tag_attributes(tag)?;
    for name in SUPPORTED_XMP_ATTRS {
        attrs.remove(*name);
    }
    for (k, v) in desired {
        attrs.insert(k, v);
    }
    if attrs.keys().any(|k| k.starts_with("exif:")) {
        attrs
            .entry("xmlns:exif".to_string())
            .or_insert_with(|| xml_escape_attr("http://ns.adobe.com/exif/1.0/"));
    }
    if attrs.keys().any(|k| k.starts_with("GPano:")) {
        attrs
            .entry("xmlns:GPano".to_string())
            .or_insert_with(|| xml_escape_attr("http://ns.google.com/photos/1.0/panorama/"));
    }
    if attrs.keys().any(|k| k.starts_with("xmp:")) {
        attrs
            .entry("xmlns:xmp".to_string())
            .or_insert_with(|| xml_escape_attr("http://ns.adobe.com/xap/1.0/"));
    }

    let replacement = build_description_start_tag(&attrs, self_closing);
    let mut out = String::with_capacity(packet.len() - (desc_end - desc_start) + replacement.len());
    out.push_str(&packet[..desc_start]);
    out.push_str(&replacement);
    out.push_str(&packet[desc_end..]);
    Ok(out)
}

fn extract_first_description_attrs(packet: &str) -> Option<BTreeMap<String, String>> {
    let desc_start = packet.find(DESCRIPTION_TAG)?;
    let desc_end = find_start_tag_end(packet, desc_start)?;
    let tag = &packet[desc_start..desc_end];
    let (attrs, _) = parse_start_tag_attributes(tag).ok()?;
    Some(attrs)
}

fn parse_embedded_metadata_from_xmp(
    packet: &str,
    format: EmbeddedMetadataFormat,
    image_width: Option<u32>,
    image_height: Option<u32>,
) -> EmbeddedMetadata {
    let attrs = extract_first_description_attrs(packet).unwrap_or_default();
    let gps_lat = parse_f64_attr(attrs.get("exif:GPSLatitude").map(|s| s.as_str()));
    let gps_lon = parse_f64_attr(attrs.get("exif:GPSLongitude").map(|s| s.as_str()));
    let gps_alt = parse_f64_attr(attrs.get("exif:GPSAltitude").map(|s| s.as_str()));
    let gps = match (gps_lat, gps_lon) {
        (Some(lat_deg), Some(lon_deg)) => Some(GpsMetadata {
            lat_deg,
            lon_deg,
            alt_m: gps_alt,
        }),
        _ => None,
    };

    EmbeddedMetadata {
        format: Some(format),
        image_width,
        image_height,
        metadata: OutputMetadata {
            gps,
            heading_deg: parse_f64_attr(attrs.get("GPano:PoseHeadingDegrees").map(|s| s.as_str()))
                .or_else(|| parse_f64_attr(attrs.get("exif:GPSImgDirection").map(|s| s.as_str()))),
            pitch_deg: parse_f64_attr(attrs.get("GPano:PosePitchDegrees").map(|s| s.as_str())),
            roll_deg: parse_f64_attr(attrs.get("GPano:PoseRollDegrees").map(|s| s.as_str())),
        },
        gpano: GpanoMetadata {
            projection_type: attrs
                .get("GPano:ProjectionType")
                .map(|s| xml_unescape_attr(s)),
            use_panorama_viewer: parse_bool_attr(
                attrs.get("GPano:UsePanoramaViewer").map(|s| s.as_str()),
            ),
            full_width_pixels: parse_u32_attr(
                attrs.get("GPano:FullPanoWidthPixels").map(|s| s.as_str()),
            ),
            full_height_pixels: parse_u32_attr(
                attrs.get("GPano:FullPanoHeightPixels").map(|s| s.as_str()),
            ),
            cropped_area_image_width_pixels: parse_u32_attr(
                attrs
                    .get("GPano:CroppedAreaImageWidthPixels")
                    .map(|s| s.as_str()),
            ),
            cropped_area_image_height_pixels: parse_u32_attr(
                attrs
                    .get("GPano:CroppedAreaImageHeightPixels")
                    .map(|s| s.as_str()),
            ),
            cropped_area_left_pixels: parse_u32_attr(
                attrs.get("GPano:CroppedAreaLeftPixels").map(|s| s.as_str()),
            ),
            cropped_area_top_pixels: parse_u32_attr(
                attrs.get("GPano:CroppedAreaTopPixels").map(|s| s.as_str()),
            ),
            stitching_software: attrs
                .get("GPano:StitchingSoftware")
                .map(|s| xml_unescape_attr(s)),
        },
    }
}

/// Build an XMP packet suitable for embedding into JPEG APP1 or TIFF tag 700.
pub fn build_xmp_packet(
    meta: &OutputMetadata,
    image_width: u32,
    image_height: u32,
    photosphere_equirect: bool,
) -> String {
    let attrs = desired_xmp_attrs(meta, image_width, image_height, photosphere_equirect);
    build_xmp_packet_from_attrs(&attrs)
}

const XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// Largest XMP packet embeddable in a JPEG APP1 segment. The 2-byte segment
/// length plus the `http://ns.adobe.com/xap/1.0/\0` marker cap the payload
/// inside the 0xFFFF segment bound. Writers use this to skip insertion
/// deterministically instead of failing the export.
pub const JPEG_XMP_APP1_MAX_PACKET_BYTES: usize = 65502;

/// iTXt keyword mandated for PNG XMP packets (Adobe XMP Part 3).
const PNG_XMP_ITXT_KEYWORD: &[u8] = b"XML:com.adobe.xmp";

fn png_chunk_crc(typ: &[u8; 4], data: &[u8]) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(typ);
    h.update(data);
    h.finalize()
}

fn read_png_chunk_len(buf: &[u8], at: usize) -> anyhow::Result<usize> {
    let b: [u8; 4] = buf
        .get(at..at + 4)
        .ok_or_else(|| anyhow::anyhow!("truncated PNG"))?
        .try_into()
        .unwrap();
    Ok(u32::from_be_bytes(b) as usize)
}

/// Insert (or replace) an XMP packet into a PNG byte stream via an
/// uncompressed iTXt chunk with the standard `XML:com.adobe.xmp` keyword
/// (Adobe XMP Part 3). The chunk is placed right after IHDR for determinism.
pub fn png_insert_xmp_itxt(png_bytes: &[u8], xmp_packet: &str) -> anyhow::Result<Vec<u8>> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    anyhow::ensure!(
        png_bytes.len() >= 8 && &png_bytes[0..8] == SIG,
        "invalid PNG signature"
    );

    let mut data = Vec::with_capacity(PNG_XMP_ITXT_KEYWORD.len() + xmp_packet.len() + 6);
    data.extend_from_slice(PNG_XMP_ITXT_KEYWORD);
    data.push(0); // keyword terminator
    data.push(0); // compression flag: uncompressed
    data.push(0); // compression method: zlib (unused when flag = 0)
    data.push(0); // language tag: empty
    data.push(0); // translated keyword: empty
    data.extend_from_slice(xmp_packet.as_bytes());

    let mut out = Vec::with_capacity(png_bytes.len() + data.len() + 12);
    out.extend_from_slice(SIG);

    let mut inserted = false;
    let mut i = 8usize;
    while i + 12 <= png_bytes.len() {
        let len = read_png_chunk_len(png_bytes, i)?;
        let typ: [u8; 4] = png_bytes
            .get(i + 4..i + 8)
            .ok_or_else(|| anyhow::anyhow!("truncated PNG"))?
            .try_into()
            .unwrap();
        let data_start = i + 8;
        let data_end = data_start + len;
        let crc_end = data_end + 4;
        anyhow::ensure!(crc_end <= png_bytes.len(), "truncated PNG chunk");

        // Drop any existing XMP iTXt chunk for deterministic replacement.
        let is_xmp_itxt =
            &typ == b"iTXt" && png_bytes[data_start..data_end].starts_with(PNG_XMP_ITXT_KEYWORD);
        if is_xmp_itxt {
            i = crc_end;
            continue;
        }

        out.extend_from_slice(&u32::to_be_bytes(len as u32));
        out.extend_from_slice(&typ);
        out.extend_from_slice(&png_bytes[data_start..data_end]);
        out.extend_from_slice(&png_bytes[data_end..crc_end]);

        if !inserted && &typ == b"IHDR" {
            let itxt_type: [u8; 4] = *b"iTXt";
            out.extend_from_slice(&u32::to_be_bytes(data.len() as u32));
            out.extend_from_slice(&itxt_type);
            out.extend_from_slice(&data);
            out.extend_from_slice(&u32::to_be_bytes(png_chunk_crc(&itxt_type, &data)));
            inserted = true;
        }

        i = crc_end;

        if &typ == b"IEND" {
            break;
        }
    }

    anyhow::ensure!(inserted, "PNG missing IHDR chunk; cannot insert XMP iTXt");
    Ok(out)
}

/// Extract the XMP packet from a PNG byte stream's `XML:com.adobe.xmp` iTXt
/// chunk, if present.
pub fn png_extract_xmp_itxt(png_bytes: &[u8]) -> anyhow::Result<Option<String>> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if png_bytes.len() < 8 || &png_bytes[0..8] != SIG {
        return Ok(None);
    }
    let mut i = 8usize;
    while i + 12 <= png_bytes.len() {
        let len = read_png_chunk_len(png_bytes, i)?;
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

        if &typ == b"iTXt" && data.starts_with(PNG_XMP_ITXT_KEYWORD) {
            // Fixed-offset parse per the iTXt layout:
            //   keyword \0 compression_flag(1) compression_method(1)
            //   language \0 translated-keyword \0 text
            // The flag/method bytes are NOT NUL-terminated, so locating the
            // header by counting NULs (the old code) read the METHOD byte as
            // the compression flag and started the text two bytes into the
            // language tag.
            let Some(keyword_end) = data.iter().position(|&b| b == 0) else {
                anyhow::bail!("invalid XMP iTXt: no keyword terminator");
            };
            anyhow::ensure!(
                keyword_end + 3 <= data.len(),
                "invalid XMP iTXt: truncated header"
            );
            let compression_flag = data[keyword_end + 1];
            anyhow::ensure!(compression_flag == 0, "compressed XMP iTXt is unsupported");
            // language \0 then translated keyword \0 then text.
            let lang_start = keyword_end + 3;
            let Some(lang_end) = data[lang_start..].iter().position(|&b| b == 0) else {
                anyhow::bail!("invalid XMP iTXt: unterminated language tag");
            };
            let translated_start = lang_start + lang_end + 1;
            let Some(translated_end) = data[translated_start..].iter().position(|&b| b == 0) else {
                anyhow::bail!("invalid XMP iTXt: unterminated translated keyword");
            };
            let text_start = translated_start + translated_end + 1;
            anyhow::ensure!(text_start <= data.len(), "invalid XMP iTXt: truncated text");
            return Ok(Some(
                String::from_utf8(data[text_start..].to_vec())
                    .map_err(|_| anyhow::anyhow!("XMP iTXt is not valid UTF-8"))?,
            ));
        }

        i = crc_end;
        if &typ == b"IEND" {
            break;
        }
    }
    Ok(None)
}

fn jpeg_build_xmp_app1_segment(xmp_packet: &str) -> anyhow::Result<Vec<u8>> {
    let xmp = xmp_packet.as_bytes();
    if xmp.len() > JPEG_XMP_APP1_MAX_PACKET_BYTES {
        anyhow::bail!("XMP packet too large for a single APP1 segment");
    }
    let seg_len = 2usize + XMP_ID.len() + xmp.len();
    let mut app1 = Vec::with_capacity(2 + 2 + seg_len);
    app1.push(0xFF);
    app1.push(0xE1);
    app1.extend_from_slice(&(seg_len as u16).to_be_bytes());
    app1.extend_from_slice(XMP_ID);
    app1.extend_from_slice(xmp);
    Ok(app1)
}

/// Insert (or append) an XMP APP1 segment into a JPEG bitstream.
pub fn jpeg_insert_xmp_app1(jpeg_bytes: &[u8], xmp_packet: &str) -> anyhow::Result<Vec<u8>> {
    if jpeg_bytes.len() < 2 || jpeg_bytes[0] != 0xFF || jpeg_bytes[1] != 0xD8 {
        anyhow::bail!("not a JPEG (missing SOI)");
    }
    let app1 = jpeg_build_xmp_app1_segment(xmp_packet)?;

    let mut i = 2usize;
    while i + 4 <= jpeg_bytes.len() {
        if jpeg_bytes[i] != 0xFF {
            break;
        }
        let marker = jpeg_bytes[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if matches!(marker, 0xD0..=0xD7 | 0x01) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([jpeg_bytes[i + 2], jpeg_bytes[i + 3]]) as usize;
        if len < 2 || i + 2 + len > jpeg_bytes.len() {
            break;
        }
        if marker == 0xE0 || marker == 0xE1 {
            i += 2 + len;
            continue;
        }
        break;
    }

    let mut out = Vec::with_capacity(jpeg_bytes.len() + app1.len());
    out.extend_from_slice(&jpeg_bytes[..i]);
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpeg_bytes[i..]);
    Ok(out)
}

/// Replace any existing standard XMP APP1 segment with the provided packet.
pub fn jpeg_upsert_xmp_app1(jpeg_bytes: &[u8], xmp_packet: &str) -> anyhow::Result<Vec<u8>> {
    if jpeg_bytes.len() < 2 || jpeg_bytes[0] != 0xFF || jpeg_bytes[1] != 0xD8 {
        anyhow::bail!("not a JPEG (missing SOI)");
    }
    let app1 = jpeg_build_xmp_app1_segment(xmp_packet)?;
    let mut cleaned = Vec::with_capacity(jpeg_bytes.len() + app1.len());
    cleaned.extend_from_slice(&jpeg_bytes[..2]);

    let mut i = 2usize;
    let mut inserted = false;
    while i + 4 <= jpeg_bytes.len() {
        if jpeg_bytes[i] != 0xFF {
            cleaned.extend_from_slice(&jpeg_bytes[i..]);
            return Ok(cleaned);
        }
        let marker = jpeg_bytes[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            if !inserted {
                cleaned.extend_from_slice(&app1);
            }
            cleaned.extend_from_slice(&jpeg_bytes[i..]);
            return Ok(cleaned);
        }
        if matches!(marker, 0xD0..=0xD7 | 0x01) {
            cleaned.extend_from_slice(&jpeg_bytes[i..i + 2]);
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([jpeg_bytes[i + 2], jpeg_bytes[i + 3]]) as usize;
        if len < 2 || i + 2 + len > jpeg_bytes.len() {
            anyhow::bail!("malformed JPEG segment stream");
        }
        let end = i + 2 + len;
        let payload = &jpeg_bytes[(i + 4)..end];
        let is_standard_xmp = marker == 0xE1 && payload.starts_with(XMP_ID);
        if is_standard_xmp {
            i = end;
            continue;
        }
        let is_app0_or_non_xmp_app1 = marker == 0xE0 || marker == 0xE1;
        if !inserted && !is_app0_or_non_xmp_app1 {
            cleaned.extend_from_slice(&app1);
            inserted = true;
        }
        cleaned.extend_from_slice(&jpeg_bytes[i..end]);
        i = end;
    }

    if !inserted {
        cleaned.extend_from_slice(&app1);
    }
    if i < jpeg_bytes.len() {
        cleaned.extend_from_slice(&jpeg_bytes[i..]);
    }
    Ok(cleaned)
}

/// Extract the raw XMP packet(s) embedded in JPEG APP1 segments.
pub fn jpeg_extract_xmp_packets(jpeg_bytes: &[u8]) -> Vec<Vec<u8>> {
    if jpeg_bytes.len() < 2 || jpeg_bytes[0] != 0xFF || jpeg_bytes[1] != 0xD8 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 2usize;
    while i + 4 <= jpeg_bytes.len() {
        if jpeg_bytes[i] != 0xFF {
            break;
        }
        let marker = jpeg_bytes[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if matches!(marker, 0xD0..=0xD7 | 0x01) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([jpeg_bytes[i + 2], jpeg_bytes[i + 3]]) as usize;
        if len < 2 || i + 2 + len > jpeg_bytes.len() {
            break;
        }
        if marker == 0xE1 {
            let payload = &jpeg_bytes[(i + 4)..(i + 2 + len)];
            if payload.starts_with(XMP_ID) {
                out.push(payload[XMP_ID.len()..].to_vec());
            }
        }
        i += 2 + len;
    }
    out
}

fn jpeg_extract_first_xmp_packet(jpeg_bytes: &[u8]) -> Option<String> {
    let packet = jpeg_extract_xmp_packets(jpeg_bytes).into_iter().next()?;
    String::from_utf8(packet).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ByteOrder {
    Little,
    Big,
}

impl ByteOrder {
    fn read_u16(self, bytes: &[u8], offset: usize) -> anyhow::Result<u16> {
        let slice = slice_at(bytes, offset, 2)
            .ok_or_else(|| anyhow::anyhow!("unexpected EOF reading u16"))?;
        Ok(match self {
            Self::Little => u16::from_le_bytes([slice[0], slice[1]]),
            Self::Big => u16::from_be_bytes([slice[0], slice[1]]),
        })
    }

    fn read_u32(self, bytes: &[u8], offset: usize) -> anyhow::Result<u32> {
        let slice = slice_at(bytes, offset, 4)
            .ok_or_else(|| anyhow::anyhow!("unexpected EOF reading u32"))?;
        Ok(match self {
            Self::Little => u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]),
            Self::Big => u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]),
        })
    }

    fn read_u64(self, bytes: &[u8], offset: usize) -> anyhow::Result<u64> {
        let slice = slice_at(bytes, offset, 8)
            .ok_or_else(|| anyhow::anyhow!("unexpected EOF reading u64"))?;
        Ok(match self {
            Self::Little => u64::from_le_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ]),
            Self::Big => u64::from_be_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ]),
        })
    }

    fn write_u16(self, out: &mut Vec<u8>, value: u16) {
        match self {
            Self::Little => out.extend_from_slice(&value.to_le_bytes()),
            Self::Big => out.extend_from_slice(&value.to_be_bytes()),
        }
    }

    fn write_u32(self, out: &mut Vec<u8>, value: u32) {
        match self {
            Self::Little => out.extend_from_slice(&value.to_le_bytes()),
            Self::Big => out.extend_from_slice(&value.to_be_bytes()),
        }
    }

    fn write_u64(self, out: &mut Vec<u8>, value: u64) {
        match self {
            Self::Little => out.extend_from_slice(&value.to_le_bytes()),
            Self::Big => out.extend_from_slice(&value.to_be_bytes()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TiffFlavor {
    Classic,
    Big,
}

#[derive(Debug, Clone, Copy)]
struct TiffHeader {
    order: ByteOrder,
    flavor: TiffFlavor,
    first_ifd_offset: u64,
}

#[derive(Debug, Clone)]
struct TiffIfdEntry {
    tag: u16,
    type_id: u16,
    count: u64,
    value_or_offset: u64,
}

fn tiff_type_size(type_id: u16) -> Option<u64> {
    Some(match type_id {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        16..=18 => 8,
        _ => return None,
    })
}

fn parse_tiff_header(bytes: &[u8]) -> anyhow::Result<TiffHeader> {
    if bytes.len() < 8 {
        anyhow::bail!("not a TIFF (too short)");
    }
    let order = match &bytes[..2] {
        b"II" => ByteOrder::Little,
        b"MM" => ByteOrder::Big,
        _ => anyhow::bail!("not a TIFF (bad byte order signature)"),
    };
    let magic = order.read_u16(bytes, 2)?;
    match magic {
        42 => Ok(TiffHeader {
            order,
            flavor: TiffFlavor::Classic,
            first_ifd_offset: order.read_u32(bytes, 4)? as u64,
        }),
        43 => {
            let offset_size = order.read_u16(bytes, 4)?;
            let zero = order.read_u16(bytes, 6)?;
            if offset_size != 8 || zero != 0 {
                anyhow::bail!("unsupported BigTIFF header layout");
            }
            Ok(TiffHeader {
                order,
                flavor: TiffFlavor::Big,
                first_ifd_offset: order.read_u64(bytes, 8)?,
            })
        }
        _ => anyhow::bail!("not a TIFF (bad magic)"),
    }
}

fn parse_tiff_ifd(bytes: &[u8], header: TiffHeader) -> anyhow::Result<(Vec<TiffIfdEntry>, u64)> {
    let offset = usize::try_from(header.first_ifd_offset)
        .map_err(|_| anyhow::anyhow!("IFD offset does not fit usize"))?;
    let mut entries = Vec::new();
    match header.flavor {
        TiffFlavor::Classic => {
            let count = header.order.read_u16(bytes, offset)? as usize;
            let mut cur = offset + 2;
            for _ in 0..count {
                let tag = header.order.read_u16(bytes, cur)?;
                let type_id = header.order.read_u16(bytes, cur + 2)?;
                let count = header.order.read_u32(bytes, cur + 4)? as u64;
                let value_or_offset = header.order.read_u32(bytes, cur + 8)? as u64;
                entries.push(TiffIfdEntry {
                    tag,
                    type_id,
                    count,
                    value_or_offset,
                });
                cur += 12;
            }
            let next_ifd = header.order.read_u32(bytes, cur)? as u64;
            Ok((entries, next_ifd))
        }
        TiffFlavor::Big => {
            let count = usize::try_from(header.order.read_u64(bytes, offset)?)
                .map_err(|_| anyhow::anyhow!("BigTIFF entry count does not fit usize"))?;
            let mut cur = offset + 8;
            for _ in 0..count {
                let tag = header.order.read_u16(bytes, cur)?;
                let type_id = header.order.read_u16(bytes, cur + 2)?;
                let count = header.order.read_u64(bytes, cur + 4)?;
                let value_or_offset = header.order.read_u64(bytes, cur + 12)?;
                entries.push(TiffIfdEntry {
                    tag,
                    type_id,
                    count,
                    value_or_offset,
                });
                cur += 20;
            }
            let next_ifd = header.order.read_u64(bytes, cur)?;
            Ok((entries, next_ifd))
        }
    }
}

fn tiff_entry_value_len(entry: &TiffIfdEntry) -> anyhow::Result<u64> {
    let type_size = tiff_type_size(entry.type_id)
        .ok_or_else(|| anyhow::anyhow!("unsupported TIFF field type {}", entry.type_id))?;
    entry
        .count
        .checked_mul(type_size)
        .ok_or_else(|| anyhow::anyhow!("TIFF field byte count overflow"))
}

fn tiff_entry_value_bytes(
    bytes: &[u8],
    header: TiffHeader,
    entry: &TiffIfdEntry,
) -> anyhow::Result<Vec<u8>> {
    let len = usize::try_from(tiff_entry_value_len(entry)?)
        .map_err(|_| anyhow::anyhow!("TIFF field too large"))?;
    let inline_limit = match header.flavor {
        TiffFlavor::Classic => 4,
        TiffFlavor::Big => 8,
    };
    if len <= inline_limit {
        let raw = match header.flavor {
            TiffFlavor::Classic => {
                let v = u32::try_from(entry.value_or_offset)
                    .map_err(|_| anyhow::anyhow!("classic TIFF inline value overflow"))?;
                match header.order {
                    ByteOrder::Little => v.to_le_bytes().to_vec(),
                    ByteOrder::Big => v.to_be_bytes().to_vec(),
                }
            }
            TiffFlavor::Big => match header.order {
                ByteOrder::Little => entry.value_or_offset.to_le_bytes().to_vec(),
                ByteOrder::Big => entry.value_or_offset.to_be_bytes().to_vec(),
            },
        };
        return Ok(raw[..len].to_vec());
    }
    let start = usize::try_from(entry.value_or_offset)
        .map_err(|_| anyhow::anyhow!("TIFF value offset does not fit usize"))?;
    let slice = slice_at(bytes, start, len)
        .ok_or_else(|| anyhow::anyhow!("TIFF value range out of bounds"))?;
    Ok(slice.to_vec())
}

fn align_up(value: usize, alignment: usize) -> usize {
    let rem = value % alignment;
    if rem == 0 {
        value
    } else {
        value + (alignment - rem)
    }
}

fn tiff_extract_xmp_packet(bytes: &[u8]) -> anyhow::Result<Option<String>> {
    let header = parse_tiff_header(bytes)?;
    let (entries, _) = parse_tiff_ifd(bytes, header)?;
    let Some(entry) = entries.iter().find(|entry| entry.tag == 700) else {
        return Ok(None);
    };
    let raw = tiff_entry_value_bytes(bytes, header, entry)?;
    Ok(Some(String::from_utf8(raw).map_err(|_| {
        anyhow::anyhow!("TIFF XMP is not valid UTF-8")
    })?))
}

fn tiff_upsert_xmp_tag(bytes: &[u8], xmp_packet: &str) -> anyhow::Result<Vec<u8>> {
    let header = parse_tiff_header(bytes)?;
    let (mut entries, next_ifd) = parse_tiff_ifd(bytes, header)?;
    entries.retain(|entry| entry.tag != 700);

    let mut out = bytes.to_vec();
    let alignment = match header.flavor {
        TiffFlavor::Classic => 2,
        TiffFlavor::Big => 8,
    };

    let xmp_bytes = xmp_packet.as_bytes();
    let xmp_offset = align_up(out.len(), alignment);
    out.resize(xmp_offset, 0);
    out.extend_from_slice(xmp_bytes);

    let inline_limit = match header.flavor {
        TiffFlavor::Classic => 4,
        TiffFlavor::Big => 8,
    };
    let value_or_offset = if xmp_bytes.len() <= inline_limit {
        let mut tmp = [0u8; 8];
        tmp[..xmp_bytes.len()].copy_from_slice(xmp_bytes);
        match header.flavor {
            TiffFlavor::Classic => match header.order {
                ByteOrder::Little => u32::from_le_bytes([tmp[0], tmp[1], tmp[2], tmp[3]]) as u64,
                ByteOrder::Big => u32::from_be_bytes([tmp[0], tmp[1], tmp[2], tmp[3]]) as u64,
            },
            TiffFlavor::Big => match header.order {
                ByteOrder::Little => u64::from_le_bytes(tmp),
                ByteOrder::Big => u64::from_be_bytes(tmp),
            },
        }
    } else {
        xmp_offset as u64
    };

    entries.push(TiffIfdEntry {
        tag: 700,
        type_id: 1,
        count: xmp_bytes.len() as u64,
        value_or_offset,
    });
    entries.sort_by_key(|entry| entry.tag);

    let ifd_offset = align_up(out.len(), alignment);
    out.resize(ifd_offset, 0);
    let ifd_offset_u64 = ifd_offset as u64;
    let mut ifd_bytes = Vec::new();
    match header.flavor {
        TiffFlavor::Classic => {
            if ifd_offset_u64 > u32::MAX as u64 {
                anyhow::bail!("classic TIFF metadata repair overflowed 32-bit offset space");
            }
            if xmp_bytes.len() > u32::MAX as usize {
                anyhow::bail!("classic TIFF XMP packet exceeds 32-bit count limit");
            }
            header.order.write_u16(
                &mut ifd_bytes,
                u16::try_from(entries.len())
                    .map_err(|_| anyhow::anyhow!("too many TIFF IFD entries"))?,
            );
            for entry in &entries {
                header.order.write_u16(&mut ifd_bytes, entry.tag);
                header.order.write_u16(&mut ifd_bytes, entry.type_id);
                header.order.write_u32(
                    &mut ifd_bytes,
                    u32::try_from(entry.count)
                        .map_err(|_| anyhow::anyhow!("classic TIFF entry count overflow"))?,
                );
                header.order.write_u32(
                    &mut ifd_bytes,
                    u32::try_from(entry.value_or_offset)
                        .map_err(|_| anyhow::anyhow!("classic TIFF entry value overflow"))?,
                );
            }
            header.order.write_u32(
                &mut ifd_bytes,
                u32::try_from(next_ifd)
                    .map_err(|_| anyhow::anyhow!("classic TIFF next IFD overflow"))?,
            );
        }
        TiffFlavor::Big => {
            header.order.write_u64(&mut ifd_bytes, entries.len() as u64);
            for entry in &entries {
                header.order.write_u16(&mut ifd_bytes, entry.tag);
                header.order.write_u16(&mut ifd_bytes, entry.type_id);
                header.order.write_u64(&mut ifd_bytes, entry.count);
                header
                    .order
                    .write_u64(&mut ifd_bytes, entry.value_or_offset);
            }
            header.order.write_u64(&mut ifd_bytes, next_ifd);
        }
    }
    out.extend_from_slice(&ifd_bytes);

    match header.flavor {
        TiffFlavor::Classic => {
            let start = 4;
            let value = u32::try_from(ifd_offset_u64)
                .map_err(|_| anyhow::anyhow!("classic TIFF IFD offset overflow"))?;
            let bytes_off = match header.order {
                ByteOrder::Little => value.to_le_bytes(),
                ByteOrder::Big => value.to_be_bytes(),
            };
            out[start..start + 4].copy_from_slice(&bytes_off);
        }
        TiffFlavor::Big => {
            let start = 8;
            let bytes_off = match header.order {
                ByteOrder::Little => ifd_offset_u64.to_le_bytes(),
                ByteOrder::Big => ifd_offset_u64.to_be_bytes(),
            };
            out[start..start + 8].copy_from_slice(&bytes_off);
        }
    }

    Ok(out)
}

fn detect_embedded_metadata_format(bytes: &[u8]) -> anyhow::Result<EmbeddedMetadataFormat> {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        return Ok(EmbeddedMetadataFormat::Jpeg);
    }
    if bytes.len() >= 4 && (&bytes[..2] == b"II" || &bytes[..2] == b"MM") {
        let order = if &bytes[..2] == b"II" {
            ByteOrder::Little
        } else {
            ByteOrder::Big
        };
        let magic = order.read_u16(bytes, 2)?;
        if magic == 42 || magic == 43 {
            return Ok(EmbeddedMetadataFormat::Tiff);
        }
    }
    anyhow::bail!("unsupported metadata container; expected JPEG or TIFF")
}

pub fn read_embedded_metadata(path: &Path) -> anyhow::Result<EmbeddedMetadata> {
    let bytes = crate::input_guard::read_regular_file(path)
        .with_context(|| format!("read metadata container {}", path.display()))?;
    let format = detect_embedded_metadata_format(&bytes)?;
    // RAW-aware: `image::image_dimensions` sniffs the format from the file
    // extension and rejects DNG outputs outright; DNG is TIFF-family, so the
    // RAW-aware dimension reader decodes its IFD header.
    let (image_width, image_height) = crate::input::load_image_dimensions(path)
        .with_context(|| format!("read image dimensions for {}", path.display()))?;

    let packet = match format {
        EmbeddedMetadataFormat::Jpeg => jpeg_extract_first_xmp_packet(&bytes),
        EmbeddedMetadataFormat::Tiff => tiff_extract_xmp_packet(&bytes)?,
    };
    let Some(packet) = packet else {
        return Ok(EmbeddedMetadata {
            format: Some(format),
            image_width: Some(image_width),
            image_height: Some(image_height),
            ..Default::default()
        });
    };
    Ok(parse_embedded_metadata_from_xmp(
        &packet,
        format,
        Some(image_width),
        Some(image_height),
    ))
}

pub fn write_embedded_metadata(
    path: &Path,
    meta: &OutputMetadata,
    photosphere_equirect: bool,
) -> anyhow::Result<EmbeddedMetadata> {
    let bytes = crate::input_guard::read_regular_file(path)
        .with_context(|| format!("read metadata container {}", path.display()))?;
    let format = detect_embedded_metadata_format(&bytes)?;
    // RAW-aware: `image::image_dimensions` sniffs the format from the file
    // extension and rejects DNG outputs outright; DNG is TIFF-family, so the
    // RAW-aware dimension reader decodes its IFD header.
    let (image_width, image_height) = crate::input::load_image_dimensions(path)
        .with_context(|| format!("read image dimensions for {}", path.display()))?;

    let existing_packet = match format {
        EmbeddedMetadataFormat::Jpeg => jpeg_extract_first_xmp_packet(&bytes),
        EmbeddedMetadataFormat::Tiff => tiff_extract_xmp_packet(&bytes)?,
    };
    let merged = merge_or_build_xmp_packet(
        existing_packet.as_deref(),
        meta,
        image_width,
        image_height,
        photosphere_equirect,
    )?;
    let out = match format {
        EmbeddedMetadataFormat::Jpeg => jpeg_upsert_xmp_app1(&bytes, &merged)?,
        EmbeddedMetadataFormat::Tiff => tiff_upsert_xmp_tag(&bytes, &merged)?,
    };
    std::fs::write(path, &out)
        .with_context(|| format!("write metadata container {}", path.display()))?;
    read_embedded_metadata(path)
}

pub fn next_backup_path(path: &Path) -> std::path::PathBuf {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "output".to_string());
    let base = path.with_file_name(format!("{file_name}.bak"));
    if !base.exists() {
        return base;
    }
    for idx in 1u32.. {
        let candidate = path.with_file_name(format!("{file_name}.bak.{idx}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("u32 backup suffix space exhausted")
}

pub fn verify_expected_metadata_subset(
    actual: &EmbeddedMetadata,
    expected: &OutputMetadata,
    expect_photosphere: bool,
) -> anyhow::Result<()> {
    const EPS: f64 = 1e-6;

    fn approx_eq(a: Option<f64>, b: Option<f64>, label: &str) -> anyhow::Result<()> {
        match (a, b) {
            (Some(a), Some(b)) if (a - b).abs() <= EPS => Ok(()),
            (None, None) => Ok(()),
            _ => anyhow::bail!("read-back verification failed for {label}"),
        }
    }

    approx_eq(
        actual.metadata.heading_deg,
        expected.heading_deg,
        "heading_deg",
    )?;
    approx_eq(actual.metadata.pitch_deg, expected.pitch_deg, "pitch_deg")?;
    approx_eq(actual.metadata.roll_deg, expected.roll_deg, "roll_deg")?;

    match (&actual.metadata.gps, &expected.gps) {
        (Some(actual), Some(expected)) => {
            if (actual.lat_deg - expected.lat_deg).abs() > EPS {
                anyhow::bail!("read-back verification failed for gps.lat_deg");
            }
            if (actual.lon_deg - expected.lon_deg).abs() > EPS {
                anyhow::bail!("read-back verification failed for gps.lon_deg");
            }
            approx_eq(actual.alt_m, expected.alt_m, "gps.alt_m")?;
        }
        (None, None) => {}
        _ => anyhow::bail!("read-back verification failed for gps"),
    }

    if expect_photosphere {
        if !actual.photosphere_equirect() {
            anyhow::bail!("read-back verification failed: GPano projection missing");
        }
        if actual.gpano.use_panorama_viewer != Some(true) {
            anyhow::bail!("read-back verification failed: GPano UsePanoramaViewer missing");
        }
        if let (Some(w), Some(h)) = (actual.image_width, actual.image_height) {
            let (full_width, full_height) = gpano_full_dims_for(w, h);
            if actual.gpano.full_width_pixels != Some(full_width)
                || actual.gpano.full_height_pixels != Some(full_height)
                || actual.gpano.cropped_area_image_width_pixels != Some(w)
                || actual.gpano.cropped_area_image_height_pixels != Some(h)
            {
                anyhow::bail!(
                    "read-back verification failed: GPano dimensions do not match image dimensions"
                );
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder as _;

    fn make_test_jpeg_bytes() -> Vec<u8> {
        let w = 2u32;
        let h = 2u32;
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        let mut jpeg_bytes = Vec::new();
        let mut cur = std::io::Cursor::new(&mut jpeg_bytes);
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cur, 90);
        enc.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        jpeg_bytes
    }

    #[test]
    fn xmp_packet_includes_photosphere_tags_when_enabled() {
        let mut meta = OutputMetadata {
            heading_deg: Some(90.0),
            ..Default::default()
        };
        meta.gps = Some(GpsMetadata {
            lat_deg: 37.5,
            lon_deg: -122.25,
            alt_m: Some(12.0),
        });
        let xmp = build_xmp_packet(&meta, 4000, 2000, true);
        assert!(xmp.contains("GPano:ProjectionType=\"equirectangular\""));
        assert!(xmp.contains("GPano:FullPanoWidthPixels=\"4000\""));
        assert!(xmp.contains("GPano:PoseHeadingDegrees=\"90\""));
        assert!(xmp.contains("exif:GPSLongitude=\"-122.25\""));
    }

    #[test]
    fn xmp_packet_includes_initial_view_heading_when_heading_set() {
        let with_heading = build_xmp_packet(
            &OutputMetadata {
                heading_deg: Some(90.0),
                ..Default::default()
            },
            4000,
            2000,
            true,
        );
        assert!(with_heading.contains("GPano:InitialViewHeadingDegrees=\"180\""));

        let without_heading = build_xmp_packet(&OutputMetadata::default(), 4000, 2000, true);
        assert!(!without_heading.contains("GPano:InitialViewHeadingDegrees"));

        // No heading, no GPano block at all (non-photosphere): never emitted.
        let non_photosphere = build_xmp_packet(
            &OutputMetadata {
                heading_deg: Some(90.0),
                ..Default::default()
            },
            4000,
            2000,
            false,
        );
        assert!(!non_photosphere.contains("GPano:InitialViewHeadingDegrees"));
    }

    /// InitialView{Heading,Pitch,Roll} are written together; pitch
    /// and roll pin the initial view to the horizon with no roll.
    #[test]
    fn xmp_packet_includes_initial_view_pitch_and_roll_zero_when_heading_set() {
        let with_heading = build_xmp_packet(
            &OutputMetadata {
                heading_deg: Some(90.0),
                ..Default::default()
            },
            4000,
            2000,
            true,
        );
        assert!(with_heading.contains("GPano:InitialViewPitchDegrees=\"0\""));
        assert!(with_heading.contains("GPano:InitialViewRollDegrees=\"0\""));

        let without_heading = build_xmp_packet(&OutputMetadata::default(), 4000, 2000, true);
        assert!(!without_heading.contains("GPano:InitialViewPitchDegrees"));
        assert!(!without_heading.contains("GPano:InitialViewRollDegrees"));

        let non_photosphere = build_xmp_packet(
            &OutputMetadata {
                heading_deg: Some(90.0),
                ..Default::default()
            },
            4000,
            2000,
            false,
        );
        assert!(!non_photosphere.contains("GPano:InitialViewPitchDegrees"));
        assert!(!non_photosphere.contains("GPano:InitialViewRollDegrees"));
    }

    /// An XMP packet over the JPEG APP1 payload cap
    /// (65502 bytes) cannot be embedded; the segment builder rejects it and
    /// the JPEG writers skip insertion instead of failing the export.
    #[test]
    fn jpeg_app1_rejects_packets_over_the_payload_cap() {
        let at_cap = " ".repeat(JPEG_XMP_APP1_MAX_PACKET_BYTES);
        assert!(jpeg_build_xmp_app1_segment(&at_cap).is_ok());
        let over_cap = " ".repeat(JPEG_XMP_APP1_MAX_PACKET_BYTES + 1);
        assert!(jpeg_build_xmp_app1_segment(&over_cap).is_err());
        assert!(jpeg_insert_xmp_app1(&make_test_jpeg_bytes(), &over_cap).is_err());
    }

    /// Partial panoramas: photosphere tags forced onto a partial
    /// canvas must describe the crop relative to a derived full-pano extent,
    /// not claim the crop is the whole sphere. Known case: a 6000x2000
    /// horizontally-full crop of a 6000x3000 sphere, centered vertically.
    #[test]
    fn xmp_packet_writes_partial_pano_gpano_fields_horizontally_full() {
        let xmp = build_xmp_packet(&OutputMetadata::default(), 6000, 2000, true);
        assert!(xmp.contains("GPano:FullPanoWidthPixels=\"6000\""));
        assert!(xmp.contains("GPano:FullPanoHeightPixels=\"3000\""));
        assert!(xmp.contains("GPano:CroppedAreaImageWidthPixels=\"6000\""));
        assert!(xmp.contains("GPano:CroppedAreaImageHeightPixels=\"2000\""));
        assert!(xmp.contains("GPano:CroppedAreaLeftPixels=\"0\""));
        assert!(xmp.contains("GPano:CroppedAreaTopPixels=\"500\""));
    }

    /// A 4:3 partial canvas cannot be horizontally full (3000 > 4000/2), so it
    /// is treated as vertically full: 6000x3000 with the crop centered
    /// horizontally.
    #[test]
    fn xmp_packet_writes_partial_pano_gpano_fields_vertically_full() {
        let xmp = build_xmp_packet(&OutputMetadata::default(), 4000, 3000, true);
        assert!(xmp.contains("GPano:FullPanoWidthPixels=\"6000\""));
        assert!(xmp.contains("GPano:FullPanoHeightPixels=\"3000\""));
        assert!(xmp.contains("GPano:CroppedAreaLeftPixels=\"1000\""));
        assert!(xmp.contains("GPano:CroppedAreaTopPixels=\"0\""));
    }

    /// Full 2:1 canvases keep the historical `full == cropped` values.
    #[test]
    fn xmp_packet_keeps_full_pano_values_for_two_to_one() {
        let xmp = build_xmp_packet(&OutputMetadata::default(), 6000, 3000, true);
        assert!(xmp.contains("GPano:FullPanoWidthPixels=\"6000\""));
        assert!(xmp.contains("GPano:FullPanoHeightPixels=\"3000\""));
        assert!(xmp.contains("GPano:CroppedAreaLeftPixels=\"0\""));
        assert!(xmp.contains("GPano:CroppedAreaTopPixels=\"0\""));
    }

    #[test]
    fn verify_expected_metadata_subset_accepts_partial_pano_gpano() {
        let expected = OutputMetadata::default();
        let actual = EmbeddedMetadata {
            format: Some(EmbeddedMetadataFormat::Jpeg),
            image_width: Some(6000),
            image_height: Some(2000),
            metadata: OutputMetadata::default(),
            gpano: GpanoMetadata {
                projection_type: Some("equirectangular".to_string()),
                use_panorama_viewer: Some(true),
                full_width_pixels: Some(6000),
                full_height_pixels: Some(3000),
                cropped_area_image_width_pixels: Some(6000),
                cropped_area_image_height_pixels: Some(2000),
                cropped_area_left_pixels: Some(0),
                cropped_area_top_pixels: Some(500),
                stitching_software: Some("AuraStitch".to_string()),
            },
        };
        verify_expected_metadata_subset(&actual, &expected, true).unwrap();
    }

    #[test]
    fn merge_xmp_packet_preserves_unrelated_attrs_and_children() {
        let existing = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="OtherTool">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:custom="urn:test" custom:KeepMe="yes" exif:GPSLatitude="1" xmlns:exif="http://ns.adobe.com/exif/1.0/">
   <custom:Child>Hello</custom:Child>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>
"#;
        let merged = merge_or_build_xmp_packet(
            Some(existing),
            &OutputMetadata {
                gps: Some(GpsMetadata {
                    lat_deg: 10.0,
                    lon_deg: 20.0,
                    alt_m: None,
                }),
                heading_deg: Some(30.0),
                pitch_deg: None,
                roll_deg: None,
            },
            4000,
            2000,
            true,
        )
        .unwrap();
        assert!(merged.contains("custom:KeepMe=\"yes\""));
        assert!(merged.contains("<custom:Child>Hello</custom:Child>"));
        assert!(merged.contains("exif:GPSLatitude=\"10\""));
        assert!(merged.contains("GPano:ProjectionType=\"equirectangular\""));
    }

    #[test]
    fn jpeg_xmp_insert_and_extract_roundtrips() {
        let jpeg_bytes = make_test_jpeg_bytes();
        let xmp = build_xmp_packet(&OutputMetadata::default(), 2, 2, false);
        let with = jpeg_insert_xmp_app1(&jpeg_bytes, &xmp).unwrap();
        let packets = jpeg_extract_xmp_packets(&with);
        assert_eq!(packets.len(), 1);
        let extracted = String::from_utf8(packets[0].clone()).unwrap();
        assert!(extracted.contains("x:xmpmeta"));
        assert!(extracted.contains("AuraStitch"));
    }

    #[test]
    fn jpeg_xmp_upsert_replaces_existing_packet_and_preserves_decode() {
        let jpeg_bytes = make_test_jpeg_bytes();
        let first = build_xmp_packet(&OutputMetadata::default(), 2, 2, false);
        let with_first = jpeg_insert_xmp_app1(&jpeg_bytes, &first).unwrap();
        let second = build_xmp_packet(
            &OutputMetadata {
                heading_deg: Some(42.0),
                ..Default::default()
            },
            2,
            2,
            true,
        );
        let with_second = jpeg_upsert_xmp_app1(&with_first, &second).unwrap();
        let packets = jpeg_extract_xmp_packets(&with_second);
        assert_eq!(packets.len(), 1);
        let extracted = String::from_utf8(packets[0].clone()).unwrap();
        assert!(extracted.contains("GPano:PoseHeadingDegrees=\"42\""));
        let img = image::load_from_memory(&with_second).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (2, 2));
    }

    #[test]
    fn parse_embedded_metadata_reads_subset() {
        let xmp = build_xmp_packet(
            &OutputMetadata {
                gps: Some(GpsMetadata {
                    lat_deg: 51.5,
                    lon_deg: -0.12,
                    alt_m: Some(35.0),
                }),
                heading_deg: Some(180.0),
                pitch_deg: Some(5.0),
                roll_deg: Some(-2.5),
            },
            4000,
            2000,
            true,
        );
        let parsed = parse_embedded_metadata_from_xmp(
            &xmp,
            EmbeddedMetadataFormat::Jpeg,
            Some(4000),
            Some(2000),
        );
        assert_eq!(parsed.metadata.heading_deg, Some(180.0));
        assert_eq!(parsed.metadata.pitch_deg, Some(5.0));
        assert_eq!(parsed.metadata.roll_deg, Some(-2.5));
        assert_eq!(parsed.metadata.gps.as_ref().unwrap().lat_deg, 51.5);
        assert!(parsed.photosphere_equirect());
        assert_eq!(parsed.gpano.full_width_pixels, Some(4000));
    }

    #[test]
    fn tiff_xmp_upsert_roundtrips_and_preserves_decode() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out.tiff");

        let w = 2u32;
        let h = 2u32;
        let rgb16 = vec![65535u16, 0, 0, 0, 65535, 0, 0, 0, 65535, 65535, 65535, 0];
        crate::export::formats::tiff::write_rgb16_tiff(
            &path,
            w,
            h,
            &rgb16,
            crate::export::options::TiffOptions::default(),
        )
        .unwrap();

        let original = std::fs::read(&path).unwrap();
        let xmp = build_xmp_packet(
            &OutputMetadata {
                heading_deg: Some(123.0),
                ..Default::default()
            },
            w,
            h,
            true,
        );
        let updated = tiff_upsert_xmp_tag(&original, &xmp).unwrap();
        std::fs::write(&path, &updated).unwrap();

        let extracted = tiff_extract_xmp_packet(&updated).unwrap().unwrap();
        assert!(extracted.contains("GPano:PoseHeadingDegrees=\"123\""));
        let dims = image::image_dimensions(&path).unwrap();
        assert_eq!(dims, (w, h));
    }

    #[test]
    fn write_and_read_embedded_metadata_roundtrip_for_jpeg() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("roundtrip.jpg");
        std::fs::write(&path, make_test_jpeg_bytes()).unwrap();

        let out = write_embedded_metadata(
            &path,
            &OutputMetadata {
                gps: Some(GpsMetadata {
                    lat_deg: 37.0,
                    lon_deg: -122.0,
                    alt_m: Some(4.0),
                }),
                heading_deg: Some(90.0),
                pitch_deg: Some(1.0),
                roll_deg: Some(2.0),
            },
            true,
        )
        .unwrap();
        assert_eq!(out.metadata.heading_deg, Some(90.0));
        assert_eq!(out.metadata.pitch_deg, Some(1.0));
        assert_eq!(out.metadata.roll_deg, Some(2.0));
        assert!(out.photosphere_equirect());
        assert_eq!(out.image_width, Some(2));
        assert_eq!(out.image_height, Some(2));
    }

    #[test]
    fn next_backup_path_adds_numeric_suffixes_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.jpg");
        std::fs::write(&path, b"x").unwrap();

        let bak0 = next_backup_path(&path);
        assert_eq!(bak0.file_name().unwrap().to_string_lossy(), "out.jpg.bak");
        std::fs::write(&bak0, b"bak0").unwrap();

        let bak1 = next_backup_path(&path);
        assert_eq!(bak1.file_name().unwrap().to_string_lossy(), "out.jpg.bak.1");
        std::fs::write(&bak1, b"bak1").unwrap();

        let bak2 = next_backup_path(&path);
        assert_eq!(bak2.file_name().unwrap().to_string_lossy(), "out.jpg.bak.2");
    }

    #[test]
    fn verify_expected_metadata_subset_accepts_matching_values() {
        let expected = OutputMetadata {
            gps: Some(GpsMetadata {
                lat_deg: 1.0,
                lon_deg: 2.0,
                alt_m: Some(3.0),
            }),
            heading_deg: Some(10.0),
            pitch_deg: Some(4.0),
            roll_deg: Some(-2.0),
        };
        let actual = EmbeddedMetadata {
            format: Some(EmbeddedMetadataFormat::Jpeg),
            image_width: Some(4000),
            image_height: Some(2000),
            metadata: expected.clone(),
            gpano: GpanoMetadata {
                projection_type: Some("equirectangular".to_string()),
                use_panorama_viewer: Some(true),
                full_width_pixels: Some(4000),
                full_height_pixels: Some(2000),
                cropped_area_image_width_pixels: Some(4000),
                cropped_area_image_height_pixels: Some(2000),
                cropped_area_left_pixels: Some(0),
                cropped_area_top_pixels: Some(0),
                stitching_software: Some("AuraStitch".to_string()),
            },
        };
        verify_expected_metadata_subset(&actual, &expected, true).unwrap();
    }
}

#[cfg(test)]
mod itxt_tests {
    use super::*;

    fn chunk(typ: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(typ);
        out.extend_from_slice(data);
        // CRC is not validated by the extractor; 4 placeholder bytes.
        out.extend_from_slice(&[0, 0, 0, 0]);
        out
    }

    fn png_with_itxt(data: &[u8]) -> Vec<u8> {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&chunk(b"iTXt", data));
        png.extend_from_slice(&chunk(b"IEND", &[]));
        png
    }

    fn itxt_payload(language: &[u8], translated: &[u8], text: &[u8]) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(b"XML:com.adobe.xmp");
        d.push(0); // keyword terminator
        d.push(0); // compression flag = 0 (uncompressed)
        d.push(0); // compression method
        d.extend_from_slice(language);
        d.push(0);
        d.extend_from_slice(translated);
        d.push(0);
        d.extend_from_slice(text);
        d
    }

    /// A non-empty LANGUAGE tag previously shifted the text parse into the
    /// translated-keyword field (stray NULs prefixed the result); exiftool-
    /// style tagged chunks now parse at the fixed offsets.
    #[test]
    fn itxt_with_language_tag_and_translated_keyword_extracts_text() {
        let png = png_with_itxt(&itxt_payload(
            b"en-US",
            b"XMP",
            b"<x:xmpmeta>hello</x:xmpmeta>",
        ));
        let xmp = png_extract_xmp_itxt(&png).unwrap().unwrap();
        assert_eq!(xmp, "<x:xmpmeta>hello</x:xmpmeta>");
    }

    #[test]
    fn itxt_empty_language_and_translated_extracts_text() {
        let png = png_with_itxt(&itxt_payload(b"", b"", b"plain"));
        assert_eq!(png_extract_xmp_itxt(&png).unwrap().unwrap(), "plain");
    }

    /// A compressed chunk (flag = 1) must be REJECTED as unsupported — the
    /// old NUL-counting read the method byte as the flag, so compressed
    /// chunks slipped through and failed later as "not valid UTF-8".
    #[test]
    fn itxt_compressed_chunk_is_rejected_as_unsupported() {
        let mut d = itxt_payload(b"", b"", b"ignored");
        d[18] = 1; // compression flag byte (keyword_end + 1; keyword is 17 bytes)
        let png = png_with_itxt(&d);
        let err = png_extract_xmp_itxt(&png).unwrap_err();
        assert!(format!("{err}").contains("compressed"));
    }
}
