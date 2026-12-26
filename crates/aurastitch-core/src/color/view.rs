use super::transfer::{linear_f32_to_srgb_f32, srgb_f32_to_linear_f32};
use serde::{Deserialize, Serialize};

/// Display/view transform applied at output time.
///
/// This is intentionally small and deterministic. It is used to map the internal working RGB
/// values (scene-linear) to a display-referred representation before encoding (e.g. to sRGB).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ViewTransform {
    /// No view transform (identity). Output encoding (e.g. sRGB transfer) still applies.
    #[default]
    None,
    /// Approximate ACES RRT+ODT (SDR video / sRGB display) using the common "ACES fitted" curve.
    ///
    /// Reference implementation (widely used):
    /// https://knarkowicz.wordpress.com/2016/01/06/aces-filmic-tone-mapping-curve/
    AcesFittedSdr,
    /// Standard photographic display rendering for scene-linear camera RAW.
    RawSdr,
    /// A contrast curve for low exposures with usable highlight separation.
    RawSdrLowExposure { pivot_q16: u16, strength_q8: u8 },
    /// Photographic contrast with a capture-wide shadow anchor. The gain is
    /// fixed-point so render parameters can be compared and persisted exactly.
    RawSdrContrast { gain_q8: u16 },
    /// RAW SDR contrast with a bounded detail adjustment after blending.
    /// The pointwise part remains usable in outputs without tile context.
    RawSdrDetail {
        gain_q8: u16,
        global_mix_q8: u16,
        shadow_display_q8: u8,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        compress_shadows: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        preserve_highlights: bool,
    },
    /// Hue-preserving headroom after an automatic exposure increase on
    /// developed sources.
    SdrHighlightRolloff,
    /// Photographic rendering for exposure-matched RAW capture passes,
    /// with upper-midtone contrast and reserved highlight headroom.
    RawSdrHighlightRolloff,
}

