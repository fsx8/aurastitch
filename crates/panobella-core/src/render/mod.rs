mod budget;
mod chunk_schedule;
pub mod diagnostic_overlays;
pub(crate) mod seam_align;
pub(crate) mod seam_level;
pub(crate) mod seam_reach;
mod tiled_output;
mod vram_budget;
mod warp;
pub mod warp_grid;

use std::collections::BTreeMap;

use image::DynamicImage;

use serde::{Deserialize, Serialize};

use crate::types::{CameraPose, Projection};

pub use budget::{
    plan_memory_budget, MemoryBudgetDecision, MemoryBudgetRequest, RenderPixelLayout,
};
pub use chunk_schedule::{RenderChunk, RenderChunkSchedule};
pub use tiled_output::{
    InMemoryTiledOutput, InMemoryTiledOutputRgb16, InMemoryTiledOutputRgbF32, MemmapTiledOutput,
    MemmapTiledOutputRgbF32, NullTiledOutput, TiledOutput, TiledOutputError, TiledOutputFlush,
    TiledOutputRgb16, TiledOutputRgbF32,
};
pub use vram_budget::{
    plan_gpu_warp_vram_budget, GpuWarpInputResidency, GpuWarpVramBudgetDecision,
    GpuWarpVramBudgetRequest,
};
pub use warp::bearing_from_pixel_for_editor_base;
pub use warp::project_world_ray_to_pixel;
pub use warp::{bearing_from_pixel, bearing_from_pixel_for_projection};
pub use warp::{
    camera_rotation_matrix, feather_weight, project_world_dir_to_pixel, sample_bilinear_rgba8,
    world_direction_for_output, world_direction_for_output_f64,
    world_direction_for_output_with_editor, world_direction_for_output_with_editor_f64,
};
pub use warp::{pixel_in_image_bounds, project_world_dir_to_pixel_unbounded};

pub fn world_direction_for_editor_output_f64(
    editor: &crate::panorama::EditorState,
    x_out: f64,
    y_out: f64,
) -> [f64; 3] {
    let r = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    );
    let global_rot_inv = r.transpose();
    let d = world_direction_for_output_with_editor_f64(editor, &global_rot_inv, x_out, y_out);
    [d.x, d.y, d.z]
}

pub fn source_pixel_for_world_dir(
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    world_dir: [f64; 3],
    plane_axis: &str,
) -> Option<(f64, f64)> {
    let r_wc = camera_rotation_matrix(cam);
    let d = nalgebra::Vector3::new(world_dir[0], world_dir[1], world_dir[2]);
    project_world_dir_to_pixel(&r_wc, cam, img_w, img_h, d, plane_axis)
}

/// Scale (in pixels) for the mask fill's soft-edge rim: the soft rim width
/// is `MASK_FILL_SOFT_RIM_PX * (1 - hardness)`, anchored to the panel's
/// default brush size (20) so the fill and the brush read as one tool
/// family. Hardness 1 gives a zero-width rim (the historical hard flood).
pub const MASK_FILL_SOFT_RIM_PX: f64 = 20.0;

