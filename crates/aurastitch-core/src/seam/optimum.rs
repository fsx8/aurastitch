use std::collections::BTreeMap;

use rayon::prelude::*;

use crate::{
    parallax::{
        axis_for_output_pixel, estimate_depth_hint_axis_map,
        estimate_parallax_stress_from_localwarp, PlaneAxis,
    },
    photometric::clip::apply_image_gain,
    render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output_with_editor, world_direction_for_output_with_editor_f64,
        MaskImage,
    },
    seam::{
        cost::{
            compute_sobel_grad_mag_with_decode, luma_linear, sample_bilinear_f32,
            sample_bilinear_linear_rgb_with_decode, sample_bilinear_linear_rgba_with_decode,
        },
        label::{
            majority_filter, reassign_small_regions, MORPHOLOGICAL_KERNEL_SIZE,
            SMALL_REGION_THRESHOLD,
        },
        refine_mincut::{refine_pair_band_changes, MincutRefineParams},
        SeamContext, SeamFinder, SeamInit, SeamMap,
    },
    Error,
};

/// Optimum seam finder using energy minimization with multi-resolution support.
///
/// This implementation uses a greedy initial pass followed by local refinement
/// (approximating graph-cut alpha-expansion). Multi-resolution allows it to
/// find global structure at low resolution and refine details at high resolution.
#[derive(Debug, Default)]
pub struct OptimumSeamFinder;

fn mask_weights_or_zero(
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
fn wide_source(img: &image::DynamicImage) -> bool {
    matches!(
        img,
        image::DynamicImage::ImageRgb16(_)
            | image::DynamicImage::ImageRgba16(_)
            | image::DynamicImage::ImageRgb32F(_)
            | image::DynamicImage::ImageRgba32F(_)
    )
}
fn seam_sample(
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
fn seam_sample_has_coverage(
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
fn seam_gradients(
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

fn scaled_target_editor(ctx: &SeamContext, out_w: u32, out_h: u32) -> crate::panorama::EditorState {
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

struct MincutCostModel<'a> {
    ctx: &'a SeamContext<'a>,
    editor: &'a crate::panorama::EditorState,
    rgba: &'a [Option<image::RgbaImage>],
    grads: &'a [Vec<f32>],
    dims: &'a [(u32, u32)],
    rots: &'a [nalgebra::Matrix3<f64>],
    rot_inv: &'a nalgebra::Matrix3<f64>,
    default_axis: PlaneAxis,
    depth_hints: Option<&'a crate::parallax::DepthHintAxisMap>,
    priorities: Option<&'a [i32]>,
    priority_weight: f32,
    /// Weight of `interior_support` in the data term.
    interior_weight: f32,
    stress_field: Option<(u32, u32, &'a [f32])>,
    has_localwarp: bool,
    out_w: u32,
    out_h: u32,
    /// One-entry per-pixel memo of `(x, y) -> (world direction, plane axis)`.
    /// Both are pure functions of the OUTPUT pixel — label-independent unless
    /// `has_localwarp` — and `project` is called back-to-back at the same
    /// pixel for each candidate label (the a/b graph nodes, the luma edge
    /// weights), so the memo hits almost always. The model is used
    /// sequentially; `RefCell` is safe here. Memoized values are identical
    /// to the recomputed ones (pure), so renders are byte-identical
    /// (2026-12-03 render-speed work). Empty when `has_localwarp`.
    pixel_ctx_memo: std::cell::RefCell<Option<PixelCtx>>,
}

/// Memoized per-output-pixel projection context: `(x, y, ray, parallax axis)`.
type PixelCtx = (u32, u32, nalgebra::Vector3<f64>, PlaneAxis);

impl MincutCostModel<'_> {
    fn project(&self, i: usize, x: u32, y: u32) -> Option<(f64, f64)> {
        if i >= self.dims.len() || i >= self.rots.len() || i >= self.ctx.cameras.len() {
            return None;
        }
        let (img_w, img_h) = self.dims[i];
        // Per-pixel context via the one-entry memo (see the field doc): the
        // trig-heavy world direction and the plane axis are pure functions
        // of the output pixel and label-independent without localwarp.
        let (wdir, plane_axis) = if self.has_localwarp {
            let (dx, dy) = self
                .ctx
                .localwarp
                .and_then(|lw| lw.get(i as u32))
                .map(|m| m.disp_at(x as f64, y as f64))
                .unwrap_or((0.0, 0.0));
            let plane_axis = axis_for_output_pixel(
                self.ctx.parallax,
                self.default_axis,
                x,
                y,
                self.out_w,
                self.out_h,
                self.depth_hints,
            );
            let wdir = world_direction_for_output_with_editor_f64(
                self.editor,
                self.rot_inv,
                (x as f64) + dx,
                (y as f64) + dy,
            );
            (wdir, plane_axis)
        } else {
            let mut memo = self.pixel_ctx_memo.borrow_mut();
            match memo.as_ref() {
                Some((mx, my, mwdir, maxis)) if *mx == x && *my == y => (*mwdir, *maxis),
                _ => {
                    let plane_axis = axis_for_output_pixel(
                        self.ctx.parallax,
                        self.default_axis,
                        x,
                        y,
                        self.out_w,
                        self.out_h,
                        self.depth_hints,
                    );
                    let wdir =
                        world_direction_for_output_with_editor(self.editor, self.rot_inv, x, y);
                    *memo = Some((x, y, wdir, plane_axis));
                    (wdir, plane_axis)
                }
            }
        };
        project_world_dir_to_pixel(
            &self.rots[i],
            &self.ctx.cameras[i],
            img_w,
            img_h,
            wdir,
            plane_axis.as_str(),
        )
    }

    fn data_cost(&self, x: u32, y: u32, label: u16) -> f64 {
        let i = label as usize;
        let Some((sx, sy)) = self.project(i, x, y) else {
            return 1.0e9;
        };
        let (img_w, img_h) = self.dims[i];
        let (exclude, include) =
            mask_weights_or_zero(self.ctx.masks, i, img_w, img_h, sx, sy).unwrap_or((0.0, 0.0));
        // Same geometric prior as the main solver: a source's local gradient
        // is not a valid per-pixel label preference (it makes the label map
        // follow image texture). Gradient/color disagreement belongs on label
        // boundaries: see `PairDisagreement` for the min-cut's edge weights.
        let mut cost = -interior_support(img_w, img_h, sx, sy) * self.interior_weight
            + sample_bilinear_f32(&self.grads[i], img_w, img_h, sx, sy) * GRAD_TIE_BREAK_WEIGHT;
        if let Some(p) = self.priorities {
            cost -= (p[i] as f32) * self.priority_weight;
        }
        cost += (exclude as f32) * 1000.0;
        // A transparent sample is not a sample — the same exclusion the
        // mask term applies (the `sample::alpha_is_coverage` contract, which
        // the render path uses too).
        if !seam_sample_has_coverage(
            &self.ctx.images[i],
            self.rgba[i].as_ref(),
            sx,
            sy,
            self.ctx.input_decode,
        ) {
            cost += 1000.0;
        }
        cost -= (include as f32) * 10.0;
        if let Some(deghost) = self.ctx.deghost {
            cost += deghost.bias_cost_at_size(i, x, y, self.out_w, self.out_h);
        }
        cost as f64
    }

    fn sample_luma(&self, i: usize, x: u32, y: u32) -> Option<f32> {
        if i >= self.rgba.len() {
            return None;
        }
        let (sx, sy) = self.project(i, x, y)?;
        // A transparent sample is not a sample — the edge-weight
        // pipeline treats it like a non-projecting sample (the documented
        // `delta = 1.0` legacy fallback / a skipped high-pass sample), so
        // garbage RGB under transparency never drives the cut. The RGBA
        // sampler's RGB half is byte-identical to the RGB one.
        let (mut rgb, a) = seam_sample(
            &self.ctx.images[i],
            self.rgba[i].as_ref(),
            sx,
            sy,
            self.ctx.input_decode,
        );
        if !crate::sample::alpha_is_coverage(a) {
            return None;
        }
        rgb = apply_image_gain(self.ctx.gains, i, &self.ctx.images[i], rgb);
        Some(luma_linear(rgb))
    }

    /// Parallax stress term of the min-cut edge weight, added to the
    /// disagreement term by the caller.
    fn parallax_edge_weight(&self, x: u32, y: u32) -> f64 {
        let mut weight = 0.0f64;
        if let Some(px) = self.ctx.parallax {
            let w_par = px.seam.parallax_smoothness_weight;
            if w_par > 0.0 {
                if let Some((fw, fh, field)) = self.stress_field {
                    if fw > 0 && fh > 0 {
                        let u = ((x as f64) + 0.5) / (self.out_w.max(1) as f64);
                        let v = ((y as f64) + 0.5) / (self.out_h.max(1) as f64);
                        let fx = (u * (fw as f64)).clamp(0.0, (fw as f64) - 1e-9);
                        let fy = (v * (fh as f64)).clamp(0.0, (fh as f64) - 1e-9);
                        let ix = fx.floor().clamp(0.0, (fw - 1) as f64) as u32;
                        let iy = fy.floor().clamp(0.0, (fh - 1) as f64) as u32;
                        let si = (iy as usize) * (fw as usize) + (ix as usize);
                        let s = field.get(si).copied().unwrap_or(0.0);
                        weight += (s * w_par) as f64;
                    }
                }
            }
        }
        weight
    }
}

/// How much two sources disagree along a possible seam, per solve pixel.
///
/// The disagreement is the mean over 3x3 pixels of the absolute difference in
/// square-root luma, after removing the pair's median difference over the
/// band (its exposure offset). It must be made absolute before it is averaged:
/// a signed mean cancels at every edge, so an object that only one source
/// shows would cost nothing. The square root puts light and dark regions on
/// one visible scale. Pixels without a sample from both sources count as full
/// disagreement.
struct PairDisagreement<'m, 'a> {
    model: &'m MincutCostModel<'a>,
    a: u16,
    b: u16,
    grid: CellGrid,
    /// Exposure offset of the pair over the band.
    offset: f32,
    /// Window the values are kept for: the band and two cells around it.
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    /// Differences at the cell centres; NaN = not sampled yet, infinite = no
    /// sample from one of the two.
    diffs: std::cell::RefCell<Vec<f32>>,
    /// Finished disagreements; NaN = not computed yet.
    values: std::cell::RefCell<Vec<f32>>,
}

impl<'m, 'a> PairDisagreement<'m, 'a> {
    fn new(
        model: &'m MincutCostModel<'a>,
        grid: CellGrid,
        band: &crate::seam::refine_mincut::PairBand,
        a: u16,
        b: u16,
    ) -> Self {
        let x0 = band.x0.saturating_sub(2);
        let y0 = band.y0.saturating_sub(2);
        let w = (band.x0 + band.w + 2).min(grid.w) - x0;
        let h = (band.y0 + band.h + 2).min(grid.h) - y0;
        let empty = vec![f32::NAN; w as usize * h as usize];
        let mut field = Self {
            model,
            a,
            b,
            grid,
            offset: 0.0,
            x0,
            y0,
            w,
            h,
            diffs: std::cell::RefCell::new(empty.clone()),
            values: std::cell::RefCell::new(empty),
        };
        let mut band_diffs: Vec<f32> = band
            .pixels(grid.w)
            .map(|(x, y, _)| field.center_diff(x, y))
            .filter(|d| d.is_finite())
            .collect();
        if !band_diffs.is_empty() {
            let mid = band_diffs.len() / 2;
            field.offset = *band_diffs.select_nth_unstable_by(mid, f32::total_cmp).1;
        }
        field
    }

    fn index(&self, x: u32, y: u32) -> usize {
        (y - self.y0) as usize * self.w as usize + (x - self.x0) as usize
    }

    /// Difference in square-root luma at a canvas pixel.
    fn diff(&self, x: u32, y: u32) -> f32 {
        match (
            self.model.sample_luma(self.a as usize, x, y),
            self.model.sample_luma(self.b as usize, x, y),
        ) {
            (Some(la), Some(lb)) => {
                let d = la.max(0.0).sqrt() - lb.max(0.0).sqrt();
                if d.is_finite() {
                    d
                } else {
                    f32::INFINITY
                }
            }
            _ => f32::INFINITY,
        }
    }

    fn center_diff(&self, x: u32, y: u32) -> f32 {
        let i = self.index(x, y);
        let known = self.diffs.borrow()[i];
        if !known.is_nan() {
            return known;
        }
        let (px, py) = self.grid.center(x, y);
        let d = self.diff(px, py);
        self.diffs.borrow_mut()[i] = d;
        d
    }

    /// Disagreement of a band cell or a neighbour of one.
    fn at(&self, x: u32, y: u32) -> f32 {
        let i = self.index(x, y);
        let known = self.values.borrow()[i];
        if !known.is_nan() {
            return known;
        }
        let v = self.compute(x, y);
        self.values.borrow_mut()[i] = v;
        v
    }

    fn compute(&self, x: u32, y: u32) -> f32 {
        if !self.center_diff(x, y).is_finite() {
            return 1.0;
        }
        let (mut sum, mut count) = (0.0f32, 0u32);
        let mut add = |d: f32| {
            if d.is_finite() {
                sum += (d - self.offset).abs();
                count += 1;
            }
        };
        for dy in -1i64..=1 {
            for dx in -1i64..=1 {
                if self.grid.cell == 1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx >= self.x0 as i64
                        && ny >= self.y0 as i64
                        && nx < (self.x0 + self.w) as i64
                        && ny < (self.y0 + self.h) as i64
                    {
                        add(self.center_diff(nx as u32, ny as u32));
                    }
                } else {
                    let (px, py) = self.grid.center(x, y);
                    let step = (self.grid.cell / 3).max(1) as i64;
                    let (nx, ny) = (px as i64 + dx * step, py as i64 + dy * step);
                    if nx >= 0
                        && ny >= 0
                        && nx < self.model.out_w as i64
                        && ny < self.model.out_h as i64
                    {
                        add(self.diff(nx as u32, ny as u32));
                    }
                }
            }
        }
        sum / count as f32
    }
}

/// The grid a min-cut pass solves on: square cells of the solve canvas.
#[derive(Clone, Copy)]
struct CellGrid {
    cell: u32,
    w: u32,
    h: u32,
    canvas_w: u32,
    canvas_h: u32,
}

impl CellGrid {
    fn new(canvas_w: u32, canvas_h: u32, cell: u32) -> Self {
        Self {
            cell,
            w: canvas_w.div_ceil(cell),
            h: canvas_h.div_ceil(cell),
            canvas_w,
            canvas_h,
        }
    }

    /// Canvas pixel that stands for a cell.
    fn center(&self, x: u32, y: u32) -> (u32, u32) {
        (
            (x * self.cell + self.cell / 2).min(self.canvas_w - 1),
            (y * self.cell + self.cell / 2).min(self.canvas_h - 1),
        )
    }

    /// Canvas pixel indexes of a cell.
    fn pixels(&self, x: u32, y: u32) -> impl Iterator<Item = (u32, u32, usize)> {
        let g = *self;
        let xs = x * g.cell..((x + 1) * g.cell).min(g.canvas_w);
        (y * g.cell..((y + 1) * g.cell).min(g.canvas_h)).flat_map(move |py| {
            xs.clone()
                .map(move |px| (px, py, py as usize * g.canvas_w as usize + px as usize))
        })
    }
}

/// Move the seams between neighbouring labels to the cheapest path within
/// `params.band` cells of `grid`.
fn mincut_pass<'a, M>(
    labels: &mut [u16],
    grid: CellGrid,
    n: usize,
    params: &MincutRefineParams,
    pins: Option<&[u16]>,
    make_model: &M,
) where
    M: Fn() -> MincutCostModel<'a> + Sync,
{
    let (gw, gh) = (grid.w, grid.h);
    let cells = |f: &mut dyn FnMut(u32, u32) -> u16| -> Vec<u16> {
        let mut out = Vec::with_capacity(gw as usize * gh as usize);
        for y in 0..gh {
            for x in 0..gw {
                out.push(f(x, y));
            }
        }
        out
    };
    // A cell with a pin anywhere inside is pinned.
    let cell_pins = pins.map(|pins| {
        cells(&mut |x, y| {
            grid.pixels(x, y)
                .map(|(_, _, i)| pins[i])
                .find(|&p| p != 0)
                .unwrap_or(0)
        })
    });
    let before = cells(&mut |x, y| match cell_pins
        .as_ref()
        .map(|p| p[y as usize * gw as usize + x as usize])
    {
        Some(pin) if pin != 0 => pin - 1,
        _ => {
            let (px, py) = grid.center(x, y);
            labels[py as usize * grid.canvas_w as usize + px as usize]
        }
    });
    let mut field = before.clone();
    // Supersets of each label's box: a refine only moves cells between its two
    // labels, so growing the receiving box keeps them valid. They bound each
    // pair's band window (`pair_band`).
    let mut label_boxes = crate::seam::refine_mincut::label_boxes(&field, gw, n);
    // A cell stands for cell^2 pixels but its sides are only `cell` long.
    let data_scale = f64::from(grid.cell);
    let pairs = collect_adjacent_pairs(&field, gw, gh);
    // A pair's refine reads and rewrites only cells of its own two labels
    // (`refine_label_pair_changes`), so pairs without a common label commute.
    // A wave's pairs solve concurrently against the same field and their
    // changes apply in pair order: the labels of a sequential loop.
    for wave in mincut_pair_waves(&pairs) {
        let wave_changes: Vec<Vec<(usize, u16)>> = wave
            .par_iter()
            .map_init(make_model, |model, &(a, b)| {
                let band = crate::seam::refine_mincut::pair_band(
                    &field,
                    gw,
                    gh,
                    a,
                    b,
                    params.band,
                    label_boxes.get(usize::from(a)).copied().flatten(),
                    label_boxes.get(usize::from(b)).copied().flatten(),
                );
                if band.w == 0 {
                    return Vec::new();
                }
                let model = &*model;
                let disagreement = PairDisagreement::new(model, grid, &band, a, b);
                refine_pair_band_changes(
                    &field,
                    gw,
                    gh,
                    a,
                    b,
                    params,
                    cell_pins.as_deref(),
                    &band,
                    |x, y, label| {
                        let (px, py) = grid.center(x, y);
                        model.data_cost(px, py, label) * data_scale
                    },
                    |x, y| {
                        let (px, py) = grid.center(x, y);
                        params.lambda * f64::from(disagreement.at(x, y)) / DISAGREEMENT_PER_PIXEL
                            + model.parallax_edge_weight(px, py)
                    },
                )
            })
            .collect();
        for changes in wave_changes {
            for (idx, label) in changes {
                field[idx] = label;
                if let Some(slot) = label_boxes.get_mut(usize::from(label)) {
                    let x = (idx % gw as usize) as u32;
                    let y = (idx / gw as usize) as u32;
                    crate::seam::refine_mincut::extend_label_box(slot, x, y);
                }
            }
        }
    }
    if grid.cell == 1 {
        labels.copy_from_slice(&field);
        return;
    }
    // Hand the moved cells back to the canvas. Pins stay, and so does a pixel
    // the new source does not cover: its neighbours only stand for the cell.
    let model = make_model();
    for (i, (&old, &new)) in before.iter().zip(&field).enumerate() {
        if old == new {
            continue;
        }
        for (px, py, p) in grid.pixels((i % gw as usize) as u32, (i / gw as usize) as u32) {
            if labels[p] == old
                && pins.is_none_or(|pins| pins[p] == 0)
                && model.project(usize::from(new), px, py).is_some()
            {
                labels[p] = new;
            }
        }
    }
}

/// Group label pairs into waves of pairwise label-disjoint pairs, keeping
/// every pair after each earlier pair it shares a label with (a topological
/// order of the sequential pair loop's dependencies). Pairs keep their
/// relative order inside a wave.
fn mincut_pair_waves(pairs: &[(u16, u16)]) -> Vec<Vec<(u16, u16)>> {
    let mut last_wave: std::collections::HashMap<u16, usize> = std::collections::HashMap::new();
    let mut waves: Vec<Vec<(u16, u16)>> = Vec::new();
    for &(a, b) in pairs {
        let wave = [a, b]
            .iter()
            .filter_map(|l| last_wave.get(l).map(|w| w + 1))
            .max()
            .unwrap_or(0);
        if waves.len() <= wave {
            waves.resize_with(wave + 1, Vec::new);
        }
        waves[wave].push((a, b));
        last_wave.insert(a, wave);
        last_wave.insert(b, wave);
    }
    waves
}

fn collect_adjacent_pairs(labels: &[u16], w: u32, h: u32) -> Vec<(u16, u16)> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut pairs = std::collections::BTreeSet::new();
    for y in 0..h {
        for x in 0..w {
            let l = labels[(y as usize) * (w as usize) + x as usize];
            if l == u16::MAX {
                continue;
            }
            if x + 1 < w {
                let r = labels[(y as usize) * (w as usize) + (x + 1) as usize];
                if r != u16::MAX && r != l {
                    pairs.insert((l.min(r), l.max(r)));
                }
            }
            if y + 1 < h {
                let d = labels[((y + 1) as usize) * (w as usize) + x as usize];
                if d != u16::MAX && d != l {
                    pairs.insert((l.min(d), l.max(d)));
                }
            }
        }
    }
    pairs.into_iter().collect()
}
/// Prefer source pixels away from the frame edge before considering local
/// image detail. Unlike `feather_weight`, this stays graded throughout the
/// frame, giving the discrete label solver a spatially coherent prior.
fn interior_support(img_w: u32, img_h: u32, x: f64, y: f64) -> f32 {
    if img_w < 2 || img_h < 2 {
        return 0.0;
    }
    let dx = x.min((img_w - 1) as f64 - x).max(0.0);
    let dy = y.min((img_h - 1) as f64 - y).max(0.0);
    let half_short_edge = ((img_w.min(img_h) - 1) as f64 * 0.5).max(1.0);
    (dx.min(dy) / half_short_edge).clamp(0.0, 1.0) as f32
}

const INTERIOR_SUPPORT_WEIGHT: f32 = 4.0;

/// The same weight inside the min-cut refine. The seam it starts from already
/// lies midway between the frames and the band limits how far it can move, so
/// the frame centre only settles ties there. At full weight it outweighs any
/// disagreement as soon as the seam has to move by a few dozen pixels.
const MINCUT_INTERIOR_SUPPORT_WEIGHT: f32 = 0.4;

/// Disagreement (square-root luma, 0 to 1) that costs as much as one more
/// pixel of seam. It must be well below what is visible (0.05 or so), or a
/// short seam through an object is cheaper than a longer one around it.
const DISAGREEMENT_PER_PIXEL: f64 = 0.01;

/// Side of the cells of the finer coarse min-cut pass, in solve pixels; the
/// first pass uses cells of twice the side.
const MINCUT_COARSE_CELL: u32 = 8;

/// Tie-break weight for the Sobel gradient magnitude in the seam data term.
///
/// The data term is deliberately geometric-first (`interior_support`): a
/// source's local gradient must not drive label choice, or the label map
/// follows image texture. But purely geometric costs tie exactly on
/// degenerate inputs (e.g. duplicate cameras projecting identically), which
/// yields uniform label maps with no adjacent pairs for the min-cut refine
/// stage to improve. This epsilon keeps texture strictly as a tie-breaker:
/// it decides only (near-)exact geometric ties and is negligible next to
/// real support differentials.
const GRAD_TIE_BREAK_WEIGHT: f32 = 1e-5;

/// Rows per band for the grid-accelerated per-pixel seam loops.
const GRID_BAND_ROWS: usize = 64;

/// The render's canvas-aligned warp grid (`render::warp_grid`, ADR-0043) for
/// rows `[y0, y0 + rows)` of an `out_w x out_h` seam canvas, built for the
/// images with `wanted(i)`. Its coverage decision (`source_xy_at` is `Some`)
/// is the exact bounded projection's at every pixel, so the per-pixel seam
/// loops use it to skip images that cannot cover a pixel. Valid only where
/// the source map depends on the output pixel alone ([`seam_grid_valid`]).
#[allow(clippy::too_many_arguments)]
fn seam_band_grid(
    ctx: &SeamContext<'_>,
    rots: &[nalgebra::Matrix3<f64>],
    dims: &[(u32, u32)],
    n: usize,
    default_axis: PlaneAxis,
    editor: &crate::panorama::EditorState,
    rot_inv: &nalgebra::Matrix3<f64>,
    (y0, rows): (u32, u32),
    (out_w, out_h): (u32, u32),
    wanted: impl Fn(usize) -> bool,
) -> crate::render::warp_grid::WarpGrid {
    crate::render::warp_grid::WarpGrid::build_subset(
        &crate::render::warp_grid::WarpGridInputs {
            rots,
            cameras: &ctx.cameras[..n],
            dims,
            plane_axis: default_axis.as_str(),
        },
        n,
        wanted,
        0,
        y0,
        out_w,
        rows,
        out_w,
        out_h,
        |x, y| world_direction_for_output_with_editor(editor, rot_inv, x, y),
    )
}

/// No localwarp displacement and no per-pixel parallax plane: the condition
/// under which the render uses the warp grid too.
fn seam_grid_valid(ctx: &SeamContext<'_>, has_localwarp: bool) -> bool {
    !has_localwarp && !ctx.parallax.is_some_and(|p| p.enabled())
}

/// Per-label data cost shared by the greedy and watershed initializations:
/// `None` = the source does not visibly cover the output pixel (projection
/// failure or `feather_weight <= 0`), and mask errors propagate. The ICM sweeps
/// keep their own inlined copy of the same term.
struct InitCostModel<'a> {
    ctx: &'a SeamContext<'a>,
    editor: &'a crate::panorama::EditorState,
    rgba: &'a [Option<image::RgbaImage>],
    grads: &'a [Vec<f32>],
    dims: &'a [(u32, u32)],
    rots: &'a [nalgebra::Matrix3<f64>],
    rot_inv: &'a nalgebra::Matrix3<f64>,
    default_axis: PlaneAxis,
    depth_hints: Option<&'a crate::parallax::DepthHintAxisMap>,
    priorities: Option<&'a [i32]>,
    priority_weight: f32,
    has_localwarp: bool,
    out_w: u32,
    out_h: u32,
}