impl ViewTransform {
    pub fn raw_sdr_with_low_exposure(median: f32, highlight: f32) -> Self {
        if !(0.009..0.048).contains(&median) || !(median..0.24).contains(&highlight) {
            return Self::None;
        }
        let ramp = |value: f32, low: f32, high: f32| {
            let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        // Leave dark scenes alone if they lack usable separation from their
        // shadows, and fade out as a normally illuminated reference appears.
        let strength = ramp(median, 0.009, 0.020)
            * (1.0 - ramp(median, 0.032, 0.048))
            * ramp(highlight / median, 2.2, 3.1)
            * (1.0 - ramp(highlight, 0.145, 0.24));
        let strength_q8 = (strength * 205.0).round() as u8;
        if strength_q8 == 0 {
            return Self::None;
        }
        // Put the contrast pivot between the typical exposure and the upper
        // end of the usable signal. The bound limits amplification of noise.
        let pivot = (0.6 * (median * highlight).sqrt()).clamp(0.020, 0.048);
        Self::RawSdrLowExposure {
            pivot_q16: (pivot * 65536.0).round() as u16,
            strength_q8,
        }
    }

    /// Select the standard RAW display curve with additional contrast around
    /// a scene-linear shadow percentile measured over the source capture.
    pub fn raw_sdr_with_shadow_anchor(shadow_luma: f32) -> Self {
        // A zero anchor provides no useful reference. An anchor above
        // middle gray suggests a high-key capture without measured shadows.
        if !(0.0..0.18).contains(&shadow_luma) || shadow_luma == 0.0 {
            return Self::RawSdr;
        }
        let pivot = raw_sdr([shadow_luma; 3])[0];
        let contrasted = pivot * pivot.sqrt();
        // Solve for the gain that leaves the measured shadow unchanged.
        // Bound it so exceptionally dark samples cannot lift the whole frame.
        let gain = ((1.0 - contrasted) / ((1.0 - pivot) * pivot.sqrt())).min(4.2);
        Self::RawSdrContrast {
            gain_q8: (gain * 256.0).round() as u16,
        }
    }

    pub fn raw_sdr_with_capture_contrast(shadow_luma: f32, median_luma: f32) -> Self {
        let base = Self::raw_sdr_with_shadow_anchor(shadow_luma);
        let Self::RawSdrContrast { gain_q8 } = base else {
            return base;
        };
        // Keep a deep-shadow anchor in darker scenes. Scenes with more
        // exposed midtones can sustain extra contrast around middle gray.
        let mix = ((median_luma - 0.115) / 0.030).clamp(0.0, 1.0);
        Self::RawSdrDetail {
            gain_q8,
            global_mix_q8: (mix * mix * (3.0 - 2.0 * mix) * 256.0).round() as u16,
            shadow_display_q8: (raw_sdr([shadow_luma; 3])[0] * 256.0).ceil() as u8,
            compress_shadows: false,
            preserve_highlights: false,
        }
    }

    pub fn with_highlight_headroom(mut self) -> Self {
        if let Self::RawSdrDetail {
            preserve_highlights,
            ..
        } = &mut self
        {
            *preserve_highlights = true;
        }
        self
    }

    pub fn with_compressed_shadows(mut self) -> Self {
        if let Self::RawSdrDetail {
            compress_shadows, ..
        } = &mut self
        {
            *compress_shadows = true;
        }
        self
    }

    pub fn from_ocio_display_view(_display: &str, view: &str) -> Option<Self> {
        let v = view.trim();
        if v.eq_ignore_ascii_case("raw")
            || v.eq_ignore_ascii_case("unmanaged")
            || v.eq_ignore_ascii_case("none")
        {
            return Some(Self::None);
        }
        if v.eq_ignore_ascii_case("ACES 1.0 SDR-video")
            || v.eq_ignore_ascii_case("ACES 1.0 SDR Video")
            || v.eq_ignore_ascii_case("aces_sdr_video")
        {
            return Some(Self::AcesFittedSdr);
        }
        None
    }

    /// Apply the view transform to scene-linear RGB.
    ///
    /// The returned value is still treated as linear RGB in the output/display primaries and will
    /// typically be encoded by the output transfer function (e.g. sRGB OETF).
    pub fn apply_linear_rgb(&self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            ViewTransform::None => rgb,
            ViewTransform::AcesFittedSdr => aces_fitted_sdr(rgb),
            ViewTransform::RawSdr => raw_sdr(rgb),
            ViewTransform::RawSdrLowExposure {
                pivot_q16,
                strength_q8,
            } => {
                let rgb = rgb.map(|v| v.clamp(0.0, 1.0));
                let luma = display_luma(rgb);
                if luma <= 0.0 || luma >= 1.0 {
                    return rgb;
                }
                let pivot = (f32::from(*pivot_q16) / 65536.0).clamp(0.020, 0.048);
                let strength = f32::from(*strength_q8) / 256.0;
                let odds = (luma / pivot).powf(1.85);
                let contrast = odds / ((1.0 - 0.024) / 0.024 + odds);
                replace_display_luma(rgb, luma, luma + strength * (contrast - luma))
            }
            ViewTransform::RawSdrContrast { gain_q8 } => {
                raw_sdr_contrast(raw_sdr(rgb), f32::from(*gain_q8) / 256.0)
            }
            ViewTransform::RawSdrDetail {
                gain_q8,
                global_mix_q8,
                shadow_display_q8,
                compress_shadows,
                ..
            } => {
                let base = capture_contrast(rgb, *gain_q8, *global_mix_q8, *shadow_display_q8);
                if *compress_shadows {
                    compress_raw_display_shadows(base)
                } else {
                    base
                }
            }
            ViewTransform::SdrHighlightRolloff => {
                let scene_peak = rgb[0].max(rgb[1]).max(rgb[2]);
                let peak = roll_off_peak(scene_peak, 0.70);
                if peak < scene_peak {
                    rgb.map(|v| v * (peak / scene_peak))
                } else {
                    rgb
                }
            }
            ViewTransform::RawSdrHighlightRolloff => {
                lift_raw_capture_highlights(raw_sdr(roll_off_raw_highlights(rgb)))
            }
        }
    }
}

