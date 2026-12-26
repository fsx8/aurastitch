use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    color::InputDecodePolicy,
    photometric::exposure::ImageGain,
    render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output_with_editor_f64, MaskImage,
    },
    seam::cost::{luma_linear, sample_bilinear_linear_rgb_with_decode},
    types::CameraPose,
};

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaneAxis {
    X,
    Y,
    Z,
}

impl PlaneAxis {
    pub fn as_str(&self) -> &'static str {
        match self {
            PlaneAxis::X => "x",
            PlaneAxis::Y => "y",
            PlaneAxis::Z => "z",
        }
    }

    pub fn from_axis_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "x" => PlaneAxis::X,
            "y" => PlaneAxis::Y,
            _ => PlaneAxis::Z,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DepthHintSettingsV1 {
    /// Enable low-res axis (plane) hints based on multi-view photometric agreement.
    #[serde(default)]
    pub enabled: bool,
    /// Resolution scale in output pixels (0..1], e.g. 0.125 => 1/8 res.
    #[serde(default = "default_depth_hint_res_scale")]
    pub res_scale: f32,
    /// Minimum confidence required to use a hint at a location.
    #[serde(default = "default_depth_hint_conf_min")]
    pub conf_min: f32,
    /// Limit the number of images sampled per pixel for performance.
    #[serde(default = "default_depth_hint_max_images")]
    pub max_images: u32,
}

fn default_depth_hint_res_scale() -> f32 {
    0.125
}

fn default_depth_hint_conf_min() -> f32 {
    0.35
}

