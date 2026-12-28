mod coherent;
mod handoff;

use std::collections::BTreeMap;

use image::{DynamicImage, GenericImageView as _};
use serde::{Deserialize, Serialize};

use crate::{
    photometric::clip::{reconcile_clipped, SampleGain},
    photometric::exposure::ImageGain,
    render::{
        bearing_from_pixel_for_editor_base, camera_rotation_matrix, feather_weight,
        project_world_dir_to_pixel, world_direction_for_output_with_editor_f64, MaskImage,
    },
    types::CameraPose,
    Error,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeghostMode {
    Soft,
    Hard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeghostParams {
    pub enabled: bool,
    pub ghost_res: f32,
    pub smooth_radius: u32,
    pub min_views: u8,
    /// Luminance delta at which ghost probability saturates to 1.0.
    pub threshold: f32,
    pub bias_weight: f32,
    pub mode: DeghostMode,
    pub dev_max: f32,
    pub texture_grad_min: f32,
}

impl Default for DeghostParams {
    fn default() -> Self {
        Self {
            enabled: false,
            ghost_res: 0.125,
            smooth_radius: 2,
            min_views: 2,
            threshold: 0.15,
            bias_weight: 1.0,
            mode: DeghostMode::Soft,
            dev_max: 0.35,
            texture_grad_min: 0.02,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturePassBias {
    /// Indexed like the source images in the seam solver.
    pub image_passes: Vec<u16>,
    /// A representative source in the preferred pass at each grid point.
    /// `u16::MAX` leaves the ordinary motion cost in effect.
    pub preferred_donor: Vec<u16>,
}

const CAPTURE_PASS_PENALTY: f32 = 6.0;

/// A channel from this level on (linear, just below the top code of an 8-bit
/// file) may stand for anything brighter, so the sample's hue says nothing.
const HUE_CLIP_LEVEL: f32 = 0.98;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeghostBias {
    pub out_w: u32,
    pub out_h: u32,
    pub w: u32,
    pub h: u32,
    pub ghost: Vec<f32>,           // 0..1
    pub preferred_label: Vec<u16>, // u16::MAX when <min_views
    pub dev: Vec<Vec<f32>>,        // per image, 0..dev_max
    pub params: DeghostParams,
    /// Seam ownership for foreground spanning several sources. Mask
    /// suggestions still use the independently measured motion deviation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_pass: Option<CapturePassBias>,
}

impl DeghostBias {
    fn idx(&self, x: u32, y: u32) -> usize {
        (y as usize) * (self.w as usize) + (x as usize)
    }

    pub fn validate_basic(&self, n_images: usize, out_w: u32, out_h: u32) -> bool {
        if self.out_w != out_w || self.out_h != out_h {
            return false;
        }
        if self.w == 0 || self.h == 0 {
            return false;
        }
        let len = (self.w as usize).saturating_mul(self.h as usize);
        if self.ghost.len() != len || self.preferred_label.len() != len {
            return false;
        }
        if self.dev.len() != n_images {
            return false;
        }
        if self.dev.iter().any(|d| d.len() != len) {
            return false;
        }
        self.capture_pass.as_ref().is_none_or(|pass| {
            pass.image_passes.len() == n_images
                && pass.preferred_donor.len() == len
                && pass
                    .preferred_donor
                    .iter()
                    .all(|&source| source == u16::MAX || (source as usize) < n_images)
        })
    }

    fn map_out_to_ghost(&self, out_w: u32, out_h: u32, x_out: u32, y_out: u32) -> (u32, u32) {
        let gx = if self.w <= 1 || out_w <= 1 {
            0
        } else {
            ((x_out as f64) * (self.w as f64 - 1.0) / (out_w as f64 - 1.0))
                .round()
                .clamp(0.0, (self.w - 1) as f64) as u32
        };
        let gy = if self.h <= 1 || out_h <= 1 {
            0
        } else {
            ((y_out as f64) * (self.h as f64 - 1.0) / (out_h as f64 - 1.0))
                .round()
                .clamp(0.0, (self.h - 1) as f64) as u32
        };
        (gx, gy)
    }

    pub fn bias_cost(&self, image_index: usize, x_out: u32, y_out: u32) -> f32 {
        self.bias_cost_at_size(image_index, x_out, y_out, self.out_w, self.out_h)
    }

    /// Seam solvers may work on a downscaled raster of the same panorama.
    pub(crate) fn bias_cost_at_size(
        &self,
        image_index: usize,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    ) -> f32 {
        if !self.params.enabled {
            return 0.0;
        }
        let (gx, gy) = self.map_out_to_ghost(w, h, x, y);
        let p = self.idx(gx, gy);
        if let Some(pass) = &self.capture_pass {
            if let Some((&preferred, &source)) = pass
                .preferred_donor
                .get(p)
                .filter(|&&donor| donor != u16::MAX)
                .and_then(|&donor| pass.image_passes.get(donor as usize))
                .zip(pass.image_passes.get(image_index))
            {
                return f32::from(preferred != source) * CAPTURE_PASS_PENALTY;
            }
        }
        let g = self.ghost.get(p).copied().unwrap_or(0.0);
        if g <= 0.0 {
            return 0.0;
        }
        let weight = self.params.bias_weight.max(0.0);
        if weight <= 0.0 {
            return 0.0;
        }
        match self.params.mode {
            DeghostMode::Hard => {
                let pref = self.preferred_label.get(p).copied().unwrap_or(u16::MAX);
                if pref == (image_index as u16) {
                    0.0
                } else {
                    weight * g
                }
            }
            DeghostMode::Soft => {
                let dev = self
                    .dev
                    .get(image_index)
                    .and_then(|m| m.get(p))
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(0.0, self.params.dev_max.max(1e-6));
                let norm = dev / self.params.dev_max.max(1e-6);
                weight * g * norm
            }
        }
    }

    pub fn ghost_prob_at(&self, x_out: u32, y_out: u32) -> f32 {
        let (gx, gy) = self.map_out_to_ghost(self.out_w.max(1), self.out_h.max(1), x_out, y_out);
        let p = self.idx(gx, gy);
        self.ghost.get(p).copied().unwrap_or(0.0)
    }

    pub fn preferred_label_at(&self, x_out: u32, y_out: u32) -> u16 {
        let (gx, gy) = self.map_out_to_ghost(self.out_w.max(1), self.out_h.max(1), x_out, y_out);
        let p = self.idx(gx, gy);
        if let Some(&donor) = self
            .capture_pass
            .as_ref()
            .and_then(|pass| pass.preferred_donor.get(p))
            .filter(|&&donor| donor != u16::MAX)
        {
            return donor;
        }
        self.preferred_label.get(p).copied().unwrap_or(u16::MAX)
    }

    /// Transfer the capture under the same rays, keeping the output-view
    /// costs wherever the angular analysis has no sample. Labels and their
    /// deviation map use nearest-neighbor together so costs never cross an
    /// ownership boundary merely because the output is a different view.
    fn apply_angular_motion(
        &mut self,
        angular: &Self,
        source: &crate::panorama::EditorState,
        output: &crate::panorama::EditorState,
    ) {
        let selection = angular.capture_pass.as_ref();
        if let Some(selection) = selection {
            self.capture_pass.get_or_insert_with(|| CapturePassBias {
                image_passes: selection.image_passes.clone(),
                preferred_donor: vec![u16::MAX; self.ghost.len()],
            });
        }
        let rot = |e: &crate::panorama::EditorState| {
            crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
                e.global_yaw_deg,
                e.global_pitch_deg,
                e.global_roll_deg,
            )
        };
        let source_rot = rot(source);
        let output_inv = rot(output).transpose();
        let (sx, sy) = source.crop_offset();
        let stride = self.w as usize;
        let step = |extent: u32, samples: u32| {
            f64::from(extent.saturating_sub(1)) / f64::from(samples.saturating_sub(1).max(1))
        };
        let dx = step(self.out_w, self.w);
        let dy = step(self.out_h, self.h);
        let gx = 1.0 / step(angular.out_w, angular.w).max(1.0);
        let gy = 1.0 / step(angular.out_h, angular.h).max(1.0);
        for i in 0..self.ghost.len() {
            let ray = world_direction_for_output_with_editor_f64(
                output,
                &output_inv,
                (i % stride) as f64 * dx,
                (i / stride) as f64 * dy,
            );
            let Some((x, y)) = bearing_from_pixel_for_editor_base(source, source_rot * ray) else {
                continue;
            };
            let cx = ((x - f64::from(sx)) * gx).round();
            let cy = ((y - f64::from(sy)) * gy).round();
            if !(0.0..f64::from(angular.w)).contains(&cx)
                || !(0.0..f64::from(angular.h)).contains(&cy)
            {
                continue;
            }
            let j = angular.idx(cx as u32, cy as u32);
            if let Some(target) = self.capture_pass.as_mut() {
                target.preferred_donor[i] =
                    selection.map_or(u16::MAX, |pass| pass.preferred_donor[j]);
            }
            self.ghost[i] = angular.ghost[j];
            self.preferred_label[i] = angular.preferred_label[j];
            for (value, grid) in self.dev.iter_mut().zip(&angular.dev) {
                value[i] = grid[j];
            }
        }
    }
}

fn luma(rgb: [f32; 3]) -> f32 {
    // Rec.709
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn mask_value_or_1(
    masks: &BTreeMap<u32, MaskImage>,
    idx: usize,
    img_w: u32,
    img_h: u32,
    x: f64,
    y: f64,
) -> Result<f64, Error> {
    if let Some(mask) = masks.get(&(idx as u32)) {
        if mask.width != img_w || mask.height != img_h {
            return Err(Error::InvalidControlPoints {
                message: format!(
                    "mask for image {idx} has wrong dimensions: {}x{} expected {img_w}x{img_h}",
                    mask.width, mask.height
                ),
            });
        }
        Ok(mask.sample_nearest(x, y))
    } else {
        Ok(1.0)
    }
}

fn sobel_grad_mag(img: &[f32], w: u32, h: u32) -> Vec<f32> {
    if w == 0 || h == 0 || img.len() != (w as usize) * (h as usize) {
        return Vec::new();
    }
    let mut out = vec![0.0f32; img.len()];
    let w_us = w as usize;
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let get = |xx: i32, yy: i32| -> f32 {
                let cx = xx.clamp(0, w as i32 - 1) as usize;
                let cy = yy.clamp(0, h as i32 - 1) as usize;
                img[cy * w_us + cx]
            };
            let gx = -get(x - 1, y - 1) + get(x + 1, y - 1) - 2.0 * get(x - 1, y)
                + 2.0 * get(x + 1, y)
                - get(x - 1, y + 1)
                + get(x + 1, y + 1);
            let gy = -get(x - 1, y - 1) - 2.0 * get(x, y - 1) - get(x + 1, y - 1)
                + get(x - 1, y + 1)
                + 2.0 * get(x, y + 1)
                + get(x + 1, y + 1);
            out[(y as usize) * w_us + (x as usize)] = (gx * gx + gy * gy).sqrt();
        }
    }
    out
}

fn box_blur_1ch(img: &mut [f32], w: u32, h: u32, radius: u32) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let len = (w as usize) * (h as usize);
    if img.len() != len {
        return;
    }
    let mut tmp = img.to_vec();
    let r = radius as i32;

    // Horizontal
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let mut sum = 0.0f64;
            let mut n = 0.0f64;
            for dx in -r..=r {
                let xx = (x + dx).clamp(0, w as i32 - 1) as usize;
                let p = (y as usize) * (w as usize) + xx;
                sum += tmp[p] as f64;
                n += 1.0;
            }
            img[(y as usize) * (w as usize) + (x as usize)] = (sum / n) as f32;
        }
    }

    // Vertical
    tmp.copy_from_slice(img);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let mut sum = 0.0f64;
            let mut n = 0.0f64;
            for dy in -r..=r {
                let yy = (y + dy).clamp(0, h as i32 - 1) as usize;
                let p = yy * (w as usize) + (x as usize);
                sum += tmp[p] as f64;
                n += 1.0;
            }
            img[(y as usize) * (w as usize) + (x as usize)] = (sum / n) as f32;
        }
    }
}