fn capture_contrast(
    rgb: [f32; 3],
    gain_q8: u16,
    global_mix_q8: u16,
    shadow_display_q8: u8,
) -> [f32; 3] {
    let base = raw_sdr_contrast(raw_sdr(rgb), f32::from(gain_q8) / 256.0);
    let luma = display_luma(base);
    if global_mix_q8 == 0 || !(0.0 < luma && luma < 1.0) {
        return base;
    }
    // A fixed white/black curve in luminance odds space. The fourth
    // root adds contrast around the 24% pivot.
    let odds = luma / (1.0 - luma);
    let changed = odds * (odds * (0.76 / 0.24)).sqrt().sqrt();
    let target = changed / (1.0 + changed);
    // Hold the measured shadow anchor through the additional contrast.
    let shadow = f32::from(shadow_display_q8) / 256.0;
    let toe = ((luma - shadow) / 0.12).clamp(0.0, 1.0);
    let mix = f32::from(global_mix_q8.min(256)) / 256.0 * toe * toe * (3.0 - 2.0 * toe);
    replace_display_luma(base, luma, luma + mix * (target - luma))
}

pub(super) fn compress_raw_display_shadows(rgb: [f32; 3]) -> [f32; 3] {
    let luma = display_luma(rgb);
    const SHOULDER: f32 = 0.54;
    if !(0.0 < luma && luma < SHOULDER) {
        return rgb;
    }
    // A bounded, monotone toe for LinearRaw inputs with bright references.
    // It keeps distinct shadow levels and fixes the slope at the join.
    let t = luma / SHOULDER;
    let mix = t * t * (3.0 - 2.0 * t);
    let scale = 0.45 + 0.55 * mix;
    rgb.map(|channel| channel * scale)
}

