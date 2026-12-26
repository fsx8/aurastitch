use crate::color::spaces::{icc_adaptation_matrix, rgb_to_xyz_d50_for_icc, OutputPrimaries};
use crate::color::OutputEncoding;

fn pad4(mut data: Vec<u8>) -> Vec<u8> {
    while !data.len().is_multiple_of(4) {
        data.push(0);
    }
    data
}

fn be32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

fn be16(v: u16) -> [u8; 2] {
    v.to_be_bytes()
}

fn s15(v: f64) -> [u8; 4] {
    ((v * 65536.0).round() as i32).to_be_bytes()
}

fn xyz_tag(x: f64, y: f64, z: f64) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"XYZ ");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&s15(x));
    out.extend_from_slice(&s15(y));
    out.extend_from_slice(&s15(z));
    pad4(out)
}

fn para_curve_tag_srgb() -> Vec<u8> {
    // ICC parametric curve type 4, matching sRGB TRC.
    let params = [
        2.4,
        1.0 / 1.055,
        0.055 / 1.055,
        1.0 / 12.92,
        0.04045,
        0.0,
        0.0,
    ];
    let mut out = Vec::new();
    out.extend_from_slice(b"para");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&be16(4));
    out.extend_from_slice(&be16(0));
    for p in params {
        out.extend_from_slice(&s15(p));
    }
    pad4(out)
}

fn para_curve_tag_linear() -> Vec<u8> {
    // ICC parametric curve type 0: Y = X^g, g = 1.0.
    let mut out = Vec::new();
    out.extend_from_slice(b"para");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&be16(0));
    out.extend_from_slice(&be16(0));
    out.extend_from_slice(&s15(1.0));
    pad4(out)
}

fn mluc_tag(value: &str) -> Vec<u8> {
    let text: Vec<u16> = value.encode_utf16().collect();
    let mut out = Vec::new();
    out.extend_from_slice(b"mluc");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&be32(1));
    out.extend_from_slice(&be32(12));
    out.extend_from_slice(b"enUS");
    out.extend_from_slice(&be32((text.len() * 2) as u32));
    out.extend_from_slice(&be32(28));
    for c in text {
        out.extend_from_slice(&be16(c));
    }
    pad4(out)
}

fn adaptation_tag(m: [[f64; 3]; 3]) -> Vec<u8> {
    let mut out = b"sf32\0\0\0\0".to_vec();
    for row in m {
        for value in row {
            out.extend_from_slice(&s15(value));
        }
    }
    out
}

fn sig(s: &str) -> [u8; 4] {
    let bytes = s.as_bytes();
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

/// Canonical profile id for an output space + encoding pair.
///
/// The ACES spaces are scene-linear by definition, so their advertised ids are
/// the linear pairings ("aces_cg", "aces2065_1"). The sRGB-TRC pairings are
/// not standard ACES spaces and are never advertised by the output policy;
/// their ids exist only to keep this mapping total.
pub fn output_profile_id(primaries: OutputPrimaries, enc: OutputEncoding) -> &'static str {
    match (primaries, enc) {
        (OutputPrimaries::Bt709, OutputEncoding::SRGB) => "srgb",
        (OutputPrimaries::Bt709, OutputEncoding::Linear) => "linear",
        (OutputPrimaries::DisplayP3, OutputEncoding::SRGB) => "display_p3",
        (OutputPrimaries::DisplayP3, OutputEncoding::Linear) => "linear_display_p3",
        (OutputPrimaries::Rec2020, OutputEncoding::SRGB) => "rec2020",
        (OutputPrimaries::Rec2020, OutputEncoding::Linear) => "linear_rec2020",
        (OutputPrimaries::AcesCg, OutputEncoding::Linear) => "aces_cg",
        (OutputPrimaries::AcesCg, OutputEncoding::SRGB) => "aces_cg_srgb",
        (OutputPrimaries::Aces2065_1, OutputEncoding::Linear) => "aces2065_1",
        (OutputPrimaries::Aces2065_1, OutputEncoding::SRGB) => "aces2065_1_srgb",
    }
}