/// Per-image luminance/visibility gather output at the ghost-grid resolution.
///
/// This is the seam between the projection-heavy gather stage
/// ([`gather_deghost_lumas`], CPU reference `deghost/mod.rs:351-405`) and the
/// pure per-pixel consensus stages ([`finish_deghost_bias`],
/// `deghost/mod.rs:407-462`). The GPU port of the consensus stages
/// (`aurastitch-gpu/src/render_kernels/deghost_bias.rs`) consumes exactly this
/// boundary: the gather stays on the CPU (f64 projection surface), the
/// post-gather selection/gating/blurring can run on the GPU.
#[derive(Debug, Clone)]
pub struct DeghostGatherMaps {
    pub out_w: u32,
    pub out_h: u32,
    /// Ghost grid width (pano space).
    pub gw: u32,
    /// Ghost grid height (pano space).
    pub gh: u32,
    /// Per-image linear luminance maps, `n` planes of `gw*gh`.
    pub lumas: Vec<Vec<f32>>,
    /// Per-image visibility flags, `n` planes of `gw*gh` (0 or 1).
    pub vis: Vec<Vec<u8>>,
    /// Per-image linear RGB maps for the automatic motion analysis; empty
    /// where only luminance is compared.
    pub rgb: Vec<Vec<[f32; 3]>>,
}

/// Compute a pano-space ghost probability map and a seam bias that can be used by seam selection.
///
/// This is CPU-first and deterministic; it is intended to be "good enough" for regression safety.
#[allow(clippy::too_many_arguments)]
pub fn compute_deghost_bias(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    params: &DeghostParams,
    viewpoint_plane_axis: &str,
) -> Result<Option<DeghostBias>, Error> {
    let Some(maps) = gather_deghost_lumas(
        images,
        cameras,
        editor,
        masks,
        gains,
        localwarp,
        params,
        viewpoint_plane_axis,
    )?
    else {
        return Ok(None);
    };
    Ok(Some(finish_deghost_bias(&maps, params)))
}

/// Stage 1 of [`compute_deghost_bias`]: project every ghost-grid pixel into
/// every source image and gather gains-compensated linear luminance plus a
/// visibility flag (CPU reference `deghost/mod.rs:318-405`).
///
/// Returns `Ok(None)` when deghosting is disabled or there are no images —
/// the same contract as [`compute_deghost_bias`]. Deterministic; f64
/// projection math (this stage is deliberately CPU-only, see the
/// `DeghostGatherMaps` docs).
#[allow(clippy::too_many_arguments)]
pub fn gather_deghost_lumas(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    params: &DeghostParams,
    viewpoint_plane_axis: &str,
) -> Result<Option<DeghostGatherMaps>, Error> {
    gather_deghost_lumas_with_decode(
        images,
        cameras,
        editor,
        masks,
        gains,
        localwarp,
        params,
        viewpoint_plane_axis,
        crate::color::InputDecodePolicy::AssumeSRGB,
    )
}

/// Gather using the same integer-input transfer policy as the renderer.
/// Floating inputs are always scene-linear, regardless of this policy.
#[allow(clippy::too_many_arguments)]
pub fn gather_deghost_lumas_with_decode(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    params: &DeghostParams,
    viewpoint_plane_axis: &str,
    input_decode: crate::color::InputDecodePolicy,
) -> Result<Option<DeghostGatherMaps>, Error> {
    gather_lumas(
        images,
        cameras,
        editor,
        masks,
        gains,
        localwarp,
        params,
        viewpoint_plane_axis,
        input_decode,
        false,
        false,
    )
}

/// Find coherent motion regions and bias the seam toward a covering source.
#[allow(clippy::too_many_arguments)]
pub fn compute_coherent_deghost_bias(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    params: &DeghostParams,
    viewpoint_plane_axis: &str,
    input_decode: crate::color::InputDecodePolicy,
    capture_passes: Option<&[u16]>,
) -> Result<Option<DeghostBias>, Error> {
    if images.len().min(cameras.len()) < 3 {
        return Ok(None);
    }
    let rotation_only = localwarp.is_none_or(|mesh| mesh.is_empty())
        && cameras
            .iter()
            .all(|cam| cam.translation.is_none_or(|t| t == [0.0; 3]));
    let image_sizes: Vec<_> = images.iter().map(|image| image.dimensions()).collect();
    // A rotation-only output samples the sources at one uniform scale, so an
    // analysis made in the output view itself can keep a fixed cell size in
    // source pixels. An analysis view of its own is independent of the output
    // size already; there the output view only serves the rays that view does
    // not cover, and keeps its historical grid.
    let native_width = rotation_only
        .then(|| crate::panorama::compute_optimal_output(cameras, &image_sizes))
        .flatten()
        .map(|frame| frame.base_width);
    let transported = rotation_only
        && (uses_upright_cylinder_motion(editor)
            || (capture_passes.is_some() && editor.projection == crate::Projection::Rectilinear));
    let solve = |view: &crate::panorama::EditorState,
                 native_width: Option<u32>,
                 recover_uncovered|
     -> Result<_, Error> {
        let params = coherent_grid_params(view, params, native_width);
        let maps = gather_lumas(
            images,
            cameras,
            view,
            masks,
            gains,
            localwarp,
            &params,
            viewpoint_plane_axis,
            input_decode,
            true,
            // Sweep selection has its own evidence and takes precedence.
            capture_passes.is_none(),
        )?;
        Ok(maps.as_ref().and_then(|maps| {
            coherent::coherent_bias(maps, &params, capture_passes, recover_uncovered)
        }))
    };
    // The angular-grid anchor of a rectilinear capture-pass render (below)
    // is independent of the output-view solve, so both run concurrently
    // (2026-12-09). Its result and its error only count when the output
    // view found a bias, as in the sequential order.
    let angular_source = (transported && editor.projection == crate::Projection::Rectilinear)
        .then(|| crate::panorama::spherical_analysis_editor(cameras, &image_sizes))
        .flatten();
    let (bias, angular_anchor) = rayon::join(
        || solve(editor, native_width.filter(|_| !transported), true),
        || {
            angular_source
                .as_ref()
                .map(|source| solve(source, None, false))
        },
    );
    let mut bias = bias?;
    if rotation_only && uses_upright_cylinder_motion(editor) {
        if let Some(source) = upright_cylinder_motion_view(cameras, &image_sizes) {
            if let Some(anchor) = solve(&source, None, true)? {
                let mut output = bias.unwrap_or_else(|| {
                    let (out_w, out_h) = editor.output_size();
                    let params = DeghostParams {
                        mode: anchor.params.mode,
                        bias_weight: anchor.params.bias_weight,
                        ..coherent_grid_params(editor, params, None)
                    };
                    let (w, h) = deghost_grid_size(out_w, out_h, &params);
                    let len = (w as usize) * (h as usize);
                    DeghostBias {
                        out_w,
                        out_h,
                        w,
                        h,
                        ghost: vec![0.0; len],
                        preferred_label: vec![u16::MAX; len],
                        dev: vec![vec![0.0; len]; anchor.dev.len()],
                        params,
                        capture_pass: None,
                    }
                });
                output.apply_angular_motion(&anchor, &source, editor);
                let active = output.ghost.iter().any(|&g| g > 0.0)
                    || output
                        .capture_pass
                        .as_ref()
                        .is_some_and(|pass| pass.preferred_donor.iter().any(|&id| id != u16::MAX));
                return Ok(active.then_some(output));
            }
        }
    }
    // Perspective stretches the edges and reweights the vote between
    // differently aimed passes. For rotation-only projects, choose the
    // foreground on a uniform angular grid and transport the decision.
    if let (Some(bias), Some(source), Some(anchor)) =
        (bias.as_mut(), angular_source.as_ref(), angular_anchor)
    {
        if let Some(anchor) = anchor?.filter(|a| a.capture_pass.is_some()) {
            bias.apply_angular_motion(&anchor, source, editor);
        }
    }
    Ok(bias)
}

