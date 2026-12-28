use serde::{Deserialize, Serialize};

use crate::types::Projection;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectionSettingsV1 {
    /// Compression for equirectangular (Spherical) projection.
    ///
    /// Semantics: `0.0` = no compression (default), `1.0` = maximum compression.
    #[serde(default)]
    pub equirectangular_compression: f64,

    /// Compression for cylindrical projection.
    #[serde(default)]
    pub cylindrical_compression: f64,

    /// Compression for mercator projection.
    #[serde(default)]
    pub mercator_compression: f64,

    /// Compression for vedutismo projection.
    #[serde(default)]
    pub vedutismo_compression: f64,
}

impl Default for ProjectionSettingsV1 {
    fn default() -> Self {
        Self {
            equirectangular_compression: 0.0,
            cylindrical_compression: 0.0,
            mercator_compression: 0.0,
            vedutismo_compression: 0.0,
        }
    }
}

impl ProjectionSettingsV1 {
    pub fn clamp_sane(&mut self) {
        let clamp01 = |v: &mut f64| {
            if !v.is_finite() {
                *v = 0.0;
            }
            *v = v.clamp(0.0, 1.0);
        };
        clamp01(&mut self.equirectangular_compression);
        clamp01(&mut self.cylindrical_compression);
        clamp01(&mut self.mercator_compression);
        clamp01(&mut self.vedutismo_compression);
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl CropRect {
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

pub fn clamp_crop_rect_to_base(rect: CropRect, base_w: u32, base_h: u32) -> Option<CropRect> {
    if base_w == 0 || base_h == 0 {
        return None;
    }
    let x0 = rect.x.min(base_w.saturating_sub(1));
    let y0 = rect.y.min(base_h.saturating_sub(1));
    let x1 = rect.x.saturating_add(rect.width).min(base_w);
    let y1 = rect.y.saturating_add(rect.height).min(base_h);
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    if w == 0 || h == 0 {
        None
    } else {
        Some(CropRect {
            x: x0,
            y: y0,
            width: w,
            height: h,
        })
    }
}

/// Scale a crop rectangle defined in `from_w x from_h` base coordinates to the new
/// `to_w x to_h` base coordinates.
pub fn scale_crop_rect(
    rect: CropRect,
    from_w: u32,
    from_h: u32,
    to_w: u32,
    to_h: u32,
) -> Option<CropRect> {
    if from_w == 0 || from_h == 0 || to_w == 0 || to_h == 0 {
        return None;
    }
    let sx = (to_w as f64) / (from_w as f64);
    let sy = (to_h as f64) / (from_h as f64);
    let x = ((rect.x as f64) * sx).round().clamp(0.0, (to_w - 1) as f64) as u32;
    let y = ((rect.y as f64) * sy).round().clamp(0.0, (to_h - 1) as f64) as u32;

    let x2 = ((rect.x.saturating_add(rect.width) as f64) * sx)
        .round()
        .clamp(0.0, to_w as f64) as u32;
    let y2 = ((rect.y.saturating_add(rect.height) as f64) * sy)
        .round()
        .clamp(0.0, to_h as f64) as u32;

    let w = x2.saturating_sub(x);
    let h = y2.saturating_sub(y);
    clamp_crop_rect_to_base(
        CropRect {
            x,
            y,
            width: w,
            height: h,
        },
        to_w,
        to_h,
    )
}

/// Compute a conservative auto-crop rectangle from an RGBA8 image's alpha channel.
///
/// Returns `None` if no pixels meet the alpha threshold.
pub fn auto_crop_rect_from_rgba8_alpha(
    rgba: &[u8],
    width: u32,
    height: u32,
    alpha_threshold: u8,
) -> Option<CropRect> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba.len() != expected {
        return None;
    }
    let mut min_x: u32 = width;
    let mut min_y: u32 = height;
    let mut max_x: u32 = 0;
    let mut max_y: u32 = 0;
    let mut any = false;
    for y in 0..height {
        for x in 0..width {
            let i = ((y as usize) * (width as usize) + (x as usize)) * 4 + 3;
            if rgba[i] >= alpha_threshold {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    Some(CropRect {
        x: min_x,
        y: min_y,
        width: max_x.saturating_sub(min_x).saturating_add(1),
        height: max_y.saturating_sub(min_y).saturating_add(1),
    })
}

/// Alpha from which a pixel counts as covered for a clean crop: the blend can
/// leave a covered pixel a step or two below opaque.
const CLEAN_ALPHA: u8 = 250;

/// The largest rectangle without a transparent pixel, or with `aspect` (width
/// to height) the largest of that shape. Linear in the number of pixels: every
/// rectangle that cannot grow ends at some row as a bar of the histogram of
/// covered columns, and a rectangle of a given shape lies inside one of those.
pub fn clean_crop_rect_from_rgba8_alpha(
    rgba: &[u8],
    width: u32,
    height: u32,
    aspect: Option<[f64; 2]>,
) -> Option<CropRect> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if expected == 0 || rgba.len() != expected {
        return None;
    }
    let score = |w: u32, h: u32| {
        let (w, h) = (f64::from(w), f64::from(h));
        let fitting = aspect.map_or(0.0, |[a, b]| (w * b).min(h * a));
        (fitting, w * h)
    };
    let mut best: Option<((f64, f64), CropRect)> = None;
    let mut heights = vec![0u32; width as usize];
    // Bars that can still grow to the right: first column and height.
    let mut open: Vec<(u32, u32)> = Vec::new();
    for (y, row) in (0..height).zip(rgba.chunks_exact(width as usize * 4)) {
        for (bar, pixel) in heights.iter_mut().zip(row.as_chunks::<4>().0) {
            *bar = if pixel[3] >= CLEAN_ALPHA { *bar + 1 } else { 0 };
        }
        open.clear();
        for x in 0..=width {
            let bar = heights.get(x as usize).copied().unwrap_or(0);
            let mut start = x;
            while let Some(&(from, h)) = open.last().filter(|(_, h)| *h >= bar) {
                open.pop();
                start = from;
                let found = score(x - from, h);
                if h > 0 && best.is_none_or(|(s, _)| found > s) {
                    let rect = CropRect {
                        x: from,
                        y: y + 1 - h,
                        width: x - from,
                        height: h,
                    };
                    best = Some((found, rect));
                }
            }
            open.push((start, bar));
        }
    }
    let (_, rect) = best?;
    Some(match aspect {
        Some(aspect) => shape_inside(rect, aspect),
        None => rect,
    })
}

/// The largest rectangle of the shape `aspect` in the middle of `rect`.
pub fn shape_inside(rect: CropRect, [a, b]: [f64; 2]) -> CropRect {
    let (w, h) = (f64::from(rect.width), f64::from(rect.height));
    // The small addend keeps an exact fit from rounding down.
    let width = ((h * a / b + 1e-6).floor().min(w) as u32).max(1);
    let height = ((w * b / a + 1e-6).floor().min(h) as u32).max(1);
    CropRect {
        x: rect.x + (rect.width - width) / 2,
        y: rect.y + (rect.height - height) / 2,
        width,
        height,
    }
}

/// The smallest rectangle of the shape `aspect` around `rect`, moved into the
/// canvas; the largest of that shape there when it does not fit.
pub fn shape_around(rect: CropRect, [a, b]: [f64; 2], base_w: u32, base_h: u32) -> CropRect {
    let (w, h) = (f64::from(rect.width), f64::from(rect.height));
    let width = (h * a / b).ceil().max(w);
    let height = (w * b / a).ceil().max(h);
    if width > f64::from(base_w) || height > f64::from(base_h) {
        let canvas = CropRect {
            x: 0,
            y: 0,
            width: base_w,
            height: base_h,
        };
        let shape = shape_inside(canvas, [a, b]);
        return centred_on(rect, shape.width, shape.height, base_w, base_h);
    }
    centred_on(rect, width as u32, height as u32, base_w, base_h)
}

fn centred_on(rect: CropRect, width: u32, height: u32, base_w: u32, base_h: u32) -> CropRect {
    let place = |from: u32, length: u32, new: u32, base: u32| {
        (i64::from(from) + (i64::from(length) - i64::from(new)) / 2).clamp(0, i64::from(base - new))
            as u32
    };
    CropRect {
        x: place(rect.x, rect.width, width, base_w),
        y: place(rect.y, rect.height, height, base_h),
        width,
        height,
    }
}

/// [`scale_crop_rect`] for a clean crop: rounded inwards, and one source pixel
/// smaller at each side that is not the canvas edge when scaling up, because a
/// covered pixel says nothing about the finer ones up to its rim.
pub fn scale_crop_rect_inwards(
    rect: CropRect,
    from: (u32, u32),
    to: (u32, u32),
) -> Option<CropRect> {
    let axis = |start: u32, length: u32, from: u32, to: u32| {
        let scale = f64::from(to) / f64::from(from.max(1));
        let inset = if scale > 1.0 { scale } else { 0.0 };
        let end = start + length;
        let low = if start == 0 {
            0.0
        } else {
            (f64::from(start) * scale + inset).ceil()
        };
        let high = if end >= from {
            f64::from(to)
        } else {
            (f64::from(end) * scale - inset).floor()
        };
        (high > low).then_some((low as u32, (high - low) as u32))
    };
    let (x, width) = axis(rect.x, rect.width, from.0, to.0)?;
    let (y, height) = axis(rect.y, rect.height, from.1, to.1)?;
    Some(CropRect {
        x,
        y,
        width,
        height,
    })
}

/// The part of the base canvas the cameras cover in the present view of
/// `editor`, for a view that was not framed automatically.
pub fn covered_crop(
    editor: &EditorState,
    cameras: &[crate::types::CameraPose],
    image_sizes: &[(u32, u32)],
) -> Option<CropRect> {
    use crate::render as warp;
    let mut whole = editor.clone();
    whole.crop_rect = None;
    let (base_w, base_h) = whole.base_size();
    let view = rotation_matrix_from_yaw_pitch_roll_deg(
        whole.global_yaw_deg,
        whole.global_pitch_deg,
        whole.global_roll_deg,
    )
    .transpose();
    let rotations: Vec<_> = cameras.iter().map(warp::camera_rotation_matrix).collect();
    // Finer than a preview, and a photo is hundreds of cells wide.
    let step = (base_w.max(base_h) / 1024).max(1);
    let mut found: Option<[u32; 4]> = None;
    for y in (0..base_h).step_by(step as usize) {
        for x in (0..base_w).step_by(step as usize) {
            let ray = warp::world_direction_for_output_with_editor(&whole, &view, x, y);
            let seen = (cameras.iter().zip(&rotations).zip(image_sizes)).any(
                |((camera, rotation), &(w, h))| {
                    warp::project_world_dir_to_pixel(rotation, camera, w, h, ray, "z").is_some()
                },
            );
            if seen {
                let [x0, y0, x1, y1] = found.get_or_insert([x, y, x, y]);
                (*x0, *x1) = ((*x0).min(x), (*x1).max(x));
                *y1 = y;
                *y0 = (*y0).min(y);
            }
        }
    }
    let [x0, y0, x1, y1] = found?;
    let (x, y) = ((x0 + 1).saturating_sub(step), (y0 + 1).saturating_sub(step));
    Some(CropRect {
        x,
        y,
        width: (x1 + step).min(base_w) - x,
        height: (y1 + step).min(base_h) - y,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditorState {
    /// Global rotation applied AFTER BA, before final render.
    pub global_yaw_deg: f64,
    pub global_pitch_deg: f64,
    pub global_roll_deg: f64,

    pub projection: Projection,

    /// Projection-specific parameters.
    #[serde(default)]
    pub projection_settings: ProjectionSettingsV1,

    /// Crop rectangle in base output coordinates.
    #[serde(default)]
    pub crop_rect: Option<CropRect>,

    /// View-center shift in normalized base output coordinates.
    ///
    /// This is applied before the yaw/pitch/roll rotation, and is intended to support
    /// “pan/center” controls where the user can shift the projection center
    /// without changing the global orientation.
    ///
    /// Units:
    /// - `view_offset_u`: horizontal shift in “u” units, where 1.0 is a full wrap for
    ///   wrap-around projections (equirectangular/cylindrical/mercator/vedutismo).
    /// - `view_offset_v`: vertical shift in “v” units, where 1.0 is the full image height.
    ///
    /// Defaults to 0.0 (no shift).
    #[serde(default)]
    pub view_offset_u: f64,
    #[serde(default)]
    pub view_offset_v: f64,

    pub output_width: u32,
    pub output_height: u32,

    /// Horizontal FOV in degrees for rectilinear projection.
    /// If omitted, defaults to 90.0.
    #[serde(default)]
    pub rectilinear_hfov_deg: Option<f64>,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            global_yaw_deg: 0.0,
            global_pitch_deg: 0.0,
            global_roll_deg: 0.0,
            projection: Projection::Spherical,
            projection_settings: ProjectionSettingsV1::default(),
            crop_rect: None,
            view_offset_u: 0.0,
            view_offset_v: 0.0,
            output_width: 2048,
            output_height: 1024,
            rectilinear_hfov_deg: Some(90.0),
        }
    }
}

/// Compute an “auto-center” yaw (in degrees) from a rendered panorama preview.
///
/// The returned yaw value is intended to place the seam (x=0 wrap boundary) in a visually
/// “safe” column region:
/// - If the panorama is *partial* (has a substantial run of transparent columns), the seam is
///   placed at the middle of the widest transparent run to avoid splitting the content.
/// - If the panorama is *full 360* (no transparent run), the seam is placed at the lowest
///   discontinuity boundary between adjacent columns.
///
/// This is deterministic and depends only on the provided RGBA buffer.
pub fn auto_center_yaw_deg_from_rgba8(
    rgba: &[u8],
    width: u32,
    height: u32,
    alpha_threshold: u8,
) -> Option<f64> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba.len() != expected || width < 2 || height < 1 {
        return None;
    }

    let w = width as usize;
    let h = height as usize;

    // Per-column alpha occupancy.
    let mut occ: Vec<f64> = vec![0.0; w];
    for (x, occ_x) in occ.iter_mut().enumerate() {
        let mut count: usize = 0;
        for y in 0..h {
            let i = (y * w + x) * 4 + 3;
            if rgba[i] >= alpha_threshold {
                count += 1;
            }
        }
        *occ_x = (count as f64) / (h as f64);
    }

    // Heuristic: consider a column “empty” if it is mostly transparent.
    let empty_thresh = 0.02f64; // 2% of rows
    let is_empty = |x: usize| occ[x] <= empty_thresh;

    // Find longest empty run, considering wrap-around.
    let min_run = ((w as f64) * 0.03).round() as usize; // ~3% of width
    let min_run = min_run.max(2).min(w);
    let mut best_start: usize = 0;
    let mut best_len: usize = 0;
    {
        // Duplicate scan for wrap. Limit to at most 2*w steps.
        let mut cur_start: usize = 0;
        let mut cur_len: usize = 0;
        for i in 0..(2 * w) {
            let x = i % w;
            if is_empty(x) {
                if cur_len == 0 {
                    cur_start = i;
                }
                cur_len += 1;
                if cur_len > best_len {
                    best_len = cur_len;
                    best_start = cur_start;
                }
            } else {
                cur_len = 0;
            }
        }
        best_len = best_len.min(w);
        best_start %= w;
    }

    let seam_col: usize = if best_len >= min_run && best_len < w {
        // Partial pano: use center of the largest empty run.
        (best_start + best_len / 2) % w
    } else {
        // Full 360: find the smallest adjacent-column discontinuity.
        // Compute mean absolute RGB difference across each boundary.
        let mut best_boundary: usize = 0;
        let mut best_cost: f64 = f64::INFINITY;

        for x in 0..w {
            let x0 = (x + w - 1) % w;
            let x1 = x;
            let mut sum: f64 = 0.0;
            let mut n: usize = 0;
            for y in 0..h {
                let i0 = (y * w + x0) * 4;
                let i1 = (y * w + x1) * 4;
                let a0 = rgba[i0 + 3];
                let a1 = rgba[i1 + 3];
                if a0 < alpha_threshold || a1 < alpha_threshold {
                    continue;
                }
                for c in 0..3 {
                    sum += (rgba[i0 + c] as f64 - rgba[i1 + c] as f64).abs();
                }
                n += 1;
            }
            let cost = if n == 0 {
                f64::INFINITY
            } else {
                sum / (n as f64)
            };
            if cost < best_cost {
                best_cost = cost;
                best_boundary = x;
            }
        }

        best_boundary
    };

    // Convert seam column to yaw such that the chosen seam column maps to x=0.
    // The equirectangular mapping uses u = x/(width-1), lon = (u-0.5)*360.
    let denom = (width.max(2) - 1) as f64;
    let u = (seam_col as f64) / denom;
    let lon_deg = (u - 0.5) * 360.0;
    let mut yaw = -180.0 - lon_deg;
    // Normalize to (-180, 180].
    while yaw <= -180.0 {
        yaw += 360.0;
    }
    while yaw > 180.0 {
        yaw -= 360.0;
    }
    Some(yaw)
}

impl EditorState {
    pub fn base_size(&self) -> (u32, u32) {
        (self.output_width, self.output_height)
    }

    pub fn output_size(&self) -> (u32, u32) {
        if let Some(r) = self.crop_rect {
            (r.width, r.height)
        } else {
            (self.output_width, self.output_height)
        }
    }

    pub fn crop_offset(&self) -> (u32, u32) {
        if let Some(r) = self.crop_rect {
            (r.x, r.y)
        } else {
            (0, 0)
        }
    }

    pub fn rectilinear_hfov_deg_or_default(&self) -> f64 {
        let v = self.rectilinear_hfov_deg.unwrap_or(90.0);
        if v.is_finite() && v > 1e-6 {
            v
        } else {
            90.0
        }
    }

    pub fn projection_settings_clamped(&self) -> ProjectionSettingsV1 {
        let mut s = self.projection_settings.clone();
        s.clamp_sane();
        s
    }
}

pub fn rotation_matrix_from_yaw_pitch_roll_deg(
    yaw_deg: f64,
    pitch_deg: f64,
    roll_deg: f64,
) -> nalgebra::Matrix3<f64> {
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let roll = roll_deg.to_radians();

    // Right-handed world: +Z forward, +X right, +Y up.
    //
    // Apply yaw (Y axis), then pitch (X axis), then roll (Z axis).
    // This yields a deterministic and intuitive "panorama view" rotation.
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let (sr, cr) = roll.sin_cos();

    let r_yaw = nalgebra::Matrix3::new(cy, 0.0, sy, 0.0, 1.0, 0.0, -sy, 0.0, cy);
    let r_pitch = nalgebra::Matrix3::new(1.0, 0.0, 0.0, 0.0, cp, -sp, 0.0, sp, cp);
    let r_roll = nalgebra::Matrix3::new(cr, -sr, 0.0, sr, cr, 0.0, 0.0, 0.0, 1.0);

    r_yaw * r_pitch * r_roll
}

/// Boundary samples per footprint edge consumed by the framing coverage fit.
const FRAMING_EDGE_SAMPLES: usize = 16;
/// Coverage raster resolution used to fit the framed window (cells across the
/// content bounding box). The fit only needs relative densities, so a fixed
/// grid keeps the pass deterministic and cheap.
const FRAMING_GRID_COLS: usize = 512;
const FRAMING_GRID_ROWS: usize = 256;
/// A boundary row/column is trimmed when its covered-cell count falls below
/// this fraction of the window's busiest row/column. Low enough that real
/// footprint columns (which span most of the window height) survive; high
/// enough to shave rolled-corner bands whose columns hold only a sliver of
/// content.
const FRAMING_TRIM_FRACTION: f64 = 0.08;
/// Upper bound on trim iterations (each pass trims at most one band per side;
/// the loop exits earlier when nothing changes).
const FRAMING_TRIM_MAX_PASSES: usize = 8;
/// Content-loss guard: the trim may discard at most this fraction of ALL
/// covered cells. The trim exists to remove mostly-empty boundary bands; this
/// bound keeps it from eating into real content beyond the corner sacrifice
/// (measured <0.2% on the comparison sets).
const FRAMING_TRIM_MAX_COVERED_LOSS: f64 = 0.005;
/// Pad added around the trimmed content window, as a fraction of the window
/// extent per side (0.5% ~= 30px on a 6000px canvas). Replaces the old fixed
/// 4%-per-side margin.
const FRAMING_PAD_FRACTION: f64 = 0.005;

/// Content window in absolute panorama angle space (radians). `lon_lo` is the
/// window start; the window never wraps (`lon_hi - lon_lo < 2*pi`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContentWindow {
    pub lon_lo: f64,
    pub lon_hi: f64,
    pub lat_lo: f64,
    pub lat_hi: f64,
}

/// Offset of longitude `lon` from the left edge of a window starting at
/// `lon_lo` and `width` wide. A window past half a turn holds content more
/// than pi from its left edge, so the wrap point is the middle of the gap
/// outside the window, not pi.
fn window_offset(lon: f64, lon_lo: f64, width: f64) -> f64 {
    let offset = wrap_pi(lon - lon_lo);
    if offset < -0.5 * (std::f64::consts::TAU - width) {
        offset + std::f64::consts::TAU
    } else {
        offset
    }
}

fn wrap_pi(x: f64) -> f64 {
    let w = (x + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    if w <= -std::f64::consts::PI {
        std::f64::consts::PI
    } else {
        w
    }
}

/// Clip a window-space polygon against the axis-aligned rectangle
/// `[0, w] x [0, h]` (Sutherland-Hodgman). Returns `None` when the polygon is
/// entirely outside.
fn clip_polygon_to_rect(poly: &[(f64, f64)], w: f64, h: f64) -> Option<Vec<(f64, f64)>> {
    let mut out: Vec<(f64, f64)> = poly.to_vec();
    // (axis, bound, keep_ge): keep points whose `axis` coordinate is
    // >= bound (keep_ge) or <= bound.
    let passes = [
        (0usize, 0.0f64, true),
        (0usize, w, false),
        (1usize, 0.0, true),
        (1usize, h, false),
    ];
    for (axis, bound, keep_ge) in passes {
        if out.is_empty() {
            return None;
        }
        let input = std::mem::take(&mut out);
        for i in 0..input.len() {
            let cur = input[i];
            let prev = input[(i + input.len() - 1) % input.len()];
            let cur_in = coord_in(cur, axis, bound, keep_ge);
            let prev_in = coord_in(prev, axis, bound, keep_ge);
            if cur_in {
                if !prev_in {
                    out.push(line_clip_point(prev, cur, axis, bound, keep_ge));
                }
                out.push(cur);
            } else if prev_in {
                out.push(line_clip_point(prev, cur, axis, bound, keep_ge));
            }
        }
    }
    if out.len() < 3 {
        None
    } else {
        Some(out)
    }
}

fn coord_of(p: (f64, f64), axis: usize) -> f64 {
    if axis == 0 {
        p.0
    } else {
        p.1
    }
}

fn coord_in(p: (f64, f64), axis: usize, bound: f64, keep_ge: bool) -> bool {
    let c = coord_of(p, axis);
    if keep_ge {
        c >= bound
    } else {
        c <= bound
    }
}

fn line_clip_point(
    a: (f64, f64),
    b: (f64, f64),
    axis: usize,
    bound: f64,
    keep_ge: bool,
) -> (f64, f64) {
    // Binary-search the crossing (fully deterministic, no division by
    // zero-length segments to special-case).
    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    let at = |t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        if coord_in(at(mid), axis, bound, keep_ge) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at(lo)
}

/// Rasterize window-space polygons into an occupancy grid via scanline
/// even-odd fill (cell-center sampling). Returns (grid, col_counts,
/// row_counts, total_covered).
fn rasterize_footprints(
    polys: &[Vec<(f64, f64)>],
    win_w: f64,
    win_h: f64,
) -> (Vec<u8>, Vec<u32>, Vec<u32>, u64) {
    let cols = FRAMING_GRID_COLS;
    let rows = FRAMING_GRID_ROWS;
    let mut grid = vec![0u8; cols * rows];
    let cw = win_w / cols as f64;
    let ch = win_h / rows as f64;
    for poly in polys {
        // Row-by-row even-odd fill.
        for j in 0..rows {
            let y = (j as f64 + 0.5) * ch;
            let mut xs: Vec<f64> = Vec::new();
            for i in 0..poly.len() {
                let (x0, y0) = poly[i];
                let (x1, y1) = poly[(i + 1) % poly.len()];
                if (y0 <= y && y1 > y) || (y1 <= y && y0 > y) {
                    let t = (y - y0) / (y1 - y0);
                    xs.push(x0 + (x1 - x0) * t);
                }
            }
            if xs.len() < 2 {
                continue;
            }
            xs.sort_by(|a, b| a.total_cmp(b));
            let mut k = 0;
            while k + 1 < xs.len() {
                let xa = (xs[k] / cw).max(0.0);
                let xb = (xs[k + 1] / cw).min(cols as f64);
                let i0 = ((xa - 0.5).ceil().max(0.0)) as usize;
                let i1 = (((xb - 0.5).floor() as usize) + 1).min(cols);
                for i in i0..i1 {
                    grid[j * cols + i] = 1;
                }
                k += 2;
            }
        }
    }
    let mut col_counts = vec![0u32; cols];
    let mut row_counts = vec![0u32; rows];
    let mut total = 0u64;
    for j in 0..rows {
        for i in 0..cols {
            if grid[j * cols + i] != 0 {
                col_counts[i] += 1;
                row_counts[j] += 1;
                total += 1;
            }
        }
    }
    (grid, col_counts, row_counts, total)
}

/// Fit the content window to the footprint coverage.
///
/// The lon/lat bounding box of the footprint samples is refined against a
/// coverage raster: boundary rows/columns whose covered-cell count is a small
/// fraction of the window's busiest row/column are trimmed (they are the
/// rolled-corner and scan bands that no source really covers), and a small
/// fixed pad is added. A content-loss guard bounds the total trim so real
/// content cannot be cropped away (see [`framing_coverage_quality`], which the
/// unit tests assert below).
pub fn framed_content_window(footprints: &[Vec<nalgebra::Vector3<f64>>]) -> Option<ContentWindow> {
    spherical_footprint_window(footprints).map(|(window, _)| window)
}

fn spherical_footprint_window(
    footprints: &[Vec<nalgebra::Vector3<f64>>],
) -> Option<(ContentWindow, f64)> {
    // Absolute lon/lat per sample.
    let mut all_lons: Vec<f64> = Vec::new();
    let mut lat_min = f64::INFINITY;
    let mut lat_max = f64::NEG_INFINITY;
    let mut per_fp: Vec<Vec<(f64, f64)>> = Vec::with_capacity(footprints.len());
    for dirs in footprints {
        if dirs.is_empty() {
            continue;
        }
        let mut pts = Vec::with_capacity(dirs.len());
        for d in dirs {
            let lon = d.x.atan2(d.z);
            let lat =
                d.y.asin()
                    .clamp(-std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
            pts.push((lon, lat));
            all_lons.push(lon);
            lat_min = lat_min.min(lat);
            lat_max = lat_max.max(lat);
        }
        per_fp.push(pts);
    }
    if all_lons.is_empty() || !lat_min.is_finite() || !lat_max.is_finite() {
        return None;
    }

    // Content longitude arc via the largest-gap method: the smallest arc
    // containing all longitudes is the complement of the largest empty gap
    // between sorted longitudes. Correct in ABSOLUTE longitude and handles
    // content straddling the +-180deg seam.
    all_lons.sort_by(|a, b| a.total_cmp(b));
    let n = all_lons.len();
    let mut best_gap = -1.0f64;
    let mut best_gap_after = 0usize;
    for i in 0..n {
        let next = if i + 1 < n {
            all_lons[i + 1]
        } else {
            all_lons[0] + std::f64::consts::TAU
        };
        let g = next - all_lons[i];
        if g > best_gap {
            best_gap = g;
            best_gap_after = i;
        }
    }
    let arc_lo = all_lons[(best_gap_after + 1) % n];
    let arc_width = std::f64::consts::TAU - best_gap;
    if arc_width <= 0.0 || lat_max <= lat_min {
        return None;
    }

    // Window-space polygons (continuous near the arc; each footprint is
    // shifted by its own center so a seam-straddling footprint stays
    // contiguous within the window frame). Y runs top-down (lat_max at row 0).
    let mut win_polys: Vec<Vec<(f64, f64)>> = Vec::with_capacity(per_fp.len());
    for pts in &per_fp {
        let clon = pts[0].0;
        let shift = window_offset(clon, arc_lo, arc_width);
        let poly: Vec<(f64, f64)> = pts
            .iter()
            .map(|&(lon, lat)| (shift + wrap_pi(lon - clon), lat_max - lat))
            .collect();
        if let Some(clipped) = clip_polygon_to_rect(&poly, arc_width, lat_max - lat_min) {
            win_polys.push(clipped);
        }
    }

    let fit = fit_footprint_window(&win_polys, arc_width, lat_max - lat_min);

    let lon_lo = arc_lo + fit.left;
    let lon_hi = arc_lo + fit.right;
    let lat_hi = lat_max - fit.top;
    let lat_lo = lat_max - fit.bottom;
    let pad_lon = (lon_hi - lon_lo) * FRAMING_PAD_FRACTION;
    let pad_lat = (lat_hi - lat_lo) * FRAMING_PAD_FRACTION;
    Some((
        ContentWindow {
            lon_lo: lon_lo - pad_lon,
            lon_hi: lon_hi + pad_lon,
            lat_lo: lat_lo - pad_lat,
            lat_hi: lat_hi + pad_lat,
        },
        fit.coverage,
    ))
}

struct FootprintWindow {
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    coverage: f64,
}

// Both projections get the same sampling resolution, boundary trim and
// content-loss budget. Measure the union so overlapping frames count once.
fn fit_footprint_window(polys: &[Vec<(f64, f64)>], width: f64, height: f64) -> FootprintWindow {
    let (grid, mut col_counts, mut row_counts, total_covered) =
        rasterize_footprints(polys, width, height);

    // Iteratively trim mostly-empty boundary rows/columns.
    let mut x0 = 0usize;
    let mut x1 = FRAMING_GRID_COLS;
    let mut y0 = 0usize;
    let mut y1 = FRAMING_GRID_ROWS;
    let mut removed_covered = 0u64;
    if total_covered > 0 {
        let loss_budget = (FRAMING_TRIM_MAX_COVERED_LOSS * total_covered as f64).floor() as u64;
        for _ in 0..FRAMING_TRIM_MAX_PASSES {
            let mut changed = false;
            // Columns against the busiest remaining column.
            let max_col = (x0..x1).map(|i| col_counts[i]).max().unwrap_or(0);
            let min_col = (FRAMING_TRIM_FRACTION * max_col as f64).ceil() as u32;
            while x1 - x0 > 1
                && col_counts[x0] < min_col
                && removed_covered + col_counts[x0] as u64 <= loss_budget
            {
                removed_covered += col_counts[x0] as u64;
                x0 += 1;
                changed = true;
            }
            while x1 - x0 > 1
                && col_counts[x1 - 1] < min_col
                && removed_covered + col_counts[x1 - 1] as u64 <= loss_budget
            {
                removed_covered += col_counts[x1 - 1] as u64;
                x1 -= 1;
                changed = true;
            }
            if changed {
                // Recompute row counts inside the trimmed columns.
                for j in 0..FRAMING_GRID_ROWS {
                    row_counts[j] = (x0..x1)
                        .filter(|&i| grid[j * FRAMING_GRID_COLS + i] != 0)
                        .count() as u32;
                }
            }
            let max_row = (y0..y1).map(|j| row_counts[j]).max().unwrap_or(0);
            let min_row = (FRAMING_TRIM_FRACTION * max_row as f64).ceil() as u32;
            while y1 - y0 > 1
                && row_counts[y0] < min_row
                && removed_covered + row_counts[y0] as u64 <= loss_budget
            {
                removed_covered += row_counts[y0] as u64;
                y0 += 1;
                changed = true;
            }
            while y1 - y0 > 1
                && row_counts[y1 - 1] < min_row
                && removed_covered + row_counts[y1 - 1] as u64 <= loss_budget
            {
                removed_covered += row_counts[y1 - 1] as u64;
                y1 -= 1;
                changed = true;
            }
            if changed {
                for i in x0..x1 {
                    col_counts[i] = (y0..y1)
                        .filter(|&j| grid[j * FRAMING_GRID_COLS + i] != 0)
                        .count() as u32;
                }
            }
            if !changed {
                break;
            }
        }
    }

    let cw = width / FRAMING_GRID_COLS as f64;
    let ch = height / FRAMING_GRID_ROWS as f64;
    let cells = (x1 - x0) * (y1 - y0);
    let padded_cells = cells as f64 * (1.0 + 2.0 * FRAMING_PAD_FRACTION).powi(2);
    FootprintWindow {
        left: x0 as f64 * cw,
        right: x1 as f64 * cw,
        top: y0 as f64 * ch,
        bottom: y1 as f64 * ch,
        coverage: (total_covered - removed_covered) as f64 / padded_cells,
    }
}

/// Coverage quality of a framed window, measured on a fine raster. Used by the
/// framing regression tests: `empty_fraction` mirrors the rendered
/// fully-transparent fraction of the crop, `content_kept_fraction` guards
/// against the trim cutting real content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FramingCoverage {
    pub empty_fraction: f64,
    pub content_kept_fraction: f64,
}

/// Measure [`FramingCoverage`] in the spherical framing window on a
/// `grid_cols x grid_rows` raster (use >=2048x1024 for a render-like estimate).
pub fn framing_coverage_quality(
    cameras: &[crate::types::CameraPose],
    image_sizes: &[(u32, u32)],
    grid_cols: usize,
    grid_rows: usize,
) -> Option<FramingCoverage> {
    let n = cameras.len().min(image_sizes.len());
    if n == 0 {
        return None;
    }
    let mut footprints: Vec<Vec<nalgebra::Vector3<f64>>> = Vec::new();
    for i in 0..n {
        let cam = &cameras[i];
        let (w, h) = image_sizes[i];
        if w == 0 || h == 0 {
            continue;
        }
        let f = if cam.focal_length_px > 0.0 && cam.focal_length_px.is_finite() {
            cam.focal_length_px
        } else {
            (w.max(h) as f64) * 0.8
        };
        let cx = (w as f64 - 1.0) * 0.5;
        let cy = (h as f64 - 1.0) * 0.5;
        let corners: [(f64, f64); 4] = [
            (0.0, 0.0),
            (w as f64 - 1.0, 0.0),
            (w as f64 - 1.0, h as f64 - 1.0),
            (0.0, h as f64 - 1.0),
        ];
        let mut dirs = Vec::new();
        let samples_per_edge = 64usize;
        for c in 0..4 {
            let (ax, ay) = corners[c];
            let (bx, by) = corners[(c + 1) % 4];
            for s in 0..samples_per_edge {
                let t = s as f64 / samples_per_edge as f64;
                let (px, py) = (ax + (bx - ax) * t, ay + (by - ay) * t);
                // Honor the camera's lens model when present: a pinhole
                // bearing at fisheye/strongly-distorted radii understates the
                // off-axis angle (86° vs 56° at r/f = 1.5), shrinking the
                // computed content window and cutting real content. Domain
                // guard rejections (None) are outside the invertible frame —
                // skip them, mirroring the render path.
                let bc = match &cam.lens {
                    Some(lens) => match crate::lens::bearing_from_pixel_yup(lens, px, py) {
                        Some(b) => b,
                        None => continue,
                    },
                    None => {
                        let b = nalgebra::Vector3::new((px - cx) / f, (cy - py) / f, 1.0);
                        b / b.norm()
                    }
                };
                dirs.push(nalgebra::Vector3::new(
                    cam.rotation[0][0] * bc[0]
                        + cam.rotation[0][1] * bc[1]
                        + cam.rotation[0][2] * bc[2],
                    cam.rotation[1][0] * bc[0]
                        + cam.rotation[1][1] * bc[1]
                        + cam.rotation[1][2] * bc[2],
                    cam.rotation[2][0] * bc[0]
                        + cam.rotation[2][1] * bc[1]
                        + cam.rotation[2][2] * bc[2],
                ));
            }
        }
        footprints.push(dirs);
    }
    let window = framed_content_window(&footprints)?;
    measure_window_coverage(&footprints, &window, grid_cols, grid_rows)
}

/// Rasterize the footprints on a fine grid over `window` and report (empty
/// fraction of the window, covered fraction kept inside the window).
fn measure_window_coverage(
    footprints: &[Vec<nalgebra::Vector3<f64>>],
    window: &ContentWindow,
    grid_cols: usize,
    grid_rows: usize,
) -> Option<FramingCoverage> {
    let win_w = window.lon_hi - window.lon_lo;
    let win_h = window.lat_hi - window.lat_lo;
    if win_w <= 0.0 || win_h <= 0.0 || win_w >= std::f64::consts::TAU {
        return None;
    }
    debug_assert!(grid_cols.is_multiple_of(4) && grid_rows.is_multiple_of(4));
    // Frame = window + 12.5% border on each side so cells carrying content the
    // trim cut are still counted (content_kept_fraction).
    let pad_cols = grid_cols / 4;
    let pad_rows = grid_rows / 4;
    let frame_cols = grid_cols + 2 * pad_cols;
    let frame_rows = grid_rows + 2 * pad_rows;
    let frame_w = win_w * (frame_cols as f64) / (grid_cols as f64);
    let frame_h = win_h * (frame_rows as f64) / (grid_rows as f64);
    let cw = frame_w / frame_cols as f64;
    let ch = frame_h / frame_rows as f64;

    let mut covered_in = 0u64;
    let mut covered_out = 0u64;
    for dirs in footprints {
        if dirs.is_empty() {
            continue;
        }
        let clon = dirs[0].x.atan2(dirs[0].z);
        let shift = window_offset(clon, window.lon_lo, win_w) + (pad_cols as f64) * cw;
        let poly: Vec<(f64, f64)> = dirs
            .iter()
            .map(|d| {
                let lon = d.x.atan2(d.z);
                let lat = d.y.asin();
                (
                    shift + wrap_pi(lon - clon),
                    (pad_rows as f64) * ch + win_h - (lat - window.lat_lo),
                )
            })
            .collect();
        let Some(clipped) = clip_polygon_to_rect(&poly, frame_w, frame_h) else {
            continue;
        };
        // Scanline even-odd fill on the frame grid; count cells inside vs
        // outside the window rect.
        for j in 0..frame_rows {
            let y = (j as f64 + 0.5) * ch;
            let mut xs: Vec<f64> = Vec::new();
            for i in 0..clipped.len() {
                let (x0, y0) = clipped[i];
                let (x1, y1) = clipped[(i + 1) % clipped.len()];
                if (y0 <= y && y1 > y) || (y1 <= y && y0 > y) {
                    let t = (y - y0) / (y1 - y0);
                    xs.push(x0 + (x1 - x0) * t);
                }
            }
            if xs.len() < 2 {
                continue;
            }
            xs.sort_by(|a, b| a.total_cmp(b));
            let mut k = 0;
            while k + 1 < xs.len() {
                let xa = (xs[k] / cw).max(0.0);
                let xb = (xs[k + 1] / cw).min(frame_cols as f64);
                let i0 = ((xa - 0.5).ceil().max(0.0)) as usize;
                let i1 = (((xb - 0.5).floor() as usize) + 1).min(frame_cols);
                for i in i0..i1 {
                    let inside_window = i >= pad_cols
                        && i < pad_cols + grid_cols
                        && j >= pad_rows
                        && j < pad_rows + grid_rows;
                    if inside_window {
                        covered_in += 1;
                    } else {
                        covered_out += 1;
                    }
                }
                k += 2;
            }
        }
    }
    if covered_in == 0 {
        return None;
    }
    let window_cells = (grid_cols * grid_rows) as u64;
    Some(FramingCoverage {
        empty_fraction: 1.0 - (covered_in as f64 / window_cells as f64).min(1.0),
        content_kept_fraction: covered_in as f64 / (covered_in + covered_out).max(1) as f64,
    })
}

/// Optimal output framing computed from the solved cameras.
///
/// Projects each image's boundary (corners + densely sampled edges) into
/// panorama angular space (via the camera world-from-camera rotation +
/// focal), fits the output window to where content actually is, and returns
/// a `CropRect` (in base output coordinates) that tightly frames the content
/// plus a suggested projection canvas size. The renderer renders only the crop
/// region, so this avoids rendering a partial (<360deg) panorama into a full
/// 360x180 canvas (large black borders). It is the "optimal size and
/// crop" step of other panorama tools.
///
/// Window fitting (see [`framed_content_window`]): the lon/lat bounding box of
/// the footprints is refined against a footprint-coverage raster so boundary
/// bands that no source covers (rolled frames push single corners to extreme
/// longitudes/latitudes) are trimmed instead of kept as fully-transparent
/// canvas (ADR-0012; the fixed 4% margin this replaced measured 16-31%
/// transparent canvas on real handheld sets).
///
/// Only meaningful for rotation panoramas (spherical/cylindrical family);
/// planar mosaics derive their bounds from the mosaic solver instead.
#[derive(Debug, Clone, PartialEq)]
pub struct OptimalOutput {
    /// Suggested projection canvas width, pixels.
    pub base_width: u32,
    /// Suggested projection canvas height, pixels.
    pub base_height: u32,
    /// Content bounding box in base output coordinates.
    pub crop: CropRect,
    /// Global view rotation to keep the content inside a single crop.
    pub global_yaw_deg: f64,
    pub global_pitch_deg: f64,
    pub global_roll_deg: f64,
    /// Base horizontal field of view for a rectilinear canvas.
    pub rectilinear_hfov_deg: Option<f64>,
    /// Horizontal field of view of the content, degrees (informational).
    pub hfov_deg: f64,
    /// Vertical field of view of the content, degrees (informational).
    pub vfov_deg: f64,
    /// Projection that fits the camera footprints. Compact perspectives can
    /// qualify with a smaller coverage gain than wider views.
    pub suggested_projection: crate::Projection,
}

impl OptimalOutput {
    pub fn apply_to(&self, editor: &mut EditorState) {
        editor.output_width = self.base_width;
        editor.output_height = self.base_height;
        editor.crop_rect = Some(self.crop);
        editor.projection = self.suggested_projection;
        editor.global_yaw_deg = self.global_yaw_deg;
        if let Some(hfov) = self.rectilinear_hfov_deg {
            editor.global_pitch_deg = self.global_pitch_deg;
            editor.global_roll_deg = self.global_roll_deg;
            editor.rectilinear_hfov_deg = Some(hfov);
        } else if self.suggested_projection == Projection::Cylindrical {
            editor.global_pitch_deg = self.global_pitch_deg;
            editor.global_roll_deg = self.global_roll_deg;
            editor.projection_settings.cylindrical_compression = 0.0;
        }
    }
}

/// Cap the actual cropped output while keeping source angular resolution on
/// ordinary projects. The base canvas itself does not allocate tiles.
const MAX_FRAMED_OUTPUT_PIXELS: f64 = 128.0e6;

pub fn compute_optimal_output(
    cameras: &[crate::types::CameraPose],
    image_sizes: &[(u32, u32)],
) -> Option<OptimalOutput> {
    compute_output_frame(cameras, image_sizes, true)
}

/// The uniform angular view used for foreground analysis. Motion preferences
/// measured here can be reused in other projections without changing the
/// area each part of the scene contributes to capture-pass selection.
pub(crate) fn spherical_analysis_editor(
    cameras: &[crate::types::CameraPose],
    image_sizes: &[(u32, u32)],
) -> Option<EditorState> {
    let frame = compute_output_frame(cameras, image_sizes, false)?;
    let mut editor = EditorState::default();
    frame.apply_to(&mut editor);
    editor.projection = Projection::Spherical;
    Some(editor)
}

fn compute_output_frame(
    cameras: &[crate::types::CameraPose],
    image_sizes: &[(u32, u32)],
    allow_alternate_projection: bool,
) -> Option<OptimalOutput> {
    use crate::types::CameraPose;
    use nalgebra::Vector3;

    let n = cameras.len().min(image_sizes.len());
    if n == 0 {
        return None;
    }

    let mut footprints: Vec<Vec<Vector3<f64>>> = Vec::new();
    let mut focal_sum = 0.0f64;
    let mut focal_n = 0u32;

    for i in 0..n {
        let cam: &CameraPose = &cameras[i];
        let (w, h) = image_sizes[i];
        if w == 0 || h == 0 {
            continue;
        }
        let f = if cam.focal_length_px > 0.0 && cam.focal_length_px.is_finite() {
            cam.focal_length_px
        } else {
            (w.max(h) as f64) * 0.8
        };
        focal_sum += f;
        focal_n += 1;

        let cx = (w as f64 - 1.0) * 0.5;
        let cy = (h as f64 - 1.0) * 0.5;
        // Rotation is world-from-camera (see render::warp::camera_rotation_matrix
        // + project_world_dir_to_pixel callers). Sample the boundary densely
        // (corners + FRAMING_EDGE_SAMPLES points per edge): wide/rolled frames
        // reach their longitude/latitude extremes along edges, not only at
        // corners, and the coverage fit below consumes the same samples.
        let corners: [(f64, f64); 4] = [
            (0.0, 0.0),
            (w as f64 - 1.0, 0.0),
            (w as f64 - 1.0, h as f64 - 1.0),
            (0.0, h as f64 - 1.0),
        ];
        let mut pts: Vec<(f64, f64)> = Vec::with_capacity(4 + 4 * FRAMING_EDGE_SAMPLES);
        for c in 0..4 {
            let (ax, ay) = corners[c];
            let (bx, by) = corners[(c + 1) % 4];
            pts.push((ax, ay));
            for s in 1..=FRAMING_EDGE_SAMPLES {
                let t = s as f64 / (FRAMING_EDGE_SAMPLES + 1) as f64;
                pts.push((ax + (bx - ax) * t, ay + (by - ay) * t));
            }
        }
        let mut boundary_dirs: Vec<Vector3<f64>> = Vec::with_capacity(pts.len());
        for (px, py) in pts {
            // Honor the camera's lens model when present (see the matching
            // comment in framing_coverage_quality): the pinhole bearing
            // understates off-axis angles for fisheye/strongly distorted
            // lenses and shrinks the framing window. Domain-guard rejections
            // (None) are outside the invertible frame — skip them.
            let bc = match &cam.lens {
                Some(lens) => match crate::lens::bearing_from_pixel_yup(lens, px, py) {
                    Some(b) => b,
                    None => continue,
                },
                None => {
                    let b = Vector3::new((px - cx) / f, (cy - py) / f, 1.0);
                    let bn = b.norm();
                    if bn <= 1e-12 {
                        continue;
                    }
                    b / bn
                }
            };
            // world_dir = R_world_from_cam * bearing_cam
            let world = Vector3::new(
                cam.rotation[0][0] * bc[0]
                    + cam.rotation[0][1] * bc[1]
                    + cam.rotation[0][2] * bc[2],
                cam.rotation[1][0] * bc[0]
                    + cam.rotation[1][1] * bc[1]
                    + cam.rotation[1][2] * bc[2],
                cam.rotation[2][0] * bc[0]
                    + cam.rotation[2][1] * bc[1]
                    + cam.rotation[2][2] * bc[2],
            );
            let wn = world.norm();
            if wn <= 1e-12 {
                continue;
            }
            let world = world / wn;
            boundary_dirs.push(world);
        }
        footprints.push(boundary_dirs);
    }

    if footprints.is_empty() {
        return None;
    }
    let median_focal = if focal_n > 0 {
        focal_sum / focal_n as f64
    } else {
        800.0
    };

    // Fit the content window to the actual footprint coverage (ADR-0012). The
    // previous corners+4%-margin bounding box kept fully-transparent canvas
    // bands on real handheld sets (16-31% measured; rolled frames push single
    // corners to extreme lon/lat).
    let (window, spherical_coverage) = spherical_footprint_window(&footprints)?;
    let ContentWindow {
        lon_lo: arc_lo,
        lon_hi,
        lat_lo,
        lat_hi,
    } = window;

    if !arc_lo.is_finite() || !lat_lo.is_finite() || !lat_hi.is_finite() {
        return None;
    }

    let lon_extent = lon_hi - arc_lo;
    let lat_extent = lat_hi - lat_lo;
    if lon_extent <= 0.0 || lat_extent <= 0.0 || lon_extent >= std::f64::consts::TAU {
        // Full (>=360deg) panorama: no crop, use a full-sphere base.
        let base_width = 4096u32;
        return Some(OptimalOutput {
            base_width,
            base_height: base_width / 2,
            crop: CropRect {
                x: 0,
                y: 0,
                width: base_width,
                height: base_width / 2,
            },
            global_yaw_deg: 0.0,
            global_pitch_deg: 0.0,
            global_roll_deg: 0.0,
            rectilinear_hfov_deg: None,
            hfov_deg: 360.0,
            vfov_deg: 180.0,
            suggested_projection: crate::Projection::Spherical,
        });
    }

    // Full-sphere base sized so the cropped content keeps ~input angular
    // resolution (pixels-per-degree ~ focal): the default optimum renders at
    // source scale. Lower-bounded for degenerate tiny
    // focals; the crop is additionally bounded by an output-pixel budget
    // below, so a huge focal cannot propose an unbounded canvas.
    let pppd = (median_focal * std::f64::consts::PI / 180.0).clamp(6.0, 512.0);
    let base_width = (360.0 * pppd).round().clamp(2048.0, 65_536.0) as u32;

    // Determine crop u-range in absolute longitude. If the arc fits within
    // [-pi, pi] it maps cleanly into u in [0,1] and no recenter is needed. If
    // it crosses the +-pi seam, recenter via global_yaw so the arc midpoint
    // maps to u=0.5 and crop symmetrically around it.
    let arc_center = arc_lo + lon_extent * 0.5;
    let lon_lo = arc_center - lon_extent * 0.5;
    let lon_hi = arc_center + lon_extent * 0.5;

    let (crop_u_min, crop_u_max, global_yaw_deg) = if lon_lo >= -std::f64::consts::PI
        && lon_hi <= std::f64::consts::PI
    {
        // No seam crossing: absolute u directly.
        (
            lon_lo / std::f64::consts::TAU + 0.5,
            lon_hi / std::f64::consts::TAU + 0.5,
            0.0,
        )
    } else {
        // Seam crossing: recenter the arc to lon 0 via global_yaw, then the
        // content sits symmetrically around u=0.5.
        (
            0.5 - lon_extent / std::f64::consts::TAU * 0.5,
            0.5 + lon_extent / std::f64::consts::TAU * 0.5,
            // Rotate the panorama so arc_center -> lon 0 (u=0.5).
            ((arc_center + std::f64::consts::PI) % std::f64::consts::TAU - std::f64::consts::PI)
                .to_degrees(),
        )
    };

    let v_min = (0.5 - lat_hi / std::f64::consts::PI).clamp(0.0, 1.0);
    let v_max = (0.5 - lat_lo / std::f64::consts::PI).clamp(0.0, 1.0);
    let u_min = crop_u_min.clamp(0.0, 1.0);
    let u_max = crop_u_max.clamp(0.0, 1.0);
    if u_max <= u_min || v_max <= v_min {
        return None;
    }

    // Compact panoramas (up to 120 degrees each way) are framed rectilinear:
    // straight scene lines and near-rectangular outlines (ADR-0040). The
    // reference renders used rectilinear for every set up to
    // 119 degrees wide (portrait sweeps included) and cylindrical from 127
    // degrees.
    let compact = lon_extent <= COMPACT_PERSPECTIVE_MAX_FOV_DEG.to_radians()
        && lat_extent <= COMPACT_PERSPECTIVE_MAX_FOV_DEG.to_radians();
    // Translated cameras require a depth model for footprint coverage. Keep
    // the established angular framing for those and for tall vertical
    // sweeps that are not compact.
    let can_reproject = allow_alternate_projection
        && (lat_extent <= lon_extent * 1.2 || compact)
        && cameras[..n]
            .iter()
            .all(|camera| camera.translation.is_none_or(|t| t == [0.0; 3]));
    if can_reproject && (spherical_coverage <= 0.95 || compact) {
        if let Some(rectilinear) = rectilinear_footprint_frame(
            &footprints,
            window,
            spherical_coverage,
            base_width,
            compact,
        ) {
            return Some(rectilinear);
        }
    }
    if can_reproject {
        if let Some(cylindrical) =
            cylindrical_footprint_frame(window, u_min, u_max, base_width, global_yaw_deg)
        {
            return Some(cylindrical);
        }
    }

    // Output-pixel budget on the framed crop: source-scale framing is the
    // default (optimum), but pathological focal×extent inputs
    // must not propose unbounded canvases. The tile pipeline renders
    // larger-than-memory outputs; 128 MP keeps every realistic stitch
    // uncapped while bounding degenerate proposals.
    let crop_w_frac = u_max - u_min;
    let crop_h_frac = v_max - v_min;
    let base_w_f = base_width as f64;
    let fit = (MAX_FRAMED_OUTPUT_PIXELS / (crop_w_frac * crop_h_frac * base_w_f * base_w_f * 0.5))
        .sqrt()
        .clamp(0.0, 1.0);
    let out_w = ((base_w_f * fit) as u32).max(64);
    let out_h = (out_w / 2).max(32);

    let crop = CropRect {
        x: (u_min * out_w as f64).round() as u32,
        y: (v_min * out_h as f64).round() as u32,
        width: ((u_max - u_min) * out_w as f64).round().max(1.0) as u32,
        height: ((v_max - v_min) * out_h as f64).round().max(1.0) as u32,
    };

    // This crop was measured on the upright spherical canvas. A transverse
    // projection reinterprets those pixels and can put the crop outside the
    // source coverage, especially on tall sweeps.
    Some(OptimalOutput {
        base_width: out_w,
        base_height: out_h,
        crop,
        global_yaw_deg,
        global_pitch_deg: 0.0,
        global_roll_deg: 0.0,
        rectilinear_hfov_deg: None,
        hfov_deg: lon_extent.to_degrees(),
        vfov_deg: lat_extent.to_degrees(),
        suggested_projection: crate::Projection::Spherical,
    })
}

fn cylindrical_footprint_frame(
    window: ContentWindow,
    u_min: f64,
    u_max: f64,
    angular_base_width: u32,
    global_yaw_deg: f64,
) -> Option<OptimalOutput> {
    let hfov_deg = (window.lon_hi - window.lon_lo).to_degrees();
    // Wide partial sweeps benefit from the cylinder's constant angular
    // sampling along the horizon and straight vertical scene lines. Leave
    // near-complete sweeps in the projection used for spherical viewing.
    // Bound stretch near the poles, where tan(latitude) grows rapidly.
    if !(130.0..=270.0).contains(&hfov_deg)
        || window.lat_lo.abs().max(window.lat_hi.abs()) > 70.0_f64.to_radians()
    {
        return None;
    }

    let top = window.lat_hi.tan();
    let bottom = window.lat_lo.tan();
    let projected_height = (top - bottom) / std::f64::consts::TAU;
    let max_width =
        (MAX_FRAMED_OUTPUT_PIXELS / ((u_max - u_min) * projected_height)).sqrt() * 0.999;
    let base_width = angular_base_width.min(max_width as u32).max(64);
    let width = f64::from(base_width);
    // Match the cylinder in render::warp. Its normalized vertical extent
    // is ±π · height / width, with ray centers at [0, height - 1].
    // Leave a little room in the base for the independently rounded crop.
    let base_height =
        (1.01 * width * top.abs().max(bottom.abs()) / std::f64::consts::PI).ceil() as u32 + 4;
    let y_max = std::f64::consts::PI * f64::from(base_height) / width;
    let y_at = |tangent| (0.5 - 0.5 * tangent / y_max) * f64::from(base_height - 1);
    let x = (u_min * f64::from(base_width - 1)).floor() as u32;
    let right = (u_max * f64::from(base_width - 1)).ceil() as u32;
    let y = y_at(top).floor() as u32;
    let bottom = y_at(bottom).ceil() as u32;
    let crop = CropRect {
        x,
        y,
        width: right - x + 1,
        height: bottom - y + 1,
    };
    if f64::from(crop.width) * f64::from(crop.height) > MAX_FRAMED_OUTPUT_PIXELS {
        return None;
    }
    Some(OptimalOutput {
        base_width,
        base_height,
        crop,
        global_yaw_deg,
        global_pitch_deg: 0.0,
        global_roll_deg: 0.0,
        rectilinear_hfov_deg: None,
        hfov_deg,
        vfov_deg: (window.lat_hi - window.lat_lo).to_degrees(),
        suggested_projection: Projection::Cylindrical,
    })
}

/// Content field of view (each axis) up to which align prefers rectilinear.
const COMPACT_PERSPECTIVE_MAX_FOV_DEG: f64 = 120.0;
/// Coverage a compact perspective may give up against the spherical frame.
const COMPACT_PERSPECTIVE_COVERAGE_SLACK: f64 = 0.05;

fn rectilinear_footprint_frame(
    footprints: &[Vec<nalgebra::Vector3<f64>>],
    angular_window: ContentWindow,
    spherical_coverage: f64,
    angular_base_width: u32,
    prefer_perspective: bool,
) -> Option<OptimalOutput> {
    // A compact perspective keeps straight scene lines without the edge
    // stretch of a wide perspective. Require a measurable coverage gain
    // there, and raise the bar to five points as the horizontal span grows.
    let horizontal_span = (angular_window.lon_hi - angular_window.lon_lo).to_degrees();
    let wide = ((horizontal_span - 100.0) / 10.0).clamp(0.0, 1.0);
    let min_gain = 0.005 + wide * (0.05 - 0.005);
    let center_lon = 0.5 * (angular_window.lon_lo + angular_window.lon_hi);
    let center_lat = 0.5 * (angular_window.lat_lo + angular_window.lat_hi);
    // A pitched sweep often has wider coverage on one side of its midpoint.
    // Check nearby view axes before scoring the perspective canvas. The
    // horizontal basis keeps the horizon level for every candidate.
    let pitch_step =
        (0.05 * (angular_window.lat_hi - angular_window.lat_lo)).min(5.0_f64.to_radians());
    let yaw_step =
        (0.03 * (angular_window.lon_hi - angular_window.lon_lo)).min(4.0_f64.to_radians());
    let mut best = None;
    // Compact sets take the perspective unless it loses more than
    // COMPACT_PERSPECTIVE_COVERAGE_SLACK of the spherical coverage; wider
    // sets need a measurable gain.
    let mut best_coverage = if prefer_perspective {
        spherical_coverage - COMPACT_PERSPECTIVE_COVERAGE_SLACK
    } else {
        spherical_coverage + min_gain
    };
    for yaw in [0.0, -1.0, 1.0] {
        for pitch in [0.0, -1.0, 1.0, -2.0, 2.0] {
            if let Some(candidate) = rectilinear_candidate(
                footprints,
                center_lon + yaw * yaw_step,
                center_lat + pitch * pitch_step,
                angular_base_width,
                best_coverage,
                false,
            ) {
                best_coverage = candidate.coverage;
                best = Some(candidate.output);
            }
        }
    }
    // On a wider perspective, oblique corner bands can dominate the mapped
    // canvas. Try a closer frame, accepting only one that clears the coverage
    // target with a small, explicitly bounded loss of source directions.
    if best.is_none() && horizontal_span >= 105.0 {
        let target = (spherical_coverage + 0.008).max(0.91);
        let mut best_retained = 0.0;
        for yaw in [0.0, -1.0, 1.0, -2.0, 2.0] {
            for pitch in [0.0, -1.0, 1.0, -2.0, 2.0, -3.0, 3.0] {
                if let Some(candidate) = rectilinear_candidate(
                    footprints,
                    center_lon + yaw * yaw_step,
                    center_lat + pitch * pitch_step,
                    angular_base_width,
                    target,
                    true,
                ) {
                    if candidate.retained_solid_angle > best_retained {
                        best_retained = candidate.retained_solid_angle;
                        best_coverage = candidate.coverage;
                        best = Some(candidate.output);
                    }
                }
            }
        }
    }
    if best.is_some() {
        tracing::debug!(
            spherical_coverage,
            rectilinear_coverage = best_coverage,
            "selected rectilinear framing"
        );
    }
    best
}

/// Trim low-coverage boundary bands until the perspective reaches the
/// target. Count covered directions once, with the solid angle of each
/// perspective cell weighted by the inverse cube of its ray length.
fn fit_wide_perspective_crop(
    polys: &[Vec<(f64, f64)>],
    width: f64,
    height: f64,
    left: f64,
    top: f64,
    target_coverage: f64,
) -> Option<(FootprintWindow, f64)> {
    const MIN_RETAINED_SOLID_ANGLE: f64 = 0.96;
    let (grid, _, _, total_covered) = rasterize_footprints(polys, width, height);
    if total_covered == 0 {
        return None;
    }
    let (w, h) = (FRAMING_GRID_COLS, FRAMING_GRID_ROWS);
    let (dx, dy) = (width / w as f64, height / h as f64);
    let stride = w + 1;
    let mut solid_angles = vec![0.0; stride * (h + 1)];
    let mut counts = vec![0u32; stride * (h + 1)];
    for (j, row) in grid.chunks_exact(w).enumerate() {
        let y = top + (j as f64 + 0.5) * dy;
        let mut weight = 0.0;
        let mut pixels = 0;
        for (i, &present) in row.iter().enumerate() {
            if present != 0 {
                let x = left + (i as f64 + 0.5) * dx;
                let length_sq = 1.0 + x * x + y * y;
                weight += 1.0 / (length_sq * length_sq.sqrt());
                pixels += 1;
            }
            let above = j * stride + i + 1;
            solid_angles[above + stride] = solid_angles[above] + weight;
            counts[above + stride] = counts[above] + pixels;
        }
    }

    let pad_area = (1.0 + 2.0 * FRAMING_PAD_FRACTION).powi(2);
    let measure = |[l, t, r, b]: [usize; 4]| {
        let [tl, tr, bl, br] = [
            t * stride + l,
            t * stride + r,
            b * stride + l,
            b * stride + r,
        ];
        let covered = counts[br] + counts[tl] - counts[bl] - counts[tr];
        let solid = solid_angles[br] + solid_angles[tl] - solid_angles[bl] - solid_angles[tr];
        (
            f64::from(covered) / (((r - l) * (b - t)) as f64 * pad_area),
            solid,
        )
    };
    let mut bounds = [0, 0, w, h];
    let (mut coverage, total_solid) = measure(bounds);
    let mut retained = total_solid;
    while coverage <= target_coverage {
        let [l, t, r, b] = bounds;
        let mut best = None::<(f64, [usize; 4], f64, f64)>;
        // Prefer the edge with the largest fill improvement per unit of
        // scene removed. Empty margins can be removed at negligible cost.
        for next in [
            [l + 1, t, r, b],
            [l, t + 1, r, b],
            [l, t, r - 1, b],
            [l, t, r, b - 1],
        ] {
            if next[0] >= next[2] || next[1] >= next[3] {
                continue;
            }
            let (fill, solid) = measure(next);
            if solid < MIN_RETAINED_SOLID_ANGLE * total_solid || fill <= coverage {
                continue;
            }
            let efficiency = (fill - coverage) / (retained - solid).max(1e-9);
            if best.is_none_or(|(score, ..)| efficiency > score) {
                best = Some((efficiency, next, fill, solid));
            }
        }
        let (_, crop, fill, solid) = best?;
        bounds = crop;
        coverage = fill;
        retained = solid;
    }
    let [l, t, r, b] = bounds;
    Some((
        FootprintWindow {
            left: l as f64 * dx,
            right: r as f64 * dx,
            top: t as f64 * dy,
            bottom: b as f64 * dy,
            coverage,
        },
        retained / total_solid,
    ))
}

struct PerspectiveCandidate {
    coverage: f64,
    retained_solid_angle: f64,
    output: OptimalOutput,
}

fn rectilinear_candidate(
    footprints: &[Vec<nalgebra::Vector3<f64>>],
    center_lon: f64,
    center_lat: f64,
    angular_base_width: u32,
    min_coverage: f64,
    tighter_crop: bool,
) -> Option<PerspectiveCandidate> {
    // Every boundary ray must stay within about 69 degrees of the view
    // axis, where perspective remains bounded and no source goes behind it.
    const MIN_VIEW_DEPTH: f64 = 0.36;
    let (slon, clon) = center_lon.sin_cos();
    let (slat, clat) = center_lat.sin_cos();
    let basis = [
        [clon, 0.0, -slon],
        [-slat * slon, clat, -slat * clon],
        [clat * slon, slat, clat * clon],
    ];
    let view = nalgebra::Matrix3::from_row_slice(basis.as_flattened());

    let mut polys = Vec::with_capacity(footprints.len());
    let (mut left, mut top) = (f64::INFINITY, f64::INFINITY);
    let (mut right, mut bottom) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for footprint in footprints {
        let mut polygon = Vec::with_capacity(footprint.len());
        for bearing in footprint {
            let ray = view * bearing;
            if !ray.z.is_finite() || ray.z < MIN_VIEW_DEPTH {
                return None;
            }
            let (x, y) = (ray.x / ray.z, -ray.y / ray.z);
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
            polygon.push((x, y));
        }
        polys.push(polygon);
    }
    if right <= left || bottom <= top {
        return None;
    }
    for (x, y) in polys.iter_mut().flatten() {
        *x -= left;
        *y -= top;
    }
    let (fit, retained_solid_angle) = if tighter_crop {
        fit_wide_perspective_crop(&polys, right - left, bottom - top, left, top, min_coverage)?
    } else {
        (
            fit_footprint_window(&polys, right - left, bottom - top),
            1.0,
        )
    };
    if fit.coverage <= min_coverage {
        return None;
    }
    let pad_x = (fit.right - fit.left) * FRAMING_PAD_FRACTION;
    let pad_y = (fit.bottom - fit.top) * FRAMING_PAD_FRACTION;
    let (left, right) = (left + fit.left - pad_x, left + fit.right + pad_x);
    let (top, bottom) = (top + fit.top - pad_y, top + fit.bottom + pad_y);
    let width = right - left;
    let height = bottom - top;
    let scale = (angular_base_width as f64 / std::f64::consts::TAU)
        .min((MAX_FRAMED_OUTPUT_PIXELS / (width * height)).sqrt() * 0.999);

    // The rectilinear projection is centered on the base canvas and uses
    // square pixels. Keep separate, possibly asymmetric output crop bounds.
    let half_width = left.abs().max(right.abs());
    let half_height = top.abs().max(bottom.abs());
    let base_width = (2.0 * half_width * scale * 1.006).ceil() as u32 + 4;
    let base_height = (2.0 * half_height * scale * 1.006).ceil() as u32 + 4;
    let horizontal_fov = 2.0 * (base_width as f64 / (2.0 * scale)).atan().to_degrees();
    let pixel =
        |p: f64, dimension: u32| (0.5 + p * scale / dimension as f64) * (dimension - 1) as f64;
    let x = pixel(left, base_width).floor() as u32;
    let y = pixel(top, base_height).floor() as u32;
    let x_end = pixel(right, base_width).ceil() as u32;
    let y_end = pixel(bottom, base_height).ceil() as u32;
    let crop = CropRect {
        x,
        y,
        width: x_end - x + 1,
        height: y_end - y + 1,
    };
    if f64::from(crop.width) * f64::from(crop.height) > MAX_FRAMED_OUTPUT_PIXELS {
        return None;
    }
    let (global_yaw_deg, global_pitch_deg, global_roll_deg) =
        crate::euler::yaw_pitch_roll_deg_from_rotation_matrix(&basis);
    Some(PerspectiveCandidate {
        coverage: fit.coverage,
        retained_solid_angle,
        output: OptimalOutput {
            base_width,
            base_height,
            crop,
            global_yaw_deg,
            global_pitch_deg,
            global_roll_deg,
            rectilinear_hfov_deg: Some(horizontal_fov),
            hfov_deg: right.atan().to_degrees() - left.atan().to_degrees(),
            vfov_deg: bottom.atan().to_degrees() - top.atan().to_degrees(),
            suggested_projection: Projection::Rectilinear,
        },
    })
}

/// Solve the yaw/pitch (in degrees) that makes `rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, 0).transpose() * forward`
/// equal `world_dir` (where `forward = (0, 0, 1)`).
///
/// This matches the yaw/pitch conventions used by [`rotation_matrix_from_yaw_pitch_roll_deg`]
/// and [`crate::render::warp::world_direction_for_output_with_editor`].
pub fn yaw_pitch_deg_for_world_dir(world_dir: [f64; 3]) -> (f64, f64) {
    let v = nalgebra::Vector3::new(world_dir[0], world_dir[1], world_dir[2]);
    let d = if v.norm_squared() > 0.0 {
        v.normalize()
    } else {
        nalgebra::Vector3::new(0.0, 0.0, 1.0)
    };
    // Derivation:
    // D = R(yaw,pitch)^T * forward, with forward=(0,0,1) and R = r_yaw * r_pitch.
    // => D = r_pitch(-pitch) * r_yaw(-yaw) * forward
    // => D = [-sin(yaw), sin(pitch)*cos(yaw), cos(pitch)*cos(yaw)]
    let yaw = (-d.x).atan2((d.y * d.y + d.z * d.z).sqrt());
    let pitch = d.y.atan2(d.z);
    (yaw.to_degrees(), pitch.to_degrees())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibrated_footprint_covers_the_same_side_as_the_renderer() {
        let (width, height) = (900, 700);
        let mut lens = crate::lens::LensParams::from_image_size_default(width, height);
        lens.cx = 501.0;
        lens.cy = 173.0;
        lens.p1 = -0.013;
        let camera = crate::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: lens.fx,
            lens: Some(lens),
            translation: None,
            ca: None,
        };
        let frame = compute_optimal_output(std::slice::from_ref(&camera), &[(width, height)])
            .expect("the calibrated frame has valid bearings");
        let mut editor = EditorState::default();
        frame.apply_to(&mut editor);
        let (out_w, out_h) = editor.output_size();
        let rotation = crate::render::camera_rotation_matrix(&camera);
        let (mut valid, mut total) = (0, 0);
        for y in (4..out_h).step_by(8) {
            for x in (4..out_w).step_by(8) {
                let ray = crate::render::world_direction_for_editor_output_f64(
                    &editor,
                    f64::from(x),
                    f64::from(y),
                );
                valid += usize::from(
                    crate::render::project_world_dir_to_pixel(
                        &rotation,
                        &camera,
                        width,
                        height,
                        ray.into(),
                        "z",
                    )
                    .is_some(),
                );
                total += 1;
            }
        }
        assert!(valid as f64 / total as f64 > 0.85, "{valid}/{total}");
    }

    #[test]
    fn wide_perspective_trims_only_to_its_coverage_target() {
        let footprints = vec![
            vec![(0.0, 0.12), (1.0, 0.12), (1.0, 0.88), (0.0, 0.88)],
            vec![(0.48, 0.0), (0.52, 0.0), (0.52, 1.0), (0.48, 1.0)],
        ];
        let (loose, more_retained) =
            fit_wide_perspective_crop(&footprints, 1.0, 1.0, -0.5, -0.5, 0.90).unwrap();
        let (tight, retained) =
            fit_wide_perspective_crop(&footprints, 1.0, 1.0, -0.5, -0.5, 0.95).unwrap();
        assert!(loose.coverage > 0.90 && tight.coverage > 0.95);
        assert!(tight.bottom - tight.top < loose.bottom - loose.top);
        assert_eq!((tight.left, tight.right), (0.0, 1.0));
        assert!(retained >= 0.96 && more_retained > retained);

        // Getting a much fuller rectangle around this cross would cut into
        // occupied directions beyond the allowed trim.
        let no_fit = fit_wide_perspective_crop(
            &[
                vec![(0.0, 0.0), (1.0, 0.0), (1.0, 0.5), (0.0, 0.5)],
                vec![(0.0, 0.5), (0.5, 0.5), (0.5, 1.0), (0.0, 1.0)],
            ],
            1.0,
            1.0,
            -0.5,
            -0.5,
            0.92,
        );
        assert!(no_fit.is_none());
    }

    #[test]
    fn sweeps_past_half_a_turn_keep_every_frame() {
        let camera = |yaw: f64| crate::types::CameraPose {
            rotation: crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(yaw, 0.0, 0.0),
            focal_length_px: 1000.0,
            lens: None,
            ca: None,
            translation: None,
        };
        // Steps of 24 degrees, frames 43.6 degrees wide, in every position
        // relative to the +-180 degree seam.
        for start in [-170.0, -110.0, 0.0, 75.0] {
            for count in [6, 8, 10, 13] {
                let cameras: Vec<_> = (0..count)
                    .map(|i| camera(start + 24.0 * f64::from(i)))
                    .collect();
                let sizes = vec![(800, 600); cameras.len()];
                let expected = 24.0 * f64::from(count - 1) + 43.6;
                let frame = compute_optimal_output(&cameras, &sizes).unwrap();
                assert!(
                    (frame.hfov_deg - expected).abs() < 0.03 * expected,
                    "{count} frames from {start}: {} instead of {expected} degrees",
                    frame.hfov_deg
                );
                let coverage = framing_coverage_quality(&cameras, &sizes, 1024, 512).unwrap();
                assert!(coverage.content_kept_fraction > 0.97, "{coverage:?}");
            }
        }
    }

    #[test]
    fn compact_sweep_uses_the_perspective_with_slightly_better_coverage() {
        let camera = |yaw, pitch, roll| crate::types::CameraPose {
            rotation: crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll),
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let cameras = [camera(0.0, 0.0, 0.0), camera(20.0, 3.0, 6.0)];
        let sizes = [(1000, 750); 2];
        let spherical = compute_output_frame(&cameras, &sizes, false).unwrap();
        let frame = compute_optimal_output(&cameras, &sizes).unwrap();

        assert_eq!(spherical.suggested_projection, Projection::Spherical);
        assert_eq!(frame.suggested_projection, Projection::Rectilinear);
        assert!((frame.hfov_deg - spherical.hfov_deg).abs() < 1.0);
        assert!(frame.crop.x + frame.crop.width <= frame.base_width);
        assert!(frame.crop.y + frame.crop.height <= frame.base_height);
    }

    #[test]
    fn compact_level_sweep_prefers_rectilinear_even_at_high_spherical_coverage() {
        // A level 2-frame sweep: the spherical window already covers almost
        // everything, so the coverage-gain rule alone would keep spherical.
        // Such compact sets are framed rectilinear.
        let camera = |yaw| crate::types::CameraPose {
            rotation: crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(yaw, 0.0, 0.0),
            focal_length_px: 1200.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let cameras = [camera(0.0), camera(25.0)];
        let sizes = [(1000, 750); 2];
        let (_, spherical_coverage) = {
            let mut footprints = Vec::new();
            for c in &cameras {
                let r = nalgebra::Matrix3::from_row_slice(c.rotation.as_flattened());
                let mut f = Vec::new();
                for (x, y) in [
                    (-499.5, -374.5),
                    (499.5, -374.5),
                    (499.5, 374.5),
                    (-499.5, 374.5),
                ] {
                    f.push((r * nalgebra::Vector3::new(x / 1200.0, -y / 1200.0, 1.0)).normalize());
                }
                footprints.push(f);
            }
            spherical_footprint_window(&footprints).unwrap()
        };
        assert!(spherical_coverage > 0.95, "{spherical_coverage}");
        let frame = compute_optimal_output(&cameras, &sizes).unwrap();
        assert_eq!(frame.suggested_projection, Projection::Rectilinear);
        assert!(frame.crop.x + frame.crop.width <= frame.base_width);
        assert!(frame.crop.y + frame.crop.height <= frame.base_height);
    }

    #[test]
    fn compact_portrait_sweep_frames_rectilinear() {
        // Two portrait frames stacked vertically: taller than wide, so the
        // old vertical-sweep guard kept them angular. Such
        // compact sets are framed rectilinear.
        let camera = |pitch| crate::types::CameraPose {
            rotation: crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(0.0, pitch, 0.0),
            focal_length_px: 1200.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let cameras = [camera(0.0), camera(25.0)];
        let sizes = [(750, 1000); 2];
        let frame = compute_optimal_output(&cameras, &sizes).unwrap();
        assert_eq!(frame.suggested_projection, Projection::Rectilinear);
        assert!(frame.crop.height > frame.crop.width);
        assert!(frame.crop.x + frame.crop.width <= frame.base_width);
        assert!(frame.crop.y + frame.crop.height <= frame.base_height);
    }

    #[test]
    fn pitched_multirow_panorama_selects_a_level_rectilinear_frame() {
        let poses = [
            (0.0, 0.0, 0.0),
            (-2.0, 23.0, 0.0),
            (-30.0, 27.0, -10.0),
            (-14.0, 35.0, -7.0),
            (11.0, 34.0, 7.0),
            (13.0, 17.0, 9.0),
            (-4.0, 14.0, -1.0),
            (-6.0, 22.0, -6.0),
            (-17.0, 17.0, -10.0),
        ];
        let mut cameras: Vec<_> = poses
            .into_iter()
            .map(|(yaw, pitch, roll)| crate::types::CameraPose {
                rotation: crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll),
                focal_length_px: 2500.0,
                lens: None,
                ca: None,
                translation: None,
            })
            .collect();
        let sizes = [(4080, 3060); 9];
        let frame = compute_optimal_output(&cameras, &sizes).unwrap();
        assert_eq!(frame.suggested_projection, Projection::Rectilinear);
        let mut editor = EditorState::default();
        frame.apply_to(&mut editor);
        assert_eq!(editor.projection, Projection::Rectilinear);
        assert_eq!(editor.crop_rect, Some(frame.crop));
        assert!(editor.rectilinear_hfov_deg_or_default() > 90.0);
        assert!(frame.crop.x + frame.crop.width <= editor.output_width);
        assert!(frame.crop.y + frame.crop.height <= editor.output_height);

        let view = rotation_matrix_from_yaw_pitch_roll_deg(
            editor.global_yaw_deg,
            editor.global_pitch_deg,
            editor.global_roll_deg,
        );
        let left = view * nalgebra::Vector3::new(-0.5, 0.0, 1.0);
        let right = view * nalgebra::Vector3::new(0.5, 0.0, 1.0);
        assert!((left.y / left.z - right.y / right.z).abs() < 1e-9);

        cameras[1].translation = Some([0.1, 0.0, 0.0]);
        let translated = compute_optimal_output(&cameras, &sizes).unwrap();
        assert_eq!(translated.suggested_projection, Projection::Spherical);
    }

    #[test]
    fn wide_multirow_sweep_keeps_its_angular_crop_on_an_upright_cylinder() {
        let mut cameras: Vec<_> = [-25.0, 25.0]
            .into_iter()
            .flat_map(|pitch| {
                [117.0, 150.0, 180.0, 210.0, 243.0].map(|yaw| crate::types::CameraPose {
                    rotation: crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                        yaw, pitch, 0.0,
                    ),
                    focal_length_px: 1600.0,
                    lens: None,
                    ca: None,
                    translation: None,
                })
            })
            .collect();
        let sizes = [(2560, 1440); 10];
        let analysis = spherical_analysis_editor(&cameras, &sizes).unwrap();
        let frame = compute_optimal_output(&cameras, &sizes).unwrap();
        assert_eq!(frame.suggested_projection, Projection::Cylindrical);
        assert_eq!(frame.base_width, analysis.output_width);
        assert_eq!(frame.global_yaw_deg, analysis.global_yaw_deg);
        assert!(frame.global_yaw_deg.abs() > 90.0);
        assert!((frame.crop.width as i64 - i64::from(analysis.output_size().0)).abs() <= 3);
        assert!(frame.crop.height > analysis.output_size().1);
        assert!(frame.crop.x + frame.crop.width <= frame.base_width);
        assert!(frame.crop.y + frame.crop.height <= frame.base_height);

        let mut view = EditorState {
            global_pitch_deg: 20.0,
            global_roll_deg: 6.0,
            projection_settings: ProjectionSettingsV1 {
                cylindrical_compression: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };
        frame.apply_to(&mut view);
        assert_eq!(view.projection_settings.cylindrical_compression, 0.0);
        assert_eq!(view.global_pitch_deg, 0.0);
        assert_eq!(view.global_roll_deg, 0.0);

        let latitudes = |editor: &EditorState| {
            let (w, h) = editor.output_size();
            [0.0, f64::from(h - 1)].map(|y| {
                let ray = crate::render::world_direction_for_editor_output_f64(
                    editor,
                    f64::from(w - 1) * 0.5,
                    y,
                );
                (ray[1] / ray.iter().map(|v| v * v).sum::<f64>().sqrt())
                    .asin()
                    .to_degrees()
            })
        };
        for (spherical, cylindrical) in latitudes(&analysis).into_iter().zip(latitudes(&view)) {
            assert!((spherical - cylindrical).abs() < 0.08);
        }

        cameras[0].translation = Some([0.1, 0.0, 0.0]);
        let translated = compute_optimal_output(&cameras, &sizes).unwrap();
        assert_eq!(translated.suggested_projection, Projection::Spherical);
    }

    #[test]
    fn cylinder_caps_pixels_and_leaves_poles_and_nearly_full_sweeps_spherical() {
        let window = ContentWindow {
            lon_lo: -100.0_f64.to_radians(),
            lon_hi: 100.0_f64.to_radians(),
            lat_lo: -68.0_f64.to_radians(),
            lat_hi: 54.0_f64.to_radians(),
        };
        let frame = cylindrical_footprint_frame(window, 2.0 / 9.0, 7.0 / 9.0, 65_536, 0.0).unwrap();
        assert!(
            f64::from(frame.crop.width) * f64::from(frame.crop.height) <= MAX_FRAMED_OUTPUT_PIXELS
        );
        assert!(frame.base_width < 65_536);
        let polar = ContentWindow {
            lat_lo: -71.0_f64.to_radians(),
            ..window
        };
        let near_full = ContentWindow {
            lon_hi: 177.0_f64.to_radians(),
            ..window
        };
        assert!(cylindrical_footprint_frame(polar, 2.0 / 9.0, 7.0 / 9.0, 4096, 0.0).is_none());
        assert!(cylindrical_footprint_frame(near_full, 0.05, 0.85, 4096, 0.0).is_none());
    }

    /// Framing resolution guard: the proposed crop must keep ~source angular
    /// resolution (pixels-per-degree ~= focal), not a clamped fraction of it.
    /// Regression for the 32 px/° optimum clamp that rendered single-row
    /// panoramas at ~40% of input detail.
    #[test]
    fn optimal_output_framing_keeps_source_resolution() {
        use crate::types::CameraPose;
        // 6-camera row, ~20° apart, boat-like focal.
        let n = 6;
        let cameras: Vec<CameraPose> = (0..n)
            .map(|i| {
                let r = rotation_matrix_from_yaw_pitch_roll_deg(i as f64 * 20.0 - 50.0, 0.0, 0.0);
                CameraPose {
                    rotation: [
                        [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                        [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                        [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
                    ],
                    focal_length_px: 4438.0,
                    lens: None,
                    ca: None,
                    translation: None,
                }
            })
            .collect();
        let sizes = vec![(3888u32, 2592u32); n];
        let out = compute_optimal_output(&cameras, &sizes).expect("row layout must frame");
        let pppd = out.crop.width as f64 / out.hfov_deg;
        // Source scale is 4438·π/180 ≈ 77.5 px/°. The old clamp produced ~32.
        assert!(
            pppd > 55.0,
            "crop {}px / {}° = {:.1} px/° is below source-scale resolution",
            out.crop.width,
            out.hfov_deg,
            pppd
        );
        // And the budget still bounds pathological inputs: a 30× zoom focal
        // must not propose a giant canvas.
        let cameras_big: Vec<CameraPose> = cameras
            .iter()
            .map(|c| CameraPose {
                focal_length_px: 4438.0 * 30.0,
                ..c.clone()
            })
            .collect();
        let out_big = compute_optimal_output(&cameras_big, &sizes).expect("must frame");
        assert!(
            (out_big.crop.width as u64) * (out_big.crop.height as u64) <= 128_000_000u64,
            "crop {}x{} exceeds the output-pixel budget",
            out_big.crop.width,
            out_big.crop.height
        );
    }

    /// A 6-camera row fixture that reproduces the real handheld layout shape
    /// (frames rolled like the brava/slovenia comparison sets): the framed
    /// window must be nearly filled with actual footprint coverage. This is
    /// the ADR-0012 regression for the fixed 4% margin that kept 16-31% of
    /// auto-framed canvases fully transparent on the real sets.
    #[test]
    fn optimal_output_framing_keeps_transparent_fraction_low() {
        use crate::types::CameraPose;
        let n = 6;
        // Straight row plus a mild alternating roll (+-4deg), the handheld
        // signature that pushed single footprint corners to the bbox corners.
        let cameras: Vec<CameraPose> = (0..n)
            .map(|i| {
                let r = rotation_matrix_from_yaw_pitch_roll_deg(
                    i as f64 * 20.0 - 50.0,
                    0.0,
                    if i % 2 == 0 { 4.0 } else { -4.0 },
                );
                CameraPose {
                    rotation: [
                        [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                        [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                        [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
                    ],
                    focal_length_px: 4438.0,
                    lens: None,
                    ca: None,
                    translation: None,
                }
            })
            .collect();
        let sizes = vec![(3888u32, 2592u32); n];
        let cov = framing_coverage_quality(&cameras, &sizes, 2048, 1024)
            .expect("row layout must be measurable");
        assert!(
            cov.empty_fraction < 0.10,
            "framed window keeps {:.1}% fully-transparent canvas (ADR-0012 gate: <10%)",
            100.0 * cov.empty_fraction
        );
        // The boundary trim must not eat real content.
        assert!(
            cov.content_kept_fraction > 0.97,
            "framing trim discarded {:.1}% of covered content (gate: <3%)",
            100.0 * (1.0 - cov.content_kept_fraction)
        );
    }

    /// Content straddling the +-180deg seam must frame with the recentering
    /// yaw and the same low empty fraction (seam-safe window fit).
    #[test]
    fn optimal_output_frames_seam_straddling_row_with_recenter() {
        use crate::types::CameraPose;
        let n = 4;
        let cameras: Vec<CameraPose> = (0..n)
            .map(|i| {
                let yaw = 165.0 + i as f64 * 10.0; // 165..195deg: crosses +-180
                let r = rotation_matrix_from_yaw_pitch_roll_deg(yaw, 0.0, 0.0);
                CameraPose {
                    rotation: [
                        [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                        [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                        [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
                    ],
                    focal_length_px: 4438.0,
                    lens: None,
                    ca: None,
                    translation: None,
                }
            })
            .collect();
        let sizes = vec![(3888u32, 2592u32); n];
        let out = compute_optimal_output(&cameras, &sizes).expect("seam row must frame");
        assert!(
            out.global_yaw_deg.abs() > 90.0,
            "expected a recentering yaw for seam-straddling content, got {}",
            out.global_yaw_deg
        );
        let cov = framing_coverage_quality(&cameras, &sizes, 2048, 1024).expect("measurable");
        assert!(
            cov.empty_fraction < 0.10,
            "seam-straddling window keeps {:.1}% transparent canvas",
            100.0 * cov.empty_fraction
        );
        assert!(cov.content_kept_fraction > 0.97);
    }

    #[test]
    fn editor_state_crop_affects_output_size() {
        let mut s = EditorState {
            output_width: 100,
            output_height: 50,
            ..Default::default()
        };
        assert_eq!(s.output_size(), (100, 50));

        s.crop_rect = Some(CropRect {
            x: 10,
            y: 5,
            width: 20,
            height: 30,
        });
        assert_eq!(s.output_size(), (20, 30));
        assert_eq!(s.crop_offset(), (10, 5));
    }

    #[test]
    fn rotation_matrix_is_orthonormalish() {
        let r = rotation_matrix_from_yaw_pitch_roll_deg(10.0, -5.0, 3.0);
        let i = r * r.transpose();
        let err = (i - nalgebra::Matrix3::identity()).abs().max();
        assert!(err < 1e-10, "err={err}");
    }

    #[test]
    fn scale_crop_rect_preserves_relative_region() {
        let r = CropRect {
            x: 10,
            y: 5,
            width: 20,
            height: 10,
        };
        let s = scale_crop_rect(r, 100, 50, 200, 100).unwrap();
        assert_eq!(s.x, 20);
        assert_eq!(s.y, 10);
        assert_eq!(s.width, 40);
        assert_eq!(s.height, 20);
    }

    /// The largest clean rectangle by trying all of them.
    fn clean_by_force(rgba: &[u8], w: u32, h: u32, aspect: Option<[f64; 2]>) -> f64 {
        let covered = |x: u32, y: u32| rgba[((y * w + x) * 4 + 3) as usize] >= CLEAN_ALPHA;
        let mut best = 0.0f64;
        for y0 in 0..h {
            for x0 in 0..w {
                for y1 in y0..h {
                    for x1 in x0..w {
                        if (y0..=y1).all(|y| (x0..=x1).all(|x| covered(x, y))) {
                            let (rw, rh) = (f64::from(x1 - x0 + 1), f64::from(y1 - y0 + 1));
                            best = best.max(aspect.map_or(rw * rh, |[a, b]| (rw * b).min(rh * a)));
                        }
                    }
                }
            }
        }
        best
    }

    #[test]
    fn a_clean_crop_is_the_largest_rectangle_without_a_hole() {
        let (w, h) = (13u32, 9u32);
        let mut state = 5u32;
        for _ in 0..40 {
            let rgba: Vec<u8> = (0..w * h)
                .flat_map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    [9, 9, 9, if state >> 24 < 40 { 0 } else { 255 }]
                })
                .collect();
            for aspect in [None, Some([3.0, 2.0]), Some([1.0, 2.0])] {
                let r = clean_crop_rect_from_rgba8_alpha(&rgba, w, h, aspect).unwrap();
                for y in r.y..r.y + r.height {
                    for x in r.x..r.x + r.width {
                        assert_eq!(rgba[((y * w + x) * 4 + 3) as usize], 255);
                    }
                }
                let best = clean_by_force(&rgba, w, h, aspect);
                match aspect {
                    None => assert_eq!(f64::from(r.width * r.height), best),
                    // Whole pixels only.
                    Some([a, b]) => {
                        assert!(f64::from(r.width + 1) * b > best);
                        assert!(f64::from(r.height + 1) * a > best);
                    }
                }
            }
        }
        assert!(clean_crop_rect_from_rgba8_alpha(&[0; 16], 2, 2, None).is_none());
    }

    #[test]
    fn a_clean_crop_scales_up_inwards() {
        let rect = CropRect {
            x: 0,
            y: 3,
            width: 10,
            height: 4,
        };
        let scaled = scale_crop_rect_inwards(rect, (10, 10), (45, 45)).unwrap();
        // The full width stays; above and below lose a pixel and the rounding.
        assert_eq!((scaled.x, scaled.width), (0, 45));
        assert_eq!((scaled.y, scaled.y + scaled.height), (18, 27));
        assert_eq!(
            scale_crop_rect_inwards(rect, (10, 10), (10, 10)),
            Some(rect)
        );
    }

    #[test]
    fn a_shape_fits_inside_and_around() {
        let rect = CropRect {
            x: 10,
            y: 10,
            width: 60,
            height: 20,
        };
        let inside = shape_inside(rect, [1.0, 1.0]);
        assert_eq!((inside.x, inside.width, inside.height), (30, 20, 20));
        let around = shape_around(rect, [1.0, 1.0], 100, 100);
        assert_eq!((around.y, around.width, around.height), (0, 60, 60));
        let capped = shape_around(rect, [1.0, 1.0], 100, 40);
        assert_eq!((capped.width, capped.height), (40, 40));
        assert_eq!(capped.x, 20);
    }

    #[test]
    fn the_covered_crop_agrees_with_the_automatic_one() {
        let camera = |yaw: f64| crate::types::CameraPose {
            rotation: crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(yaw, 0.0, 0.0),
            focal_length_px: 1000.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let cameras = [camera(-20.0), camera(20.0)];
        let sizes = [(1200, 800); 2];
        let frame = compute_optimal_output(&cameras, &sizes).unwrap();
        let mut editor = EditorState::default();
        frame.apply_to(&mut editor);
        let covered = covered_crop(&editor, &cameras, &sizes).unwrap();
        // The automatic one trims thin corners, so it lies inside.
        let slack = editor.output_width / 1024 + 2;
        assert!(covered.x <= frame.crop.x + slack && covered.y <= frame.crop.y + slack);
        assert!(covered.width + 2 * slack >= frame.crop.width);
        assert!(covered.width <= frame.crop.width * 11 / 10);
        assert!(covered.height <= frame.crop.height * 13 / 10);
    }

    #[test]
    fn auto_crop_from_alpha_finds_bbox() {
        let w = 4u32;
        let h = 3u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        // Set alpha on a 2x2 block at (1,1) to (2,2) inclusive.
        for y in 1..=2 {
            for x in 1..=2 {
                let i = ((y * w + x) * 4 + 3) as usize;
                rgba[i] = 255;
            }
        }
        let r = auto_crop_rect_from_rgba8_alpha(&rgba, w, h, 1).unwrap();
        assert_eq!(
            r,
            CropRect {
                x: 1,
                y: 1,
                width: 2,
                height: 2
            }
        );
    }

    #[test]
    fn yaw_pitch_for_world_dir_reconstructs_direction() {
        let d = nalgebra::Vector3::new(0.3, 0.2, 0.93);
        let (yaw, pitch) = yaw_pitch_deg_for_world_dir([d.x, d.y, d.z]);
        let r = rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, 0.0);
        let forward = nalgebra::Vector3::new(0.0, 0.0, 1.0);
        let d2 = (r.transpose() * forward).normalize();
        let d1 = d.normalize();
        let err = (d2 - d1).norm();
        assert!(err < 1e-12, "err={err} d1={d1:?} d2={d2:?}");
    }

    #[test]
    fn auto_center_detects_partial_pano_empty_run() {
        let width = 11u32;
        let height = 4u32;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        // Opaque everywhere...
        for i in (3..rgba.len()).step_by(4) {
            rgba[i] = 255;
        }
        // ...except a 3-column empty run.
        for y in 0..height {
            for x in 4..=6 {
                let i = ((y * width + x) * 4 + 3) as usize;
                rgba[i] = 0;
            }
        }

        let yaw = auto_center_yaw_deg_from_rgba8(&rgba, width, height, 1).unwrap();
        // Empty run starts at 4, len=3, center at 5. For width=11, denom=10, u=0.5 -> lon=0.
        // yaw = -180 - 0 = -180, normalized to 180.
        assert!((yaw - 180.0).abs() < 1e-9, "yaw={yaw}");
    }

    #[test]
    fn auto_center_picks_low_discontinuity_boundary_for_full_360() {
        let width = 10u32;
        let height = 2u32;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let i = ((y * width + x) * 4) as usize;
                let v = (x as u8).saturating_mul(20);
                rgba[i] = v;
                rgba[i + 1] = v;
                rgba[i + 2] = v;
                rgba[i + 3] = 255;
            }
        }
        let yaw = auto_center_yaw_deg_from_rgba8(&rgba, width, height, 1).unwrap();
        // The wrap boundary (between 9 and 0) is large; the first minimal boundary is x=1.
        // seam_col=1 => u=1/9, lon=(u-0.5)*360=-140, yaw=-180-(-140)=-40.
        assert!((yaw + 40.0).abs() < 1e-6, "yaw={yaw}");
    }

    /// Framing must honor the camera's lens model: a fisheye boundary sample
    /// at radius r sits at angle r/f (equidistant), not atan(r/f) — the
    /// pinhole formula understates the off-axis angle and shrinks the
    /// computed content window (e.g. 86° vs 56° at r/f = 1.5), so the default
    /// crop would cut real content.
    #[test]
    fn optimal_output_honors_fisheye_lens_geometry() {
        use crate::lens::{LensModelKind, LensParams};
        use crate::types::CameraPose;

        let (w, h) = (201u32, 201u32);
        let f = 100.0f64; // half-width radius = 100 px → 57.3° equidistant
        let mut p = LensParams::from_image_size_default(w, h);
        p.kind = LensModelKind::FisheyeEquidistant;
        p.fx = f;
        p.fy = f;
        p.cx = (w as f64 - 1.0) * 0.5;
        p.cy = (h as f64 - 1.0) * 0.5;
        // Full-frame circular fisheye with a 130° circle FOV: covers the full
        // frame circle (corner radius 141 px → θ ≈ 1.41 rad ≈ 81° < 65°? no —
        // 130/2 = 65° < 81°, so corners are domain-rejected; edge midpoints
        // at r = 100 px → 57.3° stay inside, which is what this test frames).
        p.fisheye.fov_deg = 130.0;

        let cam = |lens: Option<LensParams>| CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: f,
            lens,
            ca: None,
            translation: None,
        };
        // One camera, identity rotation: the content window is the frame's
        // own footprint. The fisheye-aware footprint must reach a LARGER
        // hfov than the pinhole misread of the same frame.
        let out_fisheye = compute_optimal_output(&[cam(Some(p))], &[(w, h)]).expect("must frame");
        let out_pinhole = compute_optimal_output(&[cam(None)], &[(w, h)]).expect("must frame");
        assert!(
            out_fisheye.hfov_deg > out_pinhole.hfov_deg + 5.0,
            "fisheye hfov {:.2}° must exceed the pinhole misread {:.2}° by >5°",
            out_fisheye.hfov_deg,
            out_pinhole.hfov_deg
        );
        // And the fisheye answer must be geometrically sane: the valid
        // domain reaches θ = fov/2 = 65° at r ≈ 113 px, inside the frame
        // (corner radius 141 px), so the widest sampled boundary longitudes
        // approach but never exceed the circle FOV — well above the pinhole
        // misread and strictly below 130°.
        assert!(
            out_fisheye.hfov_deg > 115.0 && out_fisheye.hfov_deg < 130.0,
            "fisheye hfov {:.2}° must land in (115, 130)°",
            out_fisheye.hfov_deg
        );
    }
}
