//! 8-bit output quantization dithering ("dither").
//!
//! Dithering operates at the existing f32/u16 → u8 quantization boundary of
//! 8-bit RGB outputs: input values are *output-encoded* (view transform and
//! output color policy already applied, nominal range 0..=1), and dithering
//! perturbs the final round-to-u8 step. No extra color transform is
//! introduced, and 16-bit/float outputs are never dithered.
//!
//! Determinism contract: dithering is a pure function of the input buffer,
//! the mode, and (for ordered dithering) the pixel's full-output coordinates.
//! Both policies below are fixed — there is no RNG anywhere.
//!
//! Policies (fixed, documented):
//! - [`DitherMode::OrderedBayer8`]: canonical 8×8 Bayer ordered dither. The
//!   matrix phase is keyed on full-output pixel coordinates, so tiled renders
//!   produce exactly the pattern a whole-image pass would.
//! - [`DitherMode::FloydSteinberg`]: error diffusion with a **serpentine**
//!   scan (even rows left→right, odd rows right→left; the kernel is mirrored
//!   on reverse rows). Serpentine scanning suppresses the directional
//!   "worm" artifacts of a pure raster scan. In the tiled quality render the
//!   error state is reset at render-tile boundaries (tiles are quantized
//!   independently) — deterministic for a given tile size, and invisible in
//!   practice because each tile still diffuses against its own content.

use serde::{Deserialize, Serialize};

/// Dither mode for 8-bit RGB(A) outputs.
///
/// The default is [`DitherMode::Off`], which must never change a single byte
/// of any historical output (dithering call sites keep the original
/// round-to-u8 code path when the mode is `Off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DitherMode {
    /// Round-to-nearest (historical behavior; byte-identical output).
    #[default]
    Off,
    /// Canonical 8×8 ordered Bayer dither (schema/CLI spelling: `"ordered"`).
    #[serde(rename = "ordered")]
    OrderedBayer8,
    /// Floyd–Steinberg error diffusion, serpentine scan.
    #[serde(rename = "floyd-steinberg")]
    FloydSteinberg,
}

impl DitherMode {
    /// Parse a user-facing dither spelling. Accepts the canonical schema
    /// values (`off`, `ordered`, `floyd-steinberg`) plus common aliases.
    /// Returns `None` for unknown values (callers decide whether to error).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "ordered" | "bayer" | "bayer8" | "ordered-bayer-8" | "ordered_bayer8" => {
                Some(Self::OrderedBayer8)
            }
            "floyd-steinberg" | "floyd_steinberg" | "fs" => Some(Self::FloydSteinberg),
            _ => None,
        }
    }

    /// Canonical spelling (schema, CLI, desktop `format_options`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::OrderedBayer8 => "ordered",
            Self::FloydSteinberg => "floyd-steinberg",
        }
    }

    /// True for [`DitherMode::Off`] (serde skip helper: default projects keep
    /// their historical JSON shape).
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