impl InitCostModel<'_> {
    fn cost(&self, x: u32, y: u32, i: usize) -> Result<Option<f32>, Error> {
        let plane_axis = axis_for_output_pixel(
            self.ctx.parallax,
            self.default_axis,
            x,
            y,
            self.out_w,
            self.out_h,
            self.depth_hints,
        );
        let wdir = if self.has_localwarp {
            let (dx, dy) = self
                .ctx
                .localwarp
                .and_then(|lw| lw.get(i as u32))
                .map(|m| m.disp_at(x as f64, y as f64))
                .unwrap_or((0.0, 0.0));
            world_direction_for_output_with_editor_f64(
                self.editor,
                self.rot_inv,
                (x as f64) + dx,
                (y as f64) + dy,
            )
        } else {
            world_direction_for_output_with_editor(self.editor, self.rot_inv, x, y)
        };
        self.cost_at(x, y, i, plane_axis, Some(wdir))
    }

    /// [`Self::cost`] with the caller-precomputed pixel-only plane axis and
    /// (no-localwarp) world direction: both are pure functions of the OUTPUT
    /// pixel — label-independent unless `has_localwarp` — so the greedy
    /// label loop computes them once per pixel instead of once per label
    /// (byte-identical; 2026-12-03 render-speed work). `wdir_no_lw` must be
    /// `None` only when `has_localwarp`, in which case it is derived here
    /// per label.
    fn cost_at(
        &self,
        x: u32,
        y: u32,
        i: usize,
        plane_axis: PlaneAxis,
        wdir_no_lw: Option<nalgebra::Vector3<f64>>,
    ) -> Result<Option<f32>, Error> {
        let wdir = if self.has_localwarp {
            let (dx, dy) = self
                .ctx
                .localwarp
                .and_then(|lw| lw.get(i as u32))
                .map(|m| m.disp_at(x as f64, y as f64))
                .unwrap_or((0.0, 0.0));
            world_direction_for_output_with_editor_f64(
                self.editor,
                self.rot_inv,
                (x as f64) + dx,
                (y as f64) + dy,
            )
        } else {
            wdir_no_lw.expect("no-localwarp direction required when has_localwarp is false")
        };
        let (img_w, img_h) = self.dims[i];
        let Some((sx, sy)) = project_world_dir_to_pixel(
            &self.rots[i],
            &self.ctx.cameras[i],
            img_w,
            img_h,
            wdir,
            plane_axis.as_str(),
        ) else {
            return Ok(None);
        };
        let vis = feather_weight(img_w, img_h, sx, sy);
        if vis <= 0.0 {
            return Ok(None);
        }
        let (exclude, include) = mask_weights_or_zero(self.ctx.masks, i, img_w, img_h, sx, sy)?;

        // A source's local gradient is not a valid per-pixel label
        // preference: choosing the locally flattest source makes the
        // label map follow image texture. Keep the data term geometric;
        // gradient/color disagreement belongs on label boundaries below.
        let mut cost = -interior_support(img_w, img_h, sx, sy) * INTERIOR_SUPPORT_WEIGHT
            + sample_bilinear_f32(&self.grads[i], img_w, img_h, sx, sy) * GRAD_TIE_BREAK_WEIGHT;
        if let Some(p) = self.priorities {
            cost -= (p[i] as f32) * self.priority_weight;
        }
        cost += (exclude as f32) * 1000.0;
        // A transparent sample is not a sample — the same exclusion the
        // mask term applies (the `sample::alpha_is_coverage` contract, which
        // the render path uses too).
        if !seam_sample_has_coverage(
            &self.ctx.images[i],
            self.rgba[i].as_ref(),
            sx,
            sy,
            self.ctx.input_decode,
        ) {
            cost += 1000.0;
        }
        cost -= (include as f32) * 10.0;
        if let Some(deghost) = self.ctx.deghost {
            cost += deghost.bias_cost_at_size(i, x, y, self.out_w, self.out_h);
        }
        Ok(Some(cost))
    }
}

