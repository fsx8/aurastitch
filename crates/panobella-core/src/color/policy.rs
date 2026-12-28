use serde::{Deserialize, Serialize};

use crate::color::spaces::{convert_rgb_matrix_d65, OutputPrimaries};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum WorkingSpace {
    LinearSRGB,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum OutputEncoding {
    SRGB,
    Linear,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum InputDecodePolicy {
    AssumeSRGB,
    AssumeLinear,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ColorPolicy {
    pub working: WorkingSpace,
    pub output: OutputEncoding,
    pub output_primaries: OutputPrimaries,
    pub input_decode: InputDecodePolicy,
}

impl Default for ColorPolicy {
    fn default() -> Self {
        Self {
            working: WorkingSpace::LinearSRGB,
            output: OutputEncoding::SRGB,
            output_primaries: OutputPrimaries::Bt709,
            input_decode: InputDecodePolicy::AssumeSRGB,
        }
    }
}

impl ColorPolicy {
    pub fn output_from_str(s: &str) -> OutputEncoding {
        let (_primaries, enc) = Self::output_profile_from_str(s);
        enc
    }

    pub fn output_profile_from_str(s: &str) -> (OutputPrimaries, OutputEncoding) {
        // Canonical profile ids used by project/CLI:
        // - srgb | linear
        // - display_p3 | linear_display_p3
        // - rec2020 | linear_rec2020
        // - aces_cg | aces2065_1 (scene-linear by definition)
        // - auto (handled by policy; treated as srgb/bt709 as a fallback)
        let raw = s.trim().to_ascii_lowercase();
        match raw.as_str() {
            "linear" | "linear_srgb" | "linear_bt709" => {
                (OutputPrimaries::Bt709, OutputEncoding::Linear)
            }
            "display_p3" | "p3" | "p3d65" => (OutputPrimaries::DisplayP3, OutputEncoding::SRGB),
            "linear_display_p3" | "display_p3_linear" | "linear_p3" => {
                (OutputPrimaries::DisplayP3, OutputEncoding::Linear)
            }
            "rec2020" | "bt2020" => (OutputPrimaries::Rec2020, OutputEncoding::SRGB),
            "linear_rec2020" | "rec2020_linear" | "linear_bt2020" => {
                (OutputPrimaries::Rec2020, OutputEncoding::Linear)
            }
            "aces_cg" | "acescg" | "linear_aces_cg" | "aces_cg_linear" => {
                (OutputPrimaries::AcesCg, OutputEncoding::Linear)
            }
            "aces2065_1" | "aces_2065_1" | "aces2065" => {
                (OutputPrimaries::Aces2065_1, OutputEncoding::Linear)
            }
            "auto" => (OutputPrimaries::Bt709, OutputEncoding::SRGB),
            _ => (OutputPrimaries::Bt709, OutputEncoding::SRGB),
        }
    }

    pub fn input_decode_from_str(s: &str) -> InputDecodePolicy {
        match s.to_ascii_lowercase().as_str() {
            "linear" => InputDecodePolicy::AssumeLinear,
            _ => InputDecodePolicy::AssumeSRGB,
        }
    }

    pub fn working_from_str(s: &str) -> WorkingSpace {
        let _ = s;
        // MVP: linear-srgb only.
        WorkingSpace::LinearSRGB
    }

    pub fn with_strings(working: &str, output: &str, input_assume: &str) -> Self {
        let (primaries, enc) = Self::output_profile_from_str(output);
        Self {
            working: Self::working_from_str(working),
            output: enc,
            output_primaries: primaries,
            input_decode: Self::input_decode_from_str(input_assume),
        }
    }

    fn convert_working_to_output_primaries(&self, rgb_linear_working: [f32; 3]) -> [f32; 3] {
        // Working space is currently fixed to linear sRGB / BT.709 primaries.
        // If the output primaries differ, apply a linear matrix conversion in D65.
        if self.output_primaries == OutputPrimaries::Bt709 {
            return rgb_linear_working;
        }
        let m = convert_rgb_matrix_d65(OutputPrimaries::Bt709, self.output_primaries);
        let r = (m[0][0] * (rgb_linear_working[0] as f64)
            + m[0][1] * (rgb_linear_working[1] as f64)
            + m[0][2] * (rgb_linear_working[2] as f64)) as f32;
        let g = (m[1][0] * (rgb_linear_working[0] as f64)
            + m[1][1] * (rgb_linear_working[1] as f64)
            + m[1][2] * (rgb_linear_working[2] as f64)) as f32;
        let b = (m[2][0] * (rgb_linear_working[0] as f64)
            + m[2][1] * (rgb_linear_working[1] as f64)
            + m[2][2] * (rgb_linear_working[2] as f64)) as f32;
        [r, g, b]
    }

    pub fn encode_linear_rgb_to_f32(&self, rgb_linear: [f32; 3]) -> [f32; 3] {
        let rgb_linear = self.convert_working_to_output_primaries(rgb_linear);
        match self.output {
            OutputEncoding::Linear => rgb_linear,
            OutputEncoding::SRGB => {
                let tf = |x: f32| -> f32 {
                    let x = x.clamp(0.0, 1.0);
                    if x <= 0.0031308 {
                        12.92 * x
                    } else {
                        1.055 * x.powf(1.0 / 2.4) - 0.055
                    }
                };
                [tf(rgb_linear[0]), tf(rgb_linear[1]), tf(rgb_linear[2])]
            }
        }
    }

    pub fn encode_linear_rgb_to_u8(&self, rgb_linear: [f32; 3]) -> [u8; 3] {
        let rgb_linear = self.convert_working_to_output_primaries(rgb_linear);
        match self.output {
            OutputEncoding::SRGB => [
                crate::color::transfer::linear_f32_to_srgb_u8(rgb_linear[0]),
                crate::color::transfer::linear_f32_to_srgb_u8(rgb_linear[1]),
                crate::color::transfer::linear_f32_to_srgb_u8(rgb_linear[2]),
            ],
            OutputEncoding::Linear => [
                (rgb_linear[0].clamp(0.0, 1.0) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                (rgb_linear[1].clamp(0.0, 1.0) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                (rgb_linear[2].clamp(0.0, 1.0) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8,
            ],
        }
    }

    pub fn encode_linear_rgb_to_u16(&self, rgb_linear: [f32; 3]) -> [u16; 3] {
        let rgb_linear = self.convert_working_to_output_primaries(rgb_linear);
        match self.output {
            OutputEncoding::SRGB => [
                crate::color::transfer::linear_f32_to_srgb_u16(rgb_linear[0]),
                crate::color::transfer::linear_f32_to_srgb_u16(rgb_linear[1]),
                crate::color::transfer::linear_f32_to_srgb_u16(rgb_linear[2]),
            ],
            OutputEncoding::Linear => [
                crate::color::transfer::linear_f32_to_linear_u16(rgb_linear[0]),
                crate::color::transfer::linear_f32_to_linear_u16(rgb_linear[1]),
                crate::color::transfer::linear_f32_to_linear_u16(rgb_linear[2]),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_policy_parses_strings() {
        let p = ColorPolicy::with_strings("linear-srgb", "srgb", "linear");
        assert_eq!(p.working, WorkingSpace::LinearSRGB);
        assert_eq!(p.output, OutputEncoding::SRGB);
        assert_eq!(p.output_primaries, OutputPrimaries::Bt709);
        assert_eq!(p.input_decode, InputDecodePolicy::AssumeLinear);
    }

    #[test]
    fn color_policy_parses_display_p3_profiles() {
        let p = ColorPolicy::with_strings("linear-srgb", "display_p3", "srgb");
        assert_eq!(p.output_primaries, OutputPrimaries::DisplayP3);
        assert_eq!(p.output, OutputEncoding::SRGB);
        let p = ColorPolicy::with_strings("linear-srgb", "linear_display_p3", "srgb");
        assert_eq!(p.output_primaries, OutputPrimaries::DisplayP3);
        assert_eq!(p.output, OutputEncoding::Linear);
    }

    #[test]
    fn color_policy_parses_aces_profiles_as_scene_linear() {
        // Note: like the other ids here, these are matched post-canonicalization
        // (lowercase, '-' already folded to '_') by callers.
        for id in ["aces_cg", "acescg", "linear_aces_cg", "aces_cg_linear"] {
            let (primaries, enc) = ColorPolicy::output_profile_from_str(id);
            assert_eq!(primaries, OutputPrimaries::AcesCg, "id={id}");
            assert_eq!(enc, OutputEncoding::Linear);
        }
        for id in ["aces2065_1", "aces_2065_1", "aces2065"] {
            let (primaries, enc) = ColorPolicy::output_profile_from_str(id);
            assert_eq!(primaries, OutputPrimaries::Aces2065_1, "id={id}");
            assert_eq!(enc, OutputEncoding::Linear);
        }
    }
}
