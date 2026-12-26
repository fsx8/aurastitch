#[derive(Debug, Clone, Copy)]
pub struct LumaCoefficients {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Default for LumaCoefficients {
    fn default() -> Self {
        // Rec. 709 luma coefficients.
        Self {
            r: 0.2126,
            g: 0.7152,
            b: 0.0722,
        }
    }
}

pub fn srgb_u8_to_linear_f32(v: u8) -> f32 {
    crate::color::transfer::srgb_u8_to_linear_f32(v)
}

pub fn linear_to_srgb_u8(x: f32) -> u8 {
    crate::color::transfer::linear_f32_to_srgb_u8(x)
}
