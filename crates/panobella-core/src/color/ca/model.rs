use serde::{Deserialize, Serialize};

use crate::color::policy::InputDecodePolicy;
use crate::color::transfer::{linear_f32_to_srgb_u8, srgb_u8_to_linear_f32};
use crate::lens::LensParams;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChromaticAberrationMode {
    Scale,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ChromaticAberrationParams {
    pub enabled: bool,
    #[serde(default = "default_mode")]
    pub mode: ChromaticAberrationMode,
    pub s_r: f64,
    pub s_b: f64,
}

fn default_mode() -> ChromaticAberrationMode {
    ChromaticAberrationMode::Scale
}

impl Default for ChromaticAberrationParams {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: ChromaticAberrationMode::Scale,
            s_r: 0.0,
            s_b: 0.0,
        }
    }
}

impl ChromaticAberrationParams {
    pub fn map_xy_for_channel(
        &self,
        cx: f64,
        cy: f64,
        x: f64,
        y: f64,
        channel: usize,
    ) -> (f64, f64) {
        if !self.enabled {
            return (x, y);
        }
        let s = match channel {
            0 => self.s_r,
            2 => self.s_b,
            _ => 0.0,
        };
        match self.mode {
            ChromaticAberrationMode::Scale => {
                let dx = x - cx;
                let dy = y - cy;
                (cx + dx * (1.0 + s), cy + dy * (1.0 + s))
            }
        }
    }
}

fn decode_u8(v: u8, input_decode: InputDecodePolicy) -> f32 {
    match input_decode {
        InputDecodePolicy::AssumeSRGB => srgb_u8_to_linear_f32(v),
        InputDecodePolicy::AssumeLinear => (v as f32) / 255.0,
    }
}

fn encode_u8(lin: f32, input_decode: InputDecodePolicy) -> u8 {
    match input_decode {
        InputDecodePolicy::AssumeSRGB => linear_f32_to_srgb_u8(lin),
        InputDecodePolicy::AssumeLinear => {
            (lin.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8
        }
    }
}

fn sample_bilinear_linear_channel(
    img: &image::RgbaImage,
    x: f64,
    y: f64,
    c: usize,
    input_decode: InputDecodePolicy,
) -> f32 {
    let w = img.width() as f64;
    let h = img.height() as f64;
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let x = x.clamp(0.0, w - 1.0);
    let y = y.clamp(0.0, h - 1.0);
    let x0 = x.floor();
    let y0 = y.floor();
    let x1 = (x0 + 1.0).min(w - 1.0);
    let y1 = (y0 + 1.0).min(h - 1.0);
    let tx = (x - x0) as f32;
    let ty = (y - y0) as f32;

    let p00 = decode_u8(img.get_pixel(x0 as u32, y0 as u32).0[c], input_decode);
    let p10 = decode_u8(img.get_pixel(x1 as u32, y0 as u32).0[c], input_decode);
    let p01 = decode_u8(img.get_pixel(x0 as u32, y1 as u32).0[c], input_decode);
    let p11 = decode_u8(img.get_pixel(x1 as u32, y1 as u32).0[c], input_decode);

    let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
    let a0 = lerp(p00, p10, tx);
    let a1 = lerp(p01, p11, tx);
    lerp(a0, a1, ty)
}

pub fn apply_chromatic_aberration_correction_rgba8(
    img: &image::RgbaImage,
    lens: &LensParams,
    ca: &ChromaticAberrationParams,
    input_decode: InputDecodePolicy,
) -> image::RgbaImage {
    if !ca.enabled {
        return img.clone();
    }
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return img.clone();
    }
    let mut out = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let xf = x as f64;
            let yf = y as f64;
            let mut rgb_lin = [0.0f32; 3];
            for (c, out) in rgb_lin.iter_mut().enumerate() {
                let (sx, sy) = ca.map_xy_for_channel(lens.cx, lens.cy, xf, yf, c);
                *out = sample_bilinear_linear_channel(img, sx, sy, c, input_decode);
            }
            let a = img.get_pixel(x, y).0[3];
            out.put_pixel(
                x,
                y,
                image::Rgba([
                    encode_u8(rgb_lin[0], input_decode),
                    encode_u8(rgb_lin[1], input_decode),
                    encode_u8(rgb_lin[2], input_decode),
                    a,
                ]),
            );
        }
    }
    out
}

pub fn apply_chromatic_aberration_correction_rgb32f(
    img: &image::ImageBuffer<image::Rgb<f32>, Vec<f32>>,
    lens: &LensParams,
    ca: &ChromaticAberrationParams,
) -> image::ImageBuffer<image::Rgb<f32>, Vec<f32>> {
    if !ca.enabled {
        return img.clone();
    }
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return img.clone();
    }
    let mut out = image::ImageBuffer::new(w, h);

    let sample_bilinear = |x: f64, y: f64, c: usize| -> f32 {
        let x = x.clamp(0.0, (w as f64) - 1.0);
        let y = y.clamp(0.0, (h as f64) - 1.0);
        let x0 = x.floor();
        let y0 = y.floor();
        let x1 = (x0 + 1.0).min((w as f64) - 1.0);
        let y1 = (y0 + 1.0).min((h as f64) - 1.0);
        let tx = (x - x0) as f32;
        let ty = (y - y0) as f32;

        let p00 = img.get_pixel(x0 as u32, y0 as u32).0[c];
        let p10 = img.get_pixel(x1 as u32, y0 as u32).0[c];
        let p01 = img.get_pixel(x0 as u32, y1 as u32).0[c];
        let p11 = img.get_pixel(x1 as u32, y1 as u32).0[c];

        let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
        let a0 = lerp(p00, p10, tx);
        let a1 = lerp(p01, p11, tx);
        lerp(a0, a1, ty)
    };

    for y in 0..h {
        for x in 0..w {
            let xf = x as f64;
            let yf = y as f64;
            let mut rgb = [0.0f32; 3];
            for (c, out_val) in rgb.iter_mut().enumerate() {
                let (sx, sy) = ca.map_xy_for_channel(lens.cx, lens.cy, xf, yf, c);
                *out_val = sample_bilinear(sx, sy, c);
            }
            out.put_pixel(x, y, image::Rgb(rgb));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ca_disabled_is_identity() {
        let p = ChromaticAberrationParams::default();
        assert_eq!(p.map_xy_for_channel(0.0, 0.0, 1.0, 2.0, 0), (1.0, 2.0));
    }

    #[test]
    fn apply_ca_disabled_returns_same_image() {
        let img = image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 255]));
        let lens = LensParams::from_image_size_default(4, 3);
        let ca = ChromaticAberrationParams::default();
        let out = apply_chromatic_aberration_correction_rgba8(
            &img,
            &lens,
            &ca,
            InputDecodePolicy::AssumeSRGB,
        );
        assert_eq!(out.as_raw(), img.as_raw());
    }
}