impl SeamFinder for OptimumSeamFinder {
    fn compute_seam(&self, ctx: &SeamContext) -> Result<SeamMap, Error> {
        let n = ctx.images.len().min(ctx.cameras.len());
        let (full_w, full_h) = ctx.editor.output_size();
        if n == 0 || full_w == 0 || full_h == 0 {
            return Ok(SeamMap::LabelMap {
                width: full_w,
                height: full_h,
                labels: Vec::new(),
            });
        }

        // Back-compat: seam selection historically assumed "z" even when viewpoint correction
        // was enabled. Only switch to plane-aware axis selection when parallax guidance is
        // explicitly enabled.
        let default_axis = ctx
            .parallax
            .filter(|p| p.enabled())
            .map(|_| PlaneAxis::from_axis_str(ctx.viewpoint_plane_axis))
            .unwrap_or(PlaneAxis::Z);

        let depth_hints = ctx
            .parallax
            .filter(|p| p.enabled() && p.mode_is_auto() && p.depth_hints.enabled)
            .and_then(|p| {
                estimate_depth_hint_axis_map(
                    ctx.images,
                    ctx.cameras,
                    ctx.editor,
                    ctx.masks,
                    ctx.gains,
                    &p.depth_hints,
                    ctx.input_decode,
                )
            });
        let stress_field =
            estimate_parallax_stress_from_localwarp(ctx.localwarp, full_w, full_h, 0.125);

        // Per-image conversions and gradients are independent: run them on
        // the rayon pool (order-preserving collect, byte-identical).
        let rgba: Vec<Option<image::RgbaImage>> = ctx.images[..n]
            .par_iter()
            .map(|i| (!wide_source(i)).then(|| i.to_rgba8()))
            .collect();
        let dims: Vec<(u32, u32)> = ctx
            .images
            .iter()
            .take(n)
            .map(|img| (img.width(), img.height()))
            .collect();
        let rots: Vec<nalgebra::Matrix3<f64>> = ctx
            .cameras
            .iter()
            .take(n)
            .map(camera_rotation_matrix)
            .collect();
        let grads: Vec<Vec<f32>> = rgba
            .par_iter()
            .zip(ctx.images[..n].par_iter())
            .map(|(rgba, img)| seam_gradients(img, rgba.as_ref(), ctx.input_decode))
            .collect();

        let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
            ctx.editor.global_yaw_deg,
            ctx.editor.global_pitch_deg,
            ctx.editor.global_roll_deg,
        )
        .transpose();
        let has_localwarp = ctx.localwarp.is_some_and(|lw| !lw.is_empty());

        let seam_params = ctx.seam_params.unwrap_or_default();
        // Public entry: a short `priorities` slice would panic the `&p[..n]`
        // below — reject it with the caller-facing error instead.
        let priorities = match ctx.priorities {
            None => None,
            Some(p) if p.len() >= n => Some(&p[..n]),
            Some(p) => {
                return Err(Error::InvalidControlPoints {
                    message: format!(
                        "seam priorities length {} does not cover {} images",
                        p.len(),
                        n
                    ),
                })
            }
        };

        // ADR-0032: hard label pins at the solve's full resolution.
        // Pins referencing an image index at or beyond `n` are dropped
        // (deterministically treated as unconstrained); the field dimensions
        // must match the solve resolution exactly.
        let constraints: Option<Vec<u16>> = match ctx.constraints {
            None => None,
            Some(c) => {
                if c.width != full_w
                    || c.height != full_h
                    || c.pins.len() != c.width as usize * c.height as usize
                {
                    return Err(Error::InvalidControlPoints {
                        message: format!(
                            "seam constraints have wrong dimensions {}x{} (len {}) expected {full_w}x{full_h}",
                            c.width, c.height,
                            c.pins.len()
                        ),
                    });
                }
                let mut pins = c.pins.clone();
                for p in pins.iter_mut() {
                    if *p != 0 && (*p as usize) > n {
                        *p = 0;
                    }
                }
                Some(pins)
            }
        };

        // Clamp the pyramid depth: seam_levels arrives from project JSON, and a
        // value >= 32 would shift-overflow below (panic in debug, garbage scale
        // in release). More than ~16 levels is meaningless for image pyramids.
        let levels = seam_params.levels.clamp(1, 16);
        // solve resolution (`precision_log2 <= 0`, see
        // `SeamParams::precision_log2`): the finest solved level becomes
        // `full / 2^(-precision_log2)`; the `levels` pyramid keeps its step
        // count above that floor (coarsest = finest + levels - 1). `0` keeps
        // the legacy loop bounds `(0..levels)` exactly. The magnitude is
        // clamped defensively (project/CLI validation already rejects > 0)
        // and further reduced so the finest solve grid still has >= 1 px.
        let mut min_level = (-seam_params.precision_log2).clamp(0, 16) as u32;
        while min_level > 0 && ((full_w >> min_level) == 0 || (full_h >> min_level) == 0) {
            min_level -= 1;
        }
        let mut current_labels = Vec::new();
        let mut current_w = 0;
        let mut current_h = 0;

        for level in (min_level..min_level + levels).rev() {
            // 1u64 (not 1i32): level can reach min_level + levels - 1 <= 31,
            // which would overflow a 32-bit shift.
            let scale = 1.0 / (1u64 << level) as f64;
            let target_w = ((full_w as f64) * scale).round() as u32;
            let target_h = ((full_h as f64) * scale).round() as u32;

            if target_w == 0 || target_h == 0 {
                continue;
            }

            let mut labels = if current_labels.is_empty() {
                // Initial greedy pass for the lowest resolution.
                vec![u16::MAX; (target_w as usize) * (target_h as usize)]
            } else {
                // Upscale current_labels to target resolution.
                self.upscale_labels(&current_labels, current_w, current_h, target_w, target_h)
            };
            let level_pins = constraints.as_ref().map(|pins| {
                crate::seam::downsample_pin_field(pins, full_w, full_h, target_w, target_h)
            });
            // Re-enforce pins at this level's resolution: coarse pyramid
            // levels may drop thin strokes by nearest-downsampling, and the
            // upscaled guess of a dropped stroke carries a foreign label.
            // Finest-level re-enforcement keeps every pin exact regardless.
            if let Some(pins) = level_pins.as_ref() {
                for (l, &p) in labels.iter_mut().zip(pins.iter()) {
                    if p != 0 {
                        *l = p - 1;
                    }
                }
            }

            self.refine_seams(
                &mut labels,
                target_w,
                target_h,
                n,
                &rgba,
                &grads,
                &dims,
                &rots,
                &rot_inv,
                ctx,
                default_axis,
                depth_hints.as_ref(),
                stress_field
                    .as_ref()
                    .map(|(sw, sh, s)| (*sw, *sh, s.as_slice())),
                priorities,
                &seam_params,
                has_localwarp,
                level_pins.as_deref(),
                level == min_level, // only do greedy if first time or maybe every time?
                // Actually, if we upscaled, we already have a good guess.
                current_labels.is_empty(),
            )?;

            current_labels = labels;
            current_w = target_w;
            current_h = target_h;
        }

        // Final cleanup runs at the SOLVED finest scale (see
        // `SeamParams::precision_log2`), so
        // the full-resolution pin field is nearest-downsampled to match.
        let cleanup_pins_storage;
        let cleanup_pins: Option<&[u16]> = match constraints.as_ref() {
            None => None,
            Some(pins) if current_w == full_w && current_h == full_h => Some(pins.as_slice()),
            Some(pins) => {
                cleanup_pins_storage = Some(crate::seam::downsample_pin_field(
                    pins, full_w, full_h, current_w, current_h,
                ));
                cleanup_pins_storage.as_deref()
            }
        };
        reassign_small_regions(
            &mut current_labels,
            current_w,
            current_h,
            SMALL_REGION_THRESHOLD,
            cleanup_pins,
        );
        majority_filter(
            &mut current_labels,
            current_w,
            current_h,
            MORPHOLOGICAL_KERNEL_SIZE,
            cleanup_pins,
        );

        if seam_params.mincut_band > 0 && current_w > 0 && current_h > 0 {
            let mincut_editor = scaled_target_editor(ctx, current_w, current_h);
            // One cost model per rayon worker: the model's one-entry memo is
            // a RefCell, and memoized values are pure (identical per copy).
            let make_model = || MincutCostModel {
                ctx,
                editor: &mincut_editor,
                rgba: &rgba,
                grads: &grads,
                dims: &dims,
                rots: &rots,
                rot_inv: &rot_inv,
                default_axis,
                depth_hints: depth_hints.as_ref(),
                priorities,
                priority_weight: seam_params.priority_weight,
                interior_weight: MINCUT_INTERIOR_SUPPORT_WEIGHT,
                stress_field: stress_field
                    .as_ref()
                    .map(|(sw, sh, s)| (*sw, *sh, s.as_slice())),
                has_localwarp,
                out_w: current_w,
                out_h: current_h,
                pixel_ctx_memo: std::cell::RefCell::new(None),
            };
            for (i, (img_w, img_h)) in dims.iter().enumerate().take(n) {
                mask_weights_or_zero(ctx.masks, i, *img_w, *img_h, 0.0, 0.0)?;
            }
            // First on coarse cells, so that the seam can leave the band and
            // go around an object, then on pixels. The finer coarse cells are
            // no larger than the band, so the pixel pass reaches across their
            // steps.
            let cell = seam_params.mincut_band.min(MINCUT_COARSE_CELL);
            let coarse = [2 * cell, cell].into_iter().filter(|_| cell > 1);
            for cell in coarse.chain([1]) {
                mincut_pass(
                    &mut current_labels,
                    CellGrid::new(current_w, current_h, cell),
                    n,
                    &MincutRefineParams {
                        band: seam_params.mincut_band,
                        lambda: MincutRefineParams::default().lambda
                            * f64::from(seam_params.smoothness_weight),
                    },
                    cleanup_pins,
                    &make_model,
                );
            }
        }

        // Apply: nearest-upscale the solved label map to full resolution,
        // then re-enforce the full-resolution
        // pin contract exactly — the coarse solve may drop thin strokes that
        // nearest-downsampling cannot represent.
        if current_w < full_w || current_h < full_h {
            let upscaled =
                self.upscale_labels(&current_labels, current_w, current_h, full_w, full_h);
            current_labels = upscaled;
            current_w = full_w;
            current_h = full_h;
            if let Some(pins) = constraints.as_ref() {
                for (l, &p) in current_labels.iter_mut().zip(pins.iter()) {
                    if p != 0 {
                        *l = p - 1;
                    }
                }
            }
        }