/// Soft-brush alpha profile at normalized radius `t` (0 = center/interior,
/// 1 = edge) for `hardness` in [0, 1]: full alpha out to the hardness
/// plateau (`t <= h`), then linear down to 0 at the edge. This is the math
/// [`MaskImage::draw_brush`] paints with in normalized form (`(r - d) /
/// (r - hard_r)` at `t = d/r` reduces to `(1 - t) / (1 - h)`) and the mirror
/// of the frontend preview's `softBrushAlpha` (`maskStrokeTool.ts`); the
/// region fill ([`MaskImage::flood_fill_region`]) reuses it so brush and
/// fill edges carry the same profile.
pub fn soft_brush_alpha(t: f64, hardness: f64) -> f64 {
    let h = hardness.clamp(0.0, 1.0);
    if t <= h {
        return 1.0;
    }
    if h >= 1.0 {
        return 0.0;
    }
    (1.0 - (t - h) / (1.0 - h)).clamp(0.0, 1.0)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaskImage {
    pub width: u32,
    pub height: u32,
    pub values: Vec<u8>, // RGB: R=exclude, G=include, B=unused
}

impl MaskImage {
    pub fn new(width: u32, height: u32, values: Vec<u8>) -> Result<Self, TiledOutputError> {
        if values.len() != (width as usize) * (height as usize) * 3 {
            return Err(TiledOutputError::InvalidMask {
                message: format!(
                    "mask size mismatch: got {} bytes for {width}x{height} RGB",
                    values.len()
                ),
            });
        }
        Ok(Self {
            width,
            height,
            values,
        })
    }

    pub fn new_empty(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            values: vec![0u8; (width as usize) * (height as usize) * 3],
        }
    }

    pub fn from_image_rgb(img: &DynamicImage) -> Self {
        let rgb = img.to_rgb8();
        let (w, h) = (rgb.width(), rgb.height());
        Self {
            width: w,
            height: h,
            values: rgb.into_raw(),
        }
    }

    /// Sample the mask at a location. Returns (exclude, include) weights in 0..1.
    pub fn sample_weights(&self, x: f64, y: f64) -> (f64, f64) {
        if self.width == 0 || self.height == 0 {
            return (0.0, 0.0);
        }
        let xi = x.round().clamp(0.0, (self.width - 1) as f64) as u32;
        let yi = y.round().clamp(0.0, (self.height - 1) as f64) as u32;
        let i = ((yi as usize) * (self.width as usize) + (xi as usize)) * 3;
        (
            (self.values[i] as f64) / 255.0,
            (self.values[i + 1] as f64) / 255.0,
        )
    }

    pub fn sample_nearest(&self, x: f64, y: f64) -> f64 {
        let (exclude, _include) = self.sample_weights(x, y);
        // Seam/blend masks follow semantics: Red is an *exclude* weight.
        (1.0 - exclude).clamp(0.0, 1.0)
    }

    /// Sample the Red channel as a direct 0..1 weight.
    ///
    /// This is intended for patch masks, where Red is used as an inclusion weight
    /// (0 = no patch, 255 = full patch). This differs from [`MaskImage::sample_nearest`], which
    /// treats Red as an *exclude* weight for seam/blend masking.
    pub fn sample_red_weight_nearest(&self, x: f64, y: f64) -> f64 {
        let (r, _g) = self.sample_weights(x, y);
        r.clamp(0.0, 1.0)
    }

    pub fn invert_exclude(&mut self) {
        for i in (0..self.values.len()).step_by(3) {
            self.values[i] = 255 - self.values[i];
        }
    }

    pub fn clear(&mut self) {
        self.values.fill(0);
    }

    /// 4-connected scanline flood fill of one contiguous same-value region of
    /// the mask raster's `channel` byte (0=Red, 1=Green) into `value`
    /// (the Mask panel's Fill; classic paint-bucket semantics).
    ///
    /// `hardness` (the panel's Hardness slider, 0..1) shapes the fill's edge
    /// falloff: the committed region is the same flood for every hardness,
    /// but each region pixel's alpha is [`soft_brush_alpha`] evaluated at its
    /// normalized distance from the region boundary (`t = 1 - d_edge /
    /// [`MASK_FILL_SOFT_RIM_PX`]`, so the rim fades over
    /// `MASK_FILL_SOFT_RIM_PX * (1 - hardness)` pixels — the same
    /// plateau-plus-linear profile as the brush falloff, anchored to the
    /// region rim instead of a dab center). Fully hard (`hardness >= 1`)
    /// writes `value` to every region pixel — byte-identical to the
    /// historical hard flood. Deterministic, single-threaded, O(pixels).
    /// Returns the number of filled pixels.
    pub fn flood_fill_region(
        &mut self,
        cx: u32,
        cy: u32,
        channel: usize,
        value: u8,
        hardness: f64,
    ) -> Result<usize, TiledOutputError> {
        if channel > 1 {
            return Err(TiledOutputError::InvalidMask {
                message: format!("invalid mask channel: {channel} (expected 0=red|1=green)"),
            });
        }
        if self.width == 0 || self.height == 0 {
            return Err(TiledOutputError::InvalidMask {
                message: "mask raster is empty".to_string(),
            });
        }
        if cx >= self.width || cy >= self.height {
            return Err(TiledOutputError::InvalidMask {
                message: format!(
                    "fill seed ({cx},{cy}) out of bounds for {}x{} mask",
                    self.width, self.height
                ),
            });
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let byte = |x: usize, y: usize| (y * w + x) * 3 + channel;
        let target = self.values[byte(cx as usize, cy as usize)];
        if target == value {
            // Nothing to do (the region already carries the fill value).
            return Ok(0);
        }

        // Collect the region with the same scanline flood (same-value runs,
        // 4-connected) as before; nothing is written yet.
        let mut region: Vec<usize> = Vec::new();
        let mut visited = vec![false; w * h];
        let mut stack: Vec<(usize, usize)> = vec![(cx as usize, cy as usize)];
        while let Some((x, y)) = stack.pop() {
            let p = y * w + x;
            if visited[p] || self.values[byte(x, y)] != target {
                // A pixel queued by two overlapping neighbor spans: the first
                // visit collected it; the second is a no-op.
                continue;
            }
            // Expand to the full horizontal run of same-value pixels.
            let mut x0 = x;
            while x0 > 0 && self.values[byte(x0 - 1, y)] == target {
                x0 -= 1;
            }
            let mut x1 = x;
            while x1 + 1 < w && self.values[byte(x1 + 1, y)] == target {
                x1 += 1;
            }
            for sx in x0..=x1 {
                let sp = y * w + sx;
                if !visited[sp] {
                    visited[sp] = true;
                    region.push(sp);
                }
                if y > 0 && !visited[sp - w] && self.values[byte(sx, y - 1)] == target {
                    stack.push((sx, y - 1));
                }
                if y + 1 < h && !visited[sp + w] && self.values[byte(sx, y + 1)] == target {
                    stack.push((sx, y + 1));
                }
            }
        }

        let hard = hardness.clamp(0.0, 1.0);
        if hard >= 1.0 {
            // Fully hard: byte-identical to the historical flood (every
            // region pixel carries the fill value directly).
            for &p in &region {
                self.values[p * 3 + channel] = value;
            }
            return Ok(region.len());
        }

        // Soft rim: city-block distance from the region boundary (a region
        // pixel is on the boundary when any 4-neighbor is outside the region
        // — a different value or the raster edge), via a deterministic
        // multi-source BFS. Alpha then follows the shared brush profile.
        const INF: u32 = u32::MAX;
        let mut dist = vec![INF; w * h];
        let mut queue = std::collections::VecDeque::with_capacity(region.len());
        for &p in &region {
            let x = p % w;
            let y = p / w;
            let on_boundary = (x == 0 || !visited[p - 1])
                || (x + 1 == w || !visited[p + 1])
                || (y == 0 || !visited[p - w])
                || (y + 1 == h || !visited[p + w]);
            if on_boundary {
                dist[p] = 0;
                queue.push_back(p);
            }
        }
        while let Some(p) = queue.pop_front() {
            let x = p % w;
            let y = p / w;
            let d = dist[p] + 1;
            let mut push = |q: usize, queue: &mut std::collections::VecDeque<usize>| {
                if visited[q] && dist[q] == INF {
                    dist[q] = d;
                    queue.push_back(q);
                }
            };
            if x > 0 {
                push(p - 1, &mut queue);
            }
            if x + 1 < w {
                push(p + 1, &mut queue);
            }
            if y > 0 {
                push(p - w, &mut queue);
            }
            if y + 1 < h {
                push(p + w, &mut queue);
            }
        }

        let target_f = value as f64;
        for &p in &region {
            let d_edge = dist[p];
            let alpha = if d_edge == INF {
                1.0
            } else {
                let t = 1.0 - (d_edge as f64) / MASK_FILL_SOFT_RIM_PX;
                soft_brush_alpha(t, hard)
            };
            let current = self.values[p * 3 + channel] as f64;
            let blended = current * (1.0 - alpha) + target_f * alpha;
            self.values[p * 3 + channel] = blended.round().clamp(0.0, 255.0) as u8;
        }
        Ok(region.len())
    }

    pub fn draw_brush(
        &mut self,
        cx: u32,
        cy: u32,
        radius: u32,
        channel: usize, // 0=Red, 1=Green
        value: u8,
        hardness: f64,
    ) {
        if channel >= 3 {
            return;
        }
        // Degenerate 0-sized masks must not produce wrapped ranges
        // (`u32::MAX` from `i32 - 1` cast) that then index out of bounds.
        if self.width == 0 || self.height == 0 {
            return;
        }
        let r_i = radius as i32;
        let x0 = (cx as i32 - r_i).max(0) as u32;
        let y0 = (cy as i32 - r_i).max(0) as u32;
        let x1 = (cx as i32 + r_i).min(self.width as i32 - 1).max(0) as u32;
        let y1 = (cy as i32 + r_i).min(self.height as i32 - 1).max(0) as u32;

        let r_sq = (radius * radius) as f64;
        let hard_r = (radius as f64) * hardness.clamp(0.0, 1.0);
        let hard_r_sq = hard_r * hard_r;

        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = (x as i32 - cx as i32) as f64;
                let dy = (y as i32 - cy as i32) as f64;
                let d_sq = dx * dx + dy * dy;

                if d_sq <= r_sq {
                    let alpha = if d_sq <= hard_r_sq {
                        1.0
                    } else {
                        let d = d_sq.sqrt();
                        let r = radius as f64;
                        (r - d) / (r - hard_r).max(1e-3)
                    };

                    let i = ((y as usize) * (self.width as usize) + (x as usize)) * 3 + channel;
                    let current = self.values[i] as f64;
                    let target = value as f64;
                    let blended = current * (1.0 - alpha) + target * alpha;
                    self.values[i] = blended.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    pub fn overlay_rgba(&self, opacity: f64) -> Vec<u8> {
        // usize capacity: overflow-safe for huge (>1 GP) images where the
        // u32 multiply would wrap in release builds.
        let mut out =
            Vec::with_capacity((self.width as usize).saturating_mul(self.height as usize) * 4);
        let op = opacity.clamp(0.0, 1.0);
        for i in (0..self.values.len()).step_by(3) {
            let r = self.values[i];
            let g = self.values[i + 1];
            // Show red mask as red, green mask as green.
            // If both are present, they blend.
            let alpha = (r.max(g) as f64 / 255.0 * op * 255.0).round() as u8;
            out.extend_from_slice(&[r, g, 0, alpha]);
        }
        out
    }
}

pub trait FinalRenderer: Send + Sync {
    #[allow(clippy::too_many_arguments)]
    fn render(
        &self,
        images: &[DynamicImage],
        cameras: &[CameraPose],
        projection: Projection,
        out_w: u32,
        out_h: u32,
        masks: &BTreeMap<u32, MaskImage>,
        patches: &[crate::patch::Patch],
        output: &mut dyn TiledOutput,
    ) -> Result<(), TiledOutputError>;
}

/// Raw-sRGB bilinear sample plus coverage alpha, with the straight-color
/// treatment: at PARTIAL coverage the color is the alpha-weighted
/// (premultiplied) bilinear un-premultiplied back to straight, so garbage RGB
/// under alpha-0 texels contributes nothing. Fully-opaque neighborhoods
/// return the plain bilinear unchanged (byte-identical). This view is
/// color-unmanaged by design, so the un-premultiply runs in its raw sRGB
/// code-value space.
fn sample_bilinear_rgba8_straight(img: &image::RgbaImage, x: f64, y: f64) -> ([u8; 3], u8) {
    let w = img.width() as f64;
    let h = img.height() as f64;
    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
        return ([0, 0, 0], 0);
    }
    let x0 = x.floor();
    let y0 = y.floor();
    let x1 = (x0 + 1.0).min(w - 1.0);
    let y1 = (y0 + 1.0).min(h - 1.0);
    let tx = (x - x0) as f32;
    let ty = (y - y0) as f32;
    let taps: [[u8; 4]; 4] = [
        img.get_pixel(x0 as u32, y0 as u32).0,
        img.get_pixel(x1 as u32, y0 as u32).0,
        img.get_pixel(x0 as u32, y1 as u32).0,
        img.get_pixel(x1 as u32, y1 as u32).0,
    ];
    let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
    let mut rgb = [0u8; 3];
    for c in 0..3 {
        let a0 = lerp(taps[0][c] as f32, taps[1][c] as f32, tx);
        let a1 = lerp(taps[2][c] as f32, taps[3][c] as f32, tx);
        rgb[c] = lerp(a0, a1, ty).round().clamp(0.0, 255.0) as u8;
    }
    let a0 = lerp(
        f32::from(taps[0][3]) / 255.0,
        f32::from(taps[1][3]) / 255.0,
        tx,
    );
    let a1 = lerp(
        f32::from(taps[2][3]) / 255.0,
        f32::from(taps[3][3]) / 255.0,
        tx,
    );
    let alpha = lerp(a0, a1, ty);
    let a8 = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
    if a8 == 255 {
        return (rgb, a8);
    }
    // Partial coverage: un-premultiply the alpha-weighted bilinear.
    let wx0 = 1.0 - tx;
    let wx1 = tx;
    let wy0 = 1.0 - ty;
    let wy1 = ty;
    let ws = [wx0 * wy0, wx1 * wy0, wx0 * wy1, wx1 * wy1];
    let den: f32 = ws
        .iter()
        .zip(taps.iter())
        .map(|(w, t)| w * (f32::from(t[3]) / 255.0))
        .sum();
    if den <= 0.0 {
        return ([0, 0, 0], a8);
    }
    let mut out = [0u8; 3];
    for c in 0..3 {
        let num: f32 = ws
            .iter()
            .zip(taps.iter())
            .map(|(w, t)| w * (f32::from(t[3]) / 255.0) * (t[c] as f32))
            .sum();
        out[c] = (num / den).round().clamp(0.0, 255.0) as u8;
    }
    (out, a8)
}

/// Render a "single contributing source" debug view for the given editor state.
///
/// This is intended for the Detail Viewer: it renders only one source image projected into the
/// panorama output, with alpha=0 where the source does not see the direction (or is masked out).
pub fn render_single_source_rgba8(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    source_index: usize,
    plane_axis: &str,
) -> Result<image::RgbaImage, TiledOutputError> {
    if images.is_empty() || cameras.is_empty() {
        return Err(TiledOutputError::InvalidInput {
            message: "need at least one image and camera".to_string(),
        });
    }
    if images.len() != cameras.len() {
        return Err(TiledOutputError::InvalidInput {
            message: format!(
                "images/cameras length mismatch: {} vs {}",
                images.len(),
                cameras.len()
            ),
        });
    }
    if source_index >= images.len() {
        return Err(TiledOutputError::InvalidInput {
            message: format!(
                "source_index out of range: {source_index} (n={})",
                images.len()
            ),
        });
    }
    let (out_w, out_h) = editor.output_size();
    if out_w == 0 || out_h == 0 {
        return Err(TiledOutputError::InvalidInput {
            message: "output size must be non-zero".to_string(),
        });
    }

    let rgba = images[source_index].to_rgba8();
    let (iw, ih) = rgba.dimensions();
    let cam = &cameras[source_index];
    let r_wc = camera_rotation_matrix(cam);

    if let Some(mask) = masks.get(&(source_index as u32)) {
        if mask.width != iw || mask.height != ih {
            return Err(TiledOutputError::InvalidMask {
                message: format!(
                    "mask for image {source_index} has wrong dimensions: {}x{} expected {}x{}",
                    mask.width, mask.height, iw, ih
                ),
            });
        }
    }

    let r = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    );
    let global_rot_inv = r.transpose();

    let mut out = image::RgbaImage::new(out_w, out_h);
    for y in 0..out_h {
        for x in 0..out_w {
            let wdir = world_direction_for_output_with_editor(editor, &global_rot_inv, x, y);
            let Some((sx, sy)) = project_world_dir_to_pixel(&r_wc, cam, iw, ih, wdir, plane_axis)
            else {
                out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                continue;
            };
            if let Some(mask) = masks.get(&(source_index as u32)) {
                if mask.sample_nearest(sx, sy) <= 0.0 {
                    out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                    continue;
                }
            }
            let (c, a8) = sample_bilinear_rgba8_straight(&rgba, sx, sy);
            // The view carries the source's own alpha as coverage — a
            // transparent source pixel renders transparent, never opaque
            // garbage; partial-alpha edges carry the visible content's color
            // (straight), not a garbage-tinted mix.
            if a8 <= 1 {
                out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                continue;
            }
            out.put_pixel(x, y, image::Rgba([c[0], c[1], c[2], a8]));
        }
    }
    Ok(out)
}

/// Single-source view with the same per-sample photometry application point as
/// the quality render: sample (decode-first) -> vignetting -> gain. Used by the
/// detail viewer so it matches the panorama pixels for the same project.
#[allow(clippy::too_many_arguments)]
pub fn render_single_source_rgba8_with_photometry(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    source_index: usize,
    plane_axis: &str,
    gains: Option<&[crate::photometric::exposure::ImageGain]>,
    vignetting: Option<&crate::photometric::vignetting::VignettingResult>,
) -> Result<image::RgbaImage, TiledOutputError> {
    // Reuse the plain variant's validation by rendering into a scratch buffer
    // is wasteful; instead run the same loop with photometry applied.
    if images.is_empty() || cameras.is_empty() {
        return Err(TiledOutputError::InvalidInput {
            message: "need at least one image and camera".to_string(),
        });
    }
    if images.len() != cameras.len() {
        return Err(TiledOutputError::InvalidInput {
            message: format!(
                "images/cameras length mismatch: {} vs {}",
                images.len(),
                cameras.len()
            ),
        });
    }
    if source_index >= images.len() {
        return Err(TiledOutputError::InvalidInput {
            message: format!(
                "source_index out of range: {source_index} (n={})",
                images.len()
            ),
        });
    }
    let (out_w, out_h) = editor.output_size();
    if out_w == 0 || out_h == 0 {
        return Err(TiledOutputError::InvalidInput {
            message: "output size must be non-zero".to_string(),
        });
    }

    let source = crate::sample::SampleImage::from_dynamic(&images[source_index]);
    let (iw, ih) = source.dimensions();
    let cam = &cameras[source_index];
    let r_wc = camera_rotation_matrix(cam);
    if let Some(mask) = masks.get(&(source_index as u32)) {
        if mask.width != iw || mask.height != ih {
            return Err(TiledOutputError::InvalidMask {
                message: format!(
                    "mask for image {source_index} has wrong dimensions: {}x{} expected {iw}x{ih}",
                    mask.width, mask.height
                ),
            });
        }
    }

    let gain = crate::photometric::clip::SampleGain::new(
        gains.unwrap_or_default(),
        source_index,
        source.clips_at_white(),
    );

    let r = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    );
    let global_rot_inv = r.transpose();

    let mut out = image::RgbaImage::new(out_w, out_h);
    for y in 0..out_h {
        for x in 0..out_w {
            let wdir = world_direction_for_output_with_editor(editor, &global_rot_inv, x, y);
            let Some((sx, sy)) = project_world_dir_to_pixel(&r_wc, cam, iw, ih, wdir, plane_axis)
            else {
                out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                continue;
            };
            if let Some(mask) = masks.get(&(source_index as u32)) {
                if mask.sample_nearest(sx, sy) <= 0.0 {
                    out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                    continue;
                }
            }
            let (sampled, src_alpha) = source.sample_bilinear_linear_rgba(
                sx,
                sy,
                crate::color::InputDecodePolicy::AssumeSRGB,
            );
            let mut rgb = sampled;
            // The view carries the source's own alpha as coverage — a
            // transparent source pixel renders transparent, never opaque
            // garbage.
            if !crate::sample::alpha_is_coverage(src_alpha) {
                out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                continue;
            }
            if let Some(vignette_res) = vignetting {
                if let Some(vig_params) = vignette_res.vignetting_for_image(source_index) {
                    let r_norm =
                        crate::photometric::vignetting::radius_norm_for_pixel(cam, iw, ih, sx, sy);
                    rgb = crate::photometric::vignetting::apply_vignetting_correction(
                        rgb, vig_params, r_norm,
                    );
                }
            }
            rgb = gain.apply(sampled, rgb);
            let encode =
                |v: f32| -> u8 { crate::color::transfer::linear_f32_to_srgb_u8(v.clamp(0.0, 1.0)) };
            out.put_pixel(
                x,
                y,
                image::Rgba([
                    encode(rgb[0]),
                    encode(rgb[1]),
                    encode(rgb[2]),
                    (src_alpha * 255.0).round().clamp(0.0, 255.0) as u8,
                ]),
            );
        }
    }
    Ok(out)
}