/// A cylinder tilted away from the solved world basis changes the relative
/// area of nearby rays. Keep automatic foreground selection on the upright
/// cylinder when that is the capture's automatic projection.
pub fn uses_upright_cylinder_motion(editor: &crate::panorama::EditorState) -> bool {
    editor.projection == crate::Projection::Cylindrical
        && (editor.global_pitch_deg.abs() > 1e-6 || editor.global_roll_deg.abs() > 1e-6)
}

fn upright_cylinder_motion_view(
    cameras: &[CameraPose],
    image_sizes: &[(u32, u32)],
) -> Option<crate::panorama::EditorState> {
    let frame = crate::panorama::compute_optimal_output(cameras, image_sizes)?;
    if frame.suggested_projection != crate::Projection::Cylindrical {
        return None;
    }
    let mut source = crate::panorama::EditorState::default();
    frame.apply_to(&mut source);
    // Keep smoothing and component margins at a stable angular scale
    // between preview and export. At native pixel density the vote can
    // connect ordinary texture misregistration across many source frames.
    let width = (frame.base_width / 4).max(64);
    let height = ((f64::from(frame.base_height) * f64::from(width) / f64::from(frame.base_width))
        .round() as u32)
        .max(2);
    source.crop_rect = Some(crate::panorama::scale_crop_rect(
        frame.crop,
        frame.base_width,
        frame.base_height,
        width,
        height,
    )?);
    source.output_width = width;
    source.output_height = height;
    Some(source)
}

/// Side of one automatic motion-analysis cell at the default analysis
/// resolution, in pixels of the native output canvas. Seeding, smoothing and
/// component margins are counted in cells, so a cell of fixed size in source
/// pixels keeps them at one angular size in a reduced export and a native one.
const MOTION_CELL_NATIVE_PX: f32 = 32.0;

/// `native_width` is the base canvas width the sources resolve to; it is
/// omitted for analysis views whose size does not follow the output.
fn coherent_grid_params(
    view: &crate::panorama::EditorState,
    params: &DeghostParams,
    native_width: Option<u32>,
) -> DeghostParams {
    let (w, h) = view.output_size();
    let capped = params.ghost_res.min(760.0 / w.max(h).max(1) as f32);
    // A native export must not analyze at a finer angular scale than the
    // reduced one beside it: that connects ordinary texture misregistration
    // across many source frames and splits one moving subject into fragments.
    // The cell is the one the reduced export has for this resolution, so a
    // finer or coarser `ghost_res` keeps its meaning at native scale.
    // Cell sizes are compared in whole output pixels, so a canvas at exactly
    // the reference scale keeps its historical grid bit for bit.
    let per_resolution = if params.ghost_res > 0.0 {
        DeghostParams::default().ghost_res / params.ghost_res
    } else {
        1.0
    };
    let stable = native_width.map(|native| {
        (MOTION_CELL_NATIVE_PX * per_resolution * view.output_width as f32 / native.max(1) as f32)
            .round() as u32
    });
    let ghost_res = match stable {
        Some(stable) if stable as f32 > 1.0 / capped => 1.0 / stable.max(1) as f32,
        _ => capped,
    };
    DeghostParams {
        ghost_res,
        ..params.clone()
    }
}

fn deghost_grid_size(out_w: u32, out_h: u32, params: &DeghostParams) -> (u32, u32) {
    let scale = params.ghost_res.clamp(0.01, 1.0);
    let grid = |extent| ((extent as f32) * scale).round().max(1.0) as u32;
    (grid(out_w), grid(out_h))
}

#[allow(clippy::too_many_arguments)]
fn gather_lumas(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    params: &DeghostParams,
    viewpoint_plane_axis: &str,
    input_decode: crate::color::InputDecodePolicy,
    weight_coverage: bool,
    keep_rgb: bool,
) -> Result<Option<DeghostGatherMaps>, Error> {
    if !params.enabled {
        return Ok(None);
    }
    let n = images.len().min(cameras.len());
    if n == 0 {
        return Ok(None);
    }
    let (out_w, out_h) = editor.output_size();
    let (gw, gh) = deghost_grid_size(out_w, out_h, params);

    // Borrow native-precision sources: converting HDR to u8 clamps all
    // highlights to the same value and destroys the motion evidence.
    let sources: Vec<_> = images
        .iter()
        .take(n)
        .map(crate::sample::SampleImage::from_dynamic)
        .collect();
    let dims: Vec<(u32, u32)> = sources.iter().map(|img| img.dimensions()).collect();
    let rots: Vec<nalgebra::Matrix3<f64>> =
        cameras.iter().take(n).map(camera_rotation_matrix).collect();

    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();

    let has_localwarp = localwarp.is_some_and(|lw| !lw.is_empty());

    let len = (gw as usize) * (gh as usize);
    let mut lumas: Vec<Vec<f32>> = (0..n).map(|_| vec![0.0f32; len]).collect();
    let mut vis: Vec<Vec<u8>> = (0..n).map(|_| vec![0u8; len]).collect();
    let mut colors: Vec<Vec<[f32; 3]>> = if keep_rgb {
        vec![vec![[0.0; 3]; len]; n]
    } else {
        Vec::new()
    };

    // 2026-12-09: grid rows are gathered in parallel (each row's samples
    // are independent) and copied into place; the first error in row
    // order wins, as in the sequential scan.
    use rayon::prelude::*;
    let row_len = gw as usize;
    type GatherRow = Result<(Vec<f32>, Vec<u8>, Vec<[f32; 3]>), Error>;
    let gather_row = |y: u32| -> GatherRow {
        let mut row_lumas = vec![0.0f32; n * row_len];
        let mut row_vis = vec![0u8; n * row_len];
        let mut row_rgb = vec![[0.0f32; 3]; colors.len() * row_len];
        let mut seen = Vec::with_capacity(n);
        let mut seen_lumas = Vec::with_capacity(n);
        let mut seen_levels = Vec::with_capacity(n);
        for x in 0..gw {
            let ox = if gw <= 1 || out_w <= 1 {
                0.0
            } else {
                (x as f64) * (out_w as f64 - 1.0) / (gw as f64 - 1.0)
            };
            let oy = if gh <= 1 || out_h <= 1 {
                0.0
            } else {
                (y as f64) * (out_h as f64 - 1.0) / (gh as f64 - 1.0)
            };
            let p = x as usize;
            seen.clear();
            seen_lumas.clear();
            seen_levels.clear();

            for i in 0..n {
                let (dx, dy) = if has_localwarp {
                    localwarp
                        .and_then(|lw| lw.get(i as u32))
                        .map(|m| m.disp_at(ox, oy))
                        .unwrap_or((0.0, 0.0))
                } else {
                    (0.0, 0.0)
                };

                let wdir =
                    world_direction_for_output_with_editor_f64(editor, &rot_inv, ox + dx, oy + dy);
                let (img_w, img_h) = dims[i];
                let Some((sx, sy)) = project_world_dir_to_pixel(
                    &rots[i],
                    &cameras[i],
                    img_w,
                    img_h,
                    wdir,
                    viewpoint_plane_axis,
                ) else {
                    continue;
                };
                let vis_w = feather_weight(img_w, img_h, sx, sy);
                if vis_w <= 0.0 {
                    continue;
                }
                let mv = mask_value_or_1(masks, i, img_w, img_h, sx, sy)?;
                if mv <= 1e-6 {
                    continue;
                }
                let (mut rgb, alpha) = sources[i].sample_bilinear_linear_rgba(sx, sy, input_decode);
                if !crate::sample::alpha_is_coverage(alpha) || !rgb.iter().all(|v| v.is_finite()) {
                    continue;
                }
                let clips = sources[i].clips_at_white();
                let level = if clips {
                    rgb[0].min(rgb[1]).min(rgb[2])
                } else {
                    0.0
                };
                let hue_known = !clips || rgb.iter().all(|&v| v < HUE_CLIP_LEVEL);
                let gain = SampleGain::new(gains, i, false).gain;
                for (v, g) in rgb.iter_mut().zip(gain) {
                    *v *= g;
                }
                seen.push(i);
                seen_lumas.push(luma(rgb));
                seen_levels.push(level);
                if let Some(color) = row_rgb.get_mut(i * row_len + p) {
                    *color = if hue_known { rgb } else { [f32::NAN; 3] };
                }
                row_vis[i * row_len + p] = if weight_coverage {
                    // Favor a region donor that sees it well inside its frame.
                    let edge_distance = sx
                        .min(f64::from(img_w - 1) - sx)
                        .min(sy.min(f64::from(img_h - 1) - sy));
                    let radius = f64::from(img_w.min(img_h)) * 0.5;
                    (254.0 * (edge_distance / radius).clamp(0.0, 1.0)).round() as u8 + 1
                } else {
                    1
                };
            }
            reconcile_clipped(&mut seen_lumas, &seen_levels);
            for (&i, &luma) in seen.iter().zip(&seen_lumas) {
                row_lumas[i * row_len + p] = luma;
            }
        }
        Ok((row_lumas, row_vis, row_rgb))
    };
    let rows: Vec<GatherRow> = (0..gh).into_par_iter().map(gather_row).collect();
    for (y, row) in rows.into_iter().enumerate() {
        let (row_lumas, row_vis, row_rgb) = row?;
        let at = y * row_len..(y + 1) * row_len;
        for i in 0..n {
            lumas[i][at.clone()].copy_from_slice(&row_lumas[i * row_len..(i + 1) * row_len]);
            vis[i][at.clone()].copy_from_slice(&row_vis[i * row_len..(i + 1) * row_len]);
        }
        for (i, color) in colors.iter_mut().enumerate() {
            color[at.clone()].copy_from_slice(&row_rgb[i * row_len..(i + 1) * row_len]);
        }
    }

    Ok(Some(DeghostGatherMaps {
        out_w,
        out_h,
        gw,
        gh,
        lumas,
        vis,
        rgb: colors,
    }))
}

