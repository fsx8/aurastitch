use crate::deghost::DeghostBias;
use crate::photometric::exposure::ExposureResult;
use crate::render::MaskImage;
use crate::seam::SeamMap;
use crate::types::CameraPose;
use std::collections::BTreeMap;

/// Alpha-blend an RGBA overlay onto an RGBA image in-place.
///
/// Both buffers must be `w*h*4`.
pub fn alpha_blend_rgba8_inplace(base: &mut [u8], overlay: &[u8]) {
    if base.len() != overlay.len() {
        return;
    }
    for p in 0..(base.len() / 4) {
        let bi = p * 4;
        let oa = overlay[bi + 3] as f32 / 255.0;
        if oa <= 0.0 {
            continue;
        }
        let inv = 1.0 - oa;
        base[bi] = ((base[bi] as f32) * inv + (overlay[bi] as f32) * oa)
            .round()
            .clamp(0.0, 255.0) as u8;
        base[bi + 1] = ((base[bi + 1] as f32) * inv + (overlay[bi + 1] as f32) * oa)
            .round()
            .clamp(0.0, 255.0) as u8;
        base[bi + 2] = ((base[bi + 2] as f32) * inv + (overlay[bi + 2] as f32) * oa)
            .round()
            .clamp(0.0, 255.0) as u8;
        base[bi + 3] = 255;
    }
}

/// Build an exposure-delta overlay (EV) using the seam label map.
///
/// - Blue = darker (negative EV), Red = brighter (positive EV)
/// - Alpha scales with |EV|
pub fn exposure_ev_overlay_rgba8(
    seam: &SeamMap,
    exposure: &ExposureResult,
    max_abs_ev: f32,
) -> Vec<u8> {
    let (w, h) = seam.dimensions();
    let len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let max_abs_ev = max_abs_ev.max(0.25);
    let mut out = vec![0u8; len];

    for y in 0..h {
        for x in 0..w {
            let lab = seam.label_at(x, y);
            if lab == u16::MAX {
                continue;
            }
            let idx = lab as usize;
            let g = exposure
                .gains
                .get(idx)
                .filter(|gg| gg.enabled)
                .map(|gg| gg.gain_rgb)
                .unwrap_or([1.0, 1.0, 1.0]);
            let scalar = (g[0] + g[1] + g[2]) / 3.0;
            if !(scalar.is_finite() && scalar > 0.0) {
                continue;
            }
            let ev = scalar.log2().clamp(-max_abs_ev, max_abs_ev);
            let t = (ev / max_abs_ev).clamp(-1.0, 1.0);
            let a = (t.abs() * 220.0).round().clamp(0.0, 255.0) as u8;

            // Simple diverging ramp.
            let (r, b) = if t >= 0.0 {
                ((t * 255.0) as u8, 0u8)
            } else {
                (0u8, ((-t) * 255.0) as u8)
            };
            let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
            out[i] = r;
            out[i + 1] = 0;
            out[i + 2] = b;
            out[i + 3] = a;
        }
    }
    out
}

/// Build a per-channel exposure gain overlay using the seam label map.
///
/// Each RGB channel encodes the corresponding channel EV value of the selected image gain:
/// `v = (log2(gain) / max_abs_ev) * 0.5 + 0.5` mapped to 0..255.
///
/// Alpha is constant (semi-opaque) so it reads as a tint.
pub fn exposure_gain_rgb_overlay_rgba8(
    seam: &SeamMap,
    exposure: &ExposureResult,
    max_abs_ev: f32,
) -> Vec<u8> {
    let (w, h) = seam.dimensions();
    let len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let max_abs_ev = max_abs_ev.max(0.25);
    let mut out = vec![0u8; len];

    let to_u8 = |ev: f32| -> u8 {
        let t = (ev / max_abs_ev).clamp(-1.0, 1.0);
        let v = (t * 0.5 + 0.5).clamp(0.0, 1.0);
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };

    for y in 0..h {
        for x in 0..w {
            let lab = seam.label_at(x, y);
            if lab == u16::MAX {
                continue;
            }
            let idx = lab as usize;
            let g = exposure
                .gains
                .get(idx)
                .filter(|gg| gg.enabled)
                .map(|gg| gg.gain_rgb)
                .unwrap_or([1.0, 1.0, 1.0]);

            if !(g[0].is_finite() && g[1].is_finite() && g[2].is_finite()) {
                continue;
            }
            if g[0] <= 0.0 || g[1] <= 0.0 || g[2] <= 0.0 {
                continue;
            }

            let ev_r = g[0].log2();
            let ev_g = g[1].log2();
            let ev_b = g[2].log2();

            let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
            out[i] = to_u8(ev_r);
            out[i + 1] = to_u8(ev_g);
            out[i + 2] = to_u8(ev_b);
            out[i + 3] = 160;
        }
    }

    out
}

