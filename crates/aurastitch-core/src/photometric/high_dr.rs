//! Scene dynamic-range classification for the auto exposure-fusion default
//! (ADR-0012).
//!
//! A comparison on real 16-bit high-DR sets found the
//! default multiband render leaving a crushed-shadow tail that the opt-in
//! exposure-fusion blend largely removes (slovenia: per-source exposure p5
//! −2.28 stops default vs −1.61 fused, medians closer to source tone; the
//! decoder/encode chain itself was verified tone-correct). Fusion is
//! therefore auto-enabled when the decoded inputs measure as
//! high-dynamic-range. The detector is a pure function of decoded pixels:
//! deterministic across runs and platforms.
//!
//! Metric domain: display-referred luma. 8/16-bit inputs are treated as
//! sRGB-encoded (the `AssumeSRGB` decode convention); float inputs are
//! scene-linear and are encoded to sRGB display first so all input families
//! produce comparable numbers. Analysis point-samples a fixed stride grid
//! (no interpolation, no block averaging), so the result only depends on
//! pixel values.

use image::GenericImageView as _;

/// Measured dynamic-range profile of an image set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicRangeProfile {
    /// Mean over inputs of the fraction of luma samples below
    /// [`SHADOW_LUMA`] (deep-shadow mass; foliage/gorge interiors).
    pub shadow_fraction: f64,
    /// Median over inputs of `log2(p99.5 / p50)` display luma — how far the
    /// highlights stretch above the midtone.
    pub median_log2_span: f64,
}

/// Display luma below which a sample counts as crushed shadow.
pub const SHADOW_LUMA: f64 = 0.04;
/// Mean shadow mass above which a set is classified high-DR. Calibrated on
/// the comparison sets (slovenia gorge 0.082 trips; brava 0.007 and
/// malaga dusk 0.015 do not).
pub const HIGH_DR_SHADOW_FRACTION: f64 = 0.05;
/// Median highlight span (stops above midtone) above which a set is
/// classified high-DR even without deep-shadow mass. Same calibration:
/// slovenia 2.13 trips; brava 1.40 / malaga 0.78 do not.
pub const HIGH_DR_LOG2_SPAN: f64 = 1.8;
/// Analysis grid cap (long edge). Luma is point-sampled on a fixed stride
/// grid of at most this many cells per image before the percentiles are
/// taken.
const ANALYSIS_MAX_EDGE: u32 = 128;
/// Inputs smaller than this on the long edge are synthetic micro-fixtures
/// (preview/scheduling patterns, thumbnails), not photographic scenes: they
/// never contribute to the profile. The thresholds above are calibrated on
/// real camera images, and an isolated-dots-on-black 16x8 test pattern must
/// not flip the auto-fusion default on a deterministic fixture.
const MIN_PHOTOGRAPHIC_EDGE: u32 = 256;

impl DynamicRangeProfile {
    /// Classification thresholds: deep-shadow mass OR highlight span.
    pub fn is_high_dr(&self) -> bool {
        self.shadow_fraction > HIGH_DR_SHADOW_FRACTION || self.median_log2_span > HIGH_DR_LOG2_SPAN
    }
}

/// Classify a set of decoded inputs. `None` when no usable pixels exist.
pub fn profile_dynamic_range(images: &[image::DynamicImage]) -> Option<DynamicRangeProfile> {
    let mut shadow_fracs = Vec::with_capacity(images.len());
    let mut spans = Vec::with_capacity(images.len());
    for img in images {
        let Some((shadow, span)) = per_image_profile(img) else {
            continue;
        };
        shadow_fracs.push(shadow);
        spans.push(span);
    }
    if shadow_fracs.is_empty() {
        return None;
    }
    shadow_fracs.sort_by(|a, b| a.total_cmp(b));
    spans.sort_by(|a, b| a.total_cmp(b));
    Some(DynamicRangeProfile {
        shadow_fraction: shadow_fracs.iter().sum::<f64>() / shadow_fracs.len() as f64,
        median_log2_span: percentile_sorted(&spans, 0.5),
    })
}

