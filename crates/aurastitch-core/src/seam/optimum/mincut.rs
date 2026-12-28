//! Graph-cut refinement of the labels between pairs of images.

use super::*;

pub(super) struct MincutCostModel<'a> {
    pub(super) ctx: &'a SeamContext<'a>,
    pub(super) editor: &'a crate::panorama::EditorState,
    pub(super) rgba: &'a [Option<image::RgbaImage>],
    pub(super) grads: &'a [Vec<f32>],
    pub(super) dims: &'a [(u32, u32)],
    pub(super) rots: &'a [nalgebra::Matrix3<f64>],
    pub(super) rot_inv: &'a nalgebra::Matrix3<f64>,
    pub(super) default_axis: PlaneAxis,
    pub(super) depth_hints: Option<&'a crate::parallax::DepthHintAxisMap>,
    pub(super) priorities: Option<&'a [i32]>,
    pub(super) priority_weight: f32,
    /// Weight of `interior_support` in the data term.
    pub(super) interior_weight: f32,
    pub(super) stress_field: Option<(u32, u32, &'a [f32])>,
    pub(super) has_localwarp: bool,
    pub(super) out_w: u32,
    pub(super) out_h: u32,
    /// One-entry per-pixel memo of `(x, y) -> (world direction, plane axis)`.
    /// Both are pure functions of the OUTPUT pixel — label-independent unless
    /// `has_localwarp` — and `project` is called back-to-back at the same
    /// pixel for each candidate label (the a/b graph nodes, the luma edge
    /// weights), so the memo hits almost always. The model is used
    /// sequentially; `RefCell` is safe here. Memoized values are identical
    /// to the recomputed ones (pure), so renders are byte-identical
    /// (2026-12-03 render-speed work). Empty when `has_localwarp`.
    pub(super) pixel_ctx_memo: std::cell::RefCell<Option<PixelCtx>>,
}

/// Memoized per-output-pixel projection context: `(x, y, ray, parallax axis)`.
type PixelCtx = (u32, u32, nalgebra::Vector3<f64>, PlaneAxis);