/// Build a panorama-space mask overlay using the seam label map.
///
/// The overlay shows the (Red, Green) mask channels for the *currently selected* contributing
/// source at each pixel (as given by the seam label map), projected into the output view.
///
/// This is intended for the Panorama Editor "Show masks" overlay.
pub fn mask_overlay_from_seam_rgba8(
    seam: &SeamMap,
    masks: &BTreeMap<u32, MaskImage>,
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    plane_axis: &str,
    opacity: f64,
) -> Vec<u8> {
    let (w, h) = seam.dimensions();
    let len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let op = opacity.clamp(0.0, 1.0);
    if op <= 0.0 {
        return vec![0u8; len];
    }

    let mut out = vec![0u8; len];
    for y in 0..h {
        for x in 0..w {
            let lab = seam.label_at(x, y);
            if lab == u16::MAX {
                continue;
            }
            let idx = lab as usize;
            if idx >= cameras.len() {
                continue;
            }
            let Some(mask) = masks.get(&(idx as u32)) else {
                continue;
            };
            if mask.width == 0 || mask.height == 0 {
                continue;
            }

            let wd = crate::render::world_direction_for_editor_output_f64(
                editor,
                (x as f64) + 0.5,
                (y as f64) + 0.5,
            );
            let Some((sx, sy)) = crate::render::source_pixel_for_world_dir(
                &cameras[idx],
                mask.width,
                mask.height,
                wd,
                plane_axis,
            ) else {
                continue;
            };

            let (r_w, g_w) = mask.sample_weights(sx, sy);
            let r = (r_w * 255.0).round().clamp(0.0, 255.0) as u8;
            let g = (g_w * 255.0).round().clamp(0.0, 255.0) as u8;
            if r == 0 && g == 0 {
                continue;
            }

            let a = ((r.max(g) as f64) * op).round().clamp(0.0, 255.0) as u8;
            let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
            out[i] = r;
            out[i + 1] = g;
            out[i + 2] = 0;
            out[i + 3] = a;
        }
    }

    out
}

/// Build a ghost-probability overlay (red heat) from a computed deghost bias.
pub fn ghost_prob_overlay_rgba8(bias: &DeghostBias) -> Vec<u8> {
    let out_w = bias.out_w.max(1);
    let out_h = bias.out_h.max(1);
    let len = (out_w as usize)
        .saturating_mul(out_h as usize)
        .saturating_mul(4);
    let mut out = vec![0u8; len];

    for y in 0..out_h {
        for x in 0..out_w {
            let g = bias.ghost_prob_at(x, y).clamp(0.0, 1.0);
            if g <= 0.0 {
                continue;
            }
            let a = (g * 220.0).round().clamp(0.0, 255.0) as u8;
            // Yellow->Red ramp.
            let r = 255u8;
            let gg = ((1.0 - g) * 255.0).round().clamp(0.0, 255.0) as u8;
            let i = ((y as usize) * (out_w as usize) + (x as usize)) * 4;
            out[i] = r;
            out[i + 1] = gg;
            out[i + 2] = 0;
            out[i + 3] = a;
        }
    }
    out
}