/// Effective auto decision used by the pipeline: fusion is enabled when it is
/// explicitly requested, or when the auto knob is on and the inputs measure
/// high-DR.
pub fn exposure_fusion_effective(
    explicit: bool,
    auto: bool,
    images: &[image::DynamicImage],
) -> bool {
    if explicit {
        return true;
    }
    if !auto {
        return false;
    }
    matches!(profile_dynamic_range(images), Some(p) if p.is_high_dr())
}

fn per_image_profile(img: &image::DynamicImage) -> Option<(f64, f64)> {
    // Display-referred luma grid via stride point sampling.
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || w.max(h) < MIN_PHOTOGRAPHIC_EDGE {
        return None;
    }
    let step = (w.max(h) as f64 / ANALYSIS_MAX_EDGE as f64).ceil().max(1.0) as u32;
    let mut luma: Vec<f64> = Vec::new();
    let push = |luma: &mut Vec<f64>, rgb: [f64; 3]| {
        let [r, g, b] = rgb;
        luma.push(0.2126 * r + 0.7152 * g + 0.0722 * b);
    };
    // Sample every `step`-th pixel (deterministic grid; block averaging is not
    // needed at this grid size and raw indexing keeps the pass allocation-free).
    match img {
        image::DynamicImage::ImageRgb8(im) => {
            for y in (0..h).step_by(step as usize) {
                for x in (0..w).step_by(step as usize) {
                    let p = im.get_pixel(x, y).0;
                    push(
                        &mut luma,
                        [
                            p[0] as f64 / 255.0,
                            p[1] as f64 / 255.0,
                            p[2] as f64 / 255.0,
                        ],
                    );
                }
            }
        }
        image::DynamicImage::ImageRgba8(im) => {
            for y in (0..h).step_by(step as usize) {
                for x in (0..w).step_by(step as usize) {
                    let p = im.get_pixel(x, y).0;
                    push(
                        &mut luma,
                        [
                            p[0] as f64 / 255.0,
                            p[1] as f64 / 255.0,
                            p[2] as f64 / 255.0,
                        ],
                    );
                }
            }
        }
        image::DynamicImage::ImageRgb16(im) => {
            for y in (0..h).step_by(step as usize) {
                for x in (0..w).step_by(step as usize) {
                    let p = im.get_pixel(x, y).0;
                    push(
                        &mut luma,
                        [
                            crate::color::transfer::srgb_u16_to_linear_f32(p[0])
                                .srgb_encode_display(),
                            crate::color::transfer::srgb_u16_to_linear_f32(p[1])
                                .srgb_encode_display(),
                            crate::color::transfer::srgb_u16_to_linear_f32(p[2])
                                .srgb_encode_display(),
                        ],
                    );
                }
            }
        }
        image::DynamicImage::ImageRgba16(im) => {
            for y in (0..h).step_by(step as usize) {
                for x in (0..w).step_by(step as usize) {
                    let p = im.get_pixel(x, y).0;
                    push(
                        &mut luma,
                        [
                            crate::color::transfer::srgb_u16_to_linear_f32(p[0])
                                .srgb_encode_display(),
                            crate::color::transfer::srgb_u16_to_linear_f32(p[1])
                                .srgb_encode_display(),
                            crate::color::transfer::srgb_u16_to_linear_f32(p[2])
                                .srgb_encode_display(),
                        ],
                    );
                }
            }
        }
        image::DynamicImage::ImageRgb32F(im) => {
            for y in (0..h).step_by(step as usize) {
                for x in (0..w).step_by(step as usize) {
                    let p = im.get_pixel(x, y).0;
                    push(
                        &mut luma,
                        [
                            p[0].srgb_encode_display(),
                            p[1].srgb_encode_display(),
                            p[2].srgb_encode_display(),
                        ],
                    );
                }
            }
        }
        image::DynamicImage::ImageRgba32F(im) => {
            for y in (0..h).step_by(step as usize) {
                for x in (0..w).step_by(step as usize) {
                    let p = im.get_pixel(x, y).0;
                    push(
                        &mut luma,
                        [
                            p[0].srgb_encode_display(),
                            p[1].srgb_encode_display(),
                            p[2].srgb_encode_display(),
                        ],
                    );
                }
            }
        }
        other => {
            let rgba = other.to_rgba8();
            let (w, h) = rgba.dimensions();
            let step = (w.max(h) as f64 / ANALYSIS_MAX_EDGE as f64).ceil().max(1.0) as u32;
            for y in (0..h).step_by(step as usize) {
                for x in (0..w).step_by(step as usize) {
                    let p = rgba.get_pixel(x, y).0;
                    push(
                        &mut luma,
                        [
                            p[0] as f64 / 255.0,
                            p[1] as f64 / 255.0,
                            p[2] as f64 / 255.0,
                        ],
                    );
                }
            }
        }
    }
    if luma.is_empty() {
        return None;
    }
    let shadow = luma.iter().filter(|&&l| l < SHADOW_LUMA).count() as f64 / luma.len() as f64;
    luma.sort_by(|a, b| a.total_cmp(b));
    let p50 = percentile_sorted(&luma, 0.5);
    let p995 = percentile_sorted(&luma, 0.995);
    let span = ((p995.max(1e-4) / p50.max(1e-4)).log2()).clamp(0.0, 16.0);
    Some((shadow, span))
}

