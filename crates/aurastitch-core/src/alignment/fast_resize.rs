//! Parallel resize for the alignment front end, bit-exact with
//! `image::imageops::resize` (image 0.25) for the Lanczos3 and Triangle
//! filters.
//!
//! The crate's resize is single-threaded and routes every pixel through an
//! RGBA f32 intermediate; on a 12-48 MP RAW decode it was the largest single
//! cost of `align`. This module repeats the same arithmetic in the same order
//! (identical tap windows, f32 kernel weights normalised the same way,
//! left-to-right f32 accumulation without fused multiply-add, the same clamp
//! and round-half-away-from-zero on output), split over rows with rayon.
//! Each output sample is computed independently, so the result does not
//! depend on the thread count, and it equals the crate's output byte for
//! byte (pinned by the tests below and by the alignment fixtures).

use image::{DynamicImage, ImageBuffer, Pixel};
use rayon::prelude::*;

fn sinc(t: f32) -> f32 {
    let a = t * std::f32::consts::PI;
    if t == 0.0 {
        1.0
    } else {
        a.sin() / a
    }
}

fn lanczos3(x: f32) -> f32 {
    if x.abs() < 3.0 {
        sinc(x) * sinc(x / 3.0)
    } else {
        0.0
    }
}

fn triangle(x: f32) -> f32 {
    if x.abs() < 1.0 {
        1.0 - x.abs()
    } else {
        0.0
    }
}

/// The filters this module reproduces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filter {
    Lanczos3,
    Triangle,
}

impl Filter {
    fn kernel(self) -> fn(f32) -> f32 {
        match self {
            Filter::Lanczos3 => lanczos3,
            Filter::Triangle => triangle,
        }
    }

    fn support(self) -> f32 {
        match self {
            Filter::Lanczos3 => 3.0,
            Filter::Triangle => 1.0,
        }
    }

    fn image_filter(self) -> image::imageops::FilterType {
        match self {
            Filter::Lanczos3 => image::imageops::FilterType::Lanczos3,
            Filter::Triangle => image::imageops::FilterType::Triangle,
        }
    }
}

/// One output position's source window: first source index and the
/// normalised weights, exactly as the crate computes them.
struct Taps {
    left: usize,
    weights: Vec<f32>,
}

fn taps(src: u32, dst: u32, filter: Filter) -> Vec<Taps> {
    let kernel = filter.kernel();
    let ratio = src as f32 / dst as f32;
    let sratio = if ratio < 1.0 { 1.0 } else { ratio };
    let support = filter.support() * sratio;
    (0..dst)
        .map(|out| {
            let input = (out as f32 + 0.5) * ratio;
            let left = ((input - support).floor() as i64).clamp(0, src as i64 - 1);
            let right = ((input + support).ceil() as i64).clamp(left + 1, src as i64);
            let input = input - 0.5;
            let mut weights: Vec<f32> = (left..right)
                .map(|i| kernel((i as f32 - input) / sratio))
                .collect();
            let mut sum = 0.0f32;
            for w in &weights {
                sum += *w;
            }
            for w in weights.iter_mut() {
                *w /= sum;
            }
            Taps {
                left: left as usize,
                weights,
            }
        })
        .collect()
}

/// Sample types the crate's resize writes through `FloatNearest`.
trait Sample: Copy + Send + Sync + 'static {
    const MIN: f32;
    const MAX: f32;
    fn to_f32(self) -> f32;
    fn from_clamped(v: f32) -> Self;
}

impl Sample for u8 {
    const MIN: f32 = 0.0;
    const MAX: f32 = 255.0;
    fn to_f32(self) -> f32 {
        self as f32
    }
    fn from_clamped(v: f32) -> Self {
        v.round() as u8
    }
}

impl Sample for u16 {
    const MIN: f32 = 0.0;
    const MAX: f32 = 65535.0;
    fn to_f32(self) -> f32 {
        self as f32
    }
    fn from_clamped(v: f32) -> Self {
        v.round() as u16
    }
}

impl Sample for f32 {
    const MIN: f32 = 0.0;
    const MAX: f32 = 1.0;
    fn to_f32(self) -> f32 {
        self
    }
    fn from_clamped(v: f32) -> Self {
        v
    }
}

fn clamp(a: f32, min: f32, max: f32) -> f32 {
    if a < min {
        min
    } else if a > max {
        max
    } else {
        a
    }
}