fn default_depth_hint_max_images() -> u32 {
    6
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ParallaxSeamSettingsV1 {
    /// Additional smoothness penalty factor proportional to local parallax stress.
    ///
    /// 0 disables the parallax-aware seam term.
    #[serde(default)]
    pub parallax_smoothness_weight: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParallaxRegionPolygonV1 {
    /// Polygon vertices in normalized output coordinates (u,v) in [0,1].
    ///
    /// Pixels are tested at their centers.
    pub polygon_uv: Vec<[f32; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParallaxPlaneV1 {
    pub axis: PlaneAxis,
    /// Higher priority wins when multiple regions overlap.
    #[serde(default)]
    pub priority: i32,
    /// Regions (polygons) assigned to this plane.
    #[serde(default)]
    pub regions: Vec<ParallaxRegionPolygonV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParallaxSettingsV1 {
    /// off|planes|auto
    #[serde(default = "default_parallax_mode")]
    pub mode: String,
    #[serde(default)]
    pub planes: Vec<ParallaxPlaneV1>,
    #[serde(default)]
    pub depth_hints: DepthHintSettingsV1,
    #[serde(default)]
    pub seam: ParallaxSeamSettingsV1,
}

fn default_parallax_mode() -> String {
    "off".to_string()
}

impl Default for ParallaxSettingsV1 {
    fn default() -> Self {
        Self {
            mode: default_parallax_mode(),
            planes: Vec::new(),
            depth_hints: DepthHintSettingsV1::default(),
            seam: ParallaxSeamSettingsV1::default(),
        }
    }
}

impl ParallaxSettingsV1 {
    pub fn enabled(&self) -> bool {
        // Called per output pixel by `axis_for_output_pixel`: compare
        // case-insensitively without allocating a lowercased copy.
        !self.mode_is_any(&["off", "disabled"])
    }

    fn mode_is_any(&self, names: &[&str]) -> bool {
        let mode = self.mode.trim();
        names.iter().any(|name| mode.eq_ignore_ascii_case(name))
    }

    pub fn mode_is_auto(&self) -> bool {
        self.mode_is_any(&["auto", "depth", "hints"])
    }

    pub fn validate_basic(&self) -> Result<(), Error> {
        let mode = self.mode.trim().to_ascii_lowercase();
        let ok = matches!(
            mode.as_str(),
            "off" | "disabled" | "planes" | "auto" | "depth" | "hints"
        );
        if !ok {
            return Err(Error::InvalidProjectFile {
                message: format!(
                    "parallax.mode must be off|planes|auto (got '{}')",
                    self.mode
                ),
            });
        }

        if self.depth_hints.enabled {
            if !self.depth_hints.res_scale.is_finite()
                || self.depth_hints.res_scale <= 0.0
                || self.depth_hints.res_scale > 1.0
            {
                return Err(Error::InvalidProjectFile {
                    message: format!(
                        "parallax.depth_hints.res_scale must be finite and within (0,1] (got {})",
                        self.depth_hints.res_scale
                    ),
                });
            }
            if !self.depth_hints.conf_min.is_finite()
                || self.depth_hints.conf_min < 0.0
                || self.depth_hints.conf_min > 1.0
            {
                return Err(Error::InvalidProjectFile {
                    message: format!(
                        "parallax.depth_hints.conf_min must be finite and within [0,1] (got {})",
                        self.depth_hints.conf_min
                    ),
                });
            }
            if self.depth_hints.max_images < 2 {
                return Err(Error::InvalidProjectFile {
                    message: format!(
                        "parallax.depth_hints.max_images must be >= 2 (got {})",
                        self.depth_hints.max_images
                    ),
                });
            }
        }

        if !self.seam.parallax_smoothness_weight.is_finite()
            || self.seam.parallax_smoothness_weight < 0.0
        {
            return Err(Error::InvalidProjectFile {
                message: format!(
                    "parallax.seam.parallax_smoothness_weight must be finite and >= 0 (got {})",
                    self.seam.parallax_smoothness_weight
                ),
            });
        }

        // Validate planes/regions.
        for (pi, p) in self.planes.iter().enumerate() {
            for (ri, r) in p.regions.iter().enumerate() {
                if r.polygon_uv.len() < 3 {
                    return Err(Error::InvalidProjectFile {
                        message: format!(
                            "parallax.planes[{pi}].regions[{ri}].polygon_uv must have at least 3 points"
                        ),
                    });
                }
                for (vi, v) in r.polygon_uv.iter().enumerate() {
                    let u = v[0];
                    let vv = v[1];
                    if !(u.is_finite() && vv.is_finite()) {
                        return Err(Error::InvalidProjectFile {
                            message: format!(
                                "parallax.planes[{pi}].regions[{ri}].polygon_uv[{vi}] must be finite"
                            ),
                        });
                    }
                    if u < 0.0 || u > 1.0 || vv < 0.0 || vv > 1.0 {
                        return Err(Error::InvalidProjectFile {
                            message: format!(
                                "parallax.planes[{pi}].regions[{ri}].polygon_uv[{vi}] must be within [0,1]"
                            ),
                        });
                    }
                }
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct DepthHintAxisMap {
    pub width: u32,
    pub height: u32,
    /// Per-pixel best plane axis.
    pub axis: Vec<PlaneAxis>,
    /// Per-pixel confidence in [0,1].
    pub confidence: Vec<f32>,
}

impl DepthHintAxisMap {
    pub fn validate_basic(&self) -> bool {
        let expected = (self.width as usize).saturating_mul(self.height as usize);
        self.width > 0
            && self.height > 0
            && self.axis.len() == expected
            && self.confidence.len() == expected
    }

    pub fn axis_conf_nearest(
        &self,
        x: f64,
        y: f64,
        out_w: u32,
        out_h: u32,
    ) -> Option<(PlaneAxis, f32)> {
        if !self.validate_basic() {
            return None;
        }
        if out_w == 0 || out_h == 0 {
            return None;
        }
        let u = ((x + 0.5) / (out_w as f64)).clamp(0.0, 1.0);
        let v = ((y + 0.5) / (out_h as f64)).clamp(0.0, 1.0);
        let fx = (u * (self.width as f64)).clamp(0.0, (self.width as f64) - 1e-9);
        let fy = (v * (self.height as f64)).clamp(0.0, (self.height as f64) - 1e-9);
        let ix = fx.floor().clamp(0.0, (self.width - 1) as f64) as u32;
        let iy = fy.floor().clamp(0.0, (self.height - 1) as f64) as u32;
        let i = (iy as usize) * (self.width as usize) + (ix as usize);
        Some((self.axis[i], self.confidence[i]))
    }
}

fn point_in_poly(u: f64, v: f64, poly: &[[f32; 2]]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    // Ray casting algorithm. The branch condition guarantees yi != yj
    // (equal values fail `(yi > v) != (yj > v)`), so the raw denominator is
    // safe — clamping it to +1e-12 flattened descending edges' slope to a
    // huge negative term and they never toggled the parity.
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let xi = poly[i][0] as f64;
        let yi = poly[i][1] as f64;
        let xj = poly[j][0] as f64;
        let yj = poly[j][1] as f64;
        let intersect = ((yi > v) != (yj > v)) && (u < (xj - xi) * (v - yi) / (yj - yi) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn axis_from_planes_at(
    planes: &[ParallaxPlaneV1],
    x: u32,
    y: u32,
    out_w: u32,
    out_h: u32,
) -> Option<PlaneAxis> {
    if out_w == 0 || out_h == 0 {
        return None;
    }
    let u = ((x as f64) + 0.5) / (out_w as f64);
    let v = ((y as f64) + 0.5) / (out_h as f64);
    let mut best: Option<(i32, usize, PlaneAxis)> = None;
    for (pi, p) in planes.iter().enumerate() {
        for r in &p.regions {
            if point_in_poly(u, v, &r.polygon_uv) {
                let cand = (p.priority, pi, p.axis);
                if best.is_none()
                    || cand.0 > best.unwrap().0
                    || (cand.0 == best.unwrap().0 && cand.1 < best.unwrap().1)
                {
                    best = Some(cand);
                }
                break;
            }
        }
    }
    best.map(|t| t.2)
}

pub fn axis_for_output_pixel(
    parallax: Option<&ParallaxSettingsV1>,
    default_axis: PlaneAxis,
    x: u32,
    y: u32,
    out_w: u32,
    out_h: u32,
    depth_hints: Option<&DepthHintAxisMap>,
) -> PlaneAxis {
    let Some(px) = parallax else {
        return default_axis;
    };
    // Called per output pixel (seam solve, render): with no planes and no
    // usable depth hints every branch below returns the default, so skip the
    // mode-string check (a trim + compare per call) in that common case.
    if px.planes.is_empty() && (depth_hints.is_none() || !px.depth_hints.enabled) {
        return default_axis;
    }
    if !px.enabled() {
        return default_axis;
    }

    if let Some(a) = axis_from_planes_at(&px.planes, x, y, out_w, out_h) {
        return a;
    }

    if px.mode_is_auto() && px.depth_hints.enabled {
        if let Some(h) = depth_hints {
            if let Some((a, c)) = h.axis_conf_nearest(x as f64, y as f64, out_w, out_h) {
                if c >= px.depth_hints.conf_min {
                    return a;
                }
            }
        }
    }
    default_axis
}

#[allow(clippy::too_many_arguments)]
pub fn estimate_depth_hint_axis_map(
    images: &[image::DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    settings: &DepthHintSettingsV1,
    input_decode: InputDecodePolicy,
) -> Option<DepthHintAxisMap> {
    if !settings.enabled {
        return None;
    }
    let n = images.len().min(cameras.len());
    let (out_w, out_h) = editor.output_size();
    if n < 2 || out_w == 0 || out_h == 0 {
        return None;
    }
    // If no camera has translation, axis selection has no effect.
    if cameras.iter().take(n).all(|c| c.translation.is_none()) {
        return None;
    }

    let scale = settings.res_scale.clamp(0.01, 1.0);
    let mut w = ((out_w as f32) * scale).round() as u32;
    let mut h = ((out_h as f32) * scale).round() as u32;
    w = w.clamp(8, out_w.max(8));
    h = h.clamp(8, out_h.max(8));

    let rgba: Vec<image::RgbaImage> = images.iter().take(n).map(|i| i.to_rgba8()).collect();
    let dims: Vec<(u32, u32)> = rgba.iter().map(|img| img.dimensions()).collect();
    let rots: Vec<nalgebra::Matrix3<f64>> =
        cameras.iter().take(n).map(camera_rotation_matrix).collect();

    let r = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    );
    let global_rot_inv = r.transpose();

    let max_images = settings.max_images.max(2) as usize;

    let mut axis = vec![PlaneAxis::Z; (w as usize) * (h as usize)];
    let mut conf = vec![0.0f32; (w as usize) * (h as usize)];

    for gy in 0..h {
        for gx in 0..w {
            // Map low-res grid pixel center into output-space coordinates.
            let x_full = ((gx as f64) + 0.5) * (out_w as f64) / (w as f64) - 0.5;
            let y_full = ((gy as f64) + 0.5) * (out_h as f64) / (h as f64) - 0.5;
            let wdir =
                world_direction_for_output_with_editor_f64(editor, &global_rot_inv, x_full, y_full);

            let mut best_axis = PlaneAxis::Z;
            let mut best_err = f32::INFINITY;
            let mut second_err = f32::INFINITY;

            for cand_axis in [PlaneAxis::X, PlaneAxis::Y, PlaneAxis::Z] {
                let mut used = 0usize;
                let mut sum_w = 0.0f64;
                let mut sum = 0.0f64;
                let mut sum2 = 0.0f64;

                for i in 0..n {
                    if used >= max_images {
                        break;
                    }
                    let (iw, ih) = dims[i];
                    let Some((sx, sy)) = project_world_dir_to_pixel(
                        &rots[i],
                        &cameras[i],
                        iw,
                        ih,
                        wdir,
                        cand_axis.as_str(),
                    ) else {
                        continue;
                    };
                    let mut w_i = feather_weight(iw, ih, sx, sy);
                    if w_i <= 0.0 {
                        continue;
                    }
                    if let Some(mask) = masks.get(&(i as u32)) {
                        if mask.width == iw && mask.height == ih {
                            w_i *= mask.sample_nearest(sx, sy);
                        }
                    }
                    if w_i <= 0.0 {
                        continue;
                    }

                    let mut rgb =
                        sample_bilinear_linear_rgb_with_decode(&rgba[i], sx, sy, input_decode);
                    let g = gains
                        .get(i)
                        .filter(|gg| gg.enabled)
                        .map(|gg| gg.gain_rgb)
                        .unwrap_or([1.0, 1.0, 1.0]);
                    rgb[0] *= g[0];
                    rgb[1] *= g[1];
                    rgb[2] *= g[2];
                    let l = luma_linear(rgb) as f64;
                    let ww = w_i;
                    sum_w += ww;
                    sum += l * ww;
                    sum2 += (l * l) * ww;
                    used += 1;
                }

                let err = if used < 2 || sum_w <= 1e-9 {
                    f32::INFINITY
                } else {
                    let mean = sum / sum_w;
                    let var = (sum2 / sum_w - mean * mean).max(0.0);
                    // Scale variance into a roughly comparable range.
                    (var as f32).min(10.0)
                };

                if err < best_err {
                    second_err = best_err;
                    best_err = err;
                    best_axis = cand_axis;
                } else if err < second_err {
                    second_err = err;
                }
            }

            let c = if best_err.is_finite() && second_err.is_finite() {
                ((second_err - best_err) / (second_err + 1e-6)).clamp(0.0, 1.0)
            } else {
                0.0
            };

            let idx = (gy as usize) * (w as usize) + (gx as usize);
            axis[idx] = best_axis;
            conf[idx] = c;
        }
    }

    Some(DepthHintAxisMap {
        width: w,
        height: h,
        axis,
        confidence: conf,
    })
}

/// Compute a low-res parallax stress field from localwarp meshes.
///
/// Stress is the standard deviation (in pixels) of per-image warp displacements at an output
/// location.
pub fn estimate_parallax_stress_from_localwarp(
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    out_w: u32,
    out_h: u32,
    res_scale: f32,
) -> Option<(u32, u32, Vec<f32>)> {
    let lw = localwarp?;
    if lw.is_empty() || out_w == 0 || out_h == 0 {
        return None;
    }
    let scale = res_scale.clamp(0.01, 1.0);
    let mut w = ((out_w as f32) * scale).round() as u32;
    let mut h = ((out_h as f32) * scale).round() as u32;
    w = w.clamp(8, out_w.max(8));
    h = h.clamp(8, out_h.max(8));

    let meshes: Vec<&crate::localwarp::MeshWarp> = lw.meshes().values().collect();
    if meshes.len() < 2 {
        return None;
    }

    let mut stress = vec![0.0f32; (w as usize) * (h as usize)];
    for gy in 0..h {
        for gx in 0..w {
            let x_full = ((gx as f64) + 0.5) * (out_w as f64) / (w as f64) - 0.5;
            let y_full = ((gy as f64) + 0.5) * (out_h as f64) / (h as f64) - 0.5;
            let mut dxs = Vec::with_capacity(meshes.len());
            let mut dys = Vec::with_capacity(meshes.len());
            for m in &meshes {
                let (dx, dy) = m.disp_at(x_full, y_full);
                dxs.push(dx as f32);
                dys.push(dy as f32);
            }
            let mean = |v: &[f32]| v.iter().copied().sum::<f32>() / (v.len().max(1) as f32);
            let mx = mean(&dxs);
            let my = mean(&dys);
            let mut v = 0.0f32;
            for i in 0..dxs.len() {
                let ddx = dxs[i] - mx;
                let ddy = dys[i] - my;
                v += ddx * ddx + ddy * ddy;
            }
            v /= dxs.len().max(1) as f32;
            let s = v.sqrt();
            stress[(gy as usize) * (w as usize) + (gx as usize)] = s;
        }
    }
    Some((w, h, stress))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CameraPose;
    use image::DynamicImage;

    #[test]
    fn point_in_poly_basic_square() {
        let poly = vec![[0.25f32, 0.25f32], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]];
        assert!(point_in_poly(0.5, 0.5, &poly));
        assert!(!point_in_poly(0.1, 0.1, &poly));
    }

    #[test]
    fn point_in_poly_handles_descending_and_slanted_edges() {
        // Regression: the denominator used to be clamped with
        // `(yj - yi).max(1e-12)`, which flattened every edge whose second
        // endpoint sat ABOVE the first — those edges never toggled the
        // parity, so containment depended on vertex orientation for any
        // non-axis-aligned polygon.
        let poly = vec![[0.1f32, 0.1], [0.9, 0.5], [0.5, 0.9], [0.1, 0.7]];
        assert!(point_in_poly(0.4, 0.5, &poly), "inside the quad");
        assert!(
            !point_in_poly(0.85, 0.2, &poly),
            "above the slanted top edge"
        );
        assert!(!point_in_poly(0.05, 0.05, &poly), "outside corner");
        // Same polygon, reversed vertex order: must agree.
        let mut reversed = poly.clone();
        reversed.reverse();
        assert!(point_in_poly(0.4, 0.5, &reversed));
        assert!(!point_in_poly(0.85, 0.2, &reversed));
        assert!(!point_in_poly(0.05, 0.05, &reversed));
    }

    #[test]
    fn axis_from_planes_picks_highest_priority() {
        let planes = vec![
            ParallaxPlaneV1 {
                axis: PlaneAxis::Z,
                priority: 0,
                regions: vec![ParallaxRegionPolygonV1 {
                    polygon_uv: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                }],
            },
            ParallaxPlaneV1 {
                axis: PlaneAxis::Y,
                priority: 10,
                regions: vec![ParallaxRegionPolygonV1 {
                    polygon_uv: vec![[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]],
                }],
            },
        ];
        // Center should select Y plane due to higher priority.
        let a = axis_from_planes_at(&planes, 50, 50, 100, 100).unwrap();
        assert_eq!(a, PlaneAxis::Y);
        // Corner should fall back to Z.
        let a2 = axis_from_planes_at(&planes, 2, 2, 100, 100).unwrap();
        assert_eq!(a2, PlaneAxis::Z);
    }

    #[test]
    fn depth_hint_returns_none_when_disabled_or_no_translation() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([10, 20, 30, 255]),
        ));
        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 50.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let editor = crate::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            projection: crate::types::Projection::Rectilinear,
            ..Default::default()
        };

        let s = DepthHintSettingsV1 {
            enabled: false,
            ..Default::default()
        };
        let m = estimate_depth_hint_axis_map(
            &[img.clone(), img.clone()],
            &[cam.clone(), cam.clone()],
            &editor,
            &BTreeMap::new(),
            &[ImageGain::default(), ImageGain::default()],
            &s,
            InputDecodePolicy::AssumeSRGB,
        );
        assert!(m.is_none());

        let s2 = DepthHintSettingsV1 {
            enabled: true,
            ..Default::default()
        };
        let m2 = estimate_depth_hint_axis_map(
            &[img.clone(), img],
            &[cam.clone(), cam],
            &editor,
            &BTreeMap::new(),
            &[ImageGain::default(), ImageGain::default()],
            &s2,
            InputDecodePolicy::AssumeSRGB,
        );
        assert!(m2.is_none());
    }

    #[test]
    fn parallax_stress_none_for_empty_or_single_mesh() {
        let out = estimate_parallax_stress_from_localwarp(None, 100, 50, 0.25);
        assert!(out.is_none());
        let lw = crate::localwarp::LocalWarpSet::new([crate::localwarp::MeshWarp::zero(
            0, 100, 50, 2, 2,
        )]);
        let out2 = estimate_parallax_stress_from_localwarp(Some(&lw), 100, 50, 0.25);
        assert!(out2.is_none());
    }

    #[test]
    fn parallax_settings_validate_basic_rejects_bad_mode_and_regions() {
        let s = ParallaxSettingsV1 {
            mode: "wat".to_string(),
            ..Default::default()
        };
        assert!(s.validate_basic().is_err());

        let mut s2 = ParallaxSettingsV1 {
            mode: "planes".to_string(),
            ..Default::default()
        };
        s2.planes.push(ParallaxPlaneV1 {
            axis: PlaneAxis::Z,
            priority: 0,
            regions: vec![ParallaxRegionPolygonV1 {
                polygon_uv: vec![[0.0, 0.0], [2.0, 0.0], [1.0, 1.0]],
            }],
        });
        assert!(s2.validate_basic().is_err());
    }

    #[test]
    fn parallax_settings_validate_basic_accepts_default_and_valid_depth_hints() {
        let s = ParallaxSettingsV1::default();
        s.validate_basic().unwrap();

        let mut s2 = ParallaxSettingsV1 {
            mode: "auto".to_string(),
            ..Default::default()
        };
        s2.depth_hints.enabled = true;
        s2.depth_hints.res_scale = 0.25;
        s2.depth_hints.conf_min = 0.5;
        s2.depth_hints.max_images = 4;
        s2.validate_basic().unwrap();
    }
}
