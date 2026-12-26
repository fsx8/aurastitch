use std::collections::BTreeMap;

use crate::color::policy::InputDecodePolicy;
use crate::color::transfer::srgb_u8_to_linear_f32;
use crate::lens::{LensGroup, LensParams};

use super::model::{ChromaticAberrationMode, ChromaticAberrationParams};

#[derive(Debug, Clone, Copy)]
pub struct ChromaticAberrationEstimateOptions {
    pub enabled: bool,
    pub max_samples: usize,
    pub search_range: f64,
    pub search_steps: u32,
    pub max_abs_scale: f64,
}

impl Default for ChromaticAberrationEstimateOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            max_samples: 6000,
            search_range: 0.01,
            search_steps: 41,
            max_abs_scale: 0.05,
        }
    }
}

fn decode_u8(v: u8, input_decode: InputDecodePolicy) -> f32 {
    match input_decode {
        InputDecodePolicy::AssumeSRGB => srgb_u8_to_linear_f32(v),
        InputDecodePolicy::AssumeLinear => (v as f32) / 255.0,
    }
}

fn sobel_grad_mag_channel(
    img: &image::RgbaImage,
    channel: usize,
    input_decode: InputDecodePolicy,
) -> Vec<f32> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let idx = |x: i32, y: i32| -> usize {
        let xx = x.clamp(0, (w as i32) - 1) as u32;
        let yy = y.clamp(0, (h as i32) - 1) as u32;
        (yy as usize) * (w as usize) + (xx as usize)
    };

    let mut lum = vec![0.0f32; (w as usize) * (h as usize)];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let p = img.get_pixel(x as u32, y as u32).0[channel];
            lum[idx(x, y)] = decode_u8(p, input_decode);
        }
    }

    let mut out = vec![0.0f32; (w as usize) * (h as usize)];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let a00 = lum[idx(x - 1, y - 1)];
            let a10 = lum[idx(x, y - 1)];
            let a20 = lum[idx(x + 1, y - 1)];
            let a01 = lum[idx(x - 1, y)];
            let a21 = lum[idx(x + 1, y)];
            let a02 = lum[idx(x - 1, y + 1)];
            let a12 = lum[idx(x, y + 1)];
            let a22 = lum[idx(x + 1, y + 1)];

            let gx = (a20 + 2.0 * a21 + a22) - (a00 + 2.0 * a01 + a02);
            let gy = (a02 + 2.0 * a12 + a22) - (a00 + 2.0 * a10 + a20);
            out[idx(x, y)] = (gx * gx + gy * gy).sqrt();
        }
    }
    out
}

fn sample_bilinear_f32(field: &[f32], w: u32, h: u32, x: f64, y: f64) -> f32 {
    crate::seam::cost::sample_bilinear_f32(field, w, h, x, y)
}

#[derive(Debug, Clone, Copy)]
struct ScaleSearch {
    w: u32,
    h: u32,
    cx: f64,
    cy: f64,
    max_samples: usize,
    search_range: f64,
    search_steps: u32,
}