/// Stages 2-4 of [`compute_deghost_bias`] over gathered luminance maps: the
/// per-pixel median + deviation consensus (CPU reference
/// `deghost/mod.rs:407-438`), the Sobel texture gate on the median signal
/// (`:440-452`), and the threshold-normalized, box-blurred ghost probability
/// (`:454-462`).
///
/// Pure per-pixel math over the gather maps — deterministic, and the stage the
/// GPU port (`aurastitch-gpu/src/render_kernels/deghost_bias.rs`) mirrors
/// op-for-op. Selection semantics (all must be preserved by any port):
/// - candidate values are collected in image-index order;
/// - the median is the **upper median** `sorted[len/2]` of a `total_cmp` sort;
/// - `preferred_label` is the smallest-|deviation| image, **ties to the lowest
///   image index** (stable sort of `(index, |v-med|)` pairs, first element);
/// - deviations are clamped to `[0, dev_max.max(1e-6)]`;
/// - `ghost_raw` is the k-th smallest deviation with `k = min(3n/4, n-1)`;
/// - pixels with fewer than `min_views` visible images keep all-zero maps and
///   the `u16::MAX` preferred label (`min_views == 0` still requires one
///   visible view: a zero-visibility pixel has no consensus to form, so it
///   keeps the skip state instead of indexing an empty sort).
pub fn finish_deghost_bias(maps: &DeghostGatherMaps, params: &DeghostParams) -> DeghostBias {
    let DeghostGatherMaps {
        out_w,
        out_h,
        gw,
        gh,
        lumas,
        vis,
        rgb: _,
    } = maps;
    let (gw, gh) = (*gw, *gh);
    let len = (gw as usize) * (gh as usize);
    let n = lumas.len();

    let mut ghost_raw = vec![0.0f32; len];
    let mut preferred = vec![u16::MAX; len];
    let mut median = vec![0.0f32; len];
    let mut dev_maps: Vec<Vec<f32>> = (0..n).map(|_| vec![0.0f32; len]).collect();

    for p in 0..len {
        let mut values: Vec<(usize, f32)> = Vec::with_capacity(n);
        for i in 0..n {
            if vis[i][p] != 0 {
                values.push((i, lumas[i][p]));
            }
        }
        // A pixel with no visible view has no consensus at all: `min_views`
        // of 0 must not let that fall through to the empty-sort index below.
        // Such pixels keep the documented skip state (all-zero maps +
        // `u16::MAX` preferred label) instead of panicking; the GPU port
        // rejects this shape with Err at the same boundary.
        if values.len() < (params.min_views as usize).max(1) {
            continue;
        }
        let mut sorted = values.iter().map(|(_, v)| *v).collect::<Vec<f32>>();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let med = sorted[sorted.len() / 2];
        median[p] = med;

        let mut devs: Vec<(usize, f32)> =
            values.iter().map(|(i, v)| (*i, (*v - med).abs())).collect();
        devs.sort_by(|a, b| a.1.total_cmp(&b.1));
        preferred[p] = devs[0].0 as u16;
        for (i, d) in &devs {
            dev_maps[*i][p] = (*d).clamp(0.0, params.dev_max.max(1e-6));
        }
        let mut dev_only = devs.iter().map(|(_, d)| *d).collect::<Vec<f32>>();
        dev_only.sort_by(|a, b| a.total_cmp(b));
        let k = ((dev_only.len() * 3) / 4).min(dev_only.len().saturating_sub(1));
        ghost_raw[p] = dev_only[k];
    }

    // Texture gating on the consensus (median) signal.
    let grad = sobel_grad_mag(&median, gw, gh);
    for p in 0..len {
        if preferred[p] == u16::MAX {
            continue;
        }
        if grad.get(p).copied().unwrap_or(0.0) < params.texture_grad_min.max(0.0) {
            ghost_raw[p] = 0.0;
            for dev in &mut dev_maps {
                dev[p] = 0.0;
            }
        }
    }

    let mut ghost = vec![0.0f32; len];
    let thr = params.threshold.max(1e-6);
    for p in 0..len {
        ghost[p] = (ghost_raw[p] / thr).clamp(0.0, 1.0);
    }
    box_blur_1ch(&mut ghost, gw, gh, params.smooth_radius);
    for g in &mut ghost {
        *g = (*g).clamp(0.0, 1.0);
    }

    DeghostBias {
        out_w: *out_w,
        out_h: *out_h,
        w: gw,
        h: gh,
        ghost,
        preferred_label: preferred,
        dev: dev_maps,
        params: params.clone(),
        capture_pass: None,
    }
}