/// Vertical pass for one output row: `0 + v0*w0 + v1*w1 + ...` per sample, in
/// tap order, four taps per sweep and in blocks that stay in the L1 cache.
fn accumulate_rows<S: Sample>(src: &[S], stride: usize, tap: &Taps, row: &mut [f32]) {
    const BLOCK: usize = 2048;
    row.fill(0.0);
    for (b, block) in row.chunks_mut(BLOCK).enumerate() {
        let len = block.len();
        let line = |i: usize| &src[(tap.left + i) * stride + b * BLOCK..][..len];
        let (quads, rest) = tap.weights.as_chunks::<4>();
        for (q, w) in quads.iter().enumerate() {
            let [l0, l1, l2, l3] = [0, 1, 2, 3].map(|k| line(q * 4 + k));
            for ((((t, v0), v1), v2), v3) in block.iter_mut().zip(l0).zip(l1).zip(l2).zip(l3) {
                *t = *t
                    + v0.to_f32() * w[0]
                    + v1.to_f32() * w[1]
                    + v2.to_f32() * w[2]
                    + v3.to_f32() * w[3];
            }
        }
        for (i, w) in rest.iter().enumerate() {
            for (t, v) in block.iter_mut().zip(line(quads.len() * 4 + i)) {
                *t += v.to_f32() * *w;
            }
        }
    }
}

/// Interleaved `C`-channel resize; `src` is `w * h * C`. Each output row runs
/// both passes on its own scratch row, so no full intermediate is held.
fn resize_interleaved<S: Sample, const C: usize>(
    src: &[S],
    w: u32,
    h: u32,
    nw: u32,
    nh: u32,
    filter: Filter,
) -> Vec<S> {
    let stride = w as usize * C;
    let vtaps = taps(h, nh, filter);
    let htaps = taps(w, nw, filter);
    let mut out = vec![S::from_clamped(0.0); nw as usize * nh as usize * C];
    out.par_chunks_mut(nw as usize * C)
        .zip(vtaps.par_iter())
        .for_each_init(
            || vec![0.0f32; stride],
            |line, (row, vtap)| {
                // Vertical pass (the crate keeps it unclamped).
                accumulate_rows(src, stride, vtap, line);
                // Horizontal pass with the output clamp and rounding.
                for (px_out, tap) in row.as_chunks_mut::<C>().0.iter_mut().zip(&htaps) {
                    // All channels of a pixel together; each channel's sum
                    // still runs in tap order.
                    let mut t = [0.0f32; C];
                    let window = &line.as_chunks::<C>().0[tap.left..][..tap.weights.len()];
                    for (px, wt) in window.iter().zip(&tap.weights) {
                        for c in 0..C {
                            t[c] += px[c] * *wt;
                        }
                    }
                    *px_out = t.map(|t| S::from_clamped(clamp(t, S::MIN, S::MAX)));
                }
            },
        );
    out
}

fn resize_buffer<P>(
    img: &ImageBuffer<P, Vec<P::Subpixel>>,
    nw: u32,
    nh: u32,
    filter: Filter,
) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P: Pixel + 'static,
    P::Subpixel: Sample,
{
    let (w, h) = img.dimensions();
    if (w, h) == (nw, nh) || w == 0 || h == 0 {
        return image::imageops::resize(img, nw, nh, filter.image_filter());
    }
    let src = img.as_raw();
    let data = match P::CHANNEL_COUNT {
        1 => resize_interleaved::<_, 1>(src, w, h, nw, nh, filter),
        3 => resize_interleaved::<_, 3>(src, w, h, nw, nh, filter),
        4 => resize_interleaved::<_, 4>(src, w, h, nw, nh, filter),
        _ => return image::imageops::resize(img, nw, nh, filter.image_filter()),
    };
    ImageBuffer::from_raw(nw, nh, data).expect("resize output matches its dimensions")
}

/// `image.resize_exact(nw, nh, filter)`, parallel and bit-identical.
pub(crate) fn resize_exact(image: &DynamicImage, nw: u32, nh: u32, filter: Filter) -> DynamicImage {
    match image {
        DynamicImage::ImageLuma8(b) => DynamicImage::ImageLuma8(resize_buffer(b, nw, nh, filter)),
        DynamicImage::ImageRgb8(b) => DynamicImage::ImageRgb8(resize_buffer(b, nw, nh, filter)),
        DynamicImage::ImageRgba8(b) => DynamicImage::ImageRgba8(resize_buffer(b, nw, nh, filter)),
        DynamicImage::ImageLuma16(b) => DynamicImage::ImageLuma16(resize_buffer(b, nw, nh, filter)),
        DynamicImage::ImageRgb16(b) => DynamicImage::ImageRgb16(resize_buffer(b, nw, nh, filter)),
        DynamicImage::ImageRgba16(b) => DynamicImage::ImageRgba16(resize_buffer(b, nw, nh, filter)),
        DynamicImage::ImageRgb32F(b) => DynamicImage::ImageRgb32F(resize_buffer(b, nw, nh, filter)),
        DynamicImage::ImageRgba32F(b) => {
            DynamicImage::ImageRgba32F(resize_buffer(b, nw, nh, filter))
        }
        other => other.resize_exact(nw, nh, filter.image_filter()),
    }
}