fn lift_raw_capture_highlights(rgb: [f32; 3]) -> [f32; 3] {
    let luma = display_luma(rgb);
    let code = linear_f32_to_srgb_f32(luma);
    if code <= 0.64 || code >= 0.94 {
        return rgb;
    }
    let ramp = |x: f32| {
        let t = x.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // Ease into the shoulder around bright sky. It compresses a small
    // exposure difference while lifting the adjacent tones together, and
    // restores the original highlight rendering above 0.94.
    let shoulder = ((code - 0.735) / 0.205).clamp(0.0, 1.0);
    let falloff = if shoulder < 0.10 {
        shoulder * shoulder / 0.18
    } else if shoulder > 0.90 {
        1.0 - (1.0 - shoulder).powi(2) / 0.18
    } else {
        (shoulder - 0.05) / 0.90
    };
    let lift = 0.12 * ramp((code - 0.64) / 0.09) * (1.0 - falloff);
    replace_display_luma(rgb, luma, srgb_f32_to_linear_f32(code + lift))
}

fn roll_off_raw_highlights(rgb: [f32; 3]) -> [f32; 3] {
    // Not `clamp`: `max(0.0)` maps NaN to 0.0, which `clamp` would keep.
    #[allow(clippy::manual_clamp)]
    let rgb = rgb.map(|v| v.max(0.0).min(f32::MAX));
    let scene_peak = rgb[0].max(rgb[1]).max(rgb[2]);
    // Exposure compensation can leave real detail above display white.
    // Use a shoulder with slope 1 at the knee. Fade chroma in the brightest
    // highlights to keep clipped RAW channels from taking on a color cast.
    let peak = roll_off_peak(scene_peak, 0.65);
    if peak < scene_peak {
        let fade = ((scene_peak - 0.9) / 0.4).clamp(0.0, 1.0);
        let neutral = fade * fade * (3.0 - 2.0 * fade);
        rgb.map(|v| {
            let scaled = v * (peak / scene_peak);
            scaled + neutral * (peak - scaled)
        })
    } else {
        rgb
    }
}

fn roll_off_peak(scene_peak: f32, knee: f32) -> f32 {
    if scene_peak <= knee {
        return scene_peak;
    }
    let span = 1.0 - knee;
    let headroom = scene_peak - knee;
    // Divide before multiplying so large finite values remain finite.
    knee + span * (headroom / (span + headroom))
}

fn raw_sdr(rgb: [f32; 3]) -> [f32; 3] {
    let rgb = rgb.map(|v| v.clamp(0.0, 1.0).max(0.0));
    let peak = rgb[0].max(rgb[1]).max(rgb[2]);
    let luma = display_luma(rgb);
    // Lift dark and middle tones. One scale for all channels preserves
    // chromaticity. The normalization keeps the lifted values below white.
    let shadow = 1.0 - luma;
    let lift = 2.0 * shadow * shadow * shadow;
    let scale = (1.0 + lift) / (1.0 + lift * peak);
    rgb.map(|v| v * scale)
}

pub(super) fn display_luma(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn raw_sdr_contrast(rgb: [f32; 3], gain: f32) -> [f32; 3] {
    let luma = display_luma(rgb);
    if luma <= 0.0 || luma >= 1.0 {
        return rgb;
    }
    // Contrast in luminance odds space has fixed black and white endpoints
    // and stays monotone. Apply one exposure scale to preserve hue.
    let gain = gain.clamp(1.0, 4.2);
    let contrasted = luma * luma.sqrt();
    let target = gain * contrasted / (1.0 + (gain - 1.0) * contrasted);
    replace_display_luma(rgb, luma, target)
}

pub(super) fn replace_display_luma(rgb: [f32; 3], luma: f32, target: f32) -> [f32; 3] {
    let scale = target / luma;
    let peak = rgb[0].max(rgb[1]).max(rgb[2]) * scale;
    if peak <= 1.0 {
        return rgb.map(|v| v * scale);
    }
    // Fit the projected color into the gamut along its chroma direction.
    // This keeps the intended luminance, including for saturated highlights.
    let chroma_scale = (1.0 - target) / (peak - target);
    rgb.map(|v| (target + (v * scale - target) * chroma_scale).clamp(0.0, 1.0))
}

fn mul3x3(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn rrt_and_odt_fit(v: [f32; 3]) -> [f32; 3] {
    // Per-channel fit.
    let fit = |x: f32| {
        let x = x.max(0.0);
        let a = x * (x + 0.024_578_6) - 0.000_090_537;
        let b = x * (0.983_729 * x + 0.432_951) + 0.238_081;
        if b.abs() < 1e-8 {
            0.0
        } else {
            a / b
        }
    };
    [fit(v[0]), fit(v[1]), fit(v[2])]
}

fn aces_fitted_sdr(rgb: [f32; 3]) -> [f32; 3] {
    // Common ACES fitted matrices.
    // These operate on linear sRGB input and output a linear sRGB-ish display RGB.
    // (They are a practical approximation, not a full OCIO evaluation.)
    let input_mat: [[f32; 3]; 3] = [
        [0.59719, 0.35458, 0.04823],
        [0.07600, 0.90834, 0.01566],
        [0.02840, 0.13383, 0.83777],
    ];
    let output_mat: [[f32; 3]; 3] = [
        [1.60475, -0.53108, -0.07367],
        [-0.10208, 1.10813, -0.00605],
        [-0.00327, -0.07276, 1.07602],
    ];

    let mut c = mul3x3(input_mat, rgb);
    c = rrt_and_odt_fit(c);
    c = mul3x3(output_mat, c);
    [
        c[0].clamp(0.0, 1.0),
        c[1].clamp(0.0, 1.0),
        c[2].clamp(0.0, 1.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    #[test]
    fn view_transform_parses_common_ocio_names() {
        assert_eq!(
            ViewTransform::from_ocio_display_view("sRGB", "Raw"),
            Some(ViewTransform::None)
        );
        assert_eq!(
            ViewTransform::from_ocio_display_view("sRGB", "ACES 1.0 SDR-video"),
            Some(ViewTransform::AcesFittedSdr)
        );
        assert_eq!(
            ViewTransform::from_ocio_display_view("sRGB", "Unknown"),
            None
        );
    }

    #[test]
    fn aces_fitted_is_identity_at_ends() {
        let black = ViewTransform::AcesFittedSdr.apply_linear_rgb([0.0, 0.0, 0.0]);
        assert_relative_eq!(black[0], 0.0, epsilon = 1e-6);
        assert_relative_eq!(black[1], 0.0, epsilon = 1e-6);
        assert_relative_eq!(black[2], 0.0, epsilon = 1e-6);

        let white = ViewTransform::AcesFittedSdr.apply_linear_rgb([1.0, 1.0, 1.0]);
        // Note: this is a scene-linear -> display-linear tone scale.
        // A scene-linear value of 1.0 maps to ~0.619 (before output encoding like sRGB OETF).
        assert_relative_eq!(white[0], 0.619_115_53, epsilon = 1e-5);
        assert_relative_eq!(white[1], 0.619_115_53, epsilon = 1e-5);
        assert_relative_eq!(white[2], 0.619_115_53, epsilon = 1e-5);
    }

    #[test]
    fn aces_fitted_compresses_hdr_values() {
        let a = ViewTransform::AcesFittedSdr.apply_linear_rgb([1.0, 1.0, 1.0])[0];
        let b = ViewTransform::AcesFittedSdr.apply_linear_rgb([10.0, 10.0, 10.0])[0];
        assert!(b <= 1.0);
        assert!(b >= a);
        // 10x input in scene-linear compresses strongly towards 1.0.
        assert!(b > 0.95);
        assert!(b - a < 0.4, "expected highlight compression, a={a} b={b}");
    }

    #[test]
    fn raw_sdr_lifts_mids_and_preserves_highlights_and_chromaticity() {
        let view = ViewTransform::RawSdr;
        assert_eq!(view.apply_linear_rgb([0.0; 3]), [0.0; 3]);
        assert_eq!(view.apply_linear_rgb([1.0, 0.7, 0.4]), [1.0, 0.7, 0.4]);
        assert_eq!(view.apply_linear_rgb([1.2, 0.7, -0.1]), [1.0, 0.7, 0.0]);
        let input = [0.12, 0.09, 0.03];
        let output = view.apply_linear_rgb(input);
        assert!(output[0] > 2.0 * input[0]);
        assert_relative_eq!(output[1] / output[0], input[1] / input[0], epsilon = 1e-6);
        assert_relative_eq!(output[2] / output[0], input[2] / input[0], epsilon = 1e-6);
        let mut previous = 0.0;
        for i in 1..1000 {
            let level = i as f32 / 1000.0;
            let value = view.apply_linear_rgb([level; 3])[0];
            assert!(value >= previous && value < 1.0);
            previous = value;
        }
    }

    #[test]
    fn raw_contrast_retains_the_shadow_anchor_and_luminance_at_gamut_boundary() {
        let anchor = 0.034;
        let view = ViewTransform::raw_sdr_with_shadow_anchor(anchor);
        let normal = ViewTransform::RawSdr;
        let gray = |luma| [luma; 3];
        assert_relative_eq!(
            view.apply_linear_rgb(gray(anchor))[0],
            normal.apply_linear_rgb(gray(anchor))[0],
            epsilon = 1e-4
        );
        assert!(view.apply_linear_rgb(gray(0.01))[0] < normal.apply_linear_rgb(gray(0.01))[0]);
        assert!(view.apply_linear_rgb(gray(0.30))[0] > normal.apply_linear_rgb(gray(0.30))[0]);
        let curve: Vec<_> = (0..=1024)
            .map(|i| view.apply_linear_rgb(gray(i as f32 / 1024.0))[0])
            .collect();
        assert_eq!(curve[0], 0.0);
        assert_eq!(curve[curve.len() - 1], 1.0);
        assert!(curve.windows(2).all(|pair| pair[0] < pair[1]));

        let rgb = view.apply_linear_rgb([1.0, 0.45, 0.2]);
        let gray = display_luma([1.0, 0.45, 0.2]);
        // A peak channel at one is unchanged by the standard RAW view.
        let luma = if let ViewTransform::RawSdrContrast { gain_q8 } = view {
            raw_sdr_contrast([gray; 3], f32::from(gain_q8) / 256.0)[0]
        } else {
            panic!("expected the photographic contrast view");
        };
        assert_relative_eq!(display_luma(rgb), luma, epsilon = 1e-6);
        assert_relative_eq!(rgb[0], 1.0, epsilon = 1e-6);
        assert!(rgb[0] > rgb[1] && rgb[1] > rgb[2] && rgb[2] >= 0.0);
        assert_eq!(ViewTransform::raw_sdr_with_shadow_anchor(0.3), normal);
        assert_eq!(ViewTransform::raw_sdr_with_shadow_anchor(f32::NAN), normal);
    }

    #[test]
    fn raw_sdr_retains_above_white_contrast_and_neutralizes_hot_highlights() {
        let view = ViewTransform::RawSdrHighlightRolloff;
        let cloud = view.apply_linear_rgb([2.0, 1.7, 1.4]);
        let twig = view.apply_linear_rgb([1.22, 1.037, 0.854]);
        assert!(cloud[0] < 1.0);
        assert!(cloud[0] - twig[0] > 0.04);
        assert_eq!(cloud, [cloud[0]; 3]);
        let sky = view.apply_linear_rgb([0.68, 0.72, 0.85]);
        assert_relative_eq!(sky[0] / sky[2], 0.8, epsilon = 1e-6);
        let shadow = [0.12, 0.09, 0.03];
        assert_eq!(
            view.apply_linear_rgb(shadow),
            ViewTransform::RawSdr.apply_linear_rgb(shadow)
        );
        let mut last = 0.0;
        for i in 0..4000 {
            let peak = view.apply_linear_rgb([i as f32 / 1000.0; 3])[0];
            assert!(peak >= last);
            last = peak;
        }
    }

    #[test]
    fn raw_capture_highlights_lift_the_sky_with_a_continuous_shoulder() {
        let neutral = |code| [srgb_f32_to_linear_f32(code); 3];
        let lift = |code| linear_f32_to_srgb_f32(lift_raw_capture_highlights(neutral(code))[0]);
        assert_eq!(lift_raw_capture_highlights(neutral(0.62)), neutral(0.62));
        assert_relative_eq!(lift(0.73), 0.85, epsilon = 1e-6);
        assert!(lift(0.75) > 0.86);
        assert!((0.0..0.02).contains(&(lift(0.77) - lift(0.75))));
        assert_relative_eq!(lift(0.94), 0.94, epsilon = 1e-6);
        assert_relative_eq!(lift(1.0), 1.0, epsilon = 1e-6);
    }

    #[test]
    fn linear_raw_shadow_toe_keeps_texture_chromaticity_and_highlights() {
        let map = |luma| compress_raw_display_shadows([luma; 3])[0];
        assert_eq!(map(0.0), 0.0);
        assert!(map(0.1) < 0.055);
        for i in 0..1000 {
            assert!(map(i as f32 / 1000.0) < map((i + 1) as f32 / 1000.0));
        }
        assert!((map(0.5401) - map(0.5399) - 0.0002).abs() < 1e-6);
        let shadow = compress_raw_display_shadows([0.05, 0.10, 0.20]);
        assert_relative_eq!(shadow[0] * 2.0, shadow[1], epsilon = 1e-6);
        assert_relative_eq!(shadow[1] * 2.0, shadow[2], epsilon = 1e-6);
        let highlight = [0.68, 0.60, 0.35];
        assert_eq!(compress_raw_display_shadows(highlight), highlight);
    }

    #[test]
    fn developed_sdr_rolloff_preserves_hue_and_above_white_detail() {
        let view = ViewTransform::SdrHighlightRolloff;
        let midtone = [0.15, 0.35, 0.69];
        assert_eq!(view.apply_linear_rgb(midtone), midtone);
        let highlight = view.apply_linear_rgb([1.40, 1.12, 0.7]);
        let adjacent = view.apply_linear_rgb([1.20, 0.96, 0.6]);
        assert!(highlight[0] < 1.0);
        assert!(highlight[0] - adjacent[0] > 0.015);
        assert_relative_eq!(highlight[1] / highlight[0], 0.8, epsilon = 1e-6);
        assert_relative_eq!(highlight[2] / highlight[0], 0.5, epsilon = 1e-6);
    }
}
