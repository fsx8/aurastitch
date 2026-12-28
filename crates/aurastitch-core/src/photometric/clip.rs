//! Exposure gains that leave blown-out white alone.
//!
//! A sample at the top of its range only says "at least this bright". Scaling
//! it down by an exposure or white balance gain turns blown sky into a flat
//! grey patch beside the white of the next frame. Samples close to the clip
//! level therefore move toward the panorama's white instead of keeping the
//! full gain.
//!
//! All values are linear light. The clip level is 1.0 there as well as in the
//! encoded file, and the fade needs no transfer function in the warp loop.

use super::exposure::ImageGain;

/// Average slope of the fade, relative to an unscaled image. The fade starts
/// where a line of this slope would leave the plain gain to end at white, so
/// it is short for gains near one and never steep enough to draw a contour.
const FADE_SLOPE: f32 = 2.0;

/// No fade starts below this level, whatever the gain.
const FADE_FLOOR: f32 = (FADE_SLOPE - 1.0) / FADE_SLOPE;

/// What clipped white becomes in the panorama: the brightest gain of the set
/// in each channel, at most one. A set with one common gain or white balance
/// keeps it on white too, since no frame would stand out.
pub fn white_level(gains: &[ImageGain]) -> [f32; 3] {
    if gains.is_empty() || gains.iter().any(|gain| !gain.enabled) {
        return [1.0; 3];
    }
    std::array::from_fn(|c| {
        gains
            .iter()
            .map(|gain| gain.gain_rgb[c])
            .fold(0.0, f32::max)
            .min(1.0)
    })
}

/// Whether the brightest value an image can store may stand for anything
/// brighter. Float sources (RAW, HDR merges) carry highlights above white and
/// have their own handling (ADR-0046, ADR-0048).
pub fn clips_at_white(image: &image::DynamicImage) -> bool {
    !matches!(
        image,
        image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_)
    )
}

/// The gain of one image with the panorama's white (see [`white_level`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleGain {
    pub gain: [f32; 3],
    /// All zero for sources that do not clip: no fade.
    pub white: [f32; 3],
}

impl SampleGain {
    pub fn new(gains: &[ImageGain], idx: usize, clips: bool) -> Self {
        let gain = gains
            .get(idx)
            .filter(|gain| gain.enabled)
            .map_or([1.0; 3], |gain| gain.gain_rgb);
        let white = if clips { white_level(gains) } else { [0.0; 3] };
        Self { gain, white }
    }

    /// `source` is the sample as decoded, `corrected` the same sample after
    /// vignetting correction.
    #[inline]
    pub fn apply(&self, source: [f32; 3], corrected: [f32; 3]) -> [f32; 3] {
        apply_gain(source, corrected, self.gain, self.white)
    }
}

/// [`SampleGain`] for one sample without vignetting correction. Looks the
/// white level up only for samples that can need it.
#[inline]
pub fn apply_image_gain(
    gains: &[ImageGain],
    idx: usize,
    image: &image::DynamicImage,
    rgb: [f32; 3],
) -> [f32; 3] {
    let reduced = gains
        .get(idx)
        .is_some_and(|gain| gain.enabled && gain.gain_rgb.iter().any(|&g| g < 1.0));
    let fades = reduced && rgb.iter().all(|&v| v > FADE_FLOOR) && clips_at_white(image);
    SampleGain::new(gains, idx, fades).apply(rgb, rgb)
}

/// The fade follows the darkest channel: a saturated color with one or two
/// clipped channels is not white and keeps its gain and hue.
#[inline]
pub fn apply_gain(
    source: [f32; 3],
    corrected: [f32; 3],
    gain: [f32; 3],
    white: [f32; 3],
) -> [f32; 3] {
    let scaled = [
        corrected[0] * gain[0],
        corrected[1] * gain[1],
        corrected[2] * gain[2],
    ];
    let level = source[0].min(source[1]).min(source[2]);
    if !may_be_clipped(level) || white.contains(&0.0) {
        return scaled;
    }
    let scaled = limit_lift(level, source, scaled, gain, white);
    let target = [
        source[0] * white[0],
        source[1] * white[1],
        source[2] * white[2],
    ];
    let ratio = (scaled[0] / target[0])
        .min(scaled[1] / target[1])
        .min(scaled[2] / target[2]);
    let fade = clip_fade(level, ratio);
    if fade <= 0.0 {
        return scaled;
    }
    std::array::from_fn(|c| scaled[c] + (target[c] - scaled[c]).max(0.0) * fade)
}