/// Baseline ("legacy") final renderer: simple feather-weighted averaging.
///
/// DELIBERATE: this path is color-unmanaged by design -- it always decodes
/// inputs as sRGB (`InputDecodePolicy::AssumeSRGB`) and always encodes output
/// with the plain sRGB transfer, ignoring `output.input_assume`, the output
/// color policy, and any view transform. It exists to keep the baseline
/// render profile byte-stable against historical output; color-managed
/// rendering must go through the quality path (`final_render_quality`).
#[derive(Debug, Clone)]
pub struct CpuFeatherRenderer {
    pub tile_size: u32,
    pub plane_axis: String,
}

impl Default for CpuFeatherRenderer {
    fn default() -> Self {
        Self {
            tile_size: 256,
            plane_axis: "z".to_string(),
        }
    }
}

impl FinalRenderer for CpuFeatherRenderer {
    fn render(
        &self,
        images: &[DynamicImage],
        cameras: &[CameraPose],
        projection: Projection,
        out_w: u32,
        out_h: u32,
        masks: &BTreeMap<u32, MaskImage>,
        patches: &[crate::patch::Patch],
        output: &mut dyn TiledOutput,
    ) -> Result<(), TiledOutputError> {
        let editor = crate::panorama::EditorState {
            output_width: out_w,
            output_height: out_h,
            projection,
            ..Default::default()
        };
        self.render_with_editor(images, cameras, &editor, masks, patches, output)
    }
}

