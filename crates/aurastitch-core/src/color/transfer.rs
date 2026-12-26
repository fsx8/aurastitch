/// sRGB decode of an 8-bit code value. A table of the exact formula below:
/// identical results, without a `powf` per sample on the render hot path.
#[inline]
pub fn srgb_u8_to_linear_f32(v: u8) -> f32 {
    static LUT: std::sync::LazyLock<[f32; 256]> =
        std::sync::LazyLock::new(|| std::array::from_fn(|i| srgb_u8_to_linear_f32_exact(i as u8)));
    LUT[usize::from(v)]
}

fn srgb_u8_to_linear_f32_exact(v: u8) -> f32 {
    let x = (v as f32) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

pub fn srgb_f32_to_linear_f32(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Table-driven 8-bit sRGB encode (2026-12-09 render-speed work: three
/// `powf` per output pixel). [`linear_f32_to_srgb_u8_exact`] is monotone
/// non-decreasing over every `f32` in `[0, 1]` (checked exhaustively by
/// `srgb_u8_thresholds_match_the_formula_on_every_f32`), so its code for
/// `x` is the number of codes whose smallest input is at most `x`:
/// `THRESHOLDS[k - 1]` is the least `f32` the formula maps to `k`. NaN and
/// values below the first threshold give 0, as the formula does.
pub fn linear_f32_to_srgb_u8(x: f32) -> u8 {
    static THRESHOLDS: std::sync::LazyLock<[f32; 255]> =
        std::sync::LazyLock::new(|| std::array::from_fn(|k| srgb_u8_threshold(k as u8 + 1)));
    THRESHOLDS.partition_point(|&threshold| threshold <= x) as u8
}

/// The least `f32` in `(0, 1]` that [`linear_f32_to_srgb_u8_exact`] maps to
/// `code` (>= 1), by bisection over the ordered bit patterns.
fn srgb_u8_threshold(code: u8) -> f32 {
    let (mut low, mut high) = (0u32, 1.0f32.to_bits());
    // Invariant: the formula maps `low` below `code` and `high` to `code` or more.
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        if linear_f32_to_srgb_u8_exact(f32::from_bits(mid)) >= code {
            high = mid;
        } else {
            low = mid;
        }
    }
    f32::from_bits(high)
}

/// The direct formula behind [`linear_f32_to_srgb_u8`].
pub fn linear_f32_to_srgb_u8_exact(x: f32) -> u8 {
    let x = x.clamp(0.0, 1.0);
    let y = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (y * 255.0).round().clamp(0.0, 255.0) as u8
}

/// sRGB encode without quantization: scene-linear [0, 1] -> encoded [0, 1]
/// (the continuous counterpart of [`linear_f32_to_srgb_u8`], for paths that
/// keep working in code space, e.g. the default exposure-fusion recipe's
/// gamma-domain fusion).
pub fn linear_f32_to_srgb_f32(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// Table-driven sRGB decode of a 16-bit code (2026-12-09 render-speed
/// work): every entry is [`srgb_u16_to_linear_f32_exact`] of its index, so
/// the result is bit-identical to the direct formula. The quality render's
/// bilinear sampler decodes 12 codes per sample on 16-bit sources, where
/// the direct `powf` was the largest single render hotspot (~27% of busy
/// CPU on VV-006). 256 KiB, built once on first use.
pub fn srgb_u16_to_linear_f32(v: u16) -> f32 {
    srgb_u16_to_linear_table()[usize::from(v)]
}

/// The 65536-entry table behind [`srgb_u16_to_linear_f32`], for hot loops
/// that resolve it once instead of per code.
pub fn srgb_u16_to_linear_table() -> &'static [f32; 65536] {
    static LUT: std::sync::LazyLock<Box<[f32; 65536]>> = std::sync::LazyLock::new(|| {
        let mut table = Box::new([0.0f32; 65536]);
        for (v, entry) in table.iter_mut().enumerate() {
            *entry = srgb_u16_to_linear_f32_exact(v as u16);
        }
        table
    });
    &LUT
}

fn srgb_u16_to_linear_f32_exact(v: u16) -> f32 {
    let x = (v as f32) / 65535.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_f32_to_srgb_u16(x: f32) -> u16 {
    let x = x.clamp(0.0, 1.0);
    let y = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (y * 65535.0).round().clamp(0.0, 65535.0) as u16
}

pub fn linear_u16_to_linear_f32(v: u16) -> f32 {
    (v as f32) / 65535.0
}

pub fn linear_f32_to_linear_u16(x: f32) -> u16 {
    (x.clamp(0.0, 1.0) * 65535.0).round().clamp(0.0, 65535.0) as u16
}

#[cfg(test)]
mod tests {

    #[test]
    fn srgb_u8_table_matches_the_formula_near_every_threshold() {
        let specials = [
            f32::NAN,
            f32::NEG_INFINITY,
            f32::INFINITY,
            -1.0,
            -0.0,
            0.0,
            f32::MIN_POSITIVE,
            0.0031308,
            0.5,
            1.0,
            1.5,
        ];
        for x in specials {
            assert_eq!(
                linear_f32_to_srgb_u8(x),
                linear_f32_to_srgb_u8_exact(x),
                "{x}"
            );
        }
        for code in 1..=255u8 {
            let bits = srgb_u8_threshold(code).to_bits();
            for b in bits.saturating_sub(64)..=bits + 64 {
                let x = f32::from_bits(b);
                assert_eq!(
                    linear_f32_to_srgb_u8(x),
                    linear_f32_to_srgb_u8_exact(x),
                    "{x}"
                );
            }
        }
    }

    /// Exhaustive monotonicity check behind the table (every f32 in [0, 1];
    /// ~1e9 evaluations, run in release: `cargo test -p aurastitch-core
    /// --release --lib srgb_u8_thresholds -- --ignored`).
    #[test]
    #[ignore]
    fn srgb_u8_thresholds_match_the_formula_on_every_f32() {
        use rayon::prelude::*;
        let mismatches: u64 = (0..=1.0f32.to_bits() >> 16)
            .into_par_iter()
            .map(|hi| {
                (0..=0xffffu32)
                    .map(|lo| f32::from_bits(hi << 16 | lo))
                    .filter(|x| *x <= 1.0)
                    .filter(|&x| linear_f32_to_srgb_u8(x) != linear_f32_to_srgb_u8_exact(x))
                    .count() as u64
            })
            .sum();
        assert_eq!(mismatches, 0);
    }

    use super::*;

    #[test]
    fn srgb_u8_table_matches_the_formula_bit_for_bit() {
        for v in 0..=255u8 {
            assert_eq!(
                srgb_u8_to_linear_f32(v).to_bits(),
                srgb_u8_to_linear_f32_exact(v).to_bits()
            );
        }
    }

    #[test]
    fn srgb_u16_table_matches_the_formula_bit_for_bit() {
        for v in 0..=u16::MAX {
            assert_eq!(
                srgb_u16_to_linear_f32(v).to_bits(),
                srgb_u16_to_linear_f32_exact(v).to_bits()
            );
        }
    }

    #[test]
    fn srgb_transfer_known_points() {
        assert_eq!(linear_f32_to_srgb_u8(0.0), 0);
        assert_eq!(linear_f32_to_srgb_u8(1.0), 255);

        let mid = srgb_u8_to_linear_f32(128);
        assert!(mid > 0.2 && mid < 0.3, "mid={mid}");

        let v = 64u8;
        let lin = srgb_u8_to_linear_f32(v);
        let out = linear_f32_to_srgb_u8(lin);
        assert!((out as i32 - v as i32).abs() <= 1);
    }

    /// The unquantized encode agrees with the u8 encoder within half a code
    /// step everywhere and round-trips through the decode at every u8 code.
    #[test]
    fn linear_f32_to_srgb_f32_matches_u8_encoder() {
        for code in 0..=255u8 {
            let lin = srgb_u8_to_linear_f32(code);
            let enc = linear_f32_to_srgb_f32(lin);
            // encode(decode(code)) recovers code/255 within rounding noise.
            assert!(
                (f64::from(enc) * 255.0 - f64::from(code)).abs() < 1.0,
                "code={code} enc*255={}",
                f64::from(enc) * 255.0
            );
            assert!(
                (f64::from(linear_f32_to_srgb_u8(lin)) - (f64::from(enc) * 255.0).round()).abs()
                    <= 0.5,
                "code={code}"
            );
        }
        // Endpoints and monotone behavior. (The 1.0 endpoint computes as
        // 1.055·1.0^(1/2.4) − 0.055, which is 1.0 within f32 rounding but
        // not exactly — same as the u8 encoder, whose round() recovers 255.)
        assert_eq!(linear_f32_to_srgb_f32(0.0), 0.0);
        assert!((linear_f32_to_srgb_f32(1.0) - 1.0).abs() < 1e-6);
        assert!(linear_f32_to_srgb_f32(0.5) > linear_f32_to_srgb_f32(0.4));
        // Out-of-range inputs clamp like every other helper here.
        assert_eq!(linear_f32_to_srgb_f32(-0.5), 0.0);
        assert!((linear_f32_to_srgb_f32(2.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn srgb16_roundtrips_nearly() {
        assert_eq!(linear_f32_to_srgb_u16(0.0), 0);
        assert_eq!(linear_f32_to_srgb_u16(1.0), 65535);

        let mid = srgb_u16_to_linear_f32(32768);
        assert!(mid > 0.2 && mid < 0.3, "mid={mid}");

        let v = 12345u16;
        let lin = srgb_u16_to_linear_f32(v);
        let out = linear_f32_to_srgb_u16(lin);
        assert!((out as i32 - v as i32).abs() <= 2);
    }

    #[test]
    fn linear16_roundtrips_exactly_at_endpoints() {
        assert_eq!(linear_f32_to_linear_u16(0.0), 0);
        assert_eq!(linear_f32_to_linear_u16(1.0), 65535);
        assert!((linear_u16_to_linear_f32(0) - 0.0).abs() < 1e-9);
        assert!((linear_u16_to_linear_f32(65535) - 1.0).abs() < 1e-6);
    }
}
