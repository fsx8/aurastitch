use crate::{color::InputDecodePolicy, photometric::LumaCoefficients};

fn decode_u8(v: u8, input_decode: InputDecodePolicy) -> f32 {
    match input_decode {
        InputDecodePolicy::AssumeSRGB => crate::photometric::srgb_u8_to_linear_f32(v),
        InputDecodePolicy::AssumeLinear => (v as f32) / 255.0,
    }
}

pub fn compute_sobel_grad_mag(img: &image::RgbaImage) -> Vec<f32> {
    compute_sobel_grad_mag_with_decode(img, InputDecodePolicy::AssumeSRGB)
}

pub fn compute_sobel_grad_mag_with_decode(
    img: &image::RgbaImage,
    input_decode: InputDecodePolicy,
) -> Vec<f32> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut lum = vec![0.0f32; (w as usize) * (h as usize)];
    let k = LumaCoefficients::default();
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel(x, y).0;
            let r = decode_u8(p[0], input_decode);
            let g = decode_u8(p[1], input_decode);
            let b = decode_u8(p[2], input_decode);
            lum[(y as usize) * (w as usize) + (x as usize)] = r * k.r + g * k.g + b * k.b;
        }
    }

    let idx = |x: i32, y: i32| -> usize {
        let xx = x.clamp(0, (w as i32) - 1) as u32;
        let yy = y.clamp(0, (h as i32) - 1) as u32;
        (yy as usize) * (w as usize) + (xx as usize)
    };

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

            // Sobel.
            let gx = (a20 + 2.0 * a21 + a22) - (a00 + 2.0 * a01 + a02);
            let gy = (a02 + 2.0 * a12 + a22) - (a00 + 2.0 * a10 + a20);
            let gmag = (gx * gx + gy * gy).sqrt();
            out[(y as usize) * (w as usize) + (x as usize)] = gmag;
        }
    }
    out
}

pub fn sample_bilinear_f32(field: &[f32], w: u32, h: u32, x: f64, y: f64) -> f32 {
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
    let tx = (x - x0) as f32;
    let ty = (y - y0) as f32;

    let get = |xi: f64, yi: f64| -> f32 {
        let xx = xi as u32;
        let yy = yi as u32;
        field[(yy as usize) * (w as usize) + (xx as usize)]
    };
    let p00 = get(x0, y0);
    let p10 = get(x1, y0);
    let p01 = get(x0, y1);
    let p11 = get(x1, y1);

    let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
    let a0 = lerp(p00, p10, tx);
    let a1 = lerp(p01, p11, tx);
    lerp(a0, a1, ty)
}

pub fn sample_bilinear_linear_rgb(img: &image::RgbaImage, x: f64, y: f64) -> [f32; 3] {
    sample_bilinear_linear_rgb_with_decode(img, x, y, InputDecodePolicy::AssumeSRGB)
}

pub fn sample_bilinear_linear_rgb_with_decode(
    img: &image::RgbaImage,
    x: f64,
    y: f64,
    input_decode: InputDecodePolicy,
) -> [f32; 3] {
    sample_bilinear_linear_rgba_with_decode(img, x, y, input_decode).0
}