/// Nearest-rank percentile of an already-sorted slice.
fn percentile_sorted(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64) * q).floor() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

trait SrgbEncodeDisplay {
    /// Linear → sRGB display, clamped to [0,1] (analysis domain only).
    fn srgb_encode_display(self) -> f64;
}

impl SrgbEncodeDisplay for f32 {
    fn srgb_encode_display(self) -> f64 {
        let x = (self as f64).clamp(0.0, 1.0);
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    }
}

impl SrgbEncodeDisplay for f64 {
    fn srgb_encode_display(self) -> f64 {
        let x = self.clamp(0.0, 1.0);
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray_gradient_rgb8(lo: u8, hi: u8, w: u32, h: u32) -> image::DynamicImage {
        let mut im = image::RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x + y) as f32 / (w + h - 2) as f32;
                let v = lo as f32 + (hi as f32 - lo as f32) * t;
                im.put_pixel(x, y, image::Rgb([v as u8, v as u8, v as u8]));
            }
        }
        image::DynamicImage::ImageRgb8(im)
    }

    #[test]
    fn flat_midtone_image_is_not_high_dr() {
        let flat = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            320,
            256,
            image::Rgb([128, 128, 128]),
        ));
        let p = profile_dynamic_range(&[flat.clone(), flat]).unwrap();
        assert!(!p.is_high_dr(), "{p:?}");
        assert!(p.shadow_fraction < 1e-6);
        assert!(p.median_log2_span < 0.1);
    }

    #[test]
    fn deep_shadow_plus_bright_highlights_is_high_dr() {
        // A frame that is 30% pure shadow and has bright highlights: the
        // slovenia-gorge shape.
        let mut im = image::RgbImage::new(256, 256);
        for y in 0..256u32 {
            for x in 0..256u32 {
                let v = if y < 76 {
                    2u8 // crushed shadow band
                } else if y > 220 {
                    250u8 // highlights
                } else {
                    128u8
                };
                im.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        let p = profile_dynamic_range(&[image::DynamicImage::ImageRgb8(im)]).unwrap();
        assert!(p.is_high_dr(), "{p:?}");
        assert!(p.shadow_fraction > HIGH_DR_SHADOW_FRACTION);
    }

    #[test]
    fn high_contrast_span_alone_trips_the_detector() {
        let mut im = image::RgbImage::new(256, 256);
        for y in 0..256u32 {
            for x in 0..256u32 {
                // Midtones sit very low (exposed-for-highlight dusk frame).
                let v = if x > 240 { 255u8 } else { 30 };
                im.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        let p = profile_dynamic_range(&[image::DynamicImage::ImageRgb8(im)]).unwrap();
        assert!(p.is_high_dr(), "{p:?}");
        assert!(p.median_log2_span > HIGH_DR_LOG2_SPAN);
    }

    #[test]
    fn moderate_gradient_does_not_trip() {
        let grad = gray_gradient_rgb8(40, 220, 256, 256);
        let p = profile_dynamic_range(&[grad]).unwrap();
        assert!(!p.is_high_dr(), "{p:?}");
    }

    #[test]
    fn explicit_setting_wins_over_detector() {
        let dark = gray_gradient_rgb8(0, 3, 256, 256);
        assert!(exposure_fusion_effective(
            true,
            false,
            std::slice::from_ref(&dark)
        ));
        assert!(!exposure_fusion_effective(
            false,
            false,
            std::slice::from_ref(&dark)
        ));
        // auto=true with high-DR content (all-shadow frames trip the shadow
        // fraction) enables fusion.
        assert!(exposure_fusion_effective(false, true, &[dark]));
    }

    #[test]
    fn empty_inputs_return_none() {
        assert!(profile_dynamic_range(&[]).is_none());
        let empty = image::DynamicImage::new_rgb8(0, 0);
        assert!(profile_dynamic_range(&[empty]).is_none());
    }

    #[test]
    fn sixteen_bit_and_eight_bit_agree_on_same_scene() {
        // The same scene encoded as 8-bit and 16-bit sRGB must classify the
        // same way (the analysis domain unifies them).
        let mut im8 = image::RgbImage::new(256, 256);
        let mut im16: image::ImageBuffer<image::Rgb<u16>, Vec<u16>> =
            image::ImageBuffer::new(256, 256);
        for y in 0..256u32 {
            for x in 0..256u32 {
                let v8 = if y < 76 {
                    2u8
                } else if y > 220 {
                    250
                } else {
                    128
                };
                let v16 = ((v8 as u16) << 8) | v8 as u16;
                im8.put_pixel(x, y, image::Rgb([v8, v8, v8]));
                im16.put_pixel(x, y, image::Rgb([v16, v16, v16]));
            }
        }
        let p8 = profile_dynamic_range(&[image::DynamicImage::ImageRgb8(im8)]).unwrap();
        let p16 = profile_dynamic_range(&[image::DynamicImage::ImageRgb16(im16)]).unwrap();
        assert_eq!(p8.is_high_dr(), p16.is_high_dr());
        assert!((p8.shadow_fraction - p16.shadow_fraction).abs() < 0.01);
    }

    /// Micro-fixtures (preview/scheduling patterns) are exempt: even a
    /// dots-on-black pattern that measures extreme shadow/span must not flip
    /// the auto-fusion default (the rig-preview-2x2 regression).
    #[test]
    fn micro_fixtures_never_classify_high_dr() {
        let mut im = image::RgbImage::new(16, 8);
        for y in 0..8u32 {
            for x in 0..16u32 {
                let v = if (x + y) % 7 == 0 { 255u8 } else { 0 };
                im.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        let profile = profile_dynamic_range(&[image::DynamicImage::ImageRgb8(im.clone())]);
        assert!(profile.is_none(), "sub-256px inputs must be skipped");
        // And the effective decision stays off for them.
        assert!(!exposure_fusion_effective(
            false,
            true,
            &[image::DynamicImage::ImageRgb8(im)]
        ));
    }
}

#[cfg(test)]
mod real_probe {
    /// Calibration probe: run the detector over a directory of real sources.
    /// `AURASTITCH_HIGHDR_PROBE_DIR=<dir> cargo test -p aurastitch-core --lib photometric::high_dr::real_probe -- --ignored --nocapture`
    #[test]
    #[ignore = "needs local photos; set AURASTITCH_HIGHDR_PROBE_DIR"]
    fn probe_directory_profiles() {
        let dir = std::env::var_os("AURASTITCH_HIGHDR_PROBE_DIR")
            .expect("AURASTITCH_HIGHDR_PROBE_DIR is not set");
        let mut paths: Vec<_> = std::fs::read_dir(std::path::Path::new(&dir))
            .expect("read probe dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                matches!(
                    p.extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .as_deref(),
                    Some("tif" | "tiff" | "png" | "jpg" | "jpeg")
                ) && !p
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .contains("Panorama")
            })
            .collect();
        paths.sort();
        assert!(!paths.is_empty(), "no images in probe dir");
        let images: Vec<image::DynamicImage> = paths
            .iter()
            .map(|p| crate::input::load_any_image(p, None, None).expect("decode"))
            .collect();
        let profile = super::profile_dynamic_range(&images).expect("profile");
        println!(
            "PROBE {}: shadow_fraction={:.4} median_log2_span={:.3} high_dr={}",
            dir.to_string_lossy(),
            profile.shadow_fraction,
            profile.median_log2_span,
            profile.is_high_dr()
        );
    }
}