/// Generate conservative per-image *exclude* mask suggestions from a computed deghost bias.
///
/// The output masks are in **image space** (same dimensions as the input images) and are meant to be
/// presented to the user for optional adoption (not applied automatically).
#[allow(clippy::too_many_arguments)]
pub fn suggest_exclude_masks_from_bias(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    bias: &DeghostBias,
    ghost_threshold: f32,
    dev_threshold_ratio: f32,
) -> Result<BTreeMap<u32, MaskImage>, Error> {
    let n = images.len().min(cameras.len());
    if n == 0 {
        return Ok(BTreeMap::new());
    }
    let ghost_threshold = ghost_threshold.clamp(0.0, 1.0);
    let dev_thr = (bias.params.dev_max.max(1e-6) * dev_threshold_ratio.clamp(0.0, 1.0)).max(1e-6);

    // Note: suggestions only need image dimensions, not pixel data.
    // Avoid materializing full RGBA images (which can be very expensive for high-res/HDR inputs).
    let dims: Vec<(u32, u32)> = images.iter().take(n).map(|img| img.dimensions()).collect();
    let rots: Vec<nalgebra::Matrix3<f64>> =
        cameras.iter().take(n).map(camera_rotation_matrix).collect();
    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();
    let has_localwarp = localwarp.is_some_and(|lw| !lw.is_empty());

    let mut out: BTreeMap<u32, MaskImage> = BTreeMap::new();
    for (i, (w, h)) in dims.iter().enumerate() {
        out.insert(i as u32, MaskImage::new_empty(*w, *h));
    }

    let gw = bias.w.max(1);
    let gh = bias.h.max(1);
    for gy in 0..gh {
        for gx in 0..gw {
            let p = (gy as usize) * (gw as usize) + (gx as usize);
            let g = bias.ghost.get(p).copied().unwrap_or(0.0);
            if g < ghost_threshold {
                continue;
            }
            let pref = bias.preferred_label.get(p).copied().unwrap_or(u16::MAX);
            if pref == u16::MAX {
                continue;
            }

            let ox = if gw <= 1 || bias.out_w <= 1 {
                0.0
            } else {
                (gx as f64) * (bias.out_w as f64 - 1.0) / (gw as f64 - 1.0)
            };
            let oy = if gh <= 1 || bias.out_h <= 1 {
                0.0
            } else {
                (gy as f64) * (bias.out_h as f64 - 1.0) / (gh as f64 - 1.0)
            };

            for i in 0..n {
                if (i as u16) == pref {
                    continue;
                }
                let dev = bias
                    .dev
                    .get(i)
                    .and_then(|d| d.get(p))
                    .copied()
                    .unwrap_or(0.0);
                if dev < dev_thr {
                    continue;
                }
                let (dx, dy) = if has_localwarp {
                    localwarp
                        .and_then(|lw| lw.get(i as u32))
                        .map(|m| m.disp_at(ox, oy))
                        .unwrap_or((0.0, 0.0))
                } else {
                    (0.0, 0.0)
                };
                let wdir =
                    world_direction_for_output_with_editor_f64(editor, &rot_inv, ox + dx, oy + dy);
                let (img_w, img_h) = dims[i];
                let Some((sx, sy)) =
                    project_world_dir_to_pixel(&rots[i], &cameras[i], img_w, img_h, wdir, "z")
                else {
                    continue;
                };
                let xi = sx.round().clamp(0.0, (img_w - 1) as f64) as u32;
                let yi = sy.round().clamp(0.0, (img_h - 1) as f64) as u32;
                if let Some(mask) = out.get_mut(&(i as u32)) {
                    mask.draw_brush(xi, yi, 2, 0, 255, 1.0);
                }
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angular_capture_pass_costs_follow_rays_into_perspective() {
        use crate::panorama::{CropRect, EditorState};
        let source = EditorState {
            output_width: 201,
            output_height: 101,
            crop_rect: Some(CropRect {
                x: 90,
                y: 40,
                width: 21,
                height: 21,
            }),
            ..EditorState::default()
        };
        let output = EditorState {
            output_width: 81,
            output_height: 81,
            projection: crate::Projection::Rectilinear,
            ..EditorState::default()
        };
        let motion = |out_w, out_h, donor, ghost| DeghostBias {
            out_w,
            out_h,
            w: 3,
            h: 3,
            ghost: vec![ghost; 9],
            preferred_label: vec![donor; 9],
            dev: vec![vec![ghost; 9]; 2],
            params: DeghostParams::default(),
            capture_pass: Some(CapturePassBias {
                image_passes: vec![0, 1],
                preferred_donor: vec![donor; 9],
            }),
        };
        let angular = motion(21, 21, 1, 0.5);
        let mut perspective = motion(81, 81, 0, 0.25);
        perspective.apply_angular_motion(&angular, &source, &output);
        assert_eq!(perspective.preferred_label_at(40, 40), 1);
        assert_eq!(perspective.ghost_prob_at(40, 40), 0.5);
        assert_eq!(perspective.dev[0][4], 0.5);
        assert_eq!(perspective.preferred_label_at(0, 0), 0);
        assert_eq!(perspective.ghost_prob_at(0, 0), 0.25);
        assert!(perspective.validate_basic(2, 81, 81));

        // Ordinary motion has no capture-pass association. A view change
        // still carries the ghost strength and source selection together.
        let mut ordinary = angular;
        ordinary.capture_pass = None;
        perspective.apply_angular_motion(&ordinary, &source, &output);
        assert_eq!(
            perspective.capture_pass.as_ref().unwrap().preferred_donor[4],
            u16::MAX
        );
        assert_eq!(perspective.preferred_label_at(40, 40), 1);
        assert_eq!(perspective.ghost_prob_at(40, 40), 0.5);
        assert_eq!(perspective.preferred_label_at(0, 0), 0);
    }

    fn cam_identity(focal: f64) -> crate::types::CameraPose {
        crate::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    fn cam_yaw_deg(yaw_deg: f64, focal: f64) -> CameraPose {
        let (s, c) = yaw_deg.to_radians().sin_cos();
        CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    /// A single-row cylindrical sweep of a static scene in which only source 3
    /// photographed a dark disc. Every source also carries a radiometric ripple
    /// of its own, standing in for the local differences that remain between
    /// real photographs after alignment. Sources resolve to about 14 pixels
    /// per degree, so the analysis margins keep the angular size they have on
    /// real captures.
    fn ripple_sweep() -> &'static (Vec<DynamicImage>, Vec<CameraPose>) {
        static SCENE: std::sync::OnceLock<(Vec<DynamicImage>, Vec<CameraPose>)> =
            std::sync::OnceLock::new();
        SCENE.get_or_init(|| {
            let (w, h, focal, count, step_deg) = (800u32, 800u32, 800.0f64, 7usize, 15.0f64);
            let cameras: Vec<_> = (0..count)
                .map(|i| cam_yaw_deg((i as f64 - (count - 1) as f64 / 2.0) * step_deg, focal))
                .collect();
            let center = f64::from(w - 1) * 0.5;
            let images = cameras
                .iter()
                .enumerate()
                .map(|(i, camera)| {
                    let rotation = camera_rotation_matrix(camera);
                    let image = image::Rgba32FImage::from_fn(w, h, |x, y| {
                        let (px, py) = (f64::from(x) - center, f64::from(y) - center);
                        let view = nalgebra::Vector3::new(px / focal, -py / focal, 1.0);
                        let dir = (rotation * view).normalize();
                        let disc = i == 3 && (px * px + py * py).sqrt() < 100.0;
                        let level = if disc {
                            0.02
                        } else {
                            0.45 + 0.25 * dir.x + 0.10 * dir.y
                        };
                        let ripple = 1.0
                            + 0.3
                                * (f64::from(x) * std::f64::consts::TAU / 150.0 + i as f64 * 1.9)
                                    .sin();
                        let gain = (level * ripple) as f32;
                        image::Rgba([gain * 1.05, gain, gain * 0.9, 1.0])
                    });
                    DynamicImage::ImageRgba32F(image)
                })
                .collect();
            (images, cameras)
        })
    }

    /// The `align` frame of the ripple sweep and its native editor.
    fn sweep_frames() -> (crate::panorama::OptimalOutput, crate::panorama::EditorState) {
        let (images, cameras) = ripple_sweep();
        let sizes = vec![images[0].dimensions(); images.len()];
        let frame = crate::panorama::compute_optimal_output(cameras, &sizes).unwrap();
        let native = reduced_frame_editor(&frame, 1);
        (frame, native)
    }

    fn reduced_frame_editor(
        frame: &crate::panorama::OptimalOutput,
        divisor: u32,
    ) -> crate::panorama::EditorState {
        use crate::panorama::EditorState;
        let width = (frame.base_width / divisor).max(64);
        let height = ((f64::from(frame.base_height) * f64::from(width)
            / f64::from(frame.base_width))
        .round() as u32)
            .max(2);
        let mut editor = EditorState::default();
        frame.apply_to(&mut editor);
        editor.crop_rect = crate::panorama::scale_crop_rect(
            frame.crop,
            frame.base_width,
            frame.base_height,
            width,
            height,
        );
        editor.output_width = width;
        editor.output_height = height;
        editor
    }

    fn automatic_motion(editor: &crate::panorama::EditorState) -> Option<DeghostBias> {
        let (images, cameras) = ripple_sweep();
        compute_coherent_deghost_bias(
            images,
            cameras,
            editor,
            &BTreeMap::new(),
            &vec![ImageGain::default(); images.len()],
            None,
            &DeghostParams {
                enabled: true,
                ..DeghostParams::default()
            },
            "z",
            crate::color::InputDecodePolicy::AssumeSRGB,
            None,
        )
        .unwrap()
    }

    /// The cell of `view`'s analysis grid that sees the same ray as each cell
    /// of the `from` view's `grid`; `None` where the ray leaves the view.
    fn same_ray_cells(
        from: &crate::panorama::EditorState,
        grid: (u32, u32),
        view: &crate::panorama::EditorState,
        view_grid: (u32, u32),
    ) -> Vec<Option<(usize, usize)>> {
        let rotation = |editor: &crate::panorama::EditorState| {
            crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
                editor.global_yaw_deg,
                editor.global_pitch_deg,
                editor.global_roll_deg,
            )
        };
        let (out_w, out_h) = view.output_size();
        let (origin_x, origin_y) = view.crop_offset();
        let to_cell = |extent: u32, samples: u32, coordinate: f64, origin: u32| {
            ((coordinate - f64::from(origin))
                / (f64::from(extent.max(2) - 1) / f64::from(samples.max(2) - 1)))
            .round()
        };
        let inverse = rotation(from).transpose();
        (0..grid.1)
            .flat_map(|y| (0..grid.0).map(move |x| (x, y)))
            .map(|(x, y)| {
                let ray = world_direction_for_output_with_editor_f64(
                    from,
                    &inverse,
                    f64::from(x) * f64::from(from.output_size().0.max(2) - 1)
                        / f64::from(grid.0.max(2) - 1),
                    f64::from(y) * f64::from(from.output_size().1.max(2) - 1)
                        / f64::from(grid.1.max(2) - 1),
                );
                let (px, py) = bearing_from_pixel_for_editor_base(view, rotation(view) * ray)?;
                let gx = to_cell(out_w, view_grid.0, px, origin_x);
                let gy = to_cell(out_h, view_grid.1, py, origin_y);
                (gx >= 0.0
                    && gx < f64::from(view_grid.0)
                    && gy >= 0.0
                    && gy < f64::from(view_grid.1))
                .then_some((gx as usize, gy as usize))
            })
            .collect()
    }

    fn owners_of_motion(bias: &DeghostBias) -> std::collections::BTreeSet<u16> {
        bias.preferred_label
            .iter()
            .zip(&bias.ghost)
            .filter(|(_, &ghost)| ghost > 0.0)
            .map(|(&label, _)| label)
            .collect()
    }

    #[test]
    fn analysis_cell_keeps_a_fixed_size_in_source_pixels() {
        use crate::types::Projection;
        let params = DeghostParams::default();
        let (frame, native) = sweep_frames();
        assert_eq!(frame.suggested_projection, Projection::Cylindrical);
        let historical = |view: &crate::panorama::EditorState| -> f32 {
            coherent_grid_params(view, &params, None).ghost_res
        };
        // A reduced export keeps its historical grid bit for bit, also when
        // canvas rounding leaves it a pixel beside the exact scale.
        let quarter = reduced_frame_editor(&frame, 4);
        assert_eq!(
            coherent_grid_params(&quarter, &params, Some(frame.base_width)).ghost_res,
            historical(&quarter)
        );
        for width in [quarter.output_width - 1, quarter.output_width + 1] {
            let mut beside = quarter.clone();
            beside.output_width = width;
            beside.crop_rect = crate::panorama::scale_crop_rect(
                frame.crop,
                frame.base_width,
                frame.base_height,
                width,
                quarter.output_height,
            );
            assert_eq!(
                coherent_grid_params(&beside, &params, Some(frame.base_width)).ghost_res,
                historical(&beside)
            );
        }
        // A native export analyzes on the same grid as the reduced one.
        let stable = coherent_grid_params(&native, &params, Some(frame.base_width));
        assert_eq!(stable.ghost_res, 1.0 / MOTION_CELL_NATIVE_PX);
        assert_eq!(
            deghost_grid_size(native.output_size().0, native.output_size().1, &stable),
            deghost_grid_size(
                quarter.output_size().0,
                quarter.output_size().1,
                &coherent_grid_params(&quarter, &params, Some(frame.base_width))
            )
        );
        let half = reduced_frame_editor(&frame, 2);
        assert_eq!(
            coherent_grid_params(&half, &params, Some(frame.base_width)).ghost_res,
            1.0 / (MOTION_CELL_NATIVE_PX / 2.0)
        );
        // Analysis views that do not follow the output keep the cell-count cap.
        assert_eq!(
            historical(&native),
            params
                .ghost_res
                .min(760.0 / native.output_size().0.max(native.output_size().1) as f32)
        );
        assert_ne!(stable.ghost_res, historical(&native));
    }

    #[test]
    fn analysis_resolution_keeps_its_meaning_at_native_scale() {
        let (frame, native) = sweep_frames();
        let quarter = reduced_frame_editor(&frame, 4);
        for (ghost_res, cell) in [
            (DeghostParams::default().ghost_res, MOTION_CELL_NATIVE_PX),
            (0.5, MOTION_CELL_NATIVE_PX / 4.0),
            (0.05, MOTION_CELL_NATIVE_PX * 2.5),
        ] {
            let params = DeghostParams {
                ghost_res,
                ..DeghostParams::default()
            };
            // A native export analyzes on the cell the reduced export has
            // for this resolution: a finer setting keeps its detail and is
            // not reduced to the default cell, a coarser one keeps its reach.
            assert_eq!(
                coherent_grid_params(&native, &params, Some(frame.base_width)).ghost_res,
                1.0 / cell
            );
            // The reduced export itself keeps its historical grid.
            assert_eq!(
                coherent_grid_params(&quarter, &params, Some(frame.base_width)).ghost_res,
                coherent_grid_params(&quarter, &params, None).ghost_res
            );
        }
    }

    #[test]
    fn automatic_motion_decisions_do_not_depend_on_the_output_scale() {
        let (frame, native) = sweep_frames();
        let quarter = reduced_frame_editor(&frame, 4);
        let reduced = automatic_motion(&quarter).expect("the reduced export finds the subject");
        let full = automatic_motion(&native).expect("the native export finds the subject");
        assert_eq!((reduced.w, reduced.h), (full.w, full.h));
        let differing = reduced
            .preferred_label
            .iter()
            .zip(&full.preferred_label)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing * 100 < reduced.ghost.len(),
            "{differing} cells differ"
        );
        for bias in [&reduced, &full] {
            let owners = owners_of_motion(bias);
            assert_eq!(
                owners.len(),
                1,
                "one moving subject keeps one owner: {owners:?}"
            );
            assert!(bias.ghost.iter().filter(|&&ghost| ghost > 0.0).count() > 100);
        }
    }

    #[test]
    fn rotated_cylinder_carries_the_upright_motion_decision_on_identical_rays() {
        let (frame, native) = sweep_frames();
        let quarter = reduced_frame_editor(&frame, 4);
        let upright = automatic_motion(&quarter).unwrap();
        let mut tilted = quarter.clone();
        tilted.global_pitch_deg = -10.0;
        tilted.global_roll_deg = -4.0;
        assert!(uses_upright_cylinder_motion(&tilted));
        let rotated = automatic_motion(&tilted).unwrap();
        assert_eq!((rotated.w, rotated.h), (upright.w, upright.h));
        assert_eq!(owners_of_motion(&rotated), owners_of_motion(&upright));
        assert_eq!(owners_of_motion(&rotated).len(), 1);
        // Cells of the tilted view whose decision differs from the `reference`
        // view on the same ray, split by whether the reference decision changes
        // between neighbouring cells there. Transport is by nearest cell, so
        // only such boundary cells may differ.
        let differences = |view: &crate::panorama::EditorState, reference: &DeghostBias| {
            let cells = same_ray_cells(
                &tilted,
                (rotated.w, rotated.h),
                view,
                (reference.w, reference.h),
            );
            let (w, h) = (reference.w as usize, reference.h as usize);
            let decision = |x: usize, y: usize| {
                let index = y * w + x;
                (
                    reference.ghost[index] > 0.0,
                    reference.preferred_label[index],
                )
            };
            let (mut compared, mut boundary, mut interior) = (0, 0, 0);
            for (index, cell) in cells.iter().enumerate() {
                let Some((x, y)) = *cell else { continue };
                compared += 1;
                let here = (rotated.ghost[index] > 0.0, rotated.preferred_label[index]);
                if here == decision(x, y) {
                    continue;
                }
                let edge = (y > 0 && decision(x, y - 1) != decision(x, y))
                    || (y + 1 < h && decision(x, y + 1) != decision(x, y))
                    || (x > 0 && decision(x - 1, y) != decision(x, y))
                    || (x + 1 < w && decision(x + 1, y) != decision(x, y));
                if edge {
                    boundary += 1
                } else {
                    interior += 1
                }
            }
            (compared, boundary, interior)
        };
        // The tilted view owns the subject exactly like the upright view that
        // sees the same rays, ...
        let (compared, boundary, interior) = differences(&quarter, &upright);
        assert!(compared * 10 >= rotated.ghost.len() * 9, "{compared}");
        assert_eq!(
            interior, 0,
            "{boundary} boundary and {interior} interior cells of {compared} differ"
        );
        // ... and keeps doing so at the native output scale.
        let mut native_tilted = native.clone();
        native_tilted.global_pitch_deg = -10.0;
        native_tilted.global_roll_deg = -4.0;
        let native_rotated = automatic_motion(&native_tilted).unwrap();
        let (compared, boundary, interior) = differences(&native_tilted, &native_rotated);
        assert!(compared * 10 >= rotated.ghost.len() * 9, "{compared}");
        assert_eq!(
            interior, 0,
            "{boundary} boundary and {interior} interior cells of {compared} differ"
        );
        assert_eq!(
            owners_of_motion(&rotated),
            owners_of_motion(&native_rotated)
        );
        // A transport keeps the output view's historical grid. Only an analysis
        // made in the output view itself takes the stable cell.
        let params = DeghostParams::default();
        assert_eq!(
            (native_rotated.w, native_rotated.h),
            deghost_grid_size(
                native_tilted.output_size().0,
                native_tilted.output_size().1,
                &coherent_grid_params(&native_tilted, &params, None)
            )
        );
        assert_ne!((native_rotated.w, native_rotated.h), (rotated.w, rotated.h));
    }

    #[test]
    fn gather_preserves_hdr_and_u16_precision_and_excludes_transparency() {
        let images = vec![
            DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(16, 8, image::Rgb([2.0; 3]))),
            DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(16, 8, image::Rgb([4.0; 3]))),
            DynamicImage::ImageRgba32F(image::Rgba32FImage::from_pixel(
                16,
                8,
                image::Rgba([50.0, 50.0, 50.0, 0.0]),
            )),
            DynamicImage::ImageRgb16(crate::sample::Rgb16Buf::from_pixel(
                16,
                8,
                image::Rgb([32769; 3]),
            )),
            DynamicImage::ImageRgb16(crate::sample::Rgb16Buf::from_pixel(
                16,
                8,
                image::Rgb([32770; 3]),
            )),
        ];
        let cameras = vec![cam_identity(5.0); images.len()];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let params = DeghostParams {
            enabled: true,
            ghost_res: 1.0,
            ..Default::default()
        };
        let maps = gather_deghost_lumas(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &[],
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();
        let p = maps.vis[0]
            .iter()
            .position(|&v| v != 0)
            .expect("visible sample");
        assert!((maps.lumas[0][p] - 2.0).abs() < 1e-5);
        assert!((maps.lumas[1][p] - 4.0).abs() < 1e-5);
        assert!(maps.vis[2].iter().all(|&v| v == 0));
        assert!(
            maps.lumas[4][p] > maps.lumas[3][p],
            "one u16 quantum must survive gathering"
        );
    }

    #[test]
    fn gather_honors_linear_integer_input_policy() {
        let images = vec![DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            16,
            8,
            image::Rgb([128; 3]),
        ))];
        let cameras = vec![cam_identity(5.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let params = DeghostParams {
            enabled: true,
            ghost_res: 1.0,
            ..Default::default()
        };
        let sample = |decode| {
            gather_deghost_lumas_with_decode(
                &images,
                &cameras,
                &editor,
                &BTreeMap::new(),
                &[],
                None,
                &params,
                "z",
                decode,
            )
            .unwrap()
            .unwrap()
        };
        let linear = sample(crate::color::InputDecodePolicy::AssumeLinear);
        let srgb = sample(crate::color::InputDecodePolicy::AssumeSRGB);
        let p = linear.vis[0]
            .iter()
            .position(|&v| v != 0)
            .expect("visible sample");
        assert!((linear.lumas[0][p] - 128.0 / 255.0).abs() < 1e-6);
        assert!(
            (srgb.lumas[0][p] - crate::color::transfer::srgb_u8_to_linear_f32(128)).abs() < 1e-6
        );
    }

    #[test]
    fn identical_stack_produces_low_ghost() {
        let w = 16;
        let h = 8;
        let img0 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([40, 50, 60, 255]),
        ));
        let img1 = img0.clone();
        let images = vec![img0, img1];
        let cameras = vec![cam_identity(5.0), cam_identity(5.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let gains = vec![ImageGain::default(); 2];
        let params = DeghostParams {
            enabled: true,
            ghost_res: 0.5,
            threshold: 0.05,
            ..Default::default()
        };
        let bias = compute_deghost_bias(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();
        let max_g = bias.ghost.iter().copied().fold(0.0, f32::max);
        assert!(max_g < 0.2, "{max_g}");
    }

    #[test]
    fn changed_region_produces_high_ghost() {
        let w = 16;
        let h = 8;
        let a = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 10, 255]));
        let mut b = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 10, 255]));
        for y in 2..6 {
            for x in 5..11 {
                b.put_pixel(x, y, image::Rgba([250, 250, 250, 255]));
            }
        }
        let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
        let cameras = vec![cam_identity(5.0), cam_identity(5.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let gains = vec![ImageGain::default(); 2];
        let params = DeghostParams {
            enabled: true,
            ghost_res: 0.5,
            smooth_radius: 0,
            threshold: 0.05,
            texture_grad_min: 0.0,
            ..Default::default()
        };
        let bias = compute_deghost_bias(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();
        let max_g = bias.ghost.iter().copied().fold(0.0, f32::max);
        assert!(max_g > 0.5, "{max_g}");
    }

    #[test]
    fn hard_mode_bias_cost_prefers_preferred_label() {
        let w = 16;
        let h = 8;
        let a = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 10, 255]));
        let mut b = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 10, 255]));
        // High-contrast block.
        for y in 2..6 {
            for x in 5..11 {
                b.put_pixel(x, y, image::Rgba([250, 250, 250, 255]));
            }
        }
        let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
        let cameras = vec![cam_identity(5.0), cam_identity(5.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let gains = vec![ImageGain::default(); 2];
        let params = DeghostParams {
            enabled: true,
            ghost_res: 0.5,
            threshold: 0.05,
            texture_grad_min: 0.0,
            mode: DeghostMode::Hard,
            bias_weight: 2.0,
            ..Default::default()
        };
        let bias = compute_deghost_bias(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();

        // Pick a center output pixel and compare bias costs.
        let x_out = editor.output_width / 2;
        let y_out = editor.output_height / 2;
        let c0 = bias.bias_cost(0, x_out, y_out);
        let c1 = bias.bias_cost(1, x_out, y_out);
        // At least one should be zero (preferred) and the other non-zero if the pixel is ghosty.
        assert!(
            (c0 == 0.0 && c1 > 0.0) || (c1 == 0.0 && c0 > 0.0) || (c0 == 0.0 && c1 == 0.0),
            "c0={c0} c1={c1}"
        );
    }

    #[test]
    fn suggest_exclude_masks_marks_nonpreferred_in_ghost_regions() {
        let w = 16;
        let h = 8;
        let a = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 10, 255]));
        let mut b = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 10, 255]));
        // High-contrast block.
        for y in 2..6 {
            for x in 5..11 {
                b.put_pixel(x, y, image::Rgba([250, 250, 250, 255]));
            }
        }
        let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
        let cameras = vec![cam_identity(5.0), cam_identity(5.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let gains = vec![ImageGain::default(); 2];
        let params = DeghostParams {
            enabled: true,
            ghost_res: 0.5,
            smooth_radius: 0,
            threshold: 0.05,
            texture_grad_min: 0.0,
            ..Default::default()
        };
        let bias = compute_deghost_bias(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();

        let masks =
            suggest_exclude_masks_from_bias(&images, &cameras, &editor, None, &bias, 0.0, 0.1)
                .unwrap();
        assert_eq!(masks.len(), 2);

        // If the center pixel is ghosty, at least one image should be excluded there.
        let cx = w / 2;
        let cy = h / 2;
        let m0 = masks.get(&0).unwrap();
        let m1 = masks.get(&1).unwrap();
        let v0 = m0.values[(cy as usize) * (w as usize) + (cx as usize)];
        let v1 = m1.values[(cy as usize) * (w as usize) + (cx as usize)];
        assert!(
            v0 < 255 || v1 < 255,
            "expected at least one exclude mask to mark center: v0={v0} v1={v1}"
        );
    }

    #[test]
    fn suggested_exclude_masks_reduce_measured_ghost_when_applied() {
        let w = 16;
        let h = 8;
        let a = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 10, 255]));
        let mut b = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 10, 255]));
        // High-contrast moving block in image 1.
        for y in 2..6 {
            for x in 5..11 {
                b.put_pixel(x, y, image::Rgba([250, 250, 250, 255]));
            }
        }
        let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
        let cameras = vec![cam_identity(5.0), cam_identity(5.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let gains = vec![ImageGain::default(); 2];
        let params = DeghostParams {
            enabled: true,
            ghost_res: 0.5,
            smooth_radius: 0,
            threshold: 0.05,
            texture_grad_min: 0.0,
            ..Default::default()
        };

        let bias0 = compute_deghost_bias(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();
        let mean0 = {
            let mut sum = 0.0f64;
            let mut n = 0u64;
            for (g, pref) in bias0.ghost.iter().zip(bias0.preferred_label.iter()) {
                if *pref != u16::MAX {
                    sum += (*g as f64).clamp(0.0, 1.0);
                    n += 1;
                }
            }
            sum / (n.max(1) as f64)
        };

        let suggested =
            suggest_exclude_masks_from_bias(&images, &cameras, &editor, None, &bias0, 0.0, 0.1)
                .unwrap();
        // Apply the suggested masks and recompute bias. Ghost should decrease.
        let bias1 = compute_deghost_bias(
            &images, &cameras, &editor, &suggested, &gains, None, &params, "z",
        )
        .unwrap()
        .unwrap();
        let mean1 = {
            let mut sum = 0.0f64;
            let mut n = 0u64;
            for (g, pref) in bias1.ghost.iter().zip(bias1.preferred_label.iter()) {
                if *pref != u16::MAX {
                    sum += (*g as f64).clamp(0.0, 1.0);
                    n += 1;
                }
            }
            sum / (n.max(1) as f64)
        };

        assert!(
            mean1 <= mean0,
            "expected ghost mean to decrease: before={mean0} after={mean1}"
        );
    }

    #[test]
    fn deghost_bias_validate_basic_rejects_inconsistent_shapes() {
        let params = DeghostParams {
            enabled: true,
            ..Default::default()
        };
        let bias = DeghostBias {
            out_w: 10,
            out_h: 5,
            w: 4,
            h: 2,
            ghost: vec![0.0; 7], // should be 8
            preferred_label: vec![u16::MAX; 8],
            capture_pass: None,
            dev: vec![vec![0.0; 8], vec![0.0; 8]],
            params,
        };
        assert!(!bias.validate_basic(2, 10, 5));
    }

    #[test]
    fn ghost_prob_at_reads_from_bias_map() {
        let params = DeghostParams {
            enabled: true,
            ..Default::default()
        };
        let bias = DeghostBias {
            out_w: 4,
            out_h: 2,
            w: 2,
            h: 1,
            ghost: vec![0.0, 1.0],
            preferred_label: vec![0, 1],
            capture_pass: None,
            dev: vec![vec![0.0, 0.0], vec![0.0, 0.0]],
            params,
        };
        // x=0 maps near ghost[0]
        assert!(bias.ghost_prob_at(0, 0) <= 0.01);
        // x=max maps near ghost[1]
        assert!(bias.ghost_prob_at(3, 0) >= 0.9);
        assert_eq!(bias.preferred_label_at(3, 0), 1);
    }

    /// Regression for the GPU-port parity finding: with `min_views == 0`, a
    /// zero-visibility pixel previously indexed an empty sort (panic). A stack
    /// where every image is fully masked out (red = exclude) must run clean
    /// and produce the documented skip state everywhere.
    #[test]
    fn zero_visibility_stack_with_min_views_zero_keeps_skip_state() {
        let w = 16;
        let h = 8;
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([40, 50, 60, 255]),
        ));
        let images = vec![img.clone(), img];
        let cameras = vec![cam_identity(5.0), cam_identity(5.0)];
        let editor = crate::panorama::EditorState {
            output_width: 32,
            output_height: 16,
            ..Default::default()
        };
        let gains = vec![ImageGain::default(); 2];
        // Fully exclude both images (red = exclude weight): every output pixel
        // has zero visibility across the whole stack.
        let excluded = MaskImage::new(w, h, vec![255u8; (w * h * 3) as usize]).unwrap();
        let mut masks = BTreeMap::new();
        masks.insert(0u32, excluded.clone());
        masks.insert(1u32, excluded);
        let params = DeghostParams {
            enabled: true,
            ghost_res: 0.5,
            min_views: 0,
            ..Default::default()
        };
        let bias = compute_deghost_bias(
            &images, &cameras, &editor, &masks, &gains, None, &params, "z",
        )
        .unwrap()
        .unwrap();
        assert!(
            bias.ghost.iter().all(|g| *g == 0.0),
            "ghost map must stay all-zero"
        );
        assert!(
            bias.preferred_label.iter().all(|l| *l == u16::MAX),
            "preferred labels must stay the u16::MAX skip sentinel"
        );
        assert!(
            bias.dev.iter().all(|d| d.iter().all(|v| *v == 0.0)),
            "deviation maps must stay all-zero"
        );
    }

    /// Same guard at the gather/finish boundary the GPU port consumes: mixed
    /// visibility with `min_views == 0` keeps the skip state at the
    /// zero-visibility pixel and the normal consensus at the covered one.
    #[test]
    fn finish_deghost_bias_skips_zero_visibility_pixel_when_min_views_zero() {
        let params = DeghostParams {
            enabled: true,
            min_views: 0,
            smooth_radius: 0,
            texture_grad_min: 0.0,
            ..Default::default()
        };
        let maps = DeghostGatherMaps {
            out_w: 4,
            out_h: 2,
            gw: 2,
            gh: 1,
            lumas: vec![vec![0.5, 0.5], vec![0.5, 0.5]],
            vis: vec![vec![0, 1], vec![0, 1]],
            rgb: Vec::new(),
        };
        let bias = finish_deghost_bias(&maps, &params);
        // p=0: zero visibility -> documented skip state (previously panicked).
        assert_eq!(bias.preferred_label[0], u16::MAX);
        assert_eq!(bias.ghost[0], 0.0);
        assert!(bias.dev.iter().all(|d| d[0] == 0.0));
        // p=1: one visible view -> normal consensus path (min_views = 0 has no
        // extra minimum); a single view deviates 0 from its own median.
        assert_eq!(bias.preferred_label[1], 0);
        assert_eq!(bias.ghost[1], 0.0);
    }

    /// The gather/finish split (the GPU post-gather integration seam) must be
    /// pure code motion: `compute_deghost_bias` == `gather` + `finish`,
    /// bitwise, on every output plane.
    #[test]
    fn gather_finish_split_is_byte_identical_to_combined() {
        let w = 24;
        let h = 12;
        let a = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        let mut b = a.clone();
        let mut c = image::RgbaImage::from_pixel(w, h, image::Rgba([60, 70, 80, 255]));
        for y in 2..7 {
            for x in 4..14 {
                b.put_pixel(x, y, image::Rgba([240, 240, 240, 255]));
                c.put_pixel(x, y, image::Rgba([15, 15, 15, 255]));
            }
        }
        let images = vec![
            DynamicImage::ImageRgba8(a),
            DynamicImage::ImageRgba8(b),
            DynamicImage::ImageRgba8(c),
        ];
        let cameras = vec![cam_identity(9.0), cam_identity(9.0), cam_identity(9.0)];
        let editor = crate::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            ..Default::default()
        };
        let gains = vec![ImageGain::default(); 3];
        let params = DeghostParams {
            enabled: true,
            ghost_res: 0.5,
            threshold: 0.05,
            ..Default::default()
        };
        let combined = compute_deghost_bias(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();
        let maps = gather_deghost_lumas(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();
        let split = finish_deghost_bias(&maps, &params);
        assert_eq!(
            combined.ghost, split.ghost,
            "ghost plane must be bitwise equal"
        );
        assert_eq!(
            combined.preferred_label, split.preferred_label,
            "preferred labels must be bitwise equal"
        );
        assert_eq!(combined.dev, split.dev, "dev planes must be bitwise equal");
        // Disabled deghost keeps returning None through the split too.
        let off = DeghostParams {
            enabled: false,
            ..params
        };
        assert!(compute_deghost_bias(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &off,
            "z"
        )
        .unwrap()
        .is_none());
        assert!(gather_deghost_lumas(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &off,
            "z"
        )
        .unwrap()
        .is_none());
    }

    /// Stage-split wall-time evidence for the GPU wave-2 verdict (ADR-0029
    /// roadmap: deghost +0.28 s @24MP at 1/8 res). Ignored by default; run
    /// with `cargo test -p aurastitch-core -- --ignored -- deghost_stage_timing`.
    /// Print-only: no CI timing assertions.
    #[test]
    #[ignore]
    fn deghost_stage_timing_at_24mp_eighth_res() {
        let w = 1200u32;
        let h = 800u32;
        let base = image::RgbaImage::from_pixel(w, h, image::Rgba([70, 80, 90, 255]));
        let mut images = Vec::new();
        for i in 0..6u8 {
            let mut img = base.clone();
            // A moving high-contrast block per image so deviations are real.
            let x0 = 100 + (i as u32) * 60;
            for y in 200..500u32 {
                for x in x0..x0 + 300 {
                    img.put_pixel(x, y, image::Rgba([220, 220, 230, 255]));
                }
            }
            images.push(DynamicImage::ImageRgba8(img));
        }
        let cameras: Vec<CameraPose> = (0..6).map(|_| cam_identity(600.0)).collect();
        let editor = crate::panorama::EditorState {
            output_width: 6000,
            output_height: 4000,
            ..Default::default()
        };
        let gains = vec![ImageGain::default(); 6];
        let params = DeghostParams {
            enabled: true,
            ..Default::default()
        };
        let t0 = std::time::Instant::now();
        let maps = gather_deghost_lumas(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &gains,
            None,
            &params,
            "z",
        )
        .unwrap()
        .unwrap();
        let t_gather = t0.elapsed();
        let t1 = std::time::Instant::now();
        let bias = finish_deghost_bias(&maps, &params);
        let t_finish = t1.elapsed();
        eprintln!(
            "deghost stage timing: grid {}x{} ({} px, n=6): gather {:?}, finish {:?}, total {:?}",
            bias.w,
            bias.h,
            (bias.w as usize) * (bias.h as usize),
            t_gather,
            t_finish,
            t_gather + t_finish
        );
    }
}
