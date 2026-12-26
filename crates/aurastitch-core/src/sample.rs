//! Wide-precision input sampling shared by the render paths.
//!
//! The CPU render paths are the reference implementation: every sampler in
//! this module decodes source pixels to scene-linear *before* interpolating
//! (mirroring `seam::cost`), so 16-bit and float inputs keep their precision
//! through the warp/blend stages. Quantization happens once, at the
//! per-format output encode step, never on the inputs.
//!
//! # Source alpha is coverage
//!
//! The `*_rgba` samplers return the sampled source alpha alongside the
//! decoded linear RGB. Alpha is a LINEAR coverage fraction (`a/255` for 8-bit
//! sources, `a/65535` for 16-bit, pass-through for f32) — it is never run
//! through the sRGB decode policy, and the GPU warp path filters the alpha
//! channel of its `Rgba8Unorm(Srgb)` texture identically. Consumers apply the
//! `blend::mod` coverage semantics: alpha ≤ [`ALPHA_MIN_COVERAGE`] marks the
//! pixel NOT a sample; otherwise the effective blend weight is the blend
//! weight × the sampled alpha (weights-only model — see the `blend::mod`
//! docs for the full contract and the rationale).

use crate::color::transfer::{
    linear_u16_to_linear_f32, srgb_u16_to_linear_f32, srgb_u8_to_linear_f32,
};
use crate::color::InputDecodePolicy;

/// Minimum sampled source alpha that still counts as a sample ("coverage").
///
/// Semantics: alpha is coverage; a sampled alpha at or below this
/// threshold marks the pixel NOT a valid sample (weight 0, validity 0 —
/// identical to the projection missing the source entirely), so garbage RGB
/// stored under transparency can never enter the composite. The threshold is
/// one 8-bit alpha quantum: u8 sources with alpha 0 or 1 are excluded, and
/// sub-quantum alphas of wide sources (u16/f32) are excluded with it. The
/// seam data cost mirrors the red-mask exclusion penalty at this threshold,
/// keeping "transparent" and "red-masked" treatment aligned.
pub const ALPHA_MIN_COVERAGE: f32 = 1.0 / 255.0;

/// True when the sampled alpha still counts as a sample under the
/// coverage semantics.
#[inline]
pub fn alpha_is_coverage(alpha: f32) -> bool {
    alpha > ALPHA_MIN_COVERAGE
}

/// 16-bit RGB buffer (`image` 0.25 no longer exports a `Rgb16Image` alias).
pub type Rgb16Buf = image::ImageBuffer<image::Rgb<u16>, Vec<u16>>;
/// 16-bit RGBA buffer (`image` 0.25 no longer exports a `Rgba16Image` alias).
pub type Rgba16Buf = image::ImageBuffer<image::Rgba<u16>, Vec<u16>>;