impl CpuFeatherRenderer {
    pub fn render_with_editor(
        &self,
        images: &[DynamicImage],
        cameras: &[CameraPose],
        editor: &crate::panorama::EditorState,
        masks: &BTreeMap<u32, MaskImage>,
        patches: &[crate::patch::Patch],
        output: &mut dyn TiledOutput,
    ) -> Result<(), TiledOutputError> {
        if images.is_empty() || cameras.is_empty() {
            return Err(TiledOutputError::InvalidInput {
                message: "need at least one image and camera".to_string(),
            });
        }
        if images.len() != cameras.len() {
            return Err(TiledOutputError::InvalidInput {
                message: format!(
                    "images/cameras length mismatch: {} vs {}",
                    images.len(),
                    cameras.len()
                ),
            });
        }
        let (out_w, out_h) = editor.output_size();
        if out_w == 0 || out_h == 0 {
            return Err(TiledOutputError::InvalidInput {
                message: "output size must be non-zero".to_string(),
            });
        }

        let rgba: Vec<image::RgbaImage> = images.iter().map(|i| i.to_rgba8()).collect();
        let rot_world_from_cam: Vec<nalgebra::Matrix3<f64>> =
            cameras.iter().map(camera_rotation_matrix).collect();

        // Preload any external patch layers once for the whole render.
        let external_layers =
            crate::patch::preload_external_layers_for_patches(patches).map_err(|e| {
                TiledOutputError::InvalidInput {
                    message: format!("patch preload failed: {e}"),
                }
            })?;
        let external_layers_ref = (!external_layers.is_empty()).then_some(&external_layers);

        output.init(out_w, out_h)?;

        let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
            editor.global_yaw_deg,
            editor.global_pitch_deg,
            editor.global_roll_deg,
        )
        .transpose();

