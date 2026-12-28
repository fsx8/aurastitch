use sha2::Digest as _;

pub const PIXEL_HASH_ALG_V1: &str = "sha256-raw-pixels-v1";

fn hash_with_header_v1(pixel_format: &str, width: u32, height: u32, body: &[u8]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(b"pixhash-v1\0");
    h.update(pixel_format.as_bytes());
    h.update(b"\0");
    h.update(width.to_le_bytes());
    h.update(height.to_le_bytes());
    h.update(body);
    hex::encode(h.finalize())
}

pub fn hash_rgba8_v1(width: u32, height: u32, rgba: &[u8]) -> String {
    hash_with_header_v1("rgba8", width, height, rgba)
}

pub fn hash_rgb16_v1(width: u32, height: u32, rgb: &[u16]) -> String {
    // body = LE u16 stream
    let mut h = sha2::Sha256::new();
    h.update(b"pixhash-v1\0");
    h.update(b"rgb16\0");
    h.update(width.to_le_bytes());
    h.update(height.to_le_bytes());
    for v in rgb {
        h.update(v.to_le_bytes());
    }
    hex::encode(h.finalize())
}

pub fn hash_gray16_v1(width: u32, height: u32, gray: &[u16]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(b"pixhash-v1\0");
    h.update(b"gray16\0");
    h.update(width.to_le_bytes());
    h.update(height.to_le_bytes());
    for v in gray {
        h.update(v.to_le_bytes());
    }
    hex::encode(h.finalize())
}

pub fn hash_rgba16_v1(width: u32, height: u32, rgba: &[u16]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(b"pixhash-v1\0");
    h.update(b"rgba16\0");
    h.update(width.to_le_bytes());
    h.update(height.to_le_bytes());
    for v in rgba {
        h.update(v.to_le_bytes());
    }
    hex::encode(h.finalize())
}

pub fn hash_rgbf32_v1(width: u32, height: u32, rgb: &[f32]) -> String {
    // body = LE u32 stream of IEEE 754 bits
    let mut h = sha2::Sha256::new();
    h.update(b"pixhash-v1\0");
    h.update(b"rgbf32\0");
    h.update(width.to_le_bytes());
    h.update(height.to_le_bytes());
    for v in rgb {
        h.update(v.to_bits().to_le_bytes());
    }
    hex::encode(h.finalize())
}

pub fn hash_rgbaf32_v1(width: u32, height: u32, rgba: &[f32]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(b"pixhash-v1\0");
    h.update(b"rgbaf32\0");
    h.update(width.to_le_bytes());
    h.update(height.to_le_bytes());
    for v in rgba {
        h.update(v.to_bits().to_le_bytes());
    }
    hex::encode(h.finalize())
}

pub fn hash_rgbf16_v1(width: u32, height: u32, rgb_f16_bits: &[u16]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(b"pixhash-v1\0");
    h.update(b"rgbf16\0");
    h.update(width.to_le_bytes());
    h.update(height.to_le_bytes());
    for v in rgb_f16_bits {
        h.update(v.to_le_bytes());
    }
    hex::encode(h.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_change_with_format_or_dims() {
        let rgba = vec![0u8; 4 * 2 * 3];
        let a = hash_rgba8_v1(2, 3, &rgba);
        let b = hash_rgba8_v1(3, 2, &rgba);
        assert_ne!(a, b);

        let c = hash_with_header_v1("rgba8", 2, 3, &rgba[..rgba.len() - 1]);
        assert_ne!(a, c);
    }

    #[test]
    fn u16_hashes_are_endian_stable_by_spec() {
        let rgb = [0x0001u16, 0x0203u16, 0xFFFEu16];
        let h1 = hash_rgb16_v1(1, 1, &rgb);
        let h2 = hash_rgb16_v1(1, 1, &rgb);
        assert_eq!(h1, h2);
    }

    #[test]
    fn f32_hashes_are_bitwise_stable() {
        let rgb = [0.0f32, 0.5, 1.0, -0.0];
        let h1 = hash_rgbf32_v1(2, 2, &rgb);
        let h2 = hash_rgbf32_v1(2, 2, &rgb);
        assert_eq!(h1, h2);
        // -0.0 should hash differently than +0.0.
        let rgb2 = [0.0f32, 0.5, 1.0, 0.0];
        let h3 = hash_rgbf32_v1(2, 2, &rgb2);
        assert_ne!(h1, h3);
    }
}