/// A borrowed view of a decoded input image that can be sampled into
/// scene-linear RGB without an intermediate 8-bit quantization step.
pub enum SampleImage<'a> {
    Rgba8(&'a image::RgbaImage),
    Rgb8(&'a image::RgbImage),
    Rgba16(&'a Rgba16Buf),
    Rgb16(&'a Rgb16Buf),
    /// Float buffers are treated as already scene-linear; the decode policy
    /// does not apply to them.
    Rgba32F(&'a image::Rgba32FImage),
    Rgb32F(&'a image::Rgb32FImage),
    /// Fallback for less common buffer types, converted once up front.
    ConvertedRgba8(image::RgbaImage),
}

fn decode_u8(v: u8, input_decode: InputDecodePolicy) -> f32 {
    match input_decode {
        InputDecodePolicy::AssumeSRGB => srgb_u8_to_linear_f32(v),
        InputDecodePolicy::AssumeLinear => (v as f32) / 255.0,
    }
}

fn decode_u16(v: u16, input_decode: InputDecodePolicy) -> f32 {
    match input_decode {
        InputDecodePolicy::AssumeSRGB => srgb_u16_to_linear_f32(v),
        InputDecodePolicy::AssumeLinear => linear_u16_to_linear_f32(v),
    }
}

/// True when the image buffer has more precision than 8-bit RGBA, i.e. when
/// converting it to `RgbaImage` would quantize pixels.
pub fn dynamic_image_needs_wide_source(img: &image::DynamicImage) -> bool {
    matches!(
        img,
        image::DynamicImage::ImageRgba16(_)
            | image::DynamicImage::ImageRgb16(_)
            | image::DynamicImage::ImageRgba32F(_)
            | image::DynamicImage::ImageRgb32F(_)
    )
}

/// Bilinear interpolation over already-decoded linear RGB values plus a
/// linearly interpolated coverage alpha, matching the operation order of
/// `seam::cost::sample_bilinear_linear_rgba_with_decode`. The RGB half is
/// byte-identical to the plain RGB bilinear wherever the sampled alpha is
/// exactly 1 (which includes every no-alpha format, whose closure supplies
/// alpha 1.0 per texel).
///
/// At PARTIAL coverage the returned RGB is the straight color of the VISIBLE
/// content (the alpha-weighted bilinear, un-premultiplied back to straight) —
/// garbage RGB under alpha-0 texels contributes nothing. See
/// `seam::cost::sample_bilinear_linear_rgba_with_decode` for the full
/// rationale.
fn bilinear_linear_rgba(
    w: u32,
    h: u32,
    x: f64,
    y: f64,
    get: impl Fn(u32, u32) -> ([f32; 3], f32),
) -> ([f32; 3], f32) {
    let wf = w as f64;
    let hf = h as f64;
    if x < 0.0 || y < 0.0 || x > wf - 1.0 || y > hf - 1.0 {
        return ([0.0, 0.0, 0.0], 0.0);
    }
    let x0 = x.floor();
    let y0 = y.floor();
    let x1 = (x0 + 1.0).min(wf - 1.0);
    let y1 = (y0 + 1.0).min(hf - 1.0);
    let tx = (x - x0) as f32;
    let ty = (y - y0) as f32;

    let p00 = get(x0 as u32, y0 as u32);
    let p10 = get(x1 as u32, y0 as u32);
    let p01 = get(x0 as u32, y1 as u32);
    let p11 = get(x1 as u32, y1 as u32);

    let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
    let out = [
        lerp(
            lerp(p00.0[0], p10.0[0], tx),
            lerp(p01.0[0], p11.0[0], tx),
            ty,
        ),
        lerp(
            lerp(p00.0[1], p10.0[1], tx),
            lerp(p01.0[1], p11.0[1], tx),
            ty,
        ),
        lerp(
            lerp(p00.0[2], p10.0[2], tx),
            lerp(p01.0[2], p11.0[2], tx),
            ty,
        ),
    ];
    let a0 = lerp(p00.1, p10.1, tx);
    let a1 = lerp(p01.1, p11.1, tx);
    let alpha = lerp(a0, a1, ty);
    if alpha >= 1.0 {
        // Fully covered: the plain bilinear IS the visible content's color,
        // and keeping it un-divided pins byte-identity for opaque inputs.
        return (out, alpha);
    }
    // Partial coverage: un-premultiply the alpha-weighted bilinear.
    let wx0 = 1.0 - tx;
    let wx1 = tx;
    let wy0 = 1.0 - ty;
    let wy1 = ty;
    let w00 = wx0 * wy0;
    let w10 = wx1 * wy0;
    let w01 = wx0 * wy1;
    let w11 = wx1 * wy1;
    let den = w00 * p00.1 + w10 * p10.1 + w01 * p01.1 + w11 * p11.1;
    if den <= 0.0 {
        return ([0.0, 0.0, 0.0], alpha);
    }
    let premul = [
        (w00 * p00.1 * p00.0[0]
            + w10 * p10.1 * p10.0[0]
            + w01 * p01.1 * p01.0[0]
            + w11 * p11.1 * p11.0[0])
            / den,
        (w00 * p00.1 * p00.0[1]
            + w10 * p10.1 * p10.0[1]
            + w01 * p01.1 * p01.0[1]
            + w11 * p11.1 * p11.0[1])
            / den,
        (w00 * p00.1 * p00.0[2]
            + w10 * p10.1 * p10.0[2]
            + w01 * p01.1 * p01.0[2]
            + w11 * p11.1 * p11.0[2])
            / den,
    ];
    (premul, alpha)
}

impl<'a> SampleImage<'a> {
    /// Wrap a decoded image, borrowing wide buffers instead of quantizing.
    pub fn from_dynamic(img: &'a image::DynamicImage) -> Self {
        match img {
            image::DynamicImage::ImageRgba8(im) => Self::Rgba8(im),
            image::DynamicImage::ImageRgb8(im) => Self::Rgb8(im),
            image::DynamicImage::ImageRgba16(im) => Self::Rgba16(im),
            image::DynamicImage::ImageRgb16(im) => Self::Rgb16(im),
            image::DynamicImage::ImageRgba32F(im) => Self::Rgba32F(im),
            image::DynamicImage::ImageRgb32F(im) => Self::Rgb32F(im),
            other => Self::ConvertedRgba8(other.to_rgba8()),
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Rgba8(im) => im.dimensions(),
            Self::Rgb8(im) => im.dimensions(),
            Self::Rgba16(im) => im.dimensions(),
            Self::Rgb16(im) => im.dimensions(),
            Self::Rgba32F(im) => im.dimensions(),
            Self::Rgb32F(im) => im.dimensions(),
            Self::ConvertedRgba8(im) => im.dimensions(),
        }
    }

    /// See [`crate::photometric::clip::clips_at_white`].
    pub fn clips_at_white(&self) -> bool {
        !matches!(self, Self::Rgba32F(_) | Self::Rgb32F(_))
    }

    pub fn width(&self) -> u32 {
        self.dimensions().0
    }

    pub fn height(&self) -> u32 {
        self.dimensions().1
    }

    /// Bilinear sample decoded to scene-linear RGB (decode-before-interpolate).
    pub fn sample_bilinear_linear_rgb(
        &self,
        x: f64,
        y: f64,
        input_decode: InputDecodePolicy,
    ) -> [f32; 3] {
        self.sample_bilinear_linear_rgba(x, y, input_decode).0
    }

    /// Bilinear sample decoded to scene-linear RGB **plus the sampled source
    /// alpha** (see the module docs; `blend::mod` coverage semantics).
    ///
    /// The RGB half is byte-identical to
    /// [`Self::sample_bilinear_linear_rgb`]. The alpha half is a linear
    /// coverage fraction (never sRGB-decoded); formats without an alpha
    /// channel sample alpha 1.0 in-bounds and 0.0 out-of-bounds (mirroring
    /// the out-of-bounds black of the RGB sampler).
    pub fn sample_bilinear_linear_rgba(
        &self,
        x: f64,
        y: f64,
        input_decode: InputDecodePolicy,
    ) -> ([f32; 3], f32) {
        match self {
            Self::Rgba8(img) => {
                crate::seam::cost::sample_bilinear_linear_rgba_with_decode(img, x, y, input_decode)
            }
            Self::ConvertedRgba8(img) => {
                crate::seam::cost::sample_bilinear_linear_rgba_with_decode(img, x, y, input_decode)
            }
            Self::Rgb8(img) => bilinear_linear_rgba(img.width(), img.height(), x, y, |px, py| {
                let p = img.get_pixel(px, py).0;
                (
                    [
                        decode_u8(p[0], input_decode),
                        decode_u8(p[1], input_decode),
                        decode_u8(p[2], input_decode),
                    ],
                    1.0,
                )
            }),
            Self::Rgba16(img) => bilinear_linear_rgba(img.width(), img.height(), x, y, |px, py| {
                let p = img.get_pixel(px, py).0;
                (
                    [
                        decode_u16(p[0], input_decode),
                        decode_u16(p[1], input_decode),
                        decode_u16(p[2], input_decode),
                    ],
                    // Linear coverage fraction (u16 quantum), not sRGB-decoded.
                    (p[3] as f32) / 65535.0,
                )
            }),
            // Hot path of 16-bit renders (2026-12-09): index the raw buffer
            // and resolve the decode table once per sample instead of per
            // code. Same texels, same decoded values as `decode_u16`.
            Self::Rgb16(img) => {
                let (w, h) = img.dimensions();
                let raw: &[u16] = img.as_raw();
                let texel = |px: u32, py: u32| {
                    let i = (py as usize * w as usize + px as usize) * 3;
                    [raw[i], raw[i + 1], raw[i + 2]]
                };
                match input_decode {
                    InputDecodePolicy::AssumeSRGB => {
                        let table = crate::color::transfer::srgb_u16_to_linear_table();
                        bilinear_linear_rgba(w, h, x, y, |px, py| {
                            let p = texel(px, py);
                            (
                                [
                                    table[usize::from(p[0])],
                                    table[usize::from(p[1])],
                                    table[usize::from(p[2])],
                                ],
                                1.0,
                            )
                        })
                    }
                    InputDecodePolicy::AssumeLinear => {
                        bilinear_linear_rgba(w, h, x, y, |px, py| {
                            let p = texel(px, py);
                            (
                                [
                                    linear_u16_to_linear_f32(p[0]),
                                    linear_u16_to_linear_f32(p[1]),
                                    linear_u16_to_linear_f32(p[2]),
                                ],
                                1.0,
                            )
                        })
                    }
                }
            }
            Self::Rgba32F(img) => {
                bilinear_linear_rgba(img.width(), img.height(), x, y, |px, py| {
                    let p = img.get_pixel(px, py).0;
                    ([p[0], p[1], p[2]], p[3])
                })
            }
            // RAW renders sample developed f32 planes: index the raw buffer
            // directly (same texels as `get_pixel`, without its per-tap
            // bounds checks).
            Self::Rgb32F(img) => {
                let (w, h) = img.dimensions();
                let raw: &[f32] = img.as_raw();
                bilinear_linear_rgba(w, h, x, y, |px, py| {
                    let i = (py as usize * w as usize + px as usize) * 3;
                    ([raw[i], raw[i + 1], raw[i + 2]], 1.0)
                })
            }
        }
    }
}

impl<'a> From<&'a image::RgbaImage> for SampleImage<'a> {
    fn from(img: &'a image::RgbaImage) -> Self {
        Self::Rgba8(img)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb16_fast_path_matches_the_generic_texel_decode() {
        let mut img: Rgb16Buf = image::ImageBuffer::new(19, 13);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let v = ((x * 7919 + y * 104_729) % 65_536) as u16;
            *p = image::Rgb([v, v.wrapping_mul(31), 65_535 - v]);
        }
        let src = SampleImage::Rgb16(&img);
        for policy in [
            InputDecodePolicy::AssumeSRGB,
            InputDecodePolicy::AssumeLinear,
        ] {
            for i in 0..400u32 {
                let x = f64::from(i % 23) * 0.87 - 0.4;
                let y = f64::from(i / 23) * 0.77 - 0.3;
                let want = bilinear_linear_rgba(19, 13, x, y, |px, py| {
                    let p = img.get_pixel(px, py).0;
                    (
                        [
                            decode_u16(p[0], policy),
                            decode_u16(p[1], policy),
                            decode_u16(p[2], policy),
                        ],
                        1.0,
                    )
                });
                let got = src.sample_bilinear_linear_rgba(x, y, policy);
                assert_eq!(got.0.map(f32::to_bits), want.0.map(f32::to_bits), "{x},{y}");
                assert_eq!(got.1.to_bits(), want.1.to_bits());
            }
        }
    }

    #[test]
    fn rgb32f_fast_path_matches_get_pixel() {
        let mut img: image::Rgb32FImage = image::ImageBuffer::new(17, 11);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let v = (x * 31 + y * 17) as f32 / 97.0;
            *p = image::Rgb([v, 1.0 - v, v * v + 0.25]);
        }
        let src = SampleImage::Rgb32F(&img);
        for i in 0..400u32 {
            let x = f64::from(i % 21) * 0.83 - 0.4;
            let y = f64::from(i / 21) * 0.61 - 0.3;
            let want = bilinear_linear_rgba(17, 11, x, y, |px, py| {
                let p = img.get_pixel(px, py).0;
                ([p[0], p[1], p[2]], 1.0)
            });
            let got = src.sample_bilinear_linear_rgba(x, y, InputDecodePolicy::AssumeLinear);
            assert_eq!(got.0.map(f32::to_bits), want.0.map(f32::to_bits), "{x},{y}");
            assert_eq!(got.1.to_bits(), want.1.to_bits());
        }
    }

    #[test]
    fn rgba8_matches_legacy_sampler() {
        let mut img = image::RgbaImage::new(17, 11);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let v = ((x * 13 + y * 7) % 251) as u8;
            *p = image::Rgba([v, 255 - v, (v / 2) + 40, 255]);
        }
        let src = SampleImage::Rgba8(&img);
        let dyn_img = image::DynamicImage::ImageRgba8(img.clone());
        for policy in [
            InputDecodePolicy::AssumeSRGB,
            InputDecodePolicy::AssumeLinear,
        ] {
            for i in 0..200 {
                let x = (i as f64) * 0.37 % 16.0;
                let y = (i as f64) * 0.61 % 10.0;
                let got = src.sample_bilinear_linear_rgb(x, y, policy);
                let want =
                    crate::seam::cost::sample_bilinear_linear_rgb_with_decode(&img, x, y, policy);
                assert_eq!(got, want, "mismatch at ({x},{y}) policy={policy:?}");
                // The DynamicImage wrapper must agree with the borrowed view.
                let via_dyn = SampleImage::from_dynamic(&dyn_img);
                assert_eq!(
                    via_dyn.sample_bilinear_linear_rgb(x, y, policy),
                    want,
                    "dynamic mismatch at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn rgb16_gradient_keeps_precision_through_bilinear() {
        // 4x1 ramp with values that are not representable in 8 bits.
        let vals = [0u16, 21845, 43690, 65535];
        let mut img = Rgb16Buf::new(4, 1);
        for (x, v) in vals.iter().enumerate() {
            img.put_pixel(x as u32, 0, image::Rgb([*v, *v, *v]));
        }
        let src = SampleImage::Rgb16(&img);
        // Midpoint between the two middle samples.
        let got = src.sample_bilinear_linear_rgb(1.5, 0.0, InputDecodePolicy::AssumeLinear);
        let want = ((21845.0 + 43690.0) / 2.0) / 65535.0;
        for c in got {
            assert!(
                (c - want).abs() < 1e-6,
                "channel {c} vs want {want} (8-bit path would quantize to 85/170)"
            );
        }
    }

    #[test]
    fn f32_sources_pass_through_without_decode() {
        let mut img = image::Rgb32FImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgb([0.25f32, 1.5, 4.0]));
        img.put_pixel(1, 0, image::Rgb([0.5f32, 2.0, 8.0]));
        let src = SampleImage::Rgb32F(&img);
        // Exact pixel hit passes values through untouched (no sRGB decode),
        // including HDR values above 1.0.
        let got = src.sample_bilinear_linear_rgb(0.0, 0.0, InputDecodePolicy::AssumeSRGB);
        assert_eq!(got, [0.25, 1.5, 4.0]);
        let mid = src.sample_bilinear_linear_rgb(0.5, 0.0, InputDecodePolicy::AssumeSRGB);
        assert!((mid[2] - 6.0).abs() < 1e-6);
    }

    #[test]
    fn u16_sources_decode_before_interpolating() {
        // Two adjacent columns; sRGB decode-then-lerp differs from
        // lerp-then-decode (the old gamma-domain behavior).
        let mut img = Rgba16Buf::new(2, 1);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let v = if x == 0 { 0u16 } else { 65535u16 };
            *p = image::Rgba([v, v, v, 65535]);
            let _ = y;
        }
        let src = SampleImage::Rgba16(&img);
        let got = src.sample_bilinear_linear_rgb(0.5, 0.0, InputDecodePolicy::AssumeSRGB);
        let want = (srgb_u16_to_linear_f32(0) + srgb_u16_to_linear_f32(65535)) / 2.0;
        for c in got {
            assert!((c - want).abs() < 1e-6);
        }
    }

    #[test]
    fn dimensions_and_fallback_conversion() {
        let gray =
            image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(3, 2, image::Luma([7u8])));
        let src = SampleImage::from_dynamic(&gray);
        assert_eq!(src.dimensions(), (3, 2));
        let got = src.sample_bilinear_linear_rgb(1.0, 1.0, InputDecodePolicy::AssumeSRGB);
        let want = decode_u8(7, InputDecodePolicy::AssumeSRGB);
        for c in got {
            assert!((c - want).abs() < 1e-6);
        }
    }

    // ---- source-alpha-coverage sampler regressions ----

    /// Fully-opaque sources sample alpha exactly 1.0 and the RGBA sampler's
    /// RGB half is byte-identical to the RGB sampler's.
    #[test]
    fn opaque_source_rgba_matches_rgb_sampler_exactly() {
        let mut img = image::RgbaImage::new(23, 11);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let v = ((x * 17 + y * 5) % 251) as u8;
            *p = image::Rgba([v, v.wrapping_mul(3), 255 - v, 255]);
        }
        let src = SampleImage::Rgba8(&img);
        for i in 0..400 {
            let x = (i as f64) * 0.313 % 22.0;
            let y = (i as f64) * 0.577 % 10.0;
            let (rgb, a) = src.sample_bilinear_linear_rgba(x, y, InputDecodePolicy::AssumeSRGB);
            assert_eq!(a, 1.0, "opaque alpha must sample exactly 1.0 at ({x},{y})");
            let rgb_ref = src.sample_bilinear_linear_rgb(x, y, InputDecodePolicy::AssumeSRGB);
            assert_eq!(rgb, rgb_ref, "RGB half must be identical at ({x},{y})");
        }
    }

    /// Alpha is a LINEAR coverage fraction, never sRGB-decoded.
    #[test]
    fn alpha_is_linear_coverage_not_srgb_decoded() {
        // One pixel, alpha 128 (≈0.502 linear). An sRGB decode would give
        // ≈0.216.
        let mut img = Rgba16Buf::new(1, 1);
        img.put_pixel(0, 0, image::Rgba([65535, 65535, 65535, 32768]));
        let src = SampleImage::Rgba16(&img);
        let (_, a) = src.sample_bilinear_linear_rgba(0.0, 0.0, InputDecodePolicy::AssumeSRGB);
        let want = 32768.0f32 / 65535.0;
        assert!((a - want).abs() < 1e-6, "alpha {a} vs linear {want}");
        assert!(a > 0.4 && a < 0.6, "alpha must be linear, not sRGB-decoded");
    }

    /// Partial coverage returns the straight color of the VISIBLE content:
    /// garbage RGB under an alpha-0 texel contributes nothing to the
    /// interpolation (the plain straight lerp would tint the skirt).
    #[test]
    fn partial_alpha_interpolates_visible_content_not_garbage() {
        let mut img = image::RgbaImage::new(2, 1);
        // Left: opaque green. Right: alpha-0 garbage magenta.
        img.put_pixel(0, 0, image::Rgba([0, 255, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([255, 0, 255, 0]));
        let src = SampleImage::Rgba8(&img);
        let (rgb, a) = src.sample_bilinear_linear_rgba(0.5, 0.0, InputDecodePolicy::AssumeSRGB);
        assert!((a - 0.5).abs() < 1e-6, "coverage alpha {a} vs 0.5");
        let want = srgb_u8_to_linear_f32(0); // green channel of the visible texel
        let g = srgb_u8_to_linear_f32(255);
        assert!((rgb[1] - g).abs() < 1e-6, "green {rgb:?}");
        assert_eq!(rgb[0], want, "no magenta in the visible content: {rgb:?}");
        assert_eq!(rgb[2], want, "no magenta in the visible content: {rgb:?}");
        // The RGB entry point delegates to the same interpolation, so it
        // returns the visible content's color too (garbage-free) — pin that
        // both entry points agree.
        let plain = src.sample_bilinear_linear_rgb(0.5, 0.0, InputDecodePolicy::AssumeSRGB);
        assert_eq!(plain, rgb, "RGB sampler shares the visible-content lerp");
    }

    /// Two semi-transparent texels of the same straight color interpolate to
    /// that color (the un-premultiply is exact on constant fields).
    #[test]
    fn constant_partial_alpha_field_interpolates_to_its_color() {
        let img = image::RgbaImage::from_pixel(2, 1, image::Rgba([200, 60, 40, 64]));
        let src = SampleImage::Rgba8(&img);
        for x in [0.0f64, 0.5, 1.0] {
            let (rgb, a) = src.sample_bilinear_linear_rgba(x, 0.0, InputDecodePolicy::AssumeSRGB);
            let want = [
                srgb_u8_to_linear_f32(200),
                srgb_u8_to_linear_f32(60),
                srgb_u8_to_linear_f32(40),
            ];
            for c in 0..3 {
                assert!(
                    (rgb[c] - want[c]).abs() < 1e-5,
                    "x={x}: {rgb:?} vs {want:?}"
                );
            }
            assert!((a - 64.0 / 255.0).abs() < 1e-6);
        }
    }

    /// No-alpha formats sample alpha 1.0 in-bounds and 0.0 out-of-bounds
    /// (mirroring the out-of-bounds black of the RGB sampler).
    #[test]
    fn no_alpha_formats_coverage() {
        let img = image::RgbImage::from_pixel(2, 1, image::Rgb([10, 20, 30]));
        let src = SampleImage::Rgb8(&img);
        let (_, a) = src.sample_bilinear_linear_rgba(1.0, 0.0, InputDecodePolicy::AssumeSRGB);
        assert_eq!(a, 1.0);
        let (_, a_out) = src.sample_bilinear_linear_rgba(5.0, 0.0, InputDecodePolicy::AssumeSRGB);
        assert_eq!(a_out, 0.0);
        // f32 sources pass alpha through untouched.
        let mut f = image::Rgba32FImage::new(1, 1);
        f.put_pixel(0, 0, image::Rgba([0.25, 0.5, 0.75, 0.125]));
        let src = SampleImage::Rgba32F(&f);
        let (rgb, a) = src.sample_bilinear_linear_rgba(0.0, 0.0, InputDecodePolicy::AssumeSRGB);
        assert_eq!(rgb, [0.25, 0.5, 0.75]);
        assert_eq!(a, 0.125);
        // Threshold: 0.125 is coverage; a sub-quantum f32 alpha is not.
        assert!(crate::sample::alpha_is_coverage(a));
        assert!(!crate::sample::alpha_is_coverage(0.0));
        assert!(!crate::sample::alpha_is_coverage(0.0005));
        assert!(!crate::sample::alpha_is_coverage(
            crate::sample::ALPHA_MIN_COVERAGE
        ));
        assert!(crate::sample::alpha_is_coverage(2.0 / 255.0));
    }
}
