//! Source sampling of the optimum seam solve.

use super::*;

pub(super) fn mask_weights_or_zero(
    masks: &BTreeMap<u32, MaskImage>,
    idx: usize,
    img_w: u32,
    img_h: u32,
    x: f64,
    y: f64,
) -> Result<(f64, f64), Error> {
    if let Some(mask) = masks.get(&(idx as u32)) {
        if mask.width != img_w || mask.height != img_h {
            return Err(Error::InvalidControlPoints {
                message: format!(
                    "mask for image {idx} has wrong dimensions: {}x{} expected {img_w}x{img_h}",
                    mask.width, mask.height
                ),
            });
        }
        Ok(mask.sample_weights(x, y))
    } else {
        Ok((0.0, 0.0))
    }
}

// Preserve the historical byte path exactly, but never quantize wide or
// scene-linear samples before evaluating seam color and coverage.
pub(super) fn wide_source(img: &image::DynamicImage) -> bool {
    matches!(
        img,
        image::DynamicImage::ImageRgb16(_)
            | image::DynamicImage::ImageRgba16(_)
            | image::DynamicImage::ImageRgb32F(_)
            | image::DynamicImage::ImageRgba32F(_)
    )
}
pub(super) fn seam_sample(
    img: &image::DynamicImage,
    rgba: Option<&image::RgbaImage>,
    x: f64,
    y: f64,
    decode: crate::color::InputDecodePolicy,
) -> ([f32; 3], f32) {
    if wide_source(img) {
        crate::sample::SampleImage::from_dynamic(img).sample_bilinear_linear_rgba(x, y, decode)
    } else {
        sample_bilinear_linear_rgba_with_decode(rgba.expect("8-bit seam buffer"), x, y, decode)
    }
}
// Coverage for opaque wide RGB inputs does not require decoding four RGB
// samples. Preserve the sampler's bounds and keep alpha-bearing sources on
// the full sampling path.
pub(super) fn seam_sample_has_coverage(
    img: &image::DynamicImage,
    rgba: Option<&image::RgbaImage>,
    x: f64,
    y: f64,
    decode: crate::color::InputDecodePolicy,
) -> bool {
    match img {
        // Opaque 8-bit sources too (2026-12-08 seam-speed work): their RGBA
        // buffer has alpha 255 at every texel, so the sampled alpha is
        // `(1 - t) + t` (within an ulp of 1, far above the 1/255 coverage
        // threshold) inside the bounds and 0 outside — exactly this test.
        image::DynamicImage::ImageRgb8(_)
        | image::DynamicImage::ImageLuma8(_)
        | image::DynamicImage::ImageRgb16(_)
        | image::DynamicImage::ImageRgb32F(_) => {
            x.is_finite()
                && y.is_finite()
                && x >= 0.0
                && y >= 0.0
                && x <= img.width() as f64 - 1.0
                && y <= img.height() as f64 - 1.0
        }
        _ => crate::sample::alpha_is_coverage(seam_sample(img, rgba, x, y, decode).1),
    }
}
pub(super) fn seam_gradients(
    img: &image::DynamicImage,
    rgba: Option<&image::RgbaImage>,
    decode: crate::color::InputDecodePolicy,
) -> Vec<f32> {
    if !wide_source(img) {
        return compute_sobel_grad_mag_with_decode(rgba.expect("8-bit seam buffer"), decode);
    }
    let source = crate::sample::SampleImage::from_dynamic(img);
    let (w, h) = source.dimensions();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut lum = vec![0.0; w as usize * h as usize];
    for y in 0..h {
        for x in 0..w {
            let rgb = source.sample_bilinear_linear_rgb(x as f64, y as f64, decode);
            lum[y as usize * w as usize + x as usize] = luma_linear(rgb);
        }
    }
    let get = |x: i32, y: i32| {
        lum[y.clamp(0, h as i32 - 1) as usize * w as usize + x.clamp(0, w as i32 - 1) as usize]
    };
    let mut out = vec![0.0; lum.len()];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let gx = (get(x + 1, y - 1) + 2.0 * get(x + 1, y) + get(x + 1, y + 1))
                - (get(x - 1, y - 1) + 2.0 * get(x - 1, y) + get(x - 1, y + 1));
            let gy = (get(x - 1, y + 1) + 2.0 * get(x, y + 1) + get(x + 1, y + 1))
                - (get(x - 1, y - 1) + 2.0 * get(x, y - 1) + get(x + 1, y - 1));
            out[y as usize * w as usize + x as usize] = (gx * gx + gy * gy).sqrt();
        }
    }
    out
}

pub(super) fn scaled_target_editor(
    ctx: &SeamContext,
    out_w: u32,
    out_h: u32,
) -> crate::panorama::EditorState {
    // The seam map is sized to the visible output (which can be a crop),
    // whereas the editor's width and height describe the underlying panorama
    // canvas. Scaling the crop-sized output as the canvas moves every ray
    // when an auto-crop has a non-zero offset, leaving every label empty.
    let mut target_editor = ctx.editor.clone();
    let (base_w, base_h) = ctx.editor.base_size();
    let (visible_w, visible_h) = ctx.editor.output_size();
    let scale_x = (out_w as f64) / (visible_w.max(1) as f64);
    let scale_y = (out_h as f64) / (visible_h.max(1) as f64);
    target_editor.output_width = ((base_w as f64) * scale_x).round().max(1.0) as u32;
    target_editor.output_height = ((base_h as f64) * scale_y).round().max(1.0) as u32;
    if let Some(crop) = &mut target_editor.crop_rect {
        if let Some(new_crop) = crate::panorama::scale_crop_rect(
            *crop,
            base_w,
            base_h,
            target_editor.output_width,
            target_editor.output_height,
        ) {
            *crop = new_crop;
        }
    }
    target_editor
}