/// Build a simple gradient-magnitude overlay as a proxy for seam costs.
///
/// Red channel encodes gradient magnitude; alpha scales with magnitude.
pub fn sobel_cost_overlay_rgba8(img: &image::RgbaImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let grad = crate::seam::cost::compute_sobel_grad_mag(img);
    let mut max_v = 1e-6f32;
    for &v in &grad {
        if v.is_finite() {
            max_v = max_v.max(v);
        }
    }
    let inv = 1.0 / max_v.max(1e-6);
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let i0 = (y as usize) * (w as usize) + (x as usize);
            let v = (grad.get(i0).copied().unwrap_or(0.0) * inv).clamp(0.0, 1.0);
            if v <= 0.0 {
                continue;
            }
            let r = (v * 255.0).round().clamp(0.0, 255.0) as u8;
            let a = (v * 180.0).round().clamp(0.0, 255.0) as u8;
            let bi = i0 * 4;
            out[bi] = r;
            out[bi + 1] = 0;
            out[bi + 2] = 0;
            out[bi + 3] = a;
        }
    }
    out
}

/// Build a parallax guidance overlay.
///
/// Modes:
/// - `axis`: color by selected axis (X=red, Y=green, Z=blue)
/// - `confidence`: color by selected axis, alpha scales with depth-hint confidence (planes/default => alpha=0)
pub fn parallax_overlay_rgba8(
    editor: &crate::panorama::EditorState,
    parallax: &crate::parallax::ParallaxSettingsV1,
    default_axis: crate::parallax::PlaneAxis,
    depth_hints: Option<&crate::parallax::DepthHintAxisMap>,
    mode: &str,
) -> Vec<u8> {
    let (w, h) = editor.output_size();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    let mode = mode.trim().to_ascii_lowercase();

    for y in 0..h {
        for x in 0..w {
            let axis = crate::parallax::axis_for_output_pixel(
                Some(parallax),
                default_axis,
                x,
                y,
                w,
                h,
                depth_hints,
            );
            let (r, g, b) = match axis {
                crate::parallax::PlaneAxis::X => (255u8, 30u8, 30u8),
                crate::parallax::PlaneAxis::Y => (30u8, 220u8, 30u8),
                crate::parallax::PlaneAxis::Z => (40u8, 120u8, 255u8),
            };

            let mut a = 140u8;
            if mode.as_str() == "confidence" {
                // Only meaningful for auto + depth hints.
                a = 0;
                if parallax.mode_is_auto() && parallax.depth_hints.enabled {
                    if let Some(hm) = depth_hints {
                        if let Some((_a2, conf)) = hm.axis_conf_nearest(x as f64, y as f64, w, h) {
                            a = (conf.clamp(0.0, 1.0) * 220.0).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }

            if a == 0 {
                continue;
            }
            let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
            out[i] = r;
            out[i + 1] = g;
            out[i + 2] = b;
            out[i + 3] = a;
        }
    }
    out
}

/// Build a parallax-stress overlay (yellow->red heat) from a precomputed stress field.
pub fn parallax_stress_overlay_rgba8(
    out_w: u32,
    out_h: u32,
    stress_w: u32,
    stress_h: u32,
    stress: &[f32],
) -> Vec<u8> {
    if out_w == 0 || out_h == 0 || stress_w == 0 || stress_h == 0 {
        return Vec::new();
    }
    let expected = (stress_w as usize).saturating_mul(stress_h as usize);
    if stress.len() != expected {
        return Vec::new();
    }
    let mut max_s = 1e-6f32;
    for &v in stress {
        if v.is_finite() {
            max_s = max_s.max(v);
        }
    }
    let inv = 1.0 / max_s.max(1e-6);

    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    for y in 0..out_h {
        for x in 0..out_w {
            let u = ((x as f64) + 0.5) / (out_w.max(1) as f64);
            let v = ((y as f64) + 0.5) / (out_h.max(1) as f64);
            let fx = (u * (stress_w as f64)).clamp(0.0, (stress_w as f64) - 1e-9);
            let fy = (v * (stress_h as f64)).clamp(0.0, (stress_h as f64) - 1e-9);
            let ix = fx.floor().clamp(0.0, (stress_w - 1) as f64) as u32;
            let iy = fy.floor().clamp(0.0, (stress_h - 1) as f64) as u32;
            let si = (iy as usize) * (stress_w as usize) + (ix as usize);
            let s = stress.get(si).copied().unwrap_or(0.0);
            if !s.is_finite() || s <= 0.0 {
                continue;
            }
            let t = (s * inv).clamp(0.0, 1.0);
            let a = (t * 220.0).round().clamp(0.0, 255.0) as u8;
            let r = 255u8;
            let g = ((1.0 - t) * 255.0).round().clamp(0.0, 255.0) as u8;
            let b = 0u8;
            let i = ((y as usize) * (out_w as usize) + (x as usize)) * 4;
            out[i] = r;
            out[i + 1] = g;
            out[i + 2] = b;
            out[i + 3] = a;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panorama::EditorState;
    use crate::types::CameraPose;

    #[test]
    fn alpha_blend_noop_on_size_mismatch() {
        let mut a = vec![0u8; 8];
        let b = vec![0u8; 4];
        alpha_blend_rgba8_inplace(&mut a, &b);
        assert_eq!(a, vec![0u8; 8]);
    }

    #[test]
    fn sobel_overlay_has_expected_size() {
        let img = image::RgbaImage::new(3, 2);
        let ov = sobel_cost_overlay_rgba8(&img);
        assert_eq!(ov.len(), (3 * 2 * 4) as usize);
    }

    #[test]
    fn exposure_overlay_respects_seam_labels() {
        let seam = SeamMap::LabelMap {
            width: 2,
            height: 1,
            labels: vec![0u16, 1u16],
        };
        let exp = ExposureResult {
            gains: vec![
                crate::photometric::exposure::ImageGain {
                    gain_rgb: [1.0, 1.0, 1.0],
                    enabled: true,
                    group_id: None,
                },
                crate::photometric::exposure::ImageGain {
                    gain_rgb: [2.0, 2.0, 2.0],
                    enabled: true,
                    group_id: None,
                },
            ],
            warnings: Vec::new(),
            edges_used: Vec::new(),
        };
        let ov = exposure_ev_overlay_rgba8(&seam, &exp, 2.0);
        assert_eq!(ov.len(), 2 * 4);
        // First pixel: EV=0 -> alpha ~0
        assert_eq!(ov[3], 0);
        // Second pixel: EV=1 -> non-zero alpha and red-ish.
        assert!(ov[4] > 0);
        assert!(ov[7] > 0);
    }

    #[test]
    fn mask_overlay_has_expected_size() {
        let seam = SeamMap::LabelMap {
            width: 8,
            height: 4,
            labels: vec![0u16; 8 * 4],
        };
        let mut mask = MaskImage::new_empty(64, 32);
        // Paint a single pixel red so the overlay can be non-empty.
        mask.values[0] = 255;
        let mut masks = BTreeMap::new();
        masks.insert(0u32, mask);

        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 200.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let editor = EditorState {
            output_width: 8,
            output_height: 4,
            ..Default::default()
        };

        let ov = mask_overlay_from_seam_rgba8(&seam, &masks, &[cam], &editor, "z", 0.6);
        assert_eq!(ov.len(), 8 * 4 * 4);
    }

    #[test]
    fn ghost_overlay_size_matches_bias_output() {
        let bias = DeghostBias {
            out_w: 3,
            out_h: 2,
            w: 1,
            h: 1,
            ghost: vec![0.5],
            preferred_label: vec![0],
            capture_pass: None,
            dev: vec![vec![0.0], vec![0.0]],
            params: crate::deghost::DeghostParams::default(),
        };
        let ov = ghost_prob_overlay_rgba8(&bias);
        assert_eq!(ov.len(), 3 * 2 * 4);
    }

    #[test]
    fn parallax_overlays_have_expected_sizes() {
        let editor = EditorState {
            output_width: 7,
            output_height: 5,
            ..Default::default()
        };
        let px = crate::parallax::ParallaxSettingsV1::default();
        let ov = parallax_overlay_rgba8(&editor, &px, crate::parallax::PlaneAxis::Z, None, "axis");
        assert_eq!(ov.len(), (7 * 5 * 4) as usize);

        let stress = vec![0.0f32; 4 * 3];
        let ov2 = parallax_stress_overlay_rgba8(7, 5, 4, 3, &stress);
        assert_eq!(ov2.len(), (7 * 5 * 4) as usize);
    }
}