/// Canonical 8×8 Bayer matrix (threshold indexes 0..=63).
///
/// Constructed recursively from M2 = [[0,2],[3,1]]; see any ordered-dither
/// reference. Row-major, `[y][x]`.
const BAYER_8X8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Reference quantization for [`DitherMode::Off`]: round-to-nearest of the
/// output-encoded 0..=1 value. Bit-identical to the historical u8 encoders
/// (`linear_f32_to_srgb_u8` and the linear branch of
/// `ColorPolicy::encode_linear_rgb_to_u8`, which use exactly this arithmetic).
pub fn quantize_off_f32(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Per-pixel Bayer threshold `(B + 0.5) / 64` for full-output coordinates.
#[inline]
fn bayer_threshold(x: u32, y: u32) -> f32 {
    (f32::from(BAYER_8X8[(y & 7) as usize][(x & 7) as usize]) + 0.5) / 64.0
}

/// Ordered-Bayer quantize of one output-encoded channel value at full-output
/// pixel `(x, y)`: `floor(v*255 + (B+0.5)/64)`, clamped to 0..=255.
#[inline]
pub fn quantize_bayer_f32(v: f32, x: u32, y: u32) -> u8 {
    let level = v.clamp(0.0, 1.0) * 255.0 + bayer_threshold(x, y);
    level.floor().clamp(0.0, 255.0) as u8
}

/// Quantize a packed RGB f32 tile (output-encoded values, nominal 0..=1) to a
/// packed RGB u8 buffer, `(w*h*3) → (w*h*3)`.
///
/// `x0`/`y0` is the tile origin in full-output pixel coordinates (Bayer
/// phase); Floyd–Steinberg runs tile-locally with its error state reset at
/// the tile boundary (see module docs).
pub fn quantize_rgb_f32_tile(
    rgb: &[f32],
    w: u32,
    h: u32,
    x0: u32,
    y0: u32,
    mode: DitherMode,
) -> Vec<u8> {
    let px = (w as usize) * (h as usize);
    debug_assert_eq!(rgb.len(), px * 3, "rgb tile length mismatch");
    let mut out = vec![0u8; px * 3];
    match mode {
        DitherMode::Off => {
            for p in 0..px * 3 {
                out[p] = quantize_off_f32(rgb[p]);
            }
        }
        DitherMode::OrderedBayer8 => {
            for row in 0..h as usize {
                for col in 0..w as usize {
                    let p = row * (w as usize) + col;
                    for c in 0..3 {
                        out[p * 3 + c] =
                            quantize_bayer_f32(rgb[p * 3 + c], x0 + col as u32, y0 + row as u32);
                    }
                }
            }
        }
        DitherMode::FloydSteinberg => {
            floyd_steinberg_rgb_f32(rgb, &mut out, w, h);
        }
    }
    out
}

/// Serpentine Floyd–Steinberg over a packed RGB f32 tile → packed RGB u8.
///
/// Error accumulates in 0..255 encoded-level units; the classic kernel
/// (7/16 ahead, 3/16 + 5/16 + 1/16 on the next row) is mirrored on
/// right-to-left rows.
fn floyd_steinberg_rgb_f32(rgb: &[f32], out: &mut [u8], w: u32, h: u32) {
    let w = w as usize;
    let h = h as usize;
    let mut err_cur = vec![0.0f32; w * 3];
    let mut err_next = vec![0.0f32; w * 3];
    for row in 0..h {
        let forward = row.is_multiple_of(2);
        let cols: Box<dyn Iterator<Item = usize>> = if forward {
            Box::new(0..w)
        } else {
            Box::new((0..w).rev())
        };
        for col in cols {
            let p = row * w + col;
            for c in 0..3 {
                let old = rgb[p * 3 + c].clamp(0.0, 1.0) * 255.0 + err_cur[col * 3 + c];
                let new = old.round().clamp(0.0, 255.0);
                out[p * 3 + c] = new as u8;
                let err = old - new;
                // Kernel (forward): right 7/16; next row: left 3/16,
                // below 5/16, right 1/16. Mirrored on reverse rows.
                let (dx_ahead, dx_next_lo, dx_next_hi) =
                    if forward { (1, -1, 1) } else { (-1, 1, -1) };
                if let Some(q) = col.checked_add_signed(dx_ahead) {
                    if q < w {
                        err_cur[q * 3 + c] += err * 7.0 / 16.0;
                    }
                }
                if row + 1 < h {
                    if let Some(q) = col.checked_add_signed(dx_next_lo) {
                        if q < w {
                            err_next[q * 3 + c] += err * 3.0 / 16.0;
                        }
                    }
                    err_next[col * 3 + c] += err * 5.0 / 16.0;
                    if let Some(q) = col.checked_add_signed(dx_next_hi) {
                        if q < w {
                            err_next[q * 3 + c] += err * 1.0 / 16.0;
                        }
                    }
                }
            }
        }
        std::mem::swap(&mut err_cur, &mut err_next);
        err_next.fill(0.0);
    }
}

/// Row-streaming u16 → u8 quantizer for whole-image assembly (engine tile
/// stores render in Rgb16 and squash to 8-bit at export time).
///
/// Feed one packed-RGB row of u16 samples per [`Self::push_row`], in order,
/// and collect the dithered u8 row. `DitherMode::Off` reproduces the
/// historical `(u16 / 257) as u8` conversion bit-for-bit.
pub struct Rgb16RowQuantizer {
    w: usize,
    mode: DitherMode,
    row: u32,
    err_cur: Vec<f32>,
    err_next: Vec<f32>,
}

impl Rgb16RowQuantizer {
    pub fn new(width: u32, mode: DitherMode) -> Self {
        let w = width as usize;
        Self {
            w,
            mode,
            row: 0,
            err_cur: vec![0.0; w * 3],
            err_next: vec![0.0; w * 3],
        }
    }

    /// Dither one row: `row16` and `out8` both hold `width * 3` samples.
    pub fn push_row(&mut self, row16: &[u16], out8: &mut [u8]) {
        debug_assert_eq!(row16.len(), self.w * 3);
        debug_assert_eq!(out8.len(), self.w * 3);
        let y = self.row;
        match self.mode {
            DitherMode::Off => {
                for (dst, src) in out8.iter_mut().zip(row16.iter()) {
                    // Historical expression, kept verbatim for byte identity.
                    *dst = (*src / 257) as u8;
                }
            }
            DitherMode::OrderedBayer8 => {
                for (i, &s) in row16.iter().enumerate() {
                    let x = (i / 3) as u32;
                    let level = s as f32 / 257.0 + bayer_threshold(x, y);
                    out8[i] = level.floor().clamp(0.0, 255.0) as u8;
                }
            }
            DitherMode::FloydSteinberg => {
                let w = self.w;
                let forward = y.is_multiple_of(2);
                let cols: Box<dyn Iterator<Item = usize>> = if forward {
                    Box::new(0..w)
                } else {
                    Box::new((0..w).rev())
                };
                for col in cols {
                    for c in 0..3 {
                        let i = col * 3 + c;
                        let old = row16[i] as f32 / 257.0 + self.err_cur[i];
                        let new = old.round().clamp(0.0, 255.0);
                        out8[i] = new as u8;
                        let err = old - new;
                        let (dx_ahead, dx_next_lo, dx_next_hi) = if forward {
                            (1isize, -1isize, 1isize)
                        } else {
                            (-1isize, 1isize, -1isize)
                        };
                        if let Some(q) = col.checked_add_signed(dx_ahead) {
                            if q < w {
                                self.err_cur[q * 3 + c] += err * 7.0 / 16.0;
                            }
                        }
                        if let Some(q) = col.checked_add_signed(dx_next_lo) {
                            if q < w {
                                self.err_next[q * 3 + c] += err * 3.0 / 16.0;
                            }
                        }
                        self.err_next[i] += err * 5.0 / 16.0;
                        if let Some(q) = col.checked_add_signed(dx_next_hi) {
                            if q < w {
                                self.err_next[q * 3 + c] += err * 1.0 / 16.0;
                            }
                        }
                    }
                }
                std::mem::swap(&mut self.err_cur, &mut self.err_next);
                self.err_next.fill(0.0);
            }
        }
        self.row += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient_rgb_f32(w: u32, h: u32) -> Vec<f32> {
        let n = (w as usize) * (h as usize);
        let mut v = Vec::with_capacity(n * 3);
        for p in 0..n {
            let t = p as f32 / (n - 1).max(1) as f32;
            v.extend_from_slice(&[t, 1.0 - t, 0.5]);
        }
        v
    }

    #[test]
    fn mode_parses_canonical_and_aliases() {
        assert_eq!(DitherMode::parse("off"), Some(DitherMode::Off));
        assert_eq!(
            DitherMode::parse("ordered"),
            Some(DitherMode::OrderedBayer8)
        );
        assert_eq!(DitherMode::parse("bayer8"), Some(DitherMode::OrderedBayer8));
        assert_eq!(
            DitherMode::parse("floyd-steinberg"),
            Some(DitherMode::FloydSteinberg)
        );
        assert_eq!(DitherMode::parse("fs"), Some(DitherMode::FloydSteinberg));
        assert_eq!(
            DitherMode::parse("Ordered"),
            Some(DitherMode::OrderedBayer8)
        );
        assert_eq!(DitherMode::parse("rar"), None);
        assert_eq!(DitherMode::Off.as_str(), "off");
        assert_eq!(DitherMode::OrderedBayer8.as_str(), "ordered");
        assert_eq!(DitherMode::FloydSteinberg.as_str(), "floyd-steinberg");
    }

    #[test]
    fn serde_roundtrips_canonical_spellings() {
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            #[serde(default)]
            pub d: DitherMode,
        }
        let w: Wrapper = serde_json::from_str(r#"{"d":"floyd-steinberg"}"#).unwrap();
        assert_eq!(w.d, DitherMode::FloydSteinberg);
        let w: Wrapper = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(w.d, DitherMode::Off);
        let json = serde_json::to_string(&DitherMode::OrderedBayer8).unwrap();
        assert_eq!(json, r#""ordered""#);
    }

    /// The dither route encodes to f32 first (`encode_linear_rgb_to_f32`)
    /// and then quantizes. For `DitherMode::Off` that route must be
    /// bit-identical to the historical direct u8 encoders
    /// (`encode_linear_rgb_to_u8` / `linear_f32_to_srgb_u8`), for both the
    /// sRGB and linear output encodings.
    #[test]
    fn off_route_via_f32_matches_historical_u8_encoders() {
        for policy in [
            crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            crate::color::ColorPolicy::with_strings("linear-srgb", "linear", "srgb"),
        ] {
            // Full u8 domain (round-tripped back to linear) plus out-of-range
            // and boundary values.
            let mut lins: Vec<f32> = (0..=255u8)
                .map(crate::color::transfer::srgb_u8_to_linear_f32)
                .collect();
            lins.extend_from_slice(&[-0.25, 0.0, 1.0, 1.5, 0.0031308, 0.0031309, 0.04045]);
            for (i, &lin) in lins.iter().enumerate() {
                let encoded = policy.encode_linear_rgb_to_f32([lin; 3]);
                let direct = policy.encode_linear_rgb_to_u8([lin; 3]);
                for c in 0..3 {
                    assert_eq!(
                        quantize_off_f32(encoded[c]),
                        direct[c],
                        "policy {:?} channel {c}: f32-route mismatch at sample {i} (lin={lin})",
                        policy.output
                    );
                }
            }
        }
    }

    #[test]
    fn bayer_is_deterministic_and_respects_endpoints() {
        let rgb = gradient_rgb_f32(17, 9);
        let a = quantize_rgb_f32_tile(&rgb, 17, 9, 0, 0, DitherMode::OrderedBayer8);
        let b = quantize_rgb_f32_tile(&rgb, 17, 9, 0, 0, DitherMode::OrderedBayer8);
        assert_eq!(a, b, "ordered dither must be deterministic");

        // 0.0 and 1.0 must survive every phase (thresholds stay in (0,1)).
        for (x, y) in [(0u32, 0u32), (7, 3), (8, 8), (13, 21)] {
            assert_eq!(quantize_bayer_f32(0.0, x, y), 0);
            assert_eq!(quantize_bayer_f32(1.0, x, y), 255);
        }

        // A flat 0.5 gray must dither to multiple levels (that is the point).
        let flat = vec![0.5f32; 16 * 16 * 3];
        let dith = quantize_rgb_f32_tile(&flat, 16, 16, 0, 0, DitherMode::OrderedBayer8);
        let uniq: std::collections::BTreeSet<u8> = dith.iter().copied().collect();
        assert!(uniq.len() >= 2, "flat gray should dither across levels");
        let mean = dith.iter().map(|&v| v as f64).sum::<f64>() / dith.len() as f64;
        assert!(
            (mean - 127.5).abs() < 2.0,
            "dither mean should preserve the level, got {mean}"
        );

        // Tile phase: a tile of the same content at offset (8, 4) equals the
        // matching window of a whole-image pass (phase keyed on full-output coords).
        let whole = quantize_rgb_f32_tile(&rgb, 17, 9, 0, 0, DitherMode::OrderedBayer8);
        let sub_w = 5u32;
        let sub_h = 3u32;
        let mut sub = Vec::with_capacity((sub_w * sub_h * 3) as usize);
        for row in 0..sub_h {
            for col in 0..sub_w {
                let p = (((4 + row) * 17 + (8 + col)) as usize) * 3;
                sub.extend_from_slice(&rgb[p..p + 3]);
            }
        }
        let tiled = quantize_rgb_f32_tile(&sub, sub_w, sub_h, 8, 4, DitherMode::OrderedBayer8);
        for row in 0..sub_h {
            for col in 0..sub_w {
                let whole_p = (((4 + row) * 17 + (8 + col)) as usize) * 3;
                let tiled_p = ((row * sub_w + col) as usize) * 3;
                assert_eq!(
                    &tiled[tiled_p..tiled_p + 3],
                    &whole[whole_p..whole_p + 3],
                    "tile phase mismatch at ({col},{row})"
                );
            }
        }
    }

    #[test]
    fn floyd_steinberg_is_deterministic_and_preserves_mean() {
        let rgb = gradient_rgb_f32(31, 17);
        let a = quantize_rgb_f32_tile(&rgb, 31, 17, 0, 0, DitherMode::FloydSteinberg);
        let b = quantize_rgb_f32_tile(&rgb, 31, 17, 0, 0, DitherMode::FloydSteinberg);
        assert_eq!(a, b, "FS must be deterministic");

        // Serpentine: an FS pass over a flat gray must stay close to the
        // input level in aggregate (error diffusion is mean-preserving).
        let flat = vec![0.4f32; 20 * 9 * 3];
        let dith = quantize_rgb_f32_tile(&flat, 20, 9, 0, 0, DitherMode::FloydSteinberg);
        let mean = dith.iter().map(|&v| v as f64).sum::<f64>() / dith.len() as f64;
        assert!(
            (mean - 102.0).abs() < 1.0,
            "FS mean should preserve the level (0.4*255=102), got {mean}"
        );

        // Clamped out-of-range values must not panic: -3.0 clamps to 0 and
        // 2.0 clamps to 255 at the head of the buffer (u8 cannot escape
        // 0..=255 by type, so pin the clamped endpoints explicitly).
        let crazy = [-3.0f32, 2.0, 0.3, 0.7, -0.1, 1.2].repeat(50);
        let dith = quantize_rgb_f32_tile(&crazy, 10, 10, 0, 0, DitherMode::FloydSteinberg);
        assert_eq!((dith[0], dith[1]), (0, 255));
    }

    #[test]
    fn row_quantizer_off_is_byte_identical_to_historical_conversion() {
        // The engine's historical conversion is `(u16 / 257) as u8`.
        let mut q = Rgb16RowQuantizer::new(4, DitherMode::Off);
        let row16: Vec<u16> = (0..12u32).map(|i| (i * 5437 % 65536) as u16).collect();
        let mut out = vec![0u8; 12];
        q.push_row(&row16, &mut out);
        for (i, &s) in row16.iter().enumerate() {
            assert_eq!(out[i], (s / 257) as u8, "u16={s}");
        }
    }

    #[test]
    fn row_quantizer_dithers_deterministically() {
        let row: Vec<u16> = (0..24u32)
            .map(|i| 32768 + (i * 613 % 2000) as u16)
            .collect();
        for mode in [DitherMode::OrderedBayer8, DitherMode::FloydSteinberg] {
            let mut a = Rgb16RowQuantizer::new(8, mode);
            let mut b = Rgb16RowQuantizer::new(8, mode);
            let (mut oa, mut ob) = (vec![0u8; 24], vec![0u8; 24]);
            a.push_row(&row, &mut oa);
            b.push_row(&row, &mut ob);
            assert_eq!(oa, ob, "{mode:?} must be deterministic");
        }
        // FS across rows: a constant mid-gray u16 input must average out.
        let mut q = Rgb16RowQuantizer::new(6, DitherMode::FloydSteinberg);
        let row = vec![32768u16; 18];
        let mut all = Vec::new();
        for _ in 0..8 {
            let mut out = vec![0u8; 18];
            q.push_row(&row, &mut out);
            all.extend_from_slice(&out);
        }
        let mean = all.iter().map(|&v| v as f64).sum::<f64>() / all.len() as f64;
        assert!(
            (mean - 127.49).abs() < 1.5,
            "FS should preserve the u16 level (32768/257≈127.50), got {mean}"
        );
    }

    #[test]
    fn golden_bayer_and_fs_patterns() {
        // 9x4 tile of a slowly varying ramp at tile offset (3, 7); the exact
        // dither patterns are pinned (verified against an independent
        // implementation of the documented policies) so any change to the
        // fixed Bayer matrix / serpentine kernel is a deliberate act.
        let rgb: Vec<f32> = (0..36usize)
            .flat_map(|p| {
                let v = 0.500 + (p as f32) * 0.004;
                [v; 3]
            })
            .collect();
        let bayer = quantize_rgb_f32_tile(&rgb, 9, 4, 3, 7, DitherMode::OrderedBayer8);
        let fs = quantize_rgb_f32_tile(&rgb, 9, 4, 3, 7, DitherMode::FloydSteinberg);
        assert_eq!(
            bayer,
            vec![
                127u8, 127, 127, 129, 129, 129, 130, 130, 130, //
                131, 131, 131, 131, 131, 131, 133, 133, 133, //
                134, 134, 134, 135, 135, 135, 136, 136, 136, //
                137, 137, 137, 137, 137, 137, 139, 139, 139, //
                139, 139, 139, 141, 141, 141, 141, 141, 141, //
                143, 143, 143, 143, 143, 143, 145, 145, 145, //
                146, 146, 146, 147, 147, 147, 148, 148, 148, //
                149, 149, 149, 150, 150, 150, 151, 151, 151, //
                152, 152, 152, 153, 153, 153, 154, 154, 154, //
                155, 155, 155, 156, 156, 156, 157, 157, 157, //
                158, 158, 158, 159, 159, 159, 160, 160, 160, //
                161, 161, 161, 162, 162, 162, 163, 163, 163,
            ]
        );
        assert_eq!(
            fs,
            vec![
                128u8, 128, 128, 128, 128, 128, 130, 130, 130, //
                130, 130, 130, 132, 132, 132, 132, 132, 132, //
                134, 134, 134, 135, 135, 135, 135, 135, 135, //
                136, 136, 136, 138, 138, 138, 139, 139, 139, //
                140, 140, 140, 141, 141, 141, 142, 142, 142, //
                143, 143, 143, 144, 144, 144, 145, 145, 145, //
                146, 146, 146, 147, 147, 147, 148, 148, 148, //
                149, 149, 149, 150, 150, 150, 151, 151, 151, //
                152, 152, 152, 153, 153, 153, 154, 154, 154, //
                155, 155, 155, 156, 156, 156, 157, 157, 157, //
                158, 158, 158, 159, 159, 159, 160, 160, 160, //
                161, 161, 161, 162, 162, 162, 163, 163, 163,
            ]
        );
    }
}