        // A coarse cell may straddle a source boundary, transparent region,
        // or exclusion mask. Its nearest-upscaled owner is not necessarily a
        // sample at every full-resolution pixel. Repair only invalid owners;
        // keep the solved seam everywhere else.
        if min_level > 0 {
            let sources: Vec<_> = ctx
                .images
                .iter()
                .take(n)
                .map(crate::sample::SampleImage::from_dynamic)
                .collect();
            let editor = scaled_target_editor(ctx, full_w, full_h);
            // 2026-12-08 seam-speed work: rows are independent (each reads
            // and writes only its own pixels), so they run on the rayon pool
            // with one cost model per worker (the model's one-entry memo is
            // a RefCell and is pure, so per-worker copies give identical
            // values). Errors are reported in row-major order, exactly as
            // the sequential loop returned the first one.
            let make_model = || MincutCostModel {
                ctx,
                editor: &editor,
                rgba: &rgba,
                grads: &grads,
                dims: &dims,
                rots: &rots,
                rot_inv: &rot_inv,
                default_axis,
                depth_hints: depth_hints.as_ref(),
                priorities,
                priority_weight: seam_params.priority_weight,
                interior_weight: INTERIOR_SUPPORT_WEIGHT,
                stress_field: stress_field
                    .as_ref()
                    .map(|(w, h, s)| (*w, *h, s.as_slice())),
                has_localwarp,
                out_w: full_w,
                out_h: full_h,
                pixel_ctx_memo: std::cell::RefCell::new(None),
            };
            let pins_ref = constraints.as_deref();
            // The repair reads only the owner's
            // coverage for almost every pixel. Without localwarp or parallax
            // planes the source map depends on the output pixel only, so each
            // band of rows takes the render's canvas-aligned warp grid
            // (`render::warp_grid`, ADR-0043) for the band's unmasked opaque
            // owners: its coverage decision is the exact projection's at
            // every pixel (interpolated coordinates near an edge fall back to
            // the exact projection). Masked or alpha sources, uncovered
            // owners and the donor search keep the exact per-pixel path.
            let grid_ok = seam_grid_valid(ctx, has_localwarp);
            let grid_image: Vec<bool> = (0..n)
                .map(|i| {
                    !ctx.masks.contains_key(&(i as u32))
                        && matches!(
                            sources[i],
                            crate::sample::SampleImage::Rgb8(_)
                                | crate::sample::SampleImage::Rgb16(_)
                                | crate::sample::SampleImage::Rgb32F(_)
                        )
                })
                .collect();
            let band_len = full_w as usize * GRID_BAND_ROWS;
            // Bands run on the rayon pool; rows inside a band run in order, so
            // the first error (row-major) is the one the sequential loop hit.
            let band_results: Vec<Result<(), Error>> = current_labels
                .par_chunks_mut(band_len)
                .enumerate()
                .map_init(make_model, |model, (band, band_labels)| -> Result<(), Error> {
                    let y0 = (band * GRID_BAND_ROWS) as u32;
                    let rows = (band_labels.len() / full_w as usize) as u32;
                    let grid = grid_ok
                        .then(|| {
                            // Owners in the band, plus every image when an
                            // uncovered pixel (no owner) needs a donor search.
                            let mut owners = vec![false; n];
                            let mut uncovered = false;
                            for &l in band_labels.iter() {
                                match owners.get_mut(l as usize) {
                                    Some(o) => *o = true,
                                    None => uncovered = true,
                                }
                            }
                            let wanted = |i: usize| (owners[i] || uncovered) && grid_image[i];
                            (0..n).any(wanted).then(|| {
                                seam_band_grid(
                                    ctx,
                                    &rots,
                                    &dims,
                                    n,
                                    default_axis,
                                    &editor,
                                    &rot_inv,
                                    (y0, rows),
                                    (full_w, full_h),
                                    wanted,
                                )
                            })
                        })
                        .flatten();
                    // Coverage through the grid for an image it was built for
                    // (`None` = ask the exact path).
                    let grid_covers = |px: Option<&crate::render::warp_grid::GridPixel>,
                                       i: usize,
                                       x: u32,
                                       y: u32|
                     -> Option<bool> {
                        let (g, px) = (grid.as_ref()?, px?);
                        if !grid_image[i] || !g.has_image(i) {
                            return None;
                        }
                        let (w, h) = dims[i];
                        Some(
                            g.source_xy_at(px, i, w, h, || model.project(i, x, y))
                                .is_some(),
                        )
                    };
                    for (row_i, row) in band_labels.chunks_mut(full_w as usize).enumerate() {
                        let y = y0 + row_i as u32;
                        for x in 0..full_w {
                            let grid_px = grid.as_ref().map(|g| g.pixel(x, y));
                            let pos = y as usize * full_w as usize + x as usize;
                            // 0 = no eligible sample, 1 = red-masked fallback,
                            // 2 = unmasked sample. Seam-only must prefer unmasked
                            // owners but keep coverage where no alternative exists.
                            let eligibility = |i: usize| -> Result<u8, Error> {
                                let Some((sx, sy)) = model.project(i, x, y) else {
                                    return Ok(0);
                                };
                                let (w, h) = dims[i];
                                let (exclude, _) = mask_weights_or_zero(ctx.masks, i, w, h, sx, sy)?;
                                if exclude >= 0.999 && !seam_params.mask_seam_only {
                                    return Ok(0);
                                }
                                let rank = if exclude >= 0.999 { 1 } else { 2 };
                                // Projected samples from RGB formats are always opaque.
                                if matches!(
                                    sources[i],
                                    crate::sample::SampleImage::Rgb8(_)
                                        | crate::sample::SampleImage::Rgb16(_)
                                        | crate::sample::SampleImage::Rgb32F(_)
                                ) {
                                    return Ok(rank);
                                }
                                let (_, alpha) =
                                    sources[i].sample_bilinear_linear_rgba(sx, sy, ctx.input_decode);
                                Ok(if crate::sample::alpha_is_coverage(alpha) {
                                    rank
                                } else {
                                    0
                                })
                            };
                            let slot = &mut row[x as usize];
                            let owner = *slot as usize;
                            // For an unmasked opaque image, rank 2 is exactly
                            // "the image covers this pixel" (else 0), the
                            // decision the grid reproduces (`grid_covers`).
                            let owner_rank = if owner < n {
                                match grid_covers(grid_px.as_ref(), owner, x, y) {
                                    Some(true) => 2,
                                    Some(false) => 0,
                                    None => eligibility(owner)?,
                                }
                            } else {
                                0
                            };
                            if owner_rank == 2 {
                                continue;
                            }
                            if pins_ref.is_some_and(|pins| pins[pos] != 0) {
                                if owner_rank != 0 {
                                    continue;
                                }
                                return Err(Error::InvalidControlPoints {
                                    message: format!(
                                        "seam pin at ({x},{y}) selects a source without eligible coverage"
                                    ),
                                });
                            }
                            let mut best: Option<(u8, f64, u16)> = None;
                            for i in 0..n {
                                let rank = match grid_covers(grid_px.as_ref(), i, x, y) {
                                    Some(true) => 2,
                                    Some(false) => 0,
                                    None => eligibility(i)?,
                                };
                                if rank != 0 {
                                    let candidate = (rank, model.data_cost(x, y, i as u16), i as u16);
                                    if best.is_none_or(|b| {
                                        candidate.0 > b.0 || (candidate.0 == b.0 && candidate.1 < b.1)
                                    }) {
                                        best = Some(candidate);
                                    }
                                }
                            }
                            *slot = best.map_or(u16::MAX, |(_, _, i)| i);
                        }
                    }
                    Ok(())
                })
                .collect();
            for result in band_results {
                result?;
            }
        }

        Ok(SeamMap::LabelMap {
            width: current_w,
            height: current_h,
            labels: current_labels,
        })
    }
}

impl OptimumSeamFinder {
    fn upscale_labels(
        &self,
        src: &[u16],
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
    ) -> Vec<u16> {
        // Nearest source index per axis: the same f64 expression as the
        // historical per-pixel loop, evaluated once per column / row; rows
        // fill in parallel (2026-12-08 seam-speed work, byte-identical).
        let nearest = |d: u32, src_n: u32, dst_n: u32| -> usize {
            let s = ((d as f64 * src_n as f64) / dst_n as f64).floor() as u32;
            s.min(src_n - 1) as usize
        };
        let col: Vec<usize> = (0..dst_w).map(|x| nearest(x, src_w, dst_w)).collect();
        let mut dst = vec![u16::MAX; (dst_w as usize) * (dst_h as usize)];
        if dst_w == 0 {
            return dst;
        }
        dst.par_chunks_mut(dst_w as usize)
            .enumerate()
            .for_each(|(y, row)| {
                let sy = nearest(y as u32, src_h, dst_h);
                let src_row = &src[sy * src_w as usize..(sy + 1) * src_w as usize];
                for (d, &sx) in row.iter_mut().zip(&col) {
                    *d = src_row[sx];
                }
            });
        dst
    }