/// `image.resize(nw, nh, filter)` (aspect-preserving target size), parallel
/// and bit-identical.
pub(crate) fn resize(image: &DynamicImage, nw: u32, nh: u32, filter: Filter) -> DynamicImage {
    let (w, h) = (image.width(), image.height());
    if (nw, nh) == (w, h) {
        return image.clone();
    }
    let (w2, h2) = resize_dimensions(w, h, nw, nh);
    resize_exact(image, w2, h2, filter)
}

/// The image crate's aspect-preserving target size for `DynamicImage::resize`.
pub(crate) fn resize_dimensions(width: u32, height: u32, nwidth: u32, nheight: u32) -> (u32, u32) {
    let ratio = f64::min(
        f64::from(nwidth) / f64::from(width),
        f64::from(nheight) / f64::from(height),
    );
    let nw = ((f64::from(width) * ratio).round() as u64).max(1);
    let nh = ((f64::from(height) * ratio).round() as u64).max(1);
    (
        nw.min(u64::from(u32::MAX)) as u32,
        nh.min(u64::from(u32::MAX)) as u32,
    )
}

/// `gray` resized with `filter`, parallel and bit-identical.
pub(crate) fn resize_gray(
    gray: &image::GrayImage,
    nw: u32,
    nh: u32,
    filter: Filter,
) -> image::GrayImage {
    resize_buffer(gray, nw, nh, filter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops::FilterType;

    #[test]
    fn rows_longer_than_a_block_match_the_image_crate() {
        let wide = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(1501, 37, |x, y| {
            image::Rgb([0, 1, 2].map(|c| (noise(7 + c, y * 1501 + x) & 0xFFFF) as f32 / 65535.0))
        }));
        for (filter, theirs) in [
            (Filter::Lanczos3, FilterType::Lanczos3),
            (Filter::Triangle, FilterType::Triangle),
        ] {
            assert_eq!(
                resize_exact(&wide, 700, 11, filter).as_bytes(),
                wide.resize_exact(700, 11, theirs).as_bytes()
            );
        }
    }

    fn noise(seed: u32, i: u32) -> u32 {
        let mut x = seed.wrapping_mul(0x9E37_79B9) ^ i.wrapping_mul(0x85EB_CA6B);
        x ^= x >> 15;
        x = x.wrapping_mul(0x2C1B_3C6D);
        x ^ (x >> 12)
    }

    #[test]
    fn matches_the_image_crate_for_every_sample_type() {
        let (w, h) = (157u32, 93u32);
        let rgb8 = image::RgbImage::from_fn(w, h, |x, y| {
            let n = noise(1, y * w + x);
            image::Rgb([n as u8, (n >> 8) as u8, (n >> 16) as u8])
        });
        let gray = image::GrayImage::from_fn(w, h, |x, y| image::Luma([noise(2, y * w + x) as u8]));
        let rgb16 = image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(w, h, |x, y| {
            let n = noise(3, y * w + x);
            image::Rgb([n as u16, (n >> 16) as u16, (n >> 3) as u16])
        });
        // Values above 1 and below 0 exercise the output clamp.
        let rgb32 = image::Rgb32FImage::from_fn(w, h, |x, y| {
            let n = noise(4, y * w + x);
            image::Rgb([
                (n & 0xFFF) as f32 / 3000.0 - 0.1,
                ((n >> 12) & 0xFFF) as f32 / 4095.0,
                ((n >> 20) & 0xFFF) as f32 / 2000.0,
            ])
        });
        let images = [
            DynamicImage::ImageRgb8(rgb8),
            DynamicImage::ImageLuma8(gray),
            DynamicImage::ImageRgb16(rgb16),
            DynamicImage::ImageRgb32F(rgb32),
        ];
        for img in &images {
            for (filter, theirs_filter) in [
                (Filter::Lanczos3, FilterType::Lanczos3),
                (Filter::Triangle, FilterType::Triangle),
            ] {
                for &(nw, nh) in &[(80u32, 47u32), (31, 60), (157, 40), (300, 190), (1, 1)] {
                    let ours = resize_exact(img, nw, nh, filter);
                    let theirs = img.resize_exact(nw, nh, theirs_filter);
                    assert_eq!(
                        ours.as_bytes(),
                        theirs.as_bytes(),
                        "{filter:?} {nw}x{nh} {:?}",
                        img.color()
                    );
                }
                let ours = resize(img, 64, 64, filter);
                let theirs = img.resize(64, 64, theirs_filter);
                assert_eq!(ours.as_bytes(), theirs.as_bytes(), "{filter:?} aspect");
            }
        }
    }
}