        let tile = self.tile_size.max(1);
        let mut y0 = 0u32;
        while y0 < out_h {
            let mut x0 = 0u32;
            while x0 < out_w {
                let tw = (out_w - x0).min(tile);
                let th = (out_h - y0).min(tile);
                let mut tile_rgba_f32 = vec![0.0f32; (tw as usize) * (th as usize) * 4];

                for ty in 0..th {
                    for tx in 0..tw {
                        let ox = x0 + tx;
                        let oy = y0 + ty;
                        let wdir = world_direction_for_output_with_editor(editor, &rot_inv, ox, oy);

                        let mut sum_w = 0.0f64;
                        let mut sum = [0.0f64; 3];

                        for (i, ((img, r_wc), cam)) in rgba
                            .iter()
                            .zip(rot_world_from_cam.iter())
                            .zip(cameras.iter())
                            .enumerate()
                        {
                            let (iw, ih) = img.dimensions();
                            let Some((sx, sy)) = project_world_dir_to_pixel(
                                r_wc,
                                cam,
                                iw,
                                ih,
                                wdir,
                                &self.plane_axis,
                            ) else {
                                continue;
                            };

                            let mut w = feather_weight(iw, ih, sx, sy);
                            if let Some(mask) = masks.get(&(i as u32)) {
                                if mask.width != iw || mask.height != ih {
                                    return Err(TiledOutputError::InvalidMask {
                                        message: format!(
                                            "mask for image {i} has wrong dimensions: {}x{} expected {}x{}",
                                            mask.width, mask.height, iw, ih
                                        ),
                                    });
                                }
                                w *= mask.sample_nearest(sx, sy);
                            }

                            if w <= 0.0 {
                                continue;
                            }
                            let (rgb, src_alpha) =
                                crate::seam::cost::sample_bilinear_linear_rgba_with_decode(
                                    img,
                                    sx,
                                    sy,
                                    crate::color::InputDecodePolicy::AssumeSRGB,
                                );
                            // Source alpha is coverage (blend::mod docs):
                            // a transparent source pixel is not a sample;
                            // partial alpha scales the effective weight once.
                            // Opaque sources sample alpha == 1.0 exactly, so
                            // the multiply is exact and the baseline render
                            // stays byte-identical for them.
                            if !crate::sample::alpha_is_coverage(src_alpha) {
                                continue;
                            }
                            w *= f64::from(src_alpha);
                            sum[0] += (rgb[0] as f64) * w;
                            sum[1] += (rgb[1] as f64) * w;
                            sum[2] += (rgb[2] as f64) * w;
                            sum_w += w;
                        }

                        let p_idx = ((ty as usize) * (tw as usize) + (tx as usize)) * 4;
                        if sum_w > 1e-12 {
                            tile_rgba_f32[p_idx] = (sum[0] / sum_w) as f32;
                            tile_rgba_f32[p_idx + 1] = (sum[1] / sum_w) as f32;
                            tile_rgba_f32[p_idx + 2] = (sum[2] / sum_w) as f32;
                            tile_rgba_f32[p_idx + 3] = 1.0;
                        }
                    }
                }

                if !patches.is_empty() {
                    let gains =
                        vec![crate::photometric::exposure::ImageGain::default(); images.len()];
                    let patch_sources: Vec<crate::sample::SampleImage> =
                        rgba.iter().map(crate::sample::SampleImage::from).collect();
                    let patch_ctx = crate::patch::PatchContext {
                        images: &patch_sources,
                        cameras,
                        localwarp: None,
                        editor,
                        color_policy: crate::color::ColorPolicy::with_strings(
                            "srgb", "srgb", "srgb",
                        ),
                        vignetting: None,
                        gains: &gains,
                        plane_axis: &self.plane_axis,
                        external_layers: external_layers_ref,
                    };
                    crate::patch::apply_patches_to_tile(
                        &patch_ctx,
                        patches,
                        x0,
                        y0,
                        tw,
                        th,
                        &mut tile_rgba_f32,
                    )
                    .map_err(|e| TiledOutputError::InvalidInput {
                        message: format!("patch error: {e}"),
                    })?;
                }

                let mut tile_rgba_u8 = vec![0u8; (tw as usize) * (th as usize) * 4];
                for i in 0..(tw * th) as usize {
                    let fi = i * 4;
                    tile_rgba_u8[fi] =
                        crate::color::transfer::linear_f32_to_srgb_u8(tile_rgba_f32[fi]);
                    tile_rgba_u8[fi + 1] =
                        crate::color::transfer::linear_f32_to_srgb_u8(tile_rgba_f32[fi + 1]);
                    tile_rgba_u8[fi + 2] =
                        crate::color::transfer::linear_f32_to_srgb_u8(tile_rgba_f32[fi + 2]);
                    tile_rgba_u8[fi + 3] =
                        (tile_rgba_f32[fi + 3] * 255.0).round().clamp(0.0, 255.0) as u8;
                }

                output.write_tile_rgba8(x0, y0, tw, th, &tile_rgba_u8)?;
                x0 += tw;
            }
            y0 += (out_h - y0).min(tile);
        }

        Ok(())
    }
}