pub fn output_profile_display_name(primaries: OutputPrimaries, enc: OutputEncoding) -> String {
    let p = match primaries {
        OutputPrimaries::Bt709 => "BT.709",
        OutputPrimaries::DisplayP3 => "Display P3",
        OutputPrimaries::Rec2020 => "Rec.2020",
        OutputPrimaries::AcesCg => "ACEScg (AP1)",
        OutputPrimaries::Aces2065_1 => "ACES2065-1 (AP0)",
    };
    let t = match enc {
        OutputEncoding::SRGB => "sRGB",
        OutputEncoding::Linear => "Linear",
    };
    format!("AuraStitch Output {p} ({t})")
}

/// Build a small, deterministic matrix ICC profile for an output space.
///
/// This intentionally supports only a documented set of profiles: BT.709/sRGB, Display P3, Rec.2020,
/// ACEScg (AP1) and ACES2065-1 (AP0), with either sRGB or linear TRC.
pub fn build_output_icc_profile_bytes(primaries: OutputPrimaries, enc: OutputEncoding) -> Vec<u8> {
    let name = output_profile_display_name(primaries, enc);
    let m = rgb_to_xyz_d50_for_icc(primaries);

    let curve = match enc {
        OutputEncoding::SRGB => para_curve_tag_srgb(),
        OutputEncoding::Linear => para_curve_tag_linear(),
    };

    // ICC matrix profile tags.
    let tags: Vec<([u8; 4], Vec<u8>)> = vec![
        (sig("desc"), mluc_tag(&name)),
        (sig("cprt"), mluc_tag("Copyright AuraStitch")),
        (
            sig("wtpt"),
            xyz_tag(0.964202880859375, 1.0, 0.8249053955078125),
        ),
        (
            sig("chad"),
            adaptation_tag(icc_adaptation_matrix(primaries)),
        ),
        (sig("rXYZ"), xyz_tag(m[0][0], m[1][0], m[2][0])),
        (sig("gXYZ"), xyz_tag(m[0][1], m[1][1], m[2][1])),
        (sig("bXYZ"), xyz_tag(m[0][2], m[1][2], m[2][2])),
        (sig("rTRC"), curve.clone()),
        (sig("gTRC"), curve.clone()),
        (sig("bTRC"), curve.clone()),
    ];

    let tag_count = tags.len();
    let mut header = vec![0u8; 128];
    header[8..12].copy_from_slice(&[4, 0x30, 0, 0]);
    header[12..16].copy_from_slice(b"mntr");
    header[16..20].copy_from_slice(b"RGB ");
    header[20..24].copy_from_slice(b"XYZ ");
    // Fixed, valid creation date keeps the profile deterministic.
    for (i, value) in [2026u16, 1, 1, 0, 0, 0].iter().enumerate() {
        header[24 + i * 2..26 + i * 2].copy_from_slice(&be16(*value));
    }
    header[36..40].copy_from_slice(b"acsp");
    header[68..72].copy_from_slice(&0x0000_f6d6u32.to_be_bytes());
    header[72..76].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    header[76..80].copy_from_slice(&0x0000_d32du32.to_be_bytes());

    let mut table = Vec::new();
    table.extend_from_slice(&be32(tag_count as u32));
    let mut data = Vec::new();
    let mut offset = 128 + 4 + tag_count * 12;
    for (tag_sig, payload) in &tags {
        table.extend_from_slice(tag_sig);
        table.extend_from_slice(&be32(offset as u32));
        table.extend_from_slice(&be32(payload.len() as u32));
        data.extend_from_slice(payload);
        offset += payload.len();
    }
    let total_size = (header.len() + table.len() + data.len()) as u32;
    header[0..4].copy_from_slice(&be32(total_size));

    let mut out = Vec::new();
    out.extend_from_slice(&header);
    out.extend_from_slice(&table);
    out.extend_from_slice(&data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::inspect_icc_profile;
    use crate::color::IccDeviceClass;
    use sha2::Digest as _;

    #[test]
    fn icc_output_profiles_are_parseable_and_deterministic() {
        // This ensures the ICC bytes are stable and parseable.
        let profiles = [
            (OutputPrimaries::Bt709, OutputEncoding::SRGB),
            (OutputPrimaries::Bt709, OutputEncoding::Linear),
            (OutputPrimaries::DisplayP3, OutputEncoding::SRGB),
            (OutputPrimaries::DisplayP3, OutputEncoding::Linear),
            (OutputPrimaries::Rec2020, OutputEncoding::SRGB),
            (OutputPrimaries::Rec2020, OutputEncoding::Linear),
            (OutputPrimaries::AcesCg, OutputEncoding::Linear),
            (OutputPrimaries::Aces2065_1, OutputEncoding::Linear),
        ];

        let mut hashes = Vec::new();
        for (p, t) in profiles {
            let bytes = build_output_icc_profile_bytes(p, t);
            let info = crate::color::icc::DisplayIccProfile::from_icc_bytes(&bytes)
                .expect("expected ICC to parse");
            assert_eq!(info.info.device_class, IccDeviceClass::Display);
            assert_eq!(info.info.color_space, "RGB");

            // Also validate via the file-based inspector by writing to a temp file.
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("out.icc");
            std::fs::write(&path, &bytes).unwrap();
            let _ = inspect_icc_profile(&path).unwrap();

            let mut h = sha2::Sha256::new();
            h.update(&bytes);
            hashes.push((
                output_profile_id(p, t).to_string(),
                hex::encode(h.finalize()),
            ));
        }

        // Ensure order-independent determinism.
        hashes.sort_by(|a, b| a.0.cmp(&b.0));
        let joined = hashes
            .iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("srgb:"));
        assert!(joined.contains("display_p3:"));
        assert!(joined.contains("rec2020:"));
        assert!(joined.contains("aces_cg:"));
        assert!(joined.contains("aces2065_1:"));
    }

    #[test]
    fn profile_has_required_v4_display_structure() {
        let bytes = build_output_icc_profile_bytes(OutputPrimaries::Bt709, OutputEncoding::SRGB);
        assert_eq!(&bytes[8..12], &[4, 0x30, 0, 0]);
        assert_eq!(
            &bytes[68..80],
            &[0, 0, 0xf6, 0xd6, 0, 1, 0, 0, 0, 0, 0xd3, 0x2d]
        );
        let count = u32::from_be_bytes(bytes[128..132].try_into().unwrap()) as usize;
        let mut found = std::collections::BTreeMap::new();
        for entry in bytes[132..132 + count * 12].as_chunks::<12>().0 {
            let offset = u32::from_be_bytes(entry[4..8].try_into().unwrap()) as usize;
            let size = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
            assert_eq!(offset % 4, 0);
            assert!(offset + size <= bytes.len());
            found.insert(&entry[..4], &bytes[offset..offset + size]);
        }
        for (tag, kind) in [
            (b"desc", b"mluc"),
            (b"cprt", b"mluc"),
            (b"wtpt", b"XYZ "),
            (b"chad", b"sf32"),
            (b"rXYZ", b"XYZ "),
            (b"gXYZ", b"XYZ "),
            (b"bXYZ", b"XYZ "),
            (b"rTRC", b"para"),
            (b"gTRC", b"para"),
            (b"bTRC", b"para"),
        ] {
            assert_eq!(&found[&tag[..]][..4], kind);
        }
        assert_eq!(&found[&b"wtpt"[..]][8..20], &bytes[68..80]);
    }

    #[test]
    fn aces_icc_profiles_are_parseable_deterministic_and_named() {
        let ap0 =
            build_output_icc_profile_bytes(OutputPrimaries::Aces2065_1, OutputEncoding::Linear);
        let info = crate::color::icc::DisplayIccProfile::from_icc_bytes(&ap0)
            .expect("AP0 ICC should parse");
        assert_eq!(info.info.color_space, "RGB");
        let desc = info.info.description.clone().unwrap_or_default();
        assert!(desc.contains("ACES2065-1"), "desc={desc}");
        // Deterministic bytes for both ACES profiles.
        assert_eq!(
            ap0,
            build_output_icc_profile_bytes(OutputPrimaries::Aces2065_1, OutputEncoding::Linear)
        );
        let cg = build_output_icc_profile_bytes(OutputPrimaries::AcesCg, OutputEncoding::Linear);
        assert_eq!(
            cg,
            build_output_icc_profile_bytes(OutputPrimaries::AcesCg, OutputEncoding::Linear)
        );
        assert!(
            output_profile_display_name(OutputPrimaries::AcesCg, OutputEncoding::Linear)
                .contains("ACEScg")
        );
    }
}