/// Bilinear sample decoded to scene-linear RGB **plus the sampled source
/// alpha** (source-alpha-coverage semantics; see `blend::mod` docs and
/// [`crate::sample::ALPHA_MIN_COVERAGE`]).
///
/// The RGB half is byte-identical to
/// [`sample_bilinear_linear_rgb_with_decode`] wherever the sampled alpha is
/// exactly 1 (every fully-opaque input). The alpha half is a plain linear
/// bilinear of the stored coverage fraction — alpha is coverage, never a
/// color, so it is NOT run through the sRGB decode policy. Out-of-bounds
/// coordinates sample alpha 0 exactly like they sample black.
///
/// At PARTIAL coverage the returned RGB is the straight color of the VISIBLE
/// content: the alpha-weighted (premultiplied) bilinear, un-premultiplied
/// back to straight. Garbage RGB stored under alpha-0 texels contributes
/// nothing to it, so transparent-region colors cannot tint the interpolation
/// skirt; a plain straight lerp would mix them in proportionally to the
/// transparent texel's kernel weight.
pub fn sample_bilinear_linear_rgba_with_decode(
    img: &image::RgbaImage,
    x: f64,
    y: f64,
    input_decode: InputDecodePolicy,
) -> ([f32; 3], f32) {
    let w = img.width() as f64;
    let h = img.height() as f64;
    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
        return ([0.0, 0.0, 0.0], 0.0);
    }
    let x0 = x.floor();
    let y0 = y.floor();
    let x1 = (x0 + 1.0).min(w - 1.0);
    let y1 = (y0 + 1.0).min(h - 1.0);
    let tx = x - x0;
    let ty = y - y0;

    let p00 = img.get_pixel(x0 as u32, y0 as u32).0;
    let p10 = img.get_pixel(x1 as u32, y0 as u32).0;
    let p01 = img.get_pixel(x0 as u32, y1 as u32).0;
    let p11 = img.get_pixel(x1 as u32, y1 as u32).0;

    let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
    let mut rgb = [0.0f32; 3];
    for c in 0..3 {
        let a0 = lerp(
            decode_u8(p00[c], input_decode),
            decode_u8(p10[c], input_decode),
            tx as f32,
        );
        let a1 = lerp(
            decode_u8(p01[c], input_decode),
            decode_u8(p11[c], input_decode),
            tx as f32,
        );
        rgb[c] = lerp(a0, a1, ty as f32);
    }
    // Linear coverage fraction: the hardware path (GPU warp) filters the
    // alpha channel of an Rgba8Unorm(Srgb) texture the same way, so this must
    // stay a plain /255 lerp for parity.
    let a0 = lerp(
        f32::from(p00[3]) / 255.0,
        f32::from(p10[3]) / 255.0,
        tx as f32,
    );
    let a1 = lerp(
        f32::from(p01[3]) / 255.0,
        f32::from(p11[3]) / 255.0,
        tx as f32,
    );
    let alpha = lerp(a0, a1, ty as f32);
    if alpha >= 1.0 {
        // Fully covered: the plain bilinear IS the visible content's color,
        // and keeping it un-divided pins byte-identity for opaque inputs.
        return (rgb, alpha);
    }
    // Partial coverage: un-premultiply the alpha-weighted bilinear. The
    // kernel weights are the bilinear taps of the position; recomputing them
    // here keeps the operation order explicit.
    let tx = tx as f32;
    let ty = ty as f32;
    let wx0 = 1.0 - tx;
    let wx1 = tx;
    let wy0 = 1.0 - ty;
    let wy1 = ty;
    let w00 = wx0 * wy0;
    let w10 = wx1 * wy0;
    let w01 = wx0 * wy1;
    let w11 = wx1 * wy1;
    let a00 = f32::from(p00[3]) / 255.0;
    let a10 = f32::from(p10[3]) / 255.0;
    let a01 = f32::from(p01[3]) / 255.0;
    let a11 = f32::from(p11[3]) / 255.0;
    let den = w00 * a00 + w10 * a10 + w01 * a01 + w11 * a11;
    if den <= 0.0 {
        return ([0.0, 0.0, 0.0], alpha);
    }
    let out = [
        (w00 * a00 * decode_u8(p00[0], input_decode)
            + w10 * a10 * decode_u8(p10[0], input_decode)
            + w01 * a01 * decode_u8(p01[0], input_decode)
            + w11 * a11 * decode_u8(p11[0], input_decode))
            / den,
        (w00 * a00 * decode_u8(p00[1], input_decode)
            + w10 * a10 * decode_u8(p10[1], input_decode)
            + w01 * a01 * decode_u8(p01[1], input_decode)
            + w11 * a11 * decode_u8(p11[1], input_decode))
            / den,
        (w00 * a00 * decode_u8(p00[2], input_decode)
            + w10 * a10 * decode_u8(p10[2], input_decode)
            + w01 * a01 * decode_u8(p01[2], input_decode)
            + w11 * a11 * decode_u8(p11[2], input_decode))
            / den,
    ];
    (out, alpha)
}

pub fn luma_linear(rgb: [f32; 3]) -> f32 {
    let k = LumaCoefficients::default();
    rgb[0] * k.r + rgb[1] * k.g + rgb[2] * k.b
}