/// Blend two images with a scalar interpolation mask (mask red channel = lerp
/// factor: 0 = fully image_a, 255 = fully image_b).
///
/// DELIBERATE: this is a generic two-layer lerp utility, NOT the RGB
/// exclude/prefer mask semantics used by seam/blend (see
/// `final_render_quality::sample_weight::mask_adjusted_weight` and the mosaic renderer).
pub fn blend_two_images_with_mask(
    image_a: &DynamicImage,
    image_b: &DynamicImage,
    mask: &DynamicImage,
) -> Result<DynamicImage, TiledOutputError> {
    let a = image_a.to_rgba8();
    let b = image_b.to_rgba8();
    let m = mask.to_rgba8();
    let (w, h) = a.dimensions();
    if b.dimensions() != (w, h) || m.dimensions() != (w, h) {
        return Err(TiledOutputError::InvalidInput {
            message: format!(
                "image_a/image_b/mask must have identical dimensions (a={w}x{h}, b={:?}, m={:?})",
                b.dimensions(),
                m.dimensions()
            ),
        });
    }

    let mut out = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let pa = a.get_pixel(x, y).0;
            let pb = b.get_pixel(x, y).0;
            let t = (m.get_pixel(x, y).0[0] as f64) / 255.0;
            let lerp = |a: u8, b: u8| {
                ((a as f64) * (1.0 - t) + (b as f64) * t)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            out.put_pixel(
                x,
                y,
                image::Rgba([
                    lerp(pa[0], pb[0]),
                    lerp(pa[1], pb[1]),
                    lerp(pa[2], pb[2]),
                    255,
                ]),
            );
        }
    }
    Ok(DynamicImage::ImageRgba8(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaw_rotation_rad(yaw: f64) -> nalgebra::Matrix3<f64> {
        let (s, c) = yaw.sin_cos();
        nalgebra::Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
    }

    fn cam_yaw(yaw: f64, focal: f64) -> CameraPose {
        let r = yaw_rotation_rad(yaw);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    #[test]
    fn cpu_blend_matches_shader_mix_semantics() {
        let a = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([10, 20, 30, 255]),
        ));
        let b = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([110, 120, 130, 255]),
        ));
        let mask = DynamicImage::ImageRgba8(
            image::RgbaImage::from_raw(2, 1, vec![0, 0, 0, 255, 255, 0, 0, 255]).unwrap(),
        );

        let out = blend_two_images_with_mask(&a, &b, &mask)
            .unwrap()
            .to_rgba8();
        assert_eq!(out.get_pixel(0, 0).0, [10, 20, 30, 255]); // t=0
        assert_eq!(out.get_pixel(1, 0).0, [110, 120, 130, 255]); // t=1
    }

    #[test]
    fn tiled_renderer_respects_camera_yaw_and_mask() {
        let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([255, 0, 0, 255]),
        ));
        let green = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([0, 255, 0, 255]),
        ));

        let images = vec![red, green];
        let cams = vec![cam_yaw(0.0, 50.0), cam_yaw(std::f64::consts::PI, 50.0)];
        let mut out = InMemoryTiledOutput::default();

        let renderer = CpuFeatherRenderer {
            tile_size: 17,
            plane_axis: "z".to_string(),
        };
        renderer
            .render(
                &images,
                &cams,
                Projection::Spherical,
                101,
                51,
                &BTreeMap::new(),
                &[],
                &mut out,
            )
            .unwrap();

        let img = out.into_image_rgba8().unwrap();
        // Center (lon=0) should see camera 0 (red).
        assert_eq!(img.get_pixel(50, 25).0[0], 255);
        assert_eq!(img.get_pixel(50, 25).0[1], 0);

        // Left edge (lon=-pi) should see camera 1 (green).
        assert_eq!(img.get_pixel(0, 25).0[0], 0);
        assert_eq!(img.get_pixel(0, 25).0[1], 255);

        // Mask camera 1 out entirely -> left edge becomes black (camera 0 cannot see behind).
        let mut masks = BTreeMap::new();
        masks.insert(
            1,
            MaskImage::new(64, 32, [255, 0, 0].repeat(64 * 32)).unwrap(),
        );
        let mut out2 = InMemoryTiledOutput::default();
        renderer
            .render(
                &images,
                &cams,
                Projection::Spherical,
                101,
                51,
                &masks,
                &[],
                &mut out2,
            )
            .unwrap();
        let img2 = out2.into_image_rgba8().unwrap();
        assert_eq!(img2.get_pixel(0, 25).0[0], 0);
        assert_eq!(img2.get_pixel(0, 25).0[1], 0);
        assert_eq!(img2.get_pixel(0, 25).0[2], 0);
    }

    #[test]
    fn render_single_source_outputs_transparent_outside_visibility() {
        let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([255, 0, 0, 255]),
        ));
        let green = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([0, 255, 0, 255]),
        ));
        let images = vec![red, green];
        let cams = vec![cam_yaw(0.0, 50.0), cam_yaw(std::f64::consts::PI, 50.0)];

        let editor = crate::panorama::EditorState {
            output_width: 101,
            output_height: 51,
            projection: Projection::Spherical,
            ..crate::panorama::EditorState::default()
        };

        let img0 =
            render_single_source_rgba8(&images, &cams, &editor, &BTreeMap::new(), 0, "z").unwrap();
        // Center (lon=0) visible in cam 0.
        assert_eq!(img0.get_pixel(50, 25).0, [255, 0, 0, 255]);
        // Left edge (lon=-pi) not visible in cam 0.
        assert_eq!(img0.get_pixel(0, 25).0[3], 0);

        let img1 =
            render_single_source_rgba8(&images, &cams, &editor, &BTreeMap::new(), 1, "z").unwrap();
        // Left edge visible in cam 1.
        assert_eq!(img1.get_pixel(0, 25).0, [0, 255, 0, 255]);
        // Center not visible in cam 1.
        assert_eq!(img1.get_pixel(50, 25).0[3], 0);

        // Mask cam 1 out => left edge becomes transparent.
        let mut masks = BTreeMap::new();
        masks.insert(
            1,
            MaskImage::new(64, 32, [255, 0, 0].repeat(64 * 32)).unwrap(),
        );
        let img1m = render_single_source_rgba8(&images, &cams, &editor, &masks, 1, "z").unwrap();
        assert_eq!(img1m.get_pixel(0, 25).0[3], 0);
    }

    /// The photometry single-source view must reject mismatched image/camera
    /// counts with the same error as the plain variant (which indexes
    /// `cameras[source_index]` only after the length check) instead of
    /// panicking when `source_index` is within `images` but past `cameras`.
    #[test]
    fn render_single_source_photometry_rejects_camera_length_mismatch() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([255, 0, 0, 255]),
        ));
        // Two images, one camera, source_index 1: inside `images`, outside
        // `cameras` — the un-checked index that used to panic.
        let images = vec![img.clone(), img];
        let cams = vec![cam_yaw(0.0, 50.0)];
        let editor = crate::panorama::EditorState {
            output_width: 101,
            output_height: 51,
            projection: Projection::Spherical,
            ..crate::panorama::EditorState::default()
        };

        let err = render_single_source_rgba8_with_photometry(
            &images,
            &cams,
            &editor,
            &BTreeMap::new(),
            1,
            "z",
            None,
            None,
        )
        .unwrap_err();
        match err {
            TiledOutputError::InvalidInput { message } => {
                assert!(
                    message.contains("images/cameras length mismatch"),
                    "unexpected message: {message}"
                );
            }
            other => panic!("expected InvalidInput, got {other:?}"),
        }
    }

    /// The single-source detail view carries the source's own alpha as
    /// coverage — a transparent source pixel renders transparent (never
    /// opaque garbage RGB).
    #[test]
    fn render_single_source_carries_source_alpha() {
        // Left half opaque red, right half alpha-0 garbage magenta.
        let mut src = image::RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255]));
        for y in 0..32 {
            for x in 32..64 {
                src.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
            }
        }
        let images = vec![DynamicImage::ImageRgba8(src)];
        let cams = vec![cam_yaw(0.0, 50.0)];
        let editor = crate::panorama::EditorState {
            output_width: 101,
            output_height: 51,
            projection: Projection::Spherical,
            ..crate::panorama::EditorState::default()
        };

        let img =
            render_single_source_rgba8(&images, &cams, &editor, &BTreeMap::new(), 0, "z").unwrap();
        // The source projects to canvas x ≈ [46, 54] (f=50 on a full
        // spherical 101px canvas); its opaque left half is the left part of
        // that band.
        let center = img.get_pixel(48, 25).0;
        assert_eq!(center[3], 255, "opaque source side stays opaque");
        assert!(center[0] > 200 && center[1] < 60);
        // The alpha-0 half (canvas x ≈ [51, 54]) is transparent, not opaque
        // garbage magenta.
        let mut saw_transparent = false;
        for x in 51..55 {
            let p = img.get_pixel(x, 25).0;
            if p[3] == 0 {
                assert_eq!(p[0], 0, "transparent pixel carries zero-fill RGB");
                saw_transparent = true;
            }
        }
        assert!(saw_transparent, "the alpha-0 half must render transparent");
        // No magenta anywhere on the row.
        for x in 0..101 {
            let p = img.get_pixel(x, 25).0;
            assert!(
                !(i32::from(p[0]) > i32::from(p[1]) + 20 && i32::from(p[2]) > i32::from(p[1]) + 20),
                "garbage RGB leaked at x={x}: {:?}",
                p
            );
        }

        // The photometry variant behaves the same.
        let gains = vec![crate::photometric::exposure::ImageGain::default()];
        let img2 = render_single_source_rgba8_with_photometry(
            &images,
            &cams,
            &editor,
            &BTreeMap::new(),
            0,
            "z",
            Some(&gains),
            None,
        )
        .unwrap();
        let mut saw_transparent = false;
        for x in 51..55 {
            if img2.get_pixel(x, 25).0[3] == 0 {
                saw_transparent = true;
            }
        }
        assert!(
            saw_transparent,
            "photometry variant must carry source alpha"
        );
    }

    /// The baseline feather renderer treats source alpha as coverage —
    /// an alpha-0 region is not a sample, so it neither contributes garbage
    /// RGB nor darkens the other image's overlap; fully-opaque inputs are
    /// byte-identical (covered by the golden hashes).
    #[test]
    fn baseline_renderer_excludes_transparent_samples() {
        let a = image::RgbaImage::from_pixel(64, 32, image::Rgba([128, 128, 128, 255]));
        let mut b = image::RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 255, 0]));
        // B opaque green everywhere except its central square, which is
        // alpha-0 garbage magenta.
        for y in 0..32 {
            for x in 0..64 {
                if (8..24).contains(&y) && (16..48).contains(&x) {
                    b.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
                } else {
                    b.put_pixel(x, y, image::Rgba([0, 255, 0, 255]));
                }
            }
        }
        let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
        let cams = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
        let renderer = CpuFeatherRenderer {
            tile_size: 64,
            plane_axis: "z".to_string(),
        };
        let mut out = InMemoryTiledOutput::default();
        renderer
            .render(
                &images,
                &cams,
                Projection::Spherical,
                201,
                101,
                &BTreeMap::new(),
                &[],
                &mut out,
            )
            .unwrap();
        let img = out.into_image_rgba8().unwrap();
        for p in img.pixels() {
            let [r, g, b, _] = p.0;
            assert!(
                !(i32::from(r) > i32::from(g) + 20 && i32::from(b) > i32::from(g) + 20),
                "alpha-0 garbage RGB must never blend into the baseline render"
            );
        }
    }

    #[test]
    fn tiled_renderer_rejects_wrong_mask_dimensions() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([10, 20, 30, 255]),
        ));
        let images = vec![img.clone(), img];
        let cams = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];

        let mut masks = BTreeMap::new();
        masks.insert(0, MaskImage::new(1, 1, vec![255, 0, 0]).unwrap());

        let renderer = CpuFeatherRenderer {
            tile_size: 8,
            plane_axis: "z".to_string(),
        };
        let mut out = InMemoryTiledOutput::default();
        let err = renderer
            .render(
                &images,
                &cams,
                Projection::Spherical,
                64,
                32,
                &masks,
                &[],
                &mut out,
            )
            .unwrap_err();

        assert!(format!("{err}").contains("mask for image"));
    }

    #[test]
    fn single_source_photometry_applies_vignetting_per_sample() {
        // Constant gray source rendered through an identity pinhole camera. The
        // photometry-aware single-source view must apply vignetting per sample
        // (like the quality render): ~no change at the image center, visible
        // falloff toward the rim.
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            64,
            image::Rgba([200, 200, 200, 255]),
        ));
        let cams = vec![cam_yaw(0.0, 40.0)];
        let editor = crate::panorama::EditorState {
            projection: Projection::Rectilinear,
            output_width: 32,
            output_height: 32,
            rectilinear_hfov_deg: Some(90.0),
            ..Default::default()
        };
        let empty_masks = BTreeMap::new();

        let vignetting = crate::photometric::vignetting::VignettingResult {
            by_lens_group: [(
                "g0".to_string(),
                crate::photometric::vignetting::VignettingParams {
                    enabled: true,
                    terms: 2,
                    b1: 1.0,
                    b2: 0.0,
                    b3: 0.0,
                    strength: 1.0,
                    saturation_threshold: 0.999,
                    regularization: Default::default(),
                },
            )]
            .into_iter()
            .collect(),
            image_lens_group_ids: vec!["g0".to_string()],
            warnings: Vec::new(),
        };

        let plain = render_single_source_rgba8(
            std::slice::from_ref(&img),
            &cams,
            &editor,
            &empty_masks,
            0,
            "z",
        )
        .unwrap();
        let corrected = render_single_source_rgba8_with_photometry(
            &[img],
            &cams,
            &editor,
            &empty_masks,
            0,
            "z",
            None,
            Some(&vignetting),
        )
        .unwrap();

        // Center of the 32x32 view maps near the image center (r_norm ~ 0).
        let center_diff =
            (plain.get_pixel(16, 16).0[0] as i32) - (corrected.get_pixel(16, 16).0[0] as i32);
        assert!(center_diff.abs() <= 2, "center diff {center_diff}");
        // Corner of the view maps toward the image rim (r_norm ~ 0.4+):
        // correction divides by v(r) = exp(r^2) > 1, so the value drops.
        let corner_plain = plain.get_pixel(4, 4).0[0];
        let corner_fixed = corrected.get_pixel(4, 4).0[0];
        assert!(
            corner_fixed < corner_plain,
            "expected vignetting falloff at the rim: {corner_plain} -> {corner_fixed}"
        );
    }
}