    #[allow(clippy::too_many_arguments)]
    fn refine_seams(
        &self,
        labels: &mut [u16],
        out_w: u32,
        out_h: u32,
        n: usize,
        rgba: &[Option<image::RgbaImage>],
        grads: &[Vec<f32>],
        dims: &[(u32, u32)],
        rots: &[nalgebra::Matrix3<f64>],
        rot_inv: &nalgebra::Matrix3<f64>,
        ctx: &SeamContext,
        default_axis: PlaneAxis,
        depth_hints: Option<&crate::parallax::DepthHintAxisMap>,
        stress_field: Option<(u32, u32, &[f32])>,
        priorities: Option<&[i32]>,
        seam_params: &crate::seam::SeamParams,
        has_localwarp: bool,
        pins: Option<&[u16]>,
        is_final_res: bool,
        do_greedy: bool,
    ) -> Result<(), Error> {
        let target_editor = scaled_target_editor(ctx, out_w, out_h);
        if do_greedy {
            // Per-label data cost shared by both initializations. This is a
            // pure code motion of the historical greedy loop body; the ICM
            // sweeps below keep their own inlined copy.
            let init = InitCostModel {
                ctx,
                editor: &target_editor,
                rgba,
                grads,
                dims,
                rots,
                rot_inv,
                default_axis,
                depth_hints,
                priorities,
                priority_weight: seam_params.priority_weight,
                has_localwarp,
                out_w,
                out_h,
            };
            match seam_params.init {
                SeamInit::Greedy => {
                    // Greedy init is per-pixel independent (each pixel's
                    // argmin reads only immutable inputs), so rows run on the
                    // rayon pool byte-identically (2026-12-03 render-speed
                    // work): the per-pixel scan order over labels is
                    // unchanged and the strict `<` keeps the lowest label on
                    // exact ties regardless of thread scheduling. Row errors
                    // are the caller-facing mask/priority validation errors
                    // and carry no row identity.
                    // 2026-12-08 seam-speed work: bands of rows take a warp
                    // grid for every image ([`seam_band_grid`]); an image the
                    // grid shows cannot cover a pixel is skipped without its
                    // exact projection (`cost_at` would return `None` there),
                    // every covering image is costed exactly as before.
                    let grid_ok = seam_grid_valid(ctx, has_localwarp);
                    let row_err: Result<(), Error> = labels
                        .par_chunks_mut(out_w as usize * GRID_BAND_ROWS)
                        .enumerate()
                        .try_for_each(|(band, band_labels)| -> Result<(), Error> {
                            let y0 = band * GRID_BAND_ROWS;
                            let rows = band_labels.len() / out_w as usize;
                            let grid = grid_ok.then(|| {
                                seam_band_grid(
                                    ctx,
                                    rots,
                                    dims,
                                    n,
                                    default_axis,
                                    &target_editor,
                                    rot_inv,
                                    (y0 as u32, rows as u32),
                                    (out_w, out_h),
                                    |_| true,
                                )
                            });
                            for (row_i, row) in band_labels.chunks_mut(out_w as usize).enumerate() {
                                let y = y0 + row_i;
                                for (x, slot) in row.iter_mut().enumerate() {
                                    let x = x as u32;
                                    let idx = (y * out_w as usize) + x as usize;
                                    // ADR-0032: pinned pixels skip cost
                                    // evaluation and take their pinned label directly
                                    // (the pin field has already been sanitized:
                                    // 0 = free, else label < n).
                                    if let Some(p) = pins {
                                        if p[idx] != 0 {
                                            *slot = p[idx] - 1;
                                            continue;
                                        }
                                    }
                                    let mut best_cost = f32::INFINITY;
                                    let mut best_label = u16::MAX;

                                    // Pixel-only context, hoisted out of the
                                    // label loop (see cost_at; byte-identical).
                                    let plane_axis = axis_for_output_pixel(
                                        init.ctx.parallax,
                                        init.default_axis,
                                        x,
                                        y as u32,
                                        init.out_w,
                                        init.out_h,
                                        init.depth_hints,
                                    );
                                    let mut wdir_memo = None;
                                    let mut wdir_no_lw = || {
                                        (!init.has_localwarp).then(|| {
                                            *wdir_memo.get_or_insert_with(|| {
                                                world_direction_for_output_with_editor(
                                                    init.editor,
                                                    init.rot_inv,
                                                    x,
                                                    y as u32,
                                                )
                                            })
                                        })
                                    };
                                    let grid_px = grid.as_ref().map(|g| g.pixel(x, y as u32));
                                    for i in 0..n {
                                        if let (Some(g), Some(px)) =
                                            (grid.as_ref(), grid_px.as_ref())
                                        {
                                            let (w, h) = dims[i];
                                            let covered = g
                                                .source_xy_at(px, i, w, h, || {
                                                    project_world_dir_to_pixel(
                                                        &rots[i],
                                                        &ctx.cameras[i],
                                                        w,
                                                        h,
                                                        wdir_no_lw()
                                                            .expect("grid implies no localwarp"),
                                                        plane_axis.as_str(),
                                                    )
                                                })
                                                .is_some();
                                            if !covered {
                                                continue;
                                            }
                                        }
                                        let Some(cost) =
                                            init.cost_at(x, y as u32, i, plane_axis, wdir_no_lw())?
                                        else {
                                            continue;
                                        };
                                        if cost < best_cost || best_label == u16::MAX {
                                            best_cost = cost;
                                            best_label = i as u16;
                                        }
                                    }
                                    *slot = best_label;
                                }
                            }
                            Ok(())
                        });
                    row_err?;
                }
                SeamInit::Watershed => {
                    crate::seam::watershed::watershed_init(
                        n,
                        out_w,
                        out_h,
                        pins,
                        labels,
                        |x, y, label| init.cost(x, y, label as usize),
                    )?;
                }
            }
        }

        // Iterative refinement.
        let passes = if is_final_res { 2 } else { 1 };
        for _pass in 0..passes {
            for y in 0..out_h {
                for x in 0..out_w {
                    let curr_idx = (y as usize) * (out_w as usize) + (x as usize);
                    let curr_label = labels[curr_idx];
                    if curr_label == u16::MAX {
                        continue;
                    }
                    // ADR-0032: a constrained pixel is never a relabel
                    // candidate — it keeps its pin. It still participates as a
                    // neighbor, so its fixed label remains in the candidate
                    // sets of adjacent pixels and the seam routes around it.
                    if pins.is_some_and(|p| p[curr_idx] != 0) {
                        continue;
                    }

                    // At most the current label and four neighbors can be
                    // candidates. Keep them sorted for the same deterministic
                    // tie-breaks without allocating a tree at every pixel.
                    let mut candidates = [u16::MAX; 5];
                    candidates[0] = curr_label;
                    let mut candidate_count = 1usize;
                    for (nx, ny) in [
                        (x.wrapping_sub(1), y),
                        (x + 1, y),
                        (x, y.wrapping_sub(1)),
                        (x, y + 1),
                    ] {
                        if nx < out_w && ny < out_h {
                            let l = labels[(ny as usize) * (out_w as usize) + (nx as usize)];
                            if l != u16::MAX && !candidates[..candidate_count].contains(&l) {
                                let pos = candidates[..candidate_count].partition_point(|&v| v < l);
                                candidates.copy_within(pos..candidate_count, pos + 1);
                                candidates[pos] = l;
                                candidate_count += 1;
                            }
                        }
                    }

                    if candidate_count <= 1 {
                        continue;
                    }

                    // Pixel-only context, hoisted out of the candidate loop
                    // (2026-12-03 render-speed work): the plane axis and the
                    // world direction are pure functions of the OUTPUT pixel
                    // — label-independent unless localwarp — so computing
                    // them once per pixel instead of once per candidate is
                    // byte-identical. With localwarp the per-image offset
                    // stays inside the loop.
                    let plane_axis = axis_for_output_pixel(
                        ctx.parallax,
                        default_axis,
                        x,
                        y,
                        out_w,
                        out_h,
                        depth_hints,
                    );
                    let wdir_no_lw = if has_localwarp {
                        None
                    } else {
                        Some(world_direction_for_output_with_editor(
                            &target_editor,
                            rot_inv,
                            x,
                            y,
                        ))
                    };

                    let mut best_energy = f32::INFINITY;
                    let mut best_label = curr_label;

                    for &cand in &candidates[..candidate_count] {
                        let i = cand as usize;
                        let (img_w, img_h) = dims[i];
                        let wdir = if has_localwarp {
                            let (dx, dy) = ctx
                                .localwarp
                                .and_then(|lw| lw.get(i as u32))
                                .map(|m| m.disp_at(x as f64, y as f64))
                                .unwrap_or((0.0, 0.0));
                            world_direction_for_output_with_editor_f64(
                                &target_editor,
                                rot_inv,
                                (x as f64) + dx,
                                (y as f64) + dy,
                            )
                        } else {
                            wdir_no_lw.expect("no-localwarp direction present")
                        };
                        let Some((sx, sy)) = project_world_dir_to_pixel(
                            &rots[i],
                            &ctx.cameras[i],
                            img_w,
                            img_h,
                            wdir,
                            plane_axis.as_str(),
                        ) else {
                            continue;
                        };
                        let vis = feather_weight(img_w, img_h, sx, sy);
                        if vis <= 0.0 {
                            continue;
                        }
                        let (exclude, include) =
                            mask_weights_or_zero(ctx.masks, i, img_w, img_h, sx, sy)?;

                        let mut data_cost = -interior_support(img_w, img_h, sx, sy)
                            * INTERIOR_SUPPORT_WEIGHT
                            + sample_bilinear_f32(&grads[i], img_w, img_h, sx, sy)
                                * GRAD_TIE_BREAK_WEIGHT;
                        if let Some(p) = priorities {
                            data_cost -= (p[i] as f32) * seam_params.priority_weight;
                        }
                        data_cost += (exclude as f32) * 1000.0;
                        // A transparent sample is not a sample — the
                        // same exclusion the mask term applies (see
                        // `sample::alpha_is_coverage`); keeps the ICM sweep in
                        // lockstep with `InitCostModel::cost`.
                        if !seam_sample_has_coverage(
                            &ctx.images[i],
                            rgba[i].as_ref(),
                            sx,
                            sy,
                            ctx.input_decode,
                        ) {
                            data_cost += 1000.0;
                        }
                        data_cost -= (include as f32) * 10.0;
                        if let Some(deghost) = ctx.deghost {
                            data_cost += deghost.bias_cost_at_size(i, x, y, out_w, out_h);
                        }

                        let mut smooth_cost = 0.0f32;
                        for (nx, ny) in [
                            (x.wrapping_sub(1), y),
                            (x + 1, y),
                            (x, y.wrapping_sub(1)),
                            (x, y + 1),
                        ] {
                            if nx < out_w && ny < out_h {
                                let neighbor_label =
                                    labels[(ny as usize) * (out_w as usize) + (nx as usize)];
                                if neighbor_label == u16::MAX {
                                    continue;
                                }
                                if cand != neighbor_label {
                                    let j = neighbor_label as usize;
                                    let color_i = {
                                        let mut rgb = if wide_source(&ctx.images[i]) {
                                            seam_sample(
                                                &ctx.images[i],
                                                rgba[i].as_ref(),
                                                sx,
                                                sy,
                                                ctx.input_decode,
                                            )
                                            .0
                                        } else {
                                            sample_bilinear_linear_rgb_with_decode(
                                                rgba[i].as_ref().expect("8-bit seam buffer"),
                                                sx,
                                                sy,
                                                ctx.input_decode,
                                            )
                                        };
                                        rgb = apply_image_gain(ctx.gains, i, &ctx.images[i], rgb);
                                        luma_linear(rgb)
                                    };

                                    let wdir_j = if has_localwarp {
                                        let (dx, dy) = ctx
                                            .localwarp
                                            .and_then(|lw| lw.get(j as u32))
                                            .map(|m| m.disp_at(x as f64, y as f64))
                                            .unwrap_or((0.0, 0.0));
                                        world_direction_for_output_with_editor_f64(
                                            &target_editor,
                                            rot_inv,
                                            (x as f64) + dx,
                                            (y as f64) + dy,
                                        )
                                    } else {
                                        world_direction_for_output_with_editor(
                                            &target_editor,
                                            rot_inv,
                                            x,
                                            y,
                                        )
                                    };
                                    let (jw, jh) = dims[j];
                                    let color_j = if let Some((jsx, jsy)) =
                                        project_world_dir_to_pixel(
                                            &rots[j],
                                            &ctx.cameras[j],
                                            jw,
                                            jh,
                                            wdir_j,
                                            plane_axis.as_str(),
                                        ) {
                                        // A transparent sample is not a
                                        // sample — treat it like the
                                        // non-projecting fallback below
                                        // instead of letting garbage RGB
                                        // drive the smoothness cost.
                                        let (rgb, a_j) = seam_sample(
                                            &ctx.images[j],
                                            rgba[j].as_ref(),
                                            jsx,
                                            jsy,
                                            ctx.input_decode,
                                        );
                                        if crate::sample::alpha_is_coverage(a_j) {
                                            let mut rgb = rgb;
                                            rgb =
                                                apply_image_gain(ctx.gains, j, &ctx.images[j], rgb);
                                            luma_linear(rgb)
                                        } else {
                                            color_i + 1.0
                                        }
                                    } else {
                                        color_i + 1.0
                                    };

                                    smooth_cost +=
                                        (color_i - color_j).abs() * seam_params.smoothness_weight;
                                    smooth_cost += 0.01 * seam_params.smoothness_weight;

                                    if let Some(px) = ctx.parallax {
                                        let w_par = px.seam.parallax_smoothness_weight;
                                        if w_par > 0.0 {
                                            if let Some((sw, sh, field)) = stress_field {
                                                if sw > 0 && sh > 0 {
                                                    let u =
                                                        ((x as f64) + 0.5) / (out_w.max(1) as f64);
                                                    let v =
                                                        ((y as f64) + 0.5) / (out_h.max(1) as f64);
                                                    let fx = (u * (sw as f64))
                                                        .clamp(0.0, (sw as f64) - 1e-9);
                                                    let fy = (v * (sh as f64))
                                                        .clamp(0.0, (sh as f64) - 1e-9);
                                                    let ix = fx.floor().clamp(0.0, (sw - 1) as f64)
                                                        as u32;
                                                    let iy = fy.floor().clamp(0.0, (sh - 1) as f64)
                                                        as u32;
                                                    let si = (iy as usize) * (sw as usize)
                                                        + (ix as usize);
                                                    let s = field.get(si).copied().unwrap_or(0.0);
                                                    smooth_cost += s * w_par;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        let total_energy = data_cost + smooth_cost;
                        if total_energy < best_energy || best_label == u16::MAX {
                            best_energy = total_energy;
                            best_label = cand;
                        }
                    }
                    labels[curr_idx] = best_label;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photometric::exposure::ImageGain;

    #[test]
    fn mincut_pair_waves_keep_shared_label_order_and_disjoint_waves() {
        let pairs = vec![(0u16, 1u16), (0, 2), (1, 2), (3, 4), (1, 3), (5, 6), (2, 5)];
        let waves = mincut_pair_waves(&pairs);
        assert_eq!(
            waves,
            vec![
                vec![(0, 1), (3, 4), (5, 6)],
                vec![(0, 2)],
                vec![(1, 2)],
                // (1, 3) follows (1, 2); (2, 5) follows (1, 2) and (5, 6).
                vec![(1, 3), (2, 5)],
            ]
        );
        for wave in &waves {
            let mut seen = std::collections::BTreeSet::new();
            for &(a, b) in wave {
                assert!(
                    seen.insert(a) && seen.insert(b),
                    "labels shared inside {wave:?}"
                );
            }
        }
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

    #[test]
    fn cropped_output_keeps_graphcut_labels_in_source_coverage() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([128, 96, 64, 255]),
        ));
        let images = vec![image];
        let cameras = vec![cam_identity(50.0)];
        let editor = crate::panorama::EditorState {
            global_yaw_deg: 0.0,
            global_pitch_deg: 0.0,
            global_roll_deg: 0.0,
            projection: crate::types::Projection::Spherical,
            projection_settings: Default::default(),
            crop_rect: Some(crate::panorama::CropRect {
                x: 16,
                y: 8,
                width: 32,
                height: 16,
            }),
            view_offset_u: 0.0,
            view_offset_v: 0.0,
            output_width: 64,
            output_height: 32,
            rectilinear_hfov_deg: Some(90.0),
        };
        let masks = BTreeMap::new();
        let gains = vec![ImageGain::default()];
        let ctx = SeamContext {
            images: &images,
            cameras: &cameras,
            editor: &editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &masks,
            gains: &gains,
            priorities: None,
            seam_params: None,
            localwarp: None,
            deghost: None,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            constraints: None,
        };

        let seam = OptimumSeamFinder.compute_seam(&ctx).unwrap();
        assert_eq!(seam.dimensions(), (32, 16));
        assert_ne!(seam.label_at(16, 8), u16::MAX);
    }

    /// Two identical flat images with identical cameras: every per-label cost
    /// term except `priorities` is label-independent, so the constrained
    /// field energy is exactly `C - priority_weight * sum(priority[label])`
    /// and ICM's per-stage descent is observable through that sum.
    struct IdenticalPairFixture {
        images: [image::DynamicImage; 2],
        cameras: [crate::types::CameraPose; 2],
        editor: crate::panorama::EditorState,
        masks: std::collections::BTreeMap<u32, crate::render::MaskImage>,
        gains: Vec<ImageGain>,
        priorities: [i32; 2],
    }

    impl IdenticalPairFixture {
        fn new(out_w: u32, out_h: u32) -> Self {
            let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                out_w,
                out_h,
                image::Rgba([128, 96, 64, 255]),
            ));
            // Spherical output rays follow the fixed 90° hfov convention and
            // the pinhole projection spans `focal` output pixels per side, so
            // a short focal keeps the whole (small) output inside the source
            // coverage: the covered half-width is ~16*15.5/focal output px.
            let focal = (out_w as f64) / 4.0;
            Self {
                images: [image.clone(), image],
                cameras: [cam_identity(focal), cam_identity(focal)],
                editor: crate::panorama::EditorState {
                    projection: crate::types::Projection::Spherical,
                    output_width: out_w,
                    output_height: out_h,
                    ..Default::default()
                },
                masks: BTreeMap::new(),
                gains: vec![ImageGain::default(); 2],
                priorities: [0, 10],
            }
        }

        fn ctx(&self) -> SeamContext<'_> {
            SeamContext {
                images: &self.images,
                cameras: &self.cameras,
                editor: &self.editor,
                viewpoint_plane_axis: "z",
                parallax: None,
                masks: &self.masks,
                gains: &self.gains,
                priorities: Some(&self.priorities),
                seam_params: Some(crate::seam::SeamParams {
                    priority_weight: 10.0,
                    smoothness_weight: 0.1,
                    levels: 1,
                    mincut_band: 0,
                    precision_log2: 0,
                    init: crate::seam::SeamInit::Greedy,
                    mask_seam_only: false,
                }),
                localwarp: None,
                deghost: None,
                input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                constraints: None,
            }
        }
    }

    #[test]
    fn pins_survive_greedy_and_every_icm_pass() {
        // Stage-boundary gate (ADR-0032): pinned pixels hold their pin
        // after greedy init and after each ICM pass; free pixels descend on
        // the constrained energy (here: the priority sum never decreases).
        //
        // The pin set is derived from the free solve's covered region
        // (deterministic for this fixture): every other covered pixel is
        // pinned to image 0 while the priority favors image 1, so pins and
        // free pixels interleave and every pin keeps free neighbors.
        let (out_w, out_h) = (32u32, 16u32);
        let f = IdenticalPairFixture::new(out_w, out_h);

        let rgba: Vec<Option<image::RgbaImage>> =
            f.ctx().images.iter().map(|i| Some(i.to_rgba8())).collect();
        let grads: Vec<Vec<f32>> = rgba
            .iter()
            .map(|img| {
                compute_sobel_grad_mag_with_decode(
                    img.as_ref().unwrap(),
                    crate::color::InputDecodePolicy::AssumeSRGB,
                )
            })
            .collect();
        let dims: Vec<(u32, u32)> = rgba
            .iter()
            .map(|i| i.as_ref().unwrap().dimensions())
            .collect();
        let rots: Vec<nalgebra::Matrix3<f64>> =
            f.ctx().cameras.iter().map(camera_rotation_matrix).collect();
        let rot_inv = nalgebra::Matrix3::identity();
        let seam_params = f.ctx().seam_params.unwrap();

        let priority_sum = |labels: &[u16]| -> i64 {
            labels
                .iter()
                .filter(|&&l| l != u16::MAX)
                .map(|&l| f.priorities[l as usize] as i64)
                .sum()
        };

        // Greedy stage without pins: the deterministic covered region.
        let finder = OptimumSeamFinder;
        let mut base = vec![u16::MAX; (out_w * out_h) as usize];
        finder
            .refine_seams(
                &mut base,
                out_w,
                out_h,
                2,
                &rgba,
                &grads,
                &dims,
                &rots,
                &rot_inv,
                &f.ctx(),
                PlaneAxis::Z,
                None,
                None,
                Some(&f.priorities),
                &seam_params,
                false,
                None,
                true,
                true,
            )
            .unwrap();
        let covered: Vec<usize> = (0..base.len()).filter(|&i| base[i] != u16::MAX).collect();
        assert!(covered.len() >= 4, "fixture must cover some pixels");
        let mut pins = vec![0u16; (out_w * out_h) as usize];
        for (k, &i) in covered.iter().enumerate() {
            if k % 2 == 0 {
                pins[i] = 1; // pinned to image 0
            }
        }

        // Greedy init with pins.
        let mut labels = vec![u16::MAX; (out_w * out_h) as usize];
        finder
            .refine_seams(
                &mut labels,
                out_w,
                out_h,
                2,
                &rgba,
                &grads,
                &dims,
                &rots,
                &rot_inv,
                &f.ctx(),
                PlaneAxis::Z,
                None,
                None,
                Some(&f.priorities),
                &seam_params,
                false,
                Some(&pins),
                true,
                true,
            )
            .unwrap();
        for (i, &p) in pins.iter().enumerate() {
            if p != 0 {
                assert_eq!(labels[i], 0, "pin must hold after greedy at {i}");
            }
        }
        let s0 = priority_sum(&labels);

        // ICM passes (is_final_res = true → 2 passes).
        finder
            .refine_seams(
                &mut labels,
                out_w,
                out_h,
                2,
                &rgba,
                &grads,
                &dims,
                &rots,
                &rot_inv,
                &f.ctx(),
                PlaneAxis::Z,
                None,
                None,
                Some(&f.priorities),
                &seam_params,
                false,
                Some(&pins),
                true,
                false,
            )
            .unwrap();
        for (i, &p) in pins.iter().enumerate() {
            if p != 0 {
                assert_eq!(labels[i], 0, "pin must hold after ICM at {i}");
            }
        }
        let s1 = priority_sum(&labels);
        assert!(
            s1 >= s0,
            "ICM must not decrease the constrained energy proxy ({s1} < {s0})"
        );

        // The priority favors image 1: every covered free pixel takes label 1
        // while the interleaved pins survive as label 0.
        let mut pinned_count = 0usize;
        for (i, (&l, &p)) in labels.iter().zip(pins.iter()).enumerate() {
            if p != 0 {
                assert_eq!(l, 0, "pinned pixel {i} stays image 0");
                pinned_count += 1;
            } else if base[i] != u16::MAX {
                assert_eq!(l, 1, "free covered pixel {i} takes the high-priority label");
            }
        }
        assert!(pinned_count >= 2, "fixture must pin a meaningful subset");
    }

    #[test]
    fn constrained_icm_descends_per_pass_on_the_priority_energy() {
        // Energy-descent gate (ADR-0032: "each recorded
        // stage boundary is non-increasing on the constrained problem"). ICM
        // is a per-site descent, so every pass is a descent step on the
        // constrained energy; here the identical-pair fixture makes that
        // energy exactly observable through the priority sum (data costs are
        // label-independent except priorities; the boundary-count term is
        // bounded by ~2 energy units on 512 pixels and cannot mask a 100-unit
        // priority flip).
        let (out_w, out_h) = (32u32, 16u32);
        let f = IdenticalPairFixture::new(out_w, out_h);

        let rgba: Vec<Option<image::RgbaImage>> =
            f.ctx().images.iter().map(|i| Some(i.to_rgba8())).collect();
        let grads: Vec<Vec<f32>> = rgba
            .iter()
            .map(|img| {
                compute_sobel_grad_mag_with_decode(
                    img.as_ref().unwrap(),
                    crate::color::InputDecodePolicy::AssumeSRGB,
                )
            })
            .collect();
        let dims: Vec<(u32, u32)> = rgba
            .iter()
            .map(|i| i.as_ref().unwrap().dimensions())
            .collect();
        let rots: Vec<nalgebra::Matrix3<f64>> =
            f.ctx().cameras.iter().map(camera_rotation_matrix).collect();
        let rot_inv = nalgebra::Matrix3::identity();
        let seam_params = f.ctx().seam_params.unwrap();

        let priority_sum = |labels: &[u16]| -> i64 {
            labels
                .iter()
                .filter(|&&l| l != u16::MAX)
                .map(|&l| f.priorities[l as usize] as i64)
                .sum()
        };

        // Pin set from the free covered region, as in the boundary test.
        let finder = OptimumSeamFinder;
        let mut base = vec![u16::MAX; (out_w * out_h) as usize];
        finder
            .refine_seams(
                &mut base,
                out_w,
                out_h,
                2,
                &rgba,
                &grads,
                &dims,
                &rots,
                &rot_inv,
                &f.ctx(),
                PlaneAxis::Z,
                None,
                None,
                Some(&f.priorities),
                &seam_params,
                false,
                None,
                true,
                true,
            )
            .unwrap();
        let covered: Vec<usize> = (0..base.len()).filter(|&i| base[i] != u16::MAX).collect();
        let mut pins = vec![0u16; (out_w * out_h) as usize];
        for (k, &i) in covered.iter().enumerate() {
            if k % 2 == 0 {
                pins[i] = 1;
            }
        }

        // Stage boundaries: greedy init, then single ICM passes
        // (is_final_res = false → exactly one pass per call).
        let mut labels = vec![u16::MAX; (out_w * out_h) as usize];
        let mut energies = Vec::new();
        for pass in 0..4u32 {
            finder
                .refine_seams(
                    &mut labels,
                    out_w,
                    out_h,
                    2,
                    &rgba,
                    &grads,
                    &dims,
                    &rots,
                    &rot_inv,
                    &f.ctx(),
                    PlaneAxis::Z,
                    None,
                    None,
                    Some(&f.priorities),
                    &seam_params,
                    false,
                    Some(&pins),
                    false,
                    pass == 0,
                )
                .unwrap();
            for (i, &p) in pins.iter().enumerate() {
                if p != 0 {
                    assert_eq!(labels[i], 0, "pin must hold after pass {pass} at {i}");
                }
            }
            energies.push(priority_sum(&labels));
        }
        for w in energies.windows(2) {
            assert!(
                w[1] >= w[0],
                "each ICM pass must be a descent step on the constrained energy: {:?}",
                energies
            );
        }
    }

    #[test]
    fn empty_constraints_are_byte_identical_to_none() {
        // Byte-identity gate (ADR-0032): an all-zero constraint field
        // must produce exactly the seam map of the unconstrained solve, on a
        // fixture that also exercises the min-cut and pyramid paths.
        let mut img0_raw = image::RgbaImage::new(64, 32);
        let mut img1_raw = image::RgbaImage::new(64, 32);
        for y in 0..32 {
            for x in 0..64 {
                let v0 = if (10..50).contains(&x) { 220 } else { 60 };
                let v1 = if (24..40).contains(&x) { 20 } else { 200 };
                img0_raw.put_pixel(x, y, image::Rgba([v0, v0, v0, 255]));
                img1_raw.put_pixel(x, y, image::Rgba([v1, v1, v1, 255]));
            }
        }
        let images = [
            image::DynamicImage::ImageRgba8(img0_raw),
            image::DynamicImage::ImageRgba8(img1_raw),
        ];
        let editor = crate::panorama::EditorState {
            projection: crate::types::Projection::Spherical,
            output_width: 64,
            output_height: 32,
            ..Default::default()
        };
        let masks = BTreeMap::new();
        let gains = vec![ImageGain::default(); 2];
        let run = |constraints: Option<&crate::seam::SeamConstraintsField>,
                   band: u32,
                   levels: u32|
         -> Vec<u16> {
            let ctx = SeamContext {
                images: &images,
                cameras: &[cam_identity(100.0), cam_identity(100.0)],
                editor: &editor,
                viewpoint_plane_axis: "z",
                parallax: None,
                masks: &masks,
                gains: &gains,
                priorities: None,
                seam_params: Some(crate::seam::SeamParams {
                    priority_weight: 1.0,
                    smoothness_weight: 0.1,
                    levels,
                    mincut_band: band,
                    precision_log2: 0,
                    init: crate::seam::SeamInit::Greedy,
                    mask_seam_only: false,
                }),
                localwarp: None,
                deghost: None,
                input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                constraints,
            };
            match OptimumSeamFinder.compute_seam(&ctx).unwrap() {
                SeamMap::LabelMap { labels, .. } => labels,
            }
        };

        for (band, levels) in [(0u32, 1u32), (8, 1), (0, 3), (8, 3)] {
            let free = run(None, band, levels);
            let zeros = crate::seam::SeamConstraintsField {
                width: 64,
                height: 32,
                pins: vec![0u16; 64 * 32],
            };
            let empty = run(Some(&zeros), band, levels);
            assert_eq!(
                free, empty,
                "all-zero constraints must be byte-identical (band={band} levels={levels})"
            );
        }
    }

    #[test]
    fn dimension_mismatch_constraints_are_an_error() {
        let f = IdenticalPairFixture::new(32, 16);
        let bad = crate::seam::SeamConstraintsField {
            width: 31,
            height: 16,
            pins: vec![0u16; 31 * 16],
        };
        let mut ctx = f.ctx();
        ctx.constraints = Some(&bad);
        assert!(OptimumSeamFinder.compute_seam(&ctx).is_err());
    }

    #[test]
    fn out_of_range_pins_are_ignored_deterministically() {
        // Pins referencing an image index at or beyond the image count are
        // treated as unconstrained; the solve stays deterministic and error-free.
        let f = IdenticalPairFixture::new(32, 16);
        let mut pins = vec![0u16; 32 * 16];
        pins[8 * 32 + 16] = 5; // image index 4 >= n=2 → dropped
        pins[9 * 32 + 16] = 2; // image index 1 → valid
        let field = crate::seam::SeamConstraintsField {
            width: 32,
            height: 16,
            pins,
        };
        let mut ctx = f.ctx();
        ctx.constraints = Some(&field);
        let a = OptimumSeamFinder.compute_seam(&ctx).unwrap();
        let b = OptimumSeamFinder.compute_seam(&ctx).unwrap();
        assert_eq!(a.dimensions(), b.dimensions());
        assert_eq!(
            a.label_at(16, 8),
            1,
            "valid pin (image 1) must hold even next to a dropped pin"
        );
        assert_eq!(a.label_at(16, 9), b.label_at(16, 9));
    }

    #[test]
    fn constrained_solve_is_deterministic() {
        let mut img0_raw = image::RgbaImage::new(48, 24);
        let mut img1_raw = image::RgbaImage::new(48, 24);
        for y in 0..24 {
            for x in 0..48 {
                let v0 = (((x * 7 + y * 13) % 64) * 4) as u8;
                let v1 = (((x * 11 + y * 5) % 64) * 4) as u8;
                img0_raw.put_pixel(x, y, image::Rgba([v0, v0, v0, 255]));
                img1_raw.put_pixel(x, y, image::Rgba([v1, v1, v1, 255]));
            }
        }
        let images = [
            image::DynamicImage::ImageRgba8(img0_raw),
            image::DynamicImage::ImageRgba8(img1_raw),
        ];
        let editor = crate::panorama::EditorState {
            projection: crate::types::Projection::Spherical,
            output_width: 48,
            output_height: 24,
            ..Default::default()
        };
        let masks = BTreeMap::new();
        let gains = vec![ImageGain::default(); 2];
        let mut pins = vec![0u16; 48 * 24];
        for y in 6..18 {
            for x in 12..36 {
                if (x + y) % 3 == 0 {
                    pins[y * 48 + x] = 1 + ((x / 12) % 2) as u16;
                }
            }
        }
        let field = crate::seam::SeamConstraintsField {
            width: 48,
            height: 24,
            pins,
        };
        let labels = (0..2)
            .map(|_| {
                let ctx = SeamContext {
                    images: &images,
                    cameras: &[cam_identity(100.0), cam_identity(100.0)],
                    editor: &editor,
                    viewpoint_plane_axis: "z",
                    parallax: None,
                    masks: &masks,
                    gains: &gains,
                    priorities: None,
                    seam_params: Some(crate::seam::SeamParams {
                        priority_weight: 1.0,
                        smoothness_weight: 0.1,
                        levels: 1,
                        mincut_band: 8,
                        precision_log2: 0,
                        init: crate::seam::SeamInit::Greedy,
                        mask_seam_only: false,
                    }),
                    localwarp: None,
                    deghost: None,
                    input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                    constraints: Some(&field),
                };
                match OptimumSeamFinder.compute_seam(&ctx).unwrap() {
                    SeamMap::LabelMap { labels, .. } => labels,
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            labels[0], labels[1],
            "constrained solve must be deterministic"
        );
        for (i, &p) in field.pins.iter().enumerate() {
            if p != 0 {
                assert_eq!(labels[0][i], p - 1, "pin must hold in the final map at {i}");
            }
        }
    }

    /// Textured two-image fixture exercising the pyramid, ICM, and min-cut
    /// stages on a canvas whose dims divide evenly by 8 (so a 1/8 solve
    /// upscales to exact 8x8 blocks).
    struct TexturedPairFixture {
        images: [image::DynamicImage; 2],
        cameras: [crate::types::CameraPose; 2],
        editor: crate::panorama::EditorState,
        masks: BTreeMap<u32, crate::render::MaskImage>,
        gains: Vec<ImageGain>,
    }

    impl TexturedPairFixture {
        fn new() -> Self {
            let (out_w, out_h) = (64u32, 32u32);
            let mut img0_raw = image::RgbaImage::new(out_w, out_h);
            let mut img1_raw = image::RgbaImage::new(out_w, out_h);
            for y in 0..out_h {
                for x in 0..out_w {
                    let v0 = (((x * 7 + y * 13) % 64) * 4) as u8;
                    let v1 = (((x * 11 + y * 5) % 64) * 4) as u8;
                    img0_raw.put_pixel(x, y, image::Rgba([v0, v0, v0, 255]));
                    img1_raw.put_pixel(x, y, image::Rgba([v1, v1, v1, 255]));
                }
            }
            Self {
                images: [
                    image::DynamicImage::ImageRgba8(img0_raw),
                    image::DynamicImage::ImageRgba8(img1_raw),
                ],
                // Spherical output rays follow the fixed 90 deg hfov
                // convention; focal = out_w/4 keeps the whole small canvas
                // inside both sources' feather > 0 coverage.
                cameras: [cam_identity(16.0), cam_identity(16.0)],
                editor: crate::panorama::EditorState {
                    projection: crate::types::Projection::Spherical,
                    output_width: out_w,
                    output_height: out_h,
                    ..Default::default()
                },
                masks: BTreeMap::new(),
                gains: vec![ImageGain::default(); 2],
            }
        }

        fn run(
            &self,
            precision_log2: i32,
            pins: Option<crate::seam::SeamConstraintsField>,
        ) -> (u32, u32, Vec<u16>) {
            self.run_init(precision_log2, SeamInit::Greedy, pins)
        }

        fn run_init(
            &self,
            precision_log2: i32,
            init: SeamInit,
            pins: Option<crate::seam::SeamConstraintsField>,
        ) -> (u32, u32, Vec<u16>) {
            let constraints = pins.as_ref();
            let ctx = SeamContext {
                images: &self.images,
                cameras: &self.cameras,
                editor: &self.editor,
                viewpoint_plane_axis: "z",
                parallax: None,
                masks: &self.masks,
                gains: &self.gains,
                priorities: None,
                seam_params: Some(crate::seam::SeamParams {
                    priority_weight: 1.0,
                    smoothness_weight: 0.1,
                    levels: 3,
                    mincut_band: 8,
                    precision_log2,
                    init,
                    mask_seam_only: false,
                }),
                localwarp: None,
                deghost: None,
                input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                constraints,
            };
            match OptimumSeamFinder.compute_seam(&ctx).unwrap() {
                SeamMap::LabelMap {
                    width,
                    height,
                    labels,
                } => (width, height, labels),
            }
        }
    }

    fn fnv1a_labels(labels: &[u16]) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for l in labels {
            for b in l.to_le_bytes() {
                hash ^= b as u64;
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
        hash
    }

    #[test]
    fn opaque_wide_coverage_matches_full_sampler() {
        let images = [
            image::DynamicImage::ImageRgb16(image::ImageBuffer::from_pixel(
                3,
                2,
                image::Rgb([42u16, 1000, 65535]),
            )),
            image::DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(
                3,
                2,
                image::Rgb([0.1f32, 1.0, 2.0]),
            )),
            image::DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(3, 2, |x, _| {
                image::Rgba([42u16, 1000, 65535, if x == 0 { 0 } else { 65535 }])
            })),
        ];
        for img in &images {
            for (x, y) in [
                (-0.1, 0.0),
                (0.0, 0.0),
                (0.5, 0.5),
                (2.0, 1.0),
                (2.01, 1.0),
                (1.0, 1.01),
            ] {
                let decode = crate::color::InputDecodePolicy::AssumeSRGB;
                assert_eq!(
                    seam_sample_has_coverage(img, None, x, y, decode),
                    crate::sample::alpha_is_coverage(seam_sample(img, None, x, y, decode).1),
                    "{} at ({x},{y})",
                    img.color().channel_count()
                );
            }
        }
    }

    #[test]
    fn seam_wide_samples_keep_linear_highlights_and_sub_byte_gradients() {
        let mut hdr = image::Rgb32FImage::new(3, 1);
        hdr.put_pixel(0, 0, image::Rgb([0.5, 0.5, 0.5]));
        hdr.put_pixel(1, 0, image::Rgb([1.5, 1.5, 1.5]));
        hdr.put_pixel(2, 0, image::Rgb([3.0, 3.0, 3.0]));
        let img = image::DynamicImage::ImageRgb32F(hdr);
        let decode = crate::color::InputDecodePolicy::AssumeSRGB;
        assert!((seam_sample(&img, None, 1.0, 0.0, decode).0[0] - 1.5).abs() < 1e-6);
        assert!(seam_gradients(&img, None, decode)[1] > 5.0);
        let mut wide = image::ImageBuffer::from_pixel(3, 1, image::Rgb([10000u16; 3]));
        wide.put_pixel(2, 0, image::Rgb([10020u16; 3]));
        let img = image::DynamicImage::ImageRgb16(wide);
        assert!(seam_gradients(&img, None, crate::color::InputDecodePolicy::AssumeLinear)[1] > 0.0);
    }

    #[test]
    fn precision_zero_is_byte_identical_to_the_legacy_solve() {
        // Commit gate for the `seamfindingprecision` knob: `precision_log2 = 0`
        // must keep the loop bounds `(0..levels)`, the full-resolution cleanup,
        // and the min-cut stage exactly as before the knob existed. The
        // constant below is the FNV-1a digest of the label field produced by
        // the pre-knob implementation on this fixture (captured before the
        // change landed); the dataset suite proves the same at pixel level.
        let f = TexturedPairFixture::new();
        let (w0, h0, a) = f.run(0, None);
        let (_, _, b) = f.run(0, None);
        assert_eq!((w0, h0), (64, 32));
        assert_eq!(a, b, "p=0 solve must be deterministic");
        const GOLDEN_P0_LABELS_FNV1A: u64 = 0xdee2de0b52097cc5;
        assert_eq!(
            fnv1a_labels(&a),
            GOLDEN_P0_LABELS_FNV1A,
            "p=0 must reproduce the legacy label field byte-for-byte"
        );
    }

    #[test]
    fn precision_minus_three_solves_coarse_and_upscales_valid_labels() {
        // The solved finest scale is 1/8 (an 8x4 solve); full-resolution
        // validity repair can change labels within an upscaled 8x8 block.
        let f = TexturedPairFixture::new();
        let (w, h, a) = f.run(-3, None);
        let (_, _, b) = f.run(-3, None);
        assert_eq!((w, h), (64, 32), "the applied map must be full resolution");
        assert_eq!(a, b, "p=-3 solve must be deterministic");
        assert!(a.iter().any(|&label| label != u16::MAX));
    }

    #[test]
    fn coarse_seam_samples_motion_bias_in_the_same_panorama_region() {
        use crate::deghost::{DeghostBias, DeghostMode, DeghostParams};

        let mut fixture = IdenticalPairFixture::new(128, 96);
        fixture.editor.projection = crate::types::Projection::Rectilinear;
        fixture.editor.rectilinear_hfov_deg = Some(75.0);
        let bias = DeghostBias {
            out_w: 128,
            out_h: 96,
            w: 4,
            h: 1,
            ghost: vec![0.0, 0.0, 0.0, 1.0],
            preferred_label: vec![u16::MAX, u16::MAX, u16::MAX, 1],
            capture_pass: None,
            dev: vec![vec![0.0; 4]; 2],
            params: DeghostParams {
                enabled: true,
                mode: DeghostMode::Hard,
                bias_weight: 10.0,
                ..Default::default()
            },
        };
        for precision_log2 in [0, -1, -2] {
            let mut ctx = fixture.ctx();
            ctx.priorities = None;
            ctx.deghost = Some(&bias);
            ctx.seam_params = Some(crate::seam::SeamParams {
                precision_log2,
                levels: 2,
                mincut_band: 3,
                ..Default::default()
            });
            let seam = OptimumSeamFinder.compute_seam(&ctx).unwrap();
            assert_eq!(seam.label_at(40, 48), 0);
            assert_eq!(seam.label_at(107, 48), 1, "precision {precision_log2}");
        }
    }

    #[test]
    fn coarse_repair_respects_transparency_and_conflicting_pins() {
        let mut f = TexturedPairFixture::new();
        // Image 0 is wholly transparent; image 1 is the only eligible donor.
        // The coarse cost still assigns labels in uncovered areas, so the
        // full-resolution repair must never retain image 0 where 1 covers.
        if let image::DynamicImage::ImageRgba8(img) = &mut f.images[0] {
            for p in img.pixels_mut() {
                p.0[3] = 0;
            }
        }
        let (_, _, labels) = f.run(-3, None);
        assert!(labels.contains(&1));
        assert!(!labels.contains(&0));
        let mut pins = vec![0; 64 * 32];
        let covered = labels.iter().position(|&p| p == 1).unwrap();
        pins[covered] = 1;
        let field = crate::seam::SeamConstraintsField {
            width: 64,
            height: 32,
            pins,
        };
        let ctx = SeamContext {
            images: &f.images,
            cameras: &f.cameras,
            editor: &f.editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &f.masks,
            gains: &f.gains,
            priorities: None,
            seam_params: Some(crate::seam::SeamParams {
                precision_log2: -3,
                ..Default::default()
            }),
            localwarp: None,
            deghost: None,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            constraints: Some(&field),
        };
        let err = OptimumSeamFinder
            .compute_seam(&ctx)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("seam pin") && err.contains("eligible coverage"),
            "{err}"
        );
    }

    #[test]
    fn coarse_repair_uses_wide_alpha_at_coverage_threshold() {
        let mut f = TexturedPairFixture::new();
        // 258/65535 is above 1/255, but conversion to u8 quantizes it
        // to 1/255, which would incorrectly discard this donor.
        f.images[0] = image::DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(
            64,
            32,
            image::Rgba([5000u16, 5000, 5000, 258]),
        ));
        f.images[1] = image::DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(
            64,
            32,
            image::Rgba([5000u16, 5000, 5000, 0]),
        ));
        let (_, _, labels) = f.run(-3, None);
        assert!(
            labels.contains(&0),
            "wide alpha above the render threshold must provide coverage"
        );
        assert!(!labels.contains(&1));
    }

    #[test]
    fn coarse_repair_does_not_choose_fully_excluded_donors() {
        let mut f = TexturedPairFixture::new();
        let mut mask = crate::render::MaskImage::new_empty(64, 32);
        for rgb in mask.values.as_chunks_mut::<3>().0 {
            rgb[0] = 255;
            rgb[1] = 255; // exclusion wins even when preference is also set
        }
        f.masks.insert(0, mask);
        let (_, _, labels) = f.run(-3, None);
        assert!(labels.contains(&1));
        assert!(!labels.contains(&0));
    }

    #[test]
    fn coarse_seam_only_keeps_red_sole_coverage_but_prefers_unmasked_overlap() {
        let mut f = IdenticalPairFixture::new(64, 32);
        f.priorities = [0, 0];
        let mut mask = crate::render::MaskImage::new_empty(64, 32);
        for rgb in mask.values.as_chunks_mut::<3>().0 {
            rgb[0] = 255;
        }
        f.masks.insert(0, mask);
        // Image 1 has no coverage, leaving red-masked image 0 as the only
        // possible source. Full precision is the existing behavior oracle.
        f.cameras[1].rotation = [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];
        let run = |f: &IdenticalPairFixture, precision, seam_only| {
            let mut ctx = f.ctx();
            let mut params = ctx.seam_params.unwrap();
            params.precision_log2 = precision;
            params.mask_seam_only = seam_only;
            ctx.seam_params = Some(params);
            OptimumSeamFinder.compute_seam(&ctx).unwrap()
        };
        let full = run(&f, 0, true);
        let coarse = run(&f, -2, true);
        let transparent = run(&f, -2, false);
        let red_mask = f.masks.remove(&0).unwrap();
        let reference = run(&f, -2, false);
        f.masks.insert(0, red_mask);
        let mut covered = 0;
        for y in 0..32 {
            for x in 0..64 {
                if reference.label_at(x, y) == 0 {
                    covered += 1;
                    assert_eq!(full.label_at(x, y), 0);
                    assert_eq!(coarse.label_at(x, y), 0);
                    assert_eq!(transparent.label_at(x, y), u16::MAX);
                }
            }
        }
        assert!(covered > 100);

        // In an overlap, red still steers the seam to image 1.
        f.cameras[1] = f.cameras[0].clone();
        let overlap = run(&f, -2, true);
        assert_eq!(overlap.label_at(32, 16), 1);

        // An explicit pin remains authoritative even on a red seam-only
        // source; transparent mode still rejects the same pin.
        let mut pins = vec![0; 64 * 32];
        pins[16 * 64 + 32] = 1;
        let field = crate::seam::SeamConstraintsField {
            width: 64,
            height: 32,
            pins,
        };
        let mut ctx = f.ctx();
        let mut params = ctx.seam_params.unwrap();
        params.precision_log2 = -2;
        params.mask_seam_only = true;
        ctx.seam_params = Some(params);
        ctx.constraints = Some(&field);
        assert_eq!(
            OptimumSeamFinder
                .compute_seam(&ctx)
                .unwrap()
                .label_at(32, 16),
            0
        );
        params.mask_seam_only = false;
        ctx.seam_params = Some(params);
        assert!(OptimumSeamFinder.compute_seam(&ctx).is_err());
    }

    #[test]
    fn precision_coarse_solve_keeps_the_full_resolution_pin_contract() {
        // Hard seam constraints are authored at full resolution and the
        // returned map is full resolution, so pins must hold exactly even
        // when the solve happened at 1/8 and was nearest-upscaled.
        let f = TexturedPairFixture::new();
        let (_, _, coverage) = f.run(-3, None);
        let mut pins = vec![0u16; 64 * 32];
        for y in 4..28 {
            for x in 4..60 {
                if (x + y) % 5 == 0 && coverage[y * 64 + x] != u16::MAX {
                    pins[y * 64 + x] = 1 + ((x / 30) % 2) as u16;
                }
            }
        }
        let field = crate::seam::SeamConstraintsField {
            width: 64,
            height: 32,
            pins,
        };
        let (_, _, labels) = f.run(-3, Some(field.clone()));
        assert_eq!(labels.len(), 64 * 32);
        for (i, &p) in field.pins.iter().enumerate() {
            if p != 0 {
                assert_eq!(labels[i], p - 1, "pin must hold in the upscaled map at {i}");
            }
        }
    }

    // ---- Min-cut edge-weight source ----

    /// Standard IEC 61966-2-1 sRGB transfer function, the exact inverse of
    /// the `AssumeSRGB` decode used by `sample_luma`, so tests can author
    /// images with a prescribed LINEAR luma.
    fn srgb_encode(linear: f32) -> u8 {
        let c = linear.clamp(0.0, 1.0);
        let v = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    }

    /// Gray u8 image from a per-pixel linear luma closure.
    fn gray_image_from_linear(
        w: u32,
        h: u32,
        luma: impl Fn(u32, u32) -> f32,
    ) -> image::DynamicImage {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = srgb_encode(luma(x, y));
                img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        image::DynamicImage::ImageRgba8(img)
    }

    /// Shared harness for the edge-weight tests: two identity cameras on a
    /// small spherical canvas (focal = w/4 keeps the whole canvas inside both
    /// sources' coverage, as in `TexturedPairFixture`). The fixture owns its
    /// data; `ctx`/`pieces` lend it to a `MincutCostModel` built in the test.
    struct EdgeWeightFixture {
        images: [image::DynamicImage; 2],
        cameras: [crate::types::CameraPose; 2],
        editor: crate::panorama::EditorState,
        masks: BTreeMap<u32, crate::render::MaskImage>,
        gains: Vec<ImageGain>,
    }

    impl EdgeWeightFixture {
        fn new(a: image::DynamicImage, b: image::DynamicImage) -> Self {
            Self {
                images: [a, b],
                cameras: [cam_identity(16.0), cam_identity(16.0)],
                editor: crate::panorama::EditorState {
                    projection: crate::types::Projection::Spherical,
                    output_width: 64,
                    output_height: 32,
                    ..Default::default()
                },
                masks: BTreeMap::new(),
                gains: vec![ImageGain::default(); 2],
            }
        }

        fn ctx(&self) -> SeamContext<'_> {
            SeamContext {
                images: &self.images,
                cameras: &self.cameras,
                editor: &self.editor,
                viewpoint_plane_axis: "z",
                parallax: None,
                masks: &self.masks,
                gains: &self.gains,
                priorities: None,
                seam_params: None,
                localwarp: None,
                deghost: None,
                input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                constraints: None,
            }
        }

        fn pieces(&self) -> EdgeWeightPieces {
            let rgba: Vec<Option<image::RgbaImage>> =
                self.images.iter().map(|i| Some(i.to_rgba8())).collect();
            let grads: Vec<Vec<f32>> = rgba
                .iter()
                .map(|img| {
                    compute_sobel_grad_mag_with_decode(
                        img.as_ref().unwrap(),
                        crate::color::InputDecodePolicy::AssumeSRGB,
                    )
                })
                .collect();
            let dims: Vec<(u32, u32)> = rgba
                .iter()
                .map(|img| img.as_ref().unwrap().dimensions())
                .collect();
            let rots: Vec<nalgebra::Matrix3<f64>> =
                self.cameras.iter().map(camera_rotation_matrix).collect();
            EdgeWeightPieces {
                rgba,
                grads,
                dims,
                rots,
                rot_inv: nalgebra::Matrix3::identity(),
            }
        }
    }

    struct EdgeWeightPieces {
        rgba: Vec<Option<image::RgbaImage>>,
        grads: Vec<Vec<f32>>,
        dims: Vec<(u32, u32)>,
        rots: Vec<nalgebra::Matrix3<f64>>,
        rot_inv: nalgebra::Matrix3<f64>,
    }

    /// Borrow all fixture state into a `MincutCostModel` (smoothness weight
    /// 0.1, no parallax/priorities/stress — the plain luma pipeline).
    fn edge_model<'a>(
        fixture: &'a EdgeWeightFixture,
        ctx: &'a SeamContext<'_>,
        pieces: &'a EdgeWeightPieces,
    ) -> MincutCostModel<'a> {
        MincutCostModel {
            ctx,
            editor: &fixture.editor,
            rgba: &pieces.rgba,
            grads: &pieces.grads,
            dims: &pieces.dims,
            rots: &pieces.rots,
            rot_inv: &pieces.rot_inv,
            default_axis: PlaneAxis::Z,
            depth_hints: None,
            priorities: None,
            priority_weight: 1.0,
            interior_weight: MINCUT_INTERIOR_SUPPORT_WEIGHT,
            stress_field: None,
            has_localwarp: false,
            out_w: 64,
            out_h: 32,
            pixel_ctx_memo: std::cell::RefCell::new(None),
        }
    }

    /// Left half label 0, right half label 1 — the geometric seam these
    /// tests expect the min-cut to be able to keep.
    fn split_labels(w: u32, h: u32) -> Vec<u16> {
        let mut labels = vec![0u16; (w * h) as usize];
        for y in 0..h {
            for x in w / 2..w {
                labels[(y * w + x) as usize] = 1;
            }
        }
        labels
    }

    /// Disagreement at every band pixel of [`split_labels`].
    fn band_disagreement(fixture: &EdgeWeightFixture, band: u32) -> BTreeMap<(u32, u32), f32> {
        let (w, h) = (64u32, 32u32);
        let labels = split_labels(w, h);
        let boxes = crate::seam::refine_mincut::label_boxes(&labels, w, 2);
        let pair =
            crate::seam::refine_mincut::pair_band(&labels, w, h, 0, 1, band, boxes[0], boxes[1]);
        let ctx = fixture.ctx();
        let pieces = fixture.pieces();
        let model = edge_model(fixture, &ctx, &pieces);
        let field = PairDisagreement::new(&model, CellGrid::new(w, h, 1), &pair, 0, 1);
        pair.pixels(w)
            .map(|(x, y, _)| ((x, y), field.at(x, y)))
            .collect()
    }

    #[test]
    fn disagreement_ignores_the_exposure_offset_of_a_pair() {
        let level = |v: f32| gray_image_from_linear(64, 32, move |_, _| v);
        let field = band_disagreement(&EdgeWeightFixture::new(level(0.2), level(0.35)), 8);
        // Every band pixel both frames cover.
        let covered = field.values().filter(|&&d| d < 0.5).count();
        assert!(covered > 200, "{covered}");
        assert!(field.values().all(|&d| d < 1e-4 || d == 1.0), "{field:?}");
    }

    #[test]
    fn disagreement_sees_the_inside_and_the_outline_of_an_object_in_one_frame() {
        // Source columns 41 and up are output columns 38 and up here; output
        // columns above 44 see neither frame.
        let wall = gray_image_from_linear(64, 32, |_, _| 0.2);
        let object =
            gray_image_from_linear(
                64,
                32,
                |x, _| if (41..=60).contains(&x) { 0.35 } else { 0.2 },
            );
        let field = band_disagreement(&EdgeWeightFixture::new(wall, object), 16);
        let step = 0.35f32.sqrt() - 0.2f32.sqrt();
        assert!(field[&(30, 12)] < 0.01, "{}", field[&(30, 12)]);
        assert!(field[&(36, 12)] > 0.3 * step, "{}", field[&(36, 12)]);
        for x in 39..=41 {
            let d = field[&(x, 12)];
            assert!((d - step).abs() < 0.01, "column {x}: {d}, expected {step}");
        }
    }

    #[test]
    fn disagreement_is_deterministic_and_matches_the_golden_sums() {
        // Determinism golden for the disagreement of a textured pair:
        // identical runs produce identical fields, and the number of values
        // with three position-weighted sums pins them against accidental
        // drift. A digest of the bytes would not do: the maths libraries of
        // the platforms differ in the last bits. Regenerate only on purpose.
        let mut img0_raw = image::RgbaImage::new(64, 32);
        let mut img1_raw = image::RgbaImage::new(64, 32);
        for y in 0..32 {
            for x in 0..64 {
                let v0 = (((x * 7 + y * 13) % 64) * 4) as u8;
                let v1 = (((x * 11 + y * 5) % 64) * 4) as u8;
                img0_raw.put_pixel(x, y, image::Rgba([v0, v0, v0, 255]));
                img1_raw.put_pixel(x, y, image::Rgba([v1, v1, v1, 255]));
            }
        }
        let fixture = EdgeWeightFixture::new(
            image::DynamicImage::ImageRgba8(img0_raw),
            image::DynamicImage::ImageRgba8(img1_raw),
        );
        let first = band_disagreement(&fixture, 8);
        let second = band_disagreement(&fixture, 8);
        assert_eq!(first, second);
        let mut sums = [0.0f64; 3];
        for (&(x, y), &v) in &first {
            let (k, v) = ((y * 64 + x) as usize, f64::from(v));
            sums[0] += v;
            sums[1] += v * (k % 64) as f64;
            sums[2] += v * ((k * 7919) % 101) as f64;
        }
        const GOLDEN_COUNT: usize = 512;
        const GOLDEN_SUMS: [f64; 3] = [342.096_559_331, 10_774.801_392_734, 17_166.873_926_967];
        assert_eq!(first.len(), GOLDEN_COUNT, "sums {sums:?}");
        for (got, want) in sums.iter().zip(GOLDEN_SUMS) {
            assert!(
                (got - want).abs() <= want.abs() * 1e-5,
                "disagreement drifted ({sums:?}, expected {GOLDEN_SUMS:?})"
            );
        }
    }

    // ---- Seam init ----

    #[test]
    fn explicit_greedy_init_is_byte_identical_to_default() {
        // `SeamInit::Greedy` is the serde default: an explicit Greedy and a
        // default/missing field must produce the same label field, and both
        // stay byte-identical to the pre-knob solve (the precision golden
        // above pins the exact field on this fixture).
        let f = TexturedPairFixture::new();
        let default_run = f.run(0, None);
        let greedy_run = f.run_init(0, SeamInit::Greedy, None);
        assert_eq!(default_run, greedy_run);
    }

    #[test]
    fn watershed_init_differs_from_greedy_at_the_init_stage() {
        // Wiring gate: on this fixture the two inits genuinely differ after
        // the init stage (they converge to the same final field after
        // ICM/cleanup/min-cut, which the shared golden documents).
        let f = TexturedPairFixture::new();
        let rgba: Vec<Option<image::RgbaImage>> =
            f.images.iter().map(|i| Some(i.to_rgba8())).collect();
        let grads: Vec<Vec<f32>> = rgba
            .iter()
            .map(|img| {
                compute_sobel_grad_mag_with_decode(
                    img.as_ref().unwrap(),
                    crate::color::InputDecodePolicy::AssumeSRGB,
                )
            })
            .collect();
        let dims: Vec<(u32, u32)> = rgba
            .iter()
            .map(|i| i.as_ref().unwrap().dimensions())
            .collect();
        let rots: Vec<nalgebra::Matrix3<f64>> =
            f.cameras.iter().map(camera_rotation_matrix).collect();
        let rot_inv = nalgebra::Matrix3::identity();
        let ctx = SeamContext {
            images: &f.images,
            cameras: &f.cameras,
            editor: &f.editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &f.masks,
            gains: &f.gains,
            priorities: None,
            seam_params: None,
            localwarp: None,
            deghost: None,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            constraints: None,
        };
        let target_editor = scaled_target_editor(&ctx, 64, 32);
        let init = InitCostModel {
            ctx: &ctx,
            editor: &target_editor,
            rgba: &rgba,
            grads: &grads,
            dims: &dims,
            rots: &rots,
            rot_inv: &rot_inv,
            default_axis: PlaneAxis::Z,
            depth_hints: None,
            priorities: None,
            priority_weight: 1.0,
            has_localwarp: false,
            out_w: 64,
            out_h: 32,
        };
        let mut greedy = vec![u16::MAX; 64 * 32];
        crate::seam::watershed::watershed_init(2, 64, 32, None, &mut greedy, |x, y, label| {
            init.cost(x, y, label as usize)
        })
        .unwrap();
        let mut per_pixel = vec![u16::MAX; 64 * 32];
        for y in 0..32u32 {
            for x in 0..64u32 {
                let idx = (y * 64 + x) as usize;
                let mut best = f32::INFINITY;
                let mut arg = u16::MAX;
                for i in 0..2u16 {
                    if let Some(c) = init.cost(x, y, i as usize).unwrap() {
                        if c < best {
                            best = c;
                            arg = i;
                        }
                    }
                }
                per_pixel[idx] = arg;
            }
        }
        assert_ne!(
            greedy, per_pixel,
            "watershed init must differ from the per-pixel argmin on this fixture"
        );
    }

    #[test]
    fn watershed_init_solve_is_deterministic() {
        // Integration gate for `SeamInit::Watershed`: the whole existing
        // pipeline (upscale, ICM, cleanup, min-cut) runs on top of the
        // watershed init and the result is deterministic. Uncovered canvas
        // margins stay u16::MAX exactly as under greedy (the fixture's
        // identity cameras do not cover the full canvas).
        let f = TexturedPairFixture::new();
        let (w, h, a) = f.run_init(0, SeamInit::Watershed, None);
        let (_, _, b) = f.run_init(0, SeamInit::Watershed, None);
        assert_eq!((w, h), (64, 32));
        assert_eq!(a, b, "watershed solve must be deterministic");
        let mut hash: u64 = 0xcbf29ce484222325;
        for l in &a {
            for b in l.to_le_bytes() {
                hash ^= b as u64;
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
        // On this fixture the watershed init differs from greedy at the init
        // stage (see the wiring gate below) but the pipeline converges to
        // the same final field — the digest pins that convergence.
        const GOLDEN_WATERSHED_LABELS_FNV1A: u64 = 0xdee2_de0b_5209_7cc5;
        assert_eq!(
            hash, GOLDEN_WATERSHED_LABELS_FNV1A,
            "watershed label field drifted; regenerate only intentionally"
        );
    }

    #[test]
    fn watershed_init_keeps_the_pin_contract() {
        // Pins are watershed seeds: they hold through the watershed init and
        // the whole downstream pipeline.
        let f = TexturedPairFixture::new();
        let mut pins = vec![0u16; 64 * 32];
        for y in 4..28 {
            for x in 4..60 {
                if (x + y) % 7 == 0 {
                    pins[y * 64 + x] = 1 + ((x / 32) % 2) as u16;
                }
            }
        }
        let field = crate::seam::SeamConstraintsField {
            width: 64,
            height: 32,
            pins,
        };
        let (_, _, labels) = f.run_init(0, SeamInit::Watershed, Some(field.clone()));
        for (i, &p) in field.pins.iter().enumerate() {
            if p != 0 {
                assert_eq!(labels[i], p - 1, "pin must hold through watershed at {i}");
            }
        }
    }
}