fn estimate_scale_for_channel(green_grad: &[f32], other_grad: &[f32], s: ScaleSearch) -> f64 {
    let (w, h) = (s.w, s.h);
    if w == 0 || h == 0 || green_grad.len() != (w as usize) * (h as usize) {
        return 0.0;
    }
    if other_grad.len() != green_grad.len() {
        return 0.0;
    }

    let stride = ((w.max(h) as f64) / 512.0).ceil().max(1.0) as u32;
    let mut candidates: Vec<(f32, u32, u32)> = Vec::new();
    for y in (0..h).step_by(stride as usize) {
        for x in (0..w).step_by(stride as usize) {
            let i = (y as usize) * (w as usize) + (x as usize);
            let g = green_grad[i];
            if g.is_finite() {
                candidates.push((g, x, y));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    if candidates.len() > s.max_samples {
        candidates.truncate(s.max_samples);
    }

    if candidates.is_empty() || s.search_steps <= 1 {
        return 0.0;
    }
    let steps = s.search_steps.max(2);
    let mut best_s = 0.0;
    let mut best_err = f64::INFINITY;
    for si in 0..steps {
        let t = (si as f64) / ((steps - 1) as f64);
        let scale = -s.search_range + 2.0 * s.search_range * t;
        let mut err = 0.0f64;
        for &(_, x, y) in &candidates {
            let xf = x as f64;
            let yf = y as f64;
            let dx = xf - s.cx;
            let dy = yf - s.cy;
            let sx = s.cx + dx * (1.0 + scale);
            let sy = s.cy + dy * (1.0 + scale);
            let a = green_grad[(y as usize) * (w as usize) + (x as usize)] as f64;
            let b = sample_bilinear_f32(other_grad, w, h, sx, sy) as f64;
            let d = a - b;
            err += d * d;
        }
        if err < best_err {
            best_err = err;
            best_s = scale;
        }
    }
    best_s
}

pub fn estimate_chromatic_aberration_for_image(
    img: &image::RgbaImage,
    lens: &LensParams,
    input_decode: InputDecodePolicy,
    opts: ChromaticAberrationEstimateOptions,
) -> ChromaticAberrationParams {
    if !opts.enabled {
        return ChromaticAberrationParams::default();
    }
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        return ChromaticAberrationParams::default();
    }
    let green_grad = sobel_grad_mag_channel(img, 1, input_decode);
    let red_grad = sobel_grad_mag_channel(img, 0, input_decode);
    let blue_grad = sobel_grad_mag_channel(img, 2, input_decode);

    let search = ScaleSearch {
        w,
        h,
        cx: lens.cx,
        cy: lens.cy,
        max_samples: opts.max_samples,
        search_range: opts.search_range,
        search_steps: opts.search_steps,
    };

    let s_r = estimate_scale_for_channel(&green_grad, &red_grad, search)
        .clamp(-opts.max_abs_scale, opts.max_abs_scale);
    let s_b = estimate_scale_for_channel(&green_grad, &blue_grad, search)
        .clamp(-opts.max_abs_scale, opts.max_abs_scale);

    ChromaticAberrationParams {
        enabled: true,
        mode: ChromaticAberrationMode::Scale,
        s_r,
        s_b,
    }
}

fn median(vals: &mut [f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    vals[vals.len() / 2]
}

pub fn estimate_chromatic_aberration_for_lens_groups(
    images: &[image::DynamicImage],
    lens_groups: &[LensGroup],
    image_lens_group_ids: &[String],
    input_decode: InputDecodePolicy,
    opts: ChromaticAberrationEstimateOptions,
) -> BTreeMap<String, ChromaticAberrationParams> {
    let mut group_params: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    let by_id: BTreeMap<String, LensParams> = lens_groups
        .iter()
        .map(|g| (g.id.clone(), g.params))
        .collect();

    let n = images.len().min(image_lens_group_ids.len());
    for i in 0..n {
        let Some(lens) = by_id.get(&image_lens_group_ids[i]) else {
            continue;
        };
        let img = images[i].to_rgba8();
        let ca = estimate_chromatic_aberration_for_image(&img, lens, input_decode, opts);
        if ca.enabled {
            group_params
                .entry(image_lens_group_ids[i].clone())
                .or_default()
                .push((ca.s_r, ca.s_b));
        }
    }

    let mut out = BTreeMap::new();
    for (gid, vals) in group_params {
        if vals.is_empty() {
            continue;
        }
        let mut sr: Vec<f64> = vals.iter().map(|v| v.0).collect();
        let mut sb: Vec<f64> = vals.iter().map(|v| v.1).collect();
        out.insert(
            gid,
            ChromaticAberrationParams {
                enabled: true,
                mode: ChromaticAberrationMode::Scale,
                s_r: median(&mut sr),
                s_b: median(&mut sb),
            },
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::transfer::linear_f32_to_srgb_u8;

    fn sample_base(base: &[f32], w: u32, h: u32, x: f64, y: f64) -> f32 {
        if w == 0 || h == 0 {
            return 0.0;
        }
        let wf = w as f64;
        let hf = h as f64;
        if x < 0.0 || y < 0.0 || x > wf - 1.0 || y > hf - 1.0 {
            return 0.0;
        }
        let x0 = x.floor();
        let y0 = y.floor();
        let x1 = (x0 + 1.0).min(wf - 1.0);
        let y1 = (y0 + 1.0).min(hf - 1.0);
        let tx = x - x0;
        let ty = y - y0;
        let get = |xx: f64, yy: f64| -> f32 {
            let xi = xx as u32;
            let yi = yy as u32;
            base[(yi as usize) * (w as usize) + (xi as usize)]
        };
        let lerp = |a: f32, b: f32, t: f64| a * (1.0 - t as f32) + b * (t as f32);
        let p00 = get(x0, y0);
        let p10 = get(x1, y0);
        let p01 = get(x0, y1);
        let p11 = get(x1, y1);
        let a0 = lerp(p00, p10, tx);
        let a1 = lerp(p01, p11, tx);
        lerp(a0, a1, ty)
    }

    fn make_ca_fringe_image(w: u32, h: u32, s_r: f64, s_b: f64) -> image::RgbaImage {
        let cx = (w as f64 - 1.0) * 0.5;
        let cy = (h as f64 - 1.0) * 0.5;
        let mut base = vec![0.0f32; (w as usize) * (h as usize)];
        let rmax = (cx * cx + cy * cy).sqrt().max(1e-6);
        let r0 = 0.55;
        let sharp = 80.0;
        for y in 0..h {
            for x in 0..w {
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                let r = ((dx * dx + dy * dy).sqrt()) / rmax;
                // Sharp circular edge so radial scale shifts are measurable.
                let t = (r - r0) * sharp;
                let v = 1.0 / (1.0 + t.exp());
                base[(y as usize) * (w as usize) + (x as usize)] = v.clamp(0.0, 1.0) as f32;
            }
        }

        let mut out = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let xf = x as f64;
                let yf = y as f64;
                let dx = xf - cx;
                let dy = yf - cy;
                // Simulate CA by sampling the base at inverse scale for R/B,
                // so features appear radially shifted relative to green.
                let xr = cx + dx / (1.0 + s_r);
                let yr = cy + dy / (1.0 + s_r);
                let xb = cx + dx / (1.0 + s_b);
                let yb = cy + dy / (1.0 + s_b);
                let g = sample_base(&base, w, h, xf, yf);
                let r = sample_base(&base, w, h, xr, yr);
                let b = sample_base(&base, w, h, xb, yb);
                out.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        linear_f32_to_srgb_u8(r),
                        linear_f32_to_srgb_u8(g),
                        linear_f32_to_srgb_u8(b),
                        255,
                    ]),
                );
            }
        }
        out
    }

    #[test]
    fn ca_estimation_recovers_scale_sign_and_magnitude() {
        let w = 160;
        let h = 120;
        // Use a slightly exaggerated CA amount so the deterministic grid search has a clear signal
        // at this resolution. Real-world CA is often smaller, but this test is about correctness.
        let true_sr = 0.015;
        let true_sb = -0.010;
        let img = make_ca_fringe_image(w, h, true_sr, true_sb);
        let lens = LensParams::from_image_size_default(w, h);
        let est = estimate_chromatic_aberration_for_image(
            &img,
            &lens,
            InputDecodePolicy::AssumeSRGB,
            ChromaticAberrationEstimateOptions {
                max_samples: 4000,
                search_range: 0.03,
                search_steps: 61,
                ..Default::default()
            },
        );
        assert!(est.enabled);
        assert!(
            (est.s_r - true_sr).abs() < 0.004,
            "s_r={} true={}",
            est.s_r,
            true_sr
        );
        assert!(
            (est.s_b - true_sb).abs() < 0.004,
            "s_b={} true={}",
            est.s_b,
            true_sb
        );
    }
}