#[cfg(test)]
mod mask_fill_hardness_tests {
    use super::*;

    /// An 80x80 mask with a 60x50 zero block in the red channel on a 255
    /// background: filling the block exercises the rim falloff on a region
    /// with a known, rectangular boundary, with room for a 20px rim along
    /// the seed row (the vertical rims stay >20px away from it).
    fn block_mask() -> MaskImage {
        let mut m = MaskImage::new_empty(80, 80);
        for y in 0..80 {
            for x in 0..80 {
                m.values[(y * 80 + x) * 3] = 255;
            }
        }
        for y in 15..65 {
            for x in 10..70 {
                m.values[(y * 80 + x) * 3] = 0;
            }
        }
        m
    }

    fn red(m: &MaskImage, x: usize, y: usize) -> u8 {
        m.values[(y * m.width as usize + x) * 3]
    }

    #[test]
    fn soft_brush_alpha_profile_matches_draw_brush_math() {
        // Anchors: plateau at/below h, 0 past the edge, linear in between.
        assert_eq!(soft_brush_alpha(0.0, 0.5), 1.0);
        assert_eq!(soft_brush_alpha(0.5, 0.5), 1.0);
        assert_eq!(soft_brush_alpha(0.75, 0.5), 0.5);
        assert_eq!(soft_brush_alpha(1.0, 0.5), 0.0);
        // Hardness 1 = hard disc: the edge pixel itself is inside the
        // plateau (draw_brush paints d == r fully); only t > h yields 0.
        assert_eq!(soft_brush_alpha(1.0, 1.0), 1.0);
        assert_eq!(soft_brush_alpha(1.5, 1.0), 0.0);
        assert_eq!(soft_brush_alpha(0.5, 0.0), 0.5);
        // Equivalent to draw_brush's unnormalized `(r - d) / (r - hard_r)`.
        let (r, hard_r) = (10.0f64, 4.0f64);
        let d = 7.0f64;
        let expected = (r - d) / (r - hard_r);
        assert!((soft_brush_alpha(d / r, hard_r / r) - expected).abs() < 1e-12);
    }