impl MincutCostModel<'_> {
    pub(super) fn project(&self, i: usize, x: u32, y: u32) -> Option<(f64, f64)> {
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

    pub(super) fn data_cost(&self, x: u32, y: u32, label: u16) -> f64 {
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

    fn sample_rgb(&self, i: usize, x: u32, y: u32) -> Option<[f32; 3]> {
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
        Some(rgb)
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
/// The disagreement is the mean over 3x3 pixels of the difference of the
/// square-root RGB channels (RMS, weighted roughly by visibility), after removing the pair's median difference over
/// the band in each channel (its exposure and white balance offset). Luma alone
/// is blind to a red jacket in front of leaves. The difference must lose its
/// sign before it is averaged:
/// a signed mean cancels at every edge, so an object that only one source
/// shows would cost nothing. The square root puts light and dark regions on
/// one visible scale. Pixels without a sample from both sources count as full
/// disagreement.
pub(super) struct PairDisagreement<'m, 'a> {
    pub(super) model: &'m MincutCostModel<'a>,
    pub(super) a: u16,
    pub(super) b: u16,
    grid: CellGrid,
    /// Exposure offset of the pair over the band.
    offset: [f32; 3],
    /// Window the values are kept for: the band and two cells around it.
    x0: u32,
    pub(super) y0: u32,
    pub(super) w: u32,
    pub(super) h: u32,
    /// Differences at the cell centres; NaN = not sampled yet, infinite = no
    /// sample from one of the two.
    diffs: std::cell::RefCell<Vec<[f32; 3]>>,
    /// Finished disagreements; NaN = not computed yet.
    pub(super) values: std::cell::RefCell<Vec<f32>>,
}

impl<'m, 'a> PairDisagreement<'m, 'a> {
    pub(super) fn new(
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
            offset: [0.0; 3],
            x0,
            y0,
            w,
            h,
            diffs: std::cell::RefCell::new(vec![[f32::NAN; 3]; empty.len()]),
            values: std::cell::RefCell::new(empty),
        };
        let band_diffs: Vec<[f32; 3]> = band
            .pixels(grid.w)
            .map(|(x, y, _)| field.center_diff(x, y))
            .filter(|d| d[0].is_finite())
            .collect();
        if !band_diffs.is_empty() {
            let mid = band_diffs.len() / 2;
            field.offset = [0, 1, 2].map(|c| {
                let mut channel: Vec<f32> = band_diffs.iter().map(|d| d[c]).collect();
                *channel.select_nth_unstable_by(mid, f32::total_cmp).1
            });
        }
        field
    }

    fn index(&self, x: u32, y: u32) -> usize {
        (y - self.y0) as usize * self.w as usize + (x - self.x0) as usize
    }

    /// Difference of the square-root channels at a canvas pixel.
    fn diff(&self, x: u32, y: u32) -> [f32; 3] {
        let sample = |i: u16| self.model.sample_rgb(usize::from(i), x, y);
        sample(self.a)
            .zip(sample(self.b))
            .map(|(a, b)| [0, 1, 2].map(|c| a[c].max(0.0).sqrt() - b[c].max(0.0).sqrt()))
            .filter(|d| d.iter().all(|v| v.is_finite()))
            .unwrap_or([f32::INFINITY; 3])
    }

    fn center_diff(&self, x: u32, y: u32) -> [f32; 3] {
        let i = self.index(x, y);
        let known = self.diffs.borrow()[i];
        if !known[0].is_nan() {
            return known;
        }
        let (px, py) = self.grid.center(x, y);
        let d = self.diff(px, py);
        self.diffs.borrow_mut()[i] = d;
        d
    }

    /// Disagreement of a band cell or a neighbour of one.
    pub(super) fn at(&self, x: u32, y: u32) -> f32 {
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
        if !self.center_diff(x, y)[0].is_finite() {
            return 1.0;
        }
        let (mut sum, mut count) = (0.0f32, 0u32);
        let mut add = |d: [f32; 3]| {
            if d[0].is_finite() {
                let [r, g, b] = [0, 1, 2].map(|c| d[c] - self.offset[c]);
                sum += (0.3 * r * r + 0.55 * g * g + 0.15 * b * b).sqrt();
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
pub(super) struct CellGrid {
    pub(super) cell: u32,
    pub(super) w: u32,
    pub(super) h: u32,
    canvas_w: u32,
    canvas_h: u32,
}

impl CellGrid {
    pub(super) fn new(canvas_w: u32, canvas_h: u32, cell: u32) -> Self {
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
    pub(super) fn pixels(&self, x: u32, y: u32) -> impl Iterator<Item = (u32, u32, usize)> {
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
pub(super) fn mincut_pass<'a, M>(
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
pub(super) fn mincut_pair_waves(pairs: &[(u16, u16)]) -> Vec<Vec<(u16, u16)>> {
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

/// The same weight inside the min-cut refine. The seam it starts from already
/// lies midway between the frames and the band limits how far it can move, so
/// the frame centre only settles ties there. At full weight it outweighs any
/// disagreement as soon as the seam has to move by a few dozen pixels.
pub(super) const MINCUT_INTERIOR_SUPPORT_WEIGHT: f32 = 0.4;

/// Disagreement (square-root luma, 0 to 1) that costs as much as one more
/// pixel of seam. It must be well below what is visible (0.05 or so), or a
/// short seam through an object is cheaper than a longer one around it.
const DISAGREEMENT_PER_PIXEL: f64 = 0.01;

/// Side of the cells of the finer coarse min-cut pass, in solve pixels; the
/// first pass uses cells of twice the side.
pub(super) const MINCUT_COARSE_CELL: u32 = 8;