/// Vignetting correction makes the corners of a blown sky brighter than its
/// center, although both only say "at least white". Near the clip level a
/// sample lifted above white (or above its plain gain, if that is higher) comes
/// back down to it. One factor for all channels keeps the hue.
#[inline]
fn limit_lift(
    level: f32,
    source: [f32; 3],
    scaled: [f32; 3],
    gain: [f32; 3],
    white: [f32; 3],
) -> [f32; 3] {
    let excess = (scaled[0] / (source[0] * gain[0]).max(white[0]))
        .max(scaled[1] / (source[1] * gain[1]).max(white[1]))
        .max(scaled[2] / (source[2] * gain[2]).max(white[2]));
    let fade = clip_fade(level, 1.0 / excess);
    if fade <= 0.0 {
        return scaled;
    }
    let factor = 1.0 / (1.0 + (excess - 1.0) * fade);
    scaled.map(|v| v * factor)
}

/// False for NaN too.
#[inline]
fn may_be_clipped(level: f32) -> bool {
    level > FADE_FLOOR
}

/// How far a sample moves toward white: 0 keeps the gain, 1 is white. `level`
/// is its darkest channel, `ratio` its gain relative to white.
#[inline]
fn clip_fade(level: f32, ratio: f32) -> f32 {
    if !(ratio < 1.0 && may_be_clipped(level)) {
        return 0.0;
    }
    let start = (FADE_SLOPE - 1.0) / (FADE_SLOPE - ratio);
    // Rounding, for a ratio just below one.
    if start >= 1.0 {
        return 0.0;
    }
    let t = ((level - start) / (1.0 - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Brightness comparison of several frames at one place, for motion analysis.
/// `lumas` holds the samples after their plain gains, `levels` the darkest
/// channel of each as decoded (0 for sources that do not clip).
///
/// A clipped sample only says "at least this bright", so it cannot contradict
/// a brighter one. Each sample near the clip level is a range from its own
/// brightness up to the brightest sample; all move as close together as the
/// ranges allow. What still differs is real.
pub fn reconcile_clipped(lumas: &mut [f32], levels: &[f32]) {
    let brightest = lumas.iter().copied().fold(0.0, f32::max);
    let top =
        |luma: f32, level: f32| luma + (brightest - luma) * clip_fade(level, luma / brightest);
    let lowest_top = lumas
        .iter()
        .zip(levels)
        .map(|(&luma, &level)| top(luma, level))
        .fold(f32::INFINITY, f32::min);
    let meeting = if lowest_top >= brightest {
        brightest
    } else {
        0.5 * (brightest + lowest_top)
    };
    for (luma, &level) in lumas.iter_mut().zip(levels) {
        *luma = luma.max(meeting.min(top(*luma, level)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photometric::srgb_u8_to_linear_f32;

    const WHITE: [f32; 3] = [1.0; 3];

    fn gains(values: &[[f32; 3]]) -> Vec<ImageGain> {
        values
            .iter()
            .map(|&gain_rgb| ImageGain {
                gain_rgb,
                enabled: true,
                group_id: None,
            })
            .collect()
    }

    fn plain(rgb: [f32; 3], gain: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|c| rgb[c] * gain[c])
    }

    #[test]
    fn clipped_white_stays_white_under_exposure_and_tint() {
        for gain in [[0.6; 3], [0.98; 3], [0.1; 3], [1.0, 0.93, 0.87]] {
            assert_eq!(apply_gain(WHITE, WHITE, gain, WHITE), WHITE, "{gain:?}");
        }
        let almost_one = 1.0f32.next_down();
        assert_eq!(
            apply_gain(WHITE, WHITE, [almost_one; 3], WHITE),
            [almost_one; 3]
        );
        // Gains above one are not touched.
        assert_eq!(
            apply_gain(WHITE, WHITE, [1.4, 1.0, 0.8], WHITE),
            [1.4, 1.0, 1.0]
        );
    }

    #[test]
    fn a_clipped_frame_has_one_white_whatever_the_vignetting() {
        // Lifted corners used to end brighter than the center of a blown sky.
        for falloff in [1.0f32, 0.9, 0.75, 0.6] {
            let corrected = WHITE.map(|v| v / falloff);
            assert_eq!(apply_gain(WHITE, corrected, [0.6; 3], WHITE), WHITE);
            // White below one, white at one, and a gain above it.
            for (gain, white) in [(0.6, 0.6), (1.0, 1.0), (1.4, 1.0)] {
                for v in apply_gain(WHITE, corrected, [gain; 3], [white; 3]) {
                    assert!((v - gain).abs() < 1e-6, "{v} {gain} {falloff}");
                }
            }
            // Sources with highlights above white keep the whole correction.
            assert_eq!(apply_gain(WHITE, corrected, [1.0; 3], [0.0; 3]), corrected);
        }
    }

    #[test]
    fn the_vignetting_lift_changes_nothing_up_to_white_and_has_no_steps() {
        for falloff in [0.9f32, 0.6, 0.3] {
            let mut previous = 0.0;
            for step in 0..=4096 {
                let level = step as f32 / 4096.0;
                let lifted = level / falloff;
                let out = apply_gain([level; 3], [lifted; 3], [1.0; 3], WHITE)[0];
                if lifted <= 1.0 {
                    assert_eq!(out, lifted);
                }
                assert!(out <= lifted.max(1.0) && out >= lifted.min(1.0) - 1e-6);
                assert!((out - previous).abs() < 6.0 / falloff / 4096.0);
                previous = out;
            }
        }
        // A bright tinted sheet of paper in a corner keeps its hue.
        let (paper, gain) = ([0.9, 0.85, 0.75], [0.86, 0.84, 0.8]);
        let out = apply_gain(paper, paper.map(|v| v / 0.85), gain, [0.88, 0.86, 0.84]);
        for c in 1..3 {
            let hue = paper[c] * gain[c] / (paper[0] * gain[0]);
            assert!((out[c] / out[0] - hue).abs() < 1e-5, "{out:?}");
        }
    }

    #[test]
    fn a_color_with_one_clipped_channel_keeps_its_gain() {
        for rgb in [
            [1.0, 0.1, 0.05],
            [1.0, 1.0, 0.2],
            [0.3, 0.45, 1.0],
            [1.0, 0.5, 1.0],
        ] {
            let gain = [0.6, 0.62, 0.58];
            assert_eq!(apply_gain(rgb, rgb, gain, WHITE), plain(rgb, gain));
        }
    }

    #[test]
    fn values_well_below_the_clip_level_and_gains_from_one_keep_every_bit() {
        for code in 0..=255u8 {
            let rgb = [code, code / 2 + 100, 255 - code / 4].map(srgb_u8_to_linear_f32);
            for gain in [[1.0; 3], [1.0, 1.3, 2.0]] {
                assert_eq!(apply_gain(rgb, rgb, gain, WHITE), plain(rgb, gain));
            }
            if code <= 187 {
                let rgb = [srgb_u8_to_linear_f32(code); 3];
                assert_eq!(apply_gain(rgb, rgb, [0.1; 3], WHITE), plain(rgb, [0.1; 3]));
            }
        }
    }

    #[test]
    fn one_common_gain_changes_nothing() {
        let common = gains(&[[0.6, 0.56, 0.52]; 3]);
        assert_eq!(white_level(&common), [0.6, 0.56, 0.52]);
        for code in 0..=255u8 {
            let rgb = [srgb_u8_to_linear_f32(code); 3];
            assert_eq!(
                SampleGain::new(&common, 1, true).apply(rgb, rgb),
                plain(rgb, common[1].gain_rgb)
            );
        }
        assert_eq!(
            white_level(&gains(&[[0.6; 3], [1.7, 1.0, 0.9]])),
            [1.0, 1.0, 0.9]
        );
        assert_eq!(white_level(&[]), WHITE);
        let mut one_off = gains(&[[0.6; 3], [0.7; 3]]);
        one_off[1].enabled = false;
        assert_eq!(white_level(&one_off), WHITE);
    }

    #[test]
    fn float_sources_keep_the_plain_gain() {
        let set = gains(&[[0.5; 3], [1.0; 3]]);
        let float = image::DynamicImage::new_rgb32f(1, 1);
        let rgb = [1.0, 1.0, 1.0];
        assert_eq!(apply_image_gain(&set, 0, &float, rgb), [0.5; 3]);
        assert_eq!(
            apply_image_gain(&set, 0, &image::DynamicImage::new_rgb8(1, 1), rgb),
            WHITE
        );
        assert_eq!(
            apply_image_gain(&set, 0, &image::DynamicImage::new_rgb16(1, 1), rgb),
            WHITE
        );
    }

    /// Ramps toward white, neutral and tinted: never darker for a brighter
    /// input, no step larger than the fade slope allows, and no hue change
    /// under a neutral gain.
    #[test]
    fn the_fade_is_monotone_smooth_and_keeps_the_hue() {
        const STEPS: usize = 4096;
        for gain in [0.05f32, 0.3, 0.6, 0.8, 0.95, 0.99] {
            for tint in [[1.0f32, 1.0, 1.0], [0.8, 0.95, 1.0], [1.0, 0.9, 0.7]] {
                let mut previous = [0.0f32; 3];
                for step in 0..=STEPS {
                    let level = step as f32 / STEPS as f32;
                    let rgb = tint.map(|t| level * t);
                    let out = apply_gain(rgb, rgb, [gain; 3], WHITE);
                    for c in 0..3 {
                        let slope = (out[c] - previous[c]) * STEPS as f32;
                        // Smoothstep peaks at 1.5 times the average slope,
                        // the product with the ramp adds a little.
                        assert!(
                            (-1e-3..=3.4).contains(&slope),
                            "{gain} {tint:?} {level} {slope}"
                        );
                        assert!(
                            (out[c] * tint[0] - out[0] * tint[c]).abs() < 1e-5,
                            "hue moved: {rgb:?} -> {out:?}"
                        );
                    }
                    previous = out;
                }
            }
        }
    }

    #[test]
    fn clipped_samples_only_contradict_darker_ones() {
        let reconciled = |lumas: &[f32], levels: &[f32]| {
            let mut out = lumas.to_vec();
            reconcile_clipped(&mut out, levels);
            out
        };
        // Blown sky at three gains, above and below one: one brightness.
        assert_eq!(reconciled(&[0.6, 2.0, 1.0], &[1.0; 3]), [2.0; 3]);
        // A frame that resolves the sky at 0.8 agrees with "at least 0.6".
        assert_eq!(reconciled(&[0.6, 0.8, 0.8], &[1.0, 0.7, 0.7]), [0.8; 3]);
        // A dark bird in front of the same sky is still different.
        assert_eq!(
            reconciled(&[0.6, 0.1, 0.8], &[1.0, 0.1, 0.7]),
            [0.6, 0.1, 0.8]
        );
        // Nothing clips: nothing moves. Sources with headroom have level 0.
        for levels in [[0.3, 0.5, 0.2], [0.0; 3]] {
            assert_eq!(reconciled(&[0.6, 0.1, 1.0], &levels), [0.6, 0.1, 1.0]);
        }
        assert!(reconciled(&[], &[]).is_empty());
        assert_eq!(reconciled(&[0.0, 0.0], &[0.0; 2]), [0.0; 2]);
    }
}