    #[test]
    fn fill_hard_is_byte_identical_to_the_legacy_flood() {
        // h = 1: every region pixel carries the fill value directly (the
        // historical hard flood), and non-region pixels are untouched.
        let mut m = block_mask();
        let filled = m.flood_fill_region(40, 40, 0, 128, 1.0).expect("fill ok");
        assert_eq!(filled, 60 * 50);
        for y in 15..65 {
            for x in 10..70 {
                assert_eq!(red(&m, x, y), 128, "({x},{y})");
            }
        }
        // Background (still 255, not the target 0) untouched.
        assert_eq!(red(&m, 0, 0), 255);
        assert_eq!(red(&m, 79, 39), 255);

        // Byte-identity against the pre-hardness scanline flood semantics:
        // compare against a manually-run legacy flood on the same input.
        let mut legacy = block_mask();
        let w = legacy.width as usize;
        let target = legacy.values[(40 * w + 40) * 3];
        let mut stack = vec![(40usize, 40usize)];
        while let Some((x, y)) = stack.pop() {
            if legacy.values[(y * w + x) * 3] != target {
                continue;
            }
            let mut x0 = x;
            while x0 > 0 && legacy.values[(y * w + x0 - 1) * 3] == target {
                x0 -= 1;
            }
            let mut x1 = x;
            while x1 + 1 < 80 && legacy.values[(y * w + x1 + 1) * 3] == target {
                x1 += 1;
            }
            for sx in x0..=x1 {
                legacy.values[(y * w + sx) * 3] = 128;
                if y > 0 && legacy.values[((y - 1) * w + sx) * 3] == target {
                    stack.push((sx, y - 1));
                }
                if y + 1 < 80 && legacy.values[((y + 1) * w + sx) * 3] == target {
                    stack.push((sx, y + 1));
                }
            }
        }
        assert_eq!(m.values, legacy.values, "h=1 must be byte-identical");
    }

    #[test]
    fn fill_soft_zero_hardness_fades_monotonically_from_the_rim() {
        // h = 0: the full 20px rim fades linearly with city-block distance
        // from the region boundary (alpha = soft_brush_alpha(1 - d/20, 0)),
        // saturating once the rim is cleared. Along the seed row (y=40) the
        // horizontal rims are the nearest boundary (top/bottom are 24-25px
        // away), so x-depth is the distance.
        let mut m = block_mask();
        m.flood_fill_region(40, 40, 0, 255, 0.0).expect("fill ok");

        let expected = |depth: u32| {
            (255.0f64 * soft_brush_alpha(1.0 - (depth as f64) / MASK_FILL_SOFT_RIM_PX, 0.0)).round()
                as u8
        };
        // Depth 0 (rim pixel) is untouched (alpha 0).
        assert_eq!(red(&m, 10, 40), expected(0));
        assert_eq!(expected(0), 0);
        // Monotone rise across the whole rim, exact quantized values at the
        // sampled depths (the profile itself is anchored by the
        // soft_brush_alpha test above).
        let mut prev = 0u8;
        for d in 0..=21u32 {
            let v = red(&m, (10 + d as usize).min(69), 40);
            let want = if d >= 20 { 255 } else { expected(d) };
            assert_eq!(v, want, "depth {d}");
            assert!(v >= prev, "depth {d}: {v} >= {prev}");
            prev = v;
        }
        // Beyond the rim: fully hard; the opposite rim pixel stays untouched.
        assert_eq!(red(&m, 40, 40), 255);
        assert_eq!(red(&m, 69, 40), expected(0));
    }

    #[test]
    fn fill_middle_hardness_is_monotone_between_hard_and_soft() {
        // For every distance d, h=0.5's rim (10px) must produce values
        // between the hard flood (always 255) and the h=0 flood (20px rim:
        // strictly smaller alpha for d < 10), and be itself monotone in d.
        let mut hard = block_mask();
        hard.flood_fill_region(40, 40, 0, 255, 1.0).unwrap();
        let mut mid = block_mask();
        mid.flood_fill_region(40, 40, 0, 255, 0.5).unwrap();
        let mut soft = block_mask();
        soft.flood_fill_region(40, 40, 0, 255, 0.0).unwrap();

        for d in 0..12usize {
            let (hi, mi, lo) = (
                red(&hard, 10 + d, 40),
                red(&mid, 10 + d, 40),
                red(&soft, 10 + d, 40),
            );
            assert!(mi <= hi, "depth {d}: mid {mi} <= hard {hi}");
            assert!(mi >= lo, "depth {d}: mid {mi} >= soft {lo}");
        }
        // Monotone in distance (10px rim: depth 10 already saturates).
        let mut prev = 0u8;
        for d in 0..=11usize {
            let v = red(&mid, 10 + d, 40);
            assert!(v >= prev, "depth {d}: {v} >= {prev}");
            prev = v;
        }
        assert_eq!(red(&mid, 20, 40), 255, "beyond the 10px rim: fully hard");
    }

    #[test]
    fn fill_rejects_bad_channel_and_seed_and_noop_when_equal() {
        let mut m = block_mask();
        assert!(m.flood_fill_region(0, 0, 2, 255, 1.0).is_err());
        assert!(m.flood_fill_region(80, 0, 0, 255, 1.0).is_err());
        assert!(m.flood_fill_region(0, 80, 0, 255, 1.0).is_err());
        // Seed already carries the fill value (the background is 255):
        // nothing to do.
        assert_eq!(m.flood_fill_region(0, 0, 0, 255, 1.0).unwrap(), 0);
    }
}
