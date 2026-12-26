use aurastitch_core::color::{transfer::linear_f32_to_srgb_u8, DisplayIccProfile, ViewTransform};

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn make_linear_rgb_grid(w: u32, h: u32, max: f32) -> Vec<[f32; 3]> {
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let fx = if w <= 1 {
                0.0
            } else {
                (x as f32) / ((w - 1) as f32)
            };
            let fy = if h <= 1 {
                0.0
            } else {
                (y as f32) / ((h - 1) as f32)
            };
            let r = fx * max;
            let g = fy * max;
            let b = (1.0 - fx) * (1.0 - fy) * max;
            out.push([r, g, b]);
        }
    }
    out
}

fn apply_view_and_encode_srgb_u8(pixels: &[[f32; 3]], view: ViewTransform) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 3);
    for &p in pixels {
        let v = view.apply_linear_rgb(p);
        out.push(linear_f32_to_srgb_u8(v[0]));
        out.push(linear_f32_to_srgb_u8(v[1]));
        out.push(linear_f32_to_srgb_u8(v[2]));
    }
    out
}

fn sample_rgb(bytes: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let idx = ((y * w + x) as usize) * 3;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2]]
}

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

fn s15(v: f32) -> [u8; 4] {
    ((v * 65536.0).round() as i32).to_be_bytes()
}

fn xyz_tag(x: f32, y: f32, z: f32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"XYZ ");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&s15(x));
    out.extend_from_slice(&s15(y));
    out.extend_from_slice(&s15(z));
    pad4(out)
}

fn para_curve_tag_srgb() -> Vec<u8> {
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

fn desc_tag(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"desc");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&be32((name.len() + 1) as u32));
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    pad4(out)
}

fn make_srgb_monitor_profile() -> Vec<u8> {
    let sig = |s: &str| {
        let bytes = s.as_bytes();
        [bytes[0], bytes[1], bytes[2], bytes[3]]
    };
    let matrix = [
        [0.436_074_7, 0.385_064_9, 0.143_080_4],
        [0.222_504_5, 0.716_878_6, 0.060_616_9],
        [0.013_932_2, 0.097_104_5, 0.714_173_3],
    ];
    let curve = para_curve_tag_srgb();
    let tags: Vec<([u8; 4], Vec<u8>)> = vec![
        (sig("desc"), desc_tag("sRGB Test Monitor")),
        (
            sig("rXYZ"),
            xyz_tag(matrix[0][0], matrix[1][0], matrix[2][0]),
        ),
        (
            sig("gXYZ"),
            xyz_tag(matrix[0][1], matrix[1][1], matrix[2][1]),
        ),
        (
            sig("bXYZ"),
            xyz_tag(matrix[0][2], matrix[1][2], matrix[2][2]),
        ),
        (sig("rTRC"), curve.clone()),
        (sig("gTRC"), curve.clone()),
        (sig("bTRC"), curve.clone()),
    ];

    let tag_count = tags.len();
    let mut header = vec![0u8; 128];
    header[12..16].copy_from_slice(b"mntr");
    header[16..20].copy_from_slice(b"RGB ");
    header[20..24].copy_from_slice(b"XYZ ");
    header[36..40].copy_from_slice(b"acsp");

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

#[test]
fn color_fixture_sdr_aces_fitted_is_stable() {
    let pix = make_linear_rgb_grid(48, 24, 1.0);
    let bytes = apply_view_and_encode_srgb_u8(&pix, ViewTransform::AcesFittedSdr);

    for (x, y, expected) in [
        (0, 0, [0, 0, 204]),
        (47, 0, [216, 0, 9]),
        (0, 23, [90, 207, 47]),
        (47, 23, [209, 206, 64]),
        (24, 12, [166, 167, 118]),
    ] {
        assert_eq!(
            sample_rgb(&bytes, 48, x, y),
            expected,
            "sample mismatch at ({x},{y})"
        );
    }

    if std::env::var("DUMP_COLOR_FIXTURES").is_ok() {
        eprintln!("SDR samples:");
        for (x, y) in [(0, 0), (47, 0), (0, 23), (47, 23), (24, 12)] {
            eprintln!("  ({x},{y}) = {:?}", sample_rgb(&bytes, 48, x, y));
        }
    }
    // If this changes, it indicates a color-pipeline regression.
    // Update intentionally, and document why.
    assert_eq!(
        sha256_hex(&bytes),
        "6308b585842f43ff43e6ef18adeb8589b481feebc2b0492415042563c8bfc162"
    );
}

#[test]
fn color_fixture_hdr_aces_fitted_is_stable() {
    // Include HDR values to exercise highlight compression.
    let pix = make_linear_rgb_grid(48, 24, 16.0);
    let bytes = apply_view_and_encode_srgb_u8(&pix, ViewTransform::AcesFittedSdr);

    for (x, y, expected) in [
        (0, 0, [216, 100, 255]),
        (47, 0, [255, 211, 152]),
        (0, 23, [246, 254, 232]),
        (47, 23, [255, 254, 236]),
        (24, 12, [251, 251, 246]),
    ] {
        assert_eq!(
            sample_rgb(&bytes, 48, x, y),
            expected,
            "sample mismatch at ({x},{y})"
        );
    }

    if std::env::var("DUMP_COLOR_FIXTURES").is_ok() {
        eprintln!("HDR samples:");
        for (x, y) in [(0, 0), (47, 0), (0, 23), (47, 23), (24, 12)] {
            eprintln!("  ({x},{y}) = {:?}", sample_rgb(&bytes, 48, x, y));
        }
    }
    assert_eq!(
        sha256_hex(&bytes),
        "17073530c9fa2fbc0203960ae9e00ad9c08337c909781fdf52cfe84f604920e0"
    );
}

#[test]
fn color_fixture_monitor_icc_preview_transform_is_stable() {
    let pix = make_linear_rgb_grid(48, 24, 1.0);
    let rgb = apply_view_and_encode_srgb_u8(&pix, ViewTransform::AcesFittedSdr);
    let mut rgba = Vec::with_capacity((rgb.len() / 3) * 4);
    for chunk in rgb.as_chunks::<3>().0 {
        rgba.extend_from_slice(chunk);
        rgba.push(255);
    }

    let profile = DisplayIccProfile::from_icc_bytes(&make_srgb_monitor_profile()).unwrap();
    profile.apply_to_srgb_rgba8(&mut rgba);

    let bytes: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| [px[0], px[1], px[2]])
        .collect();

    if std::env::var("DUMP_COLOR_FIXTURES").is_ok() {
        eprintln!("Monitor ICC samples:");
        for (x, y) in [(0, 0), (47, 0), (0, 23), (47, 23), (24, 12)] {
            eprintln!("  ({x},{y}) = {:?}", sample_rgb(&bytes, 48, x, y));
        }
        eprintln!("Monitor ICC hash: {}", sha256_hex(&bytes));
    }

    for (x, y, expected) in [
        (0, 0, [0, 0, 204]),
        (47, 0, [216, 0, 9]),
        (0, 23, [90, 207, 47]),
        (47, 23, [209, 206, 64]),
        (24, 12, [166, 167, 118]),
    ] {
        assert_eq!(
            sample_rgb(&bytes, 48, x, y),
            expected,
            "sample mismatch at ({x},{y})"
        );
    }

    assert_eq!(
        sha256_hex(&bytes),
        "6308b585842f43ff43e6ef18adeb8589b481feebc2b0492415042563c8bfc162"
    );
}
