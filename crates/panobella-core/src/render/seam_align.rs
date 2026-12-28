//! Alignment of the two frames of a seam in a band around it.
//!
//! The cameras are pure rotations, so where near and far objects share an
//! overlap only one of them can line up, and a seam across the other shows a
//! step. After the seams are final this module estimates, along every seam, the
//! small shift between the two frames, and bends both frames toward each other
//! by half of it. The shift fades to nothing within [`FADE`] units of the seam.
//!
//! Matching along the seam and spreading the shift into the frame follows
//! J. Jia and C.-K. Tang, "Image Stitching Using Structure Deformation", IEEE
//! TPAMI 30(4), 2008. The shift along one seam is the exact minimum of a
//! chain energy (dynamic programming): visible difference of the two frames at
//! the seam, plus a price for shifting and for changing the shift.
//!
//! Everything depends on the canvas, the labels and the frames only, never on
//! the tiles, so tile size, thread count and resume order cannot change it.
//! Lengths are in *units*: one unit is a canvas pixel where a frame's long side
//! covers [`UNITS_PER_FRAME`] canvas pixels, and scales with the canvas.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::seam::SeamMap;

pub(super) const UNITS_PER_FRAME: f64 = 4000.0;
/// Distance between matching positions along a seam.
const STEP: f64 = 16.0;
/// Distance from the seam at which the bend has faded to nothing.
const FADE: f64 = 160.0;
/// Shifts tried on each side of zero, in x and in y, in [`COARSE`] units.
const REACH: i32 = 12;
const COARSE: f64 = 4.0;
/// Half size of the compared window, in samples (coarse and fine).
const WINDOW: i32 = 6;
/// Largest difference one sample can add: something only one frame shows costs
/// the same whatever the shift.
const TRUNCATE: f32 = 0.35;
/// Smallest shift, in units, that is worth bending a frame for.
const MIN_SHIFT: f64 = 2.0;
/// Price of a unit of shift, and of changing the shift by one coarse step
/// between neighbouring points, against the mean difference of a window.
const SHIFT_PRICE: f64 = 0.0003;
const CHANGE_PRICE: f64 = 0.010;
/// A stretch keeps its bend if that takes at least this much off the summed
/// difference and leaves at most this part of it, at the seam and beside it.
const MIN_GAIN: f64 = 0.15;
const MAX_LEFT: f64 = 0.9;
/// A thin object crosses only a few points of a seam. For such a stretch less
/// is enough, if one point gains clearly and little of the difference is left.
const MIN_THIN_GAIN: f64 = 0.08;
const MIN_THIN_BEST: f64 = 0.03;
const MAX_THIN_LEFT: f64 = 0.7;
/// Difference up to which a window can be plain surface with noise. It says
/// nothing about the shift and follows what is next to it. More than that left
/// after the shift counts against it, at this price.
const PLAIN: f64 = 0.03;
const LEFT_PRICE: f64 = 0.25;
/// Loss at a plain point that is only noise.
const NOISE: f64 = 0.003;
/// Distance from the seam, in units, of the windows that check a shift: just
/// past everything the search looked at, so a chance match does not fit there.
const BESIDE: f64 = 19.0;
/// Largest change of a frame's bend per pixel.
const MAX_STRAIN: f64 = 0.15;
/// Canvas pixels between the nodes of the bend field.
const NODE: u32 = 8;
/// Nodes per side of a stored block.
const BLOCK: usize = 16;

type Vec2 = [f64; 2];

/// How the frames are read. Coordinates are canvas pixels.
pub(crate) trait Frames: Sync {
    /// Linear RGB of frame `i` as the blend sees it; `None` where the frame
    /// has nothing to show.
    fn sample(&self, i: usize, x: f64, y: f64) -> Option<[f32; 3]>;
    /// `side` x `side` samples from `(x, y)` on, `pitch` pixels apart.
    fn samples(&self, i: usize, x: f64, y: f64, pitch: f64, side: i32) -> Vec<Option<[f32; 3]>> {
        (0..side * side)
            .map(|k| {
                let (u, v) = (f64::from(k % side), f64::from(k / side));
                self.sample(i, x + u * pitch, y + v * pitch)
            })
            .collect()
    }
    /// Canvas pixels that the long side of frame `i` covers at this scale.
    fn extent(&self, i: usize, x: f64, y: f64) -> Option<f64>;
}

type Block = [[f32; 2]; BLOCK * BLOCK];

/// Bend of every frame, on a canvas-aligned grid.
pub(crate) struct SeamAlign {
    cols: usize,
    /// Per frame and block of nodes; `None` = the frame stays as it is.
    blocks: Vec<Vec<Option<Box<Block>>>>,
}

/// One seam between two frames, from junction to junction.
struct Chain {
    a: usize,
    b: usize,
    /// Junction (corner index) at each end; `None` for a closed seam.
    ends: [Option<u64>; 2],
    /// Smoothed positions, about [`STEP`] units apart.
    points: Vec<Vec2>,
    /// Shift between the frames: a feature that `a` shows at `p + d` is at `p`
    /// in `b`.
    shift: Vec<Vec2>,
    /// Added to both frames so that three frames agree at a junction.
    common: Vec<Vec2>,
}

impl SeamAlign {
    /// `None` when no seam needs a bend.
    pub(crate) fn estimate(seam: &SeamMap, n: usize, frames: &dyn Frames) -> Option<Self> {
        let SeamMap::LabelMap {
            width,
            height,
            labels,
        } = seam;
        let cracks = crack_chains(labels, *width as usize, *height as usize, n);
        let unit = unit_px(&cracks, frames)?;
        let mut chains: Vec<Chain> = cracks
            .into_iter()
            .filter_map(|crack| crack.into_chain(unit))
            .collect();
        let white = grey_level(&chains, frames)?;
        let look = Look {
            frames,
            unit,
            white,
        };
        chains
            .par_iter_mut()
            .for_each(|chain| chain.shift = look.match_chain(chain));
        if chains
            .iter()
            .all(|c| c.shift.iter().all(|d| *d == [0.0; 2]))
        {
            return None;
        }
        settle_junctions(&mut chains);
        limit_strain(&mut chains, n, unit);
        Some(Self::spread(&chains, n, (*width, *height), unit, frames))
    }

    fn node(&self, i: usize, x: usize, y: usize) -> [f32; 2] {
        self.blocks[i]
            .get(y / BLOCK * self.cols + x / BLOCK)
            .and_then(Option::as_ref)
            .map_or([0.0; 2], |b| b[y % BLOCK * BLOCK + x % BLOCK])
    }

    /// Bend of frame `i` in the [`NODE`] px cell that holds canvas pixel
    /// `(x, y)`, or `None` where the frame stays as it is.
    #[inline]
    pub(crate) fn cell(&self, i: usize, x: u32, y: u32) -> Option<Bend> {
        let (cx, cy) = ((x / NODE) as usize, (y / NODE) as usize);
        let index = |cx: usize, cy: usize| cy / BLOCK * self.cols + cx / BLOCK;
        let blocks = &self.blocks[i];
        // Most cells: no block here and not at the rim of one.
        blocks[index(cx, cy)].as_ref()?;
        let nodes = [
            self.node(i, cx, cy),
            self.node(i, cx + 1, cy),
            self.node(i, cx, cy + 1),
            self.node(i, cx + 1, cy + 1),
        ];
        (nodes != [[0.0; 2]; 4]).then_some(Bend {
            x0: cx as u32 * NODE,
            y0: cy as u32 * NODE,
            nodes,
        })
    }

    fn spread(
        chains: &[Chain],
        n: usize,
        (w, h): (u32, u32),
        unit: f64,
        frames: &dyn Frames,
    ) -> Self {
        let node = f64::from(NODE);
        let block = node * BLOCK as f64;
        // One node past the canvas, for the cells at its edge.
        let cols = (w.div_ceil(NODE) as usize + 2).div_ceil(BLOCK);
        let rows = (h.div_ceil(NODE) as usize + 2).div_ceil(BLOCK);
        let fade = FADE * unit;
        let blocks = (0..n)
            .into_par_iter()
            .map(|i| {
                let points: Vec<(Vec2, Vec2)> = chains
                    .iter()
                    .filter(|c| c.a == i || c.b == i)
                    .flat_map(|c| {
                        let half = if c.a == i { 0.5 } else { -0.5 };
                        (0..c.points.len()).map(move |k| {
                            let (d, o) = (c.shift[k], c.common[k]);
                            (c.points[k], [half * d[0] + o[0], half * d[1] + o[1]])
                        })
                    })
                    .collect();
                let mut blocks: Vec<Option<Box<Block>>> = (0..cols * rows).map(|_| None).collect();
                // Seam points near each block that a shift reaches.
                let near = |p: Vec2, v: usize, cells: usize| {
                    let lo = ((p[v] - fade) / block).floor().max(0.0) as usize;
                    let hi = ((p[v] + fade) / block).floor().max(0.0) as usize;
                    lo..(hi + 1).min(cells)
                };
                let mut reached: Vec<Vec<u32>> = vec![Vec::new(); cols * rows];
                for (p, v) in &points {
                    if *v != [0.0; 2] {
                        for by in near(*p, 1, rows) {
                            for bx in near(*p, 0, cols) {
                                if blocks[by * cols + bx].is_none() {
                                    blocks[by * cols + bx] =
                                        Some(Box::new([[0.0; 2]; BLOCK * BLOCK]));
                                }
                            }
                        }
                    }
                }
                for (k, (p, _)) in points.iter().enumerate() {
                    for by in near(*p, 1, rows) {
                        for bx in near(*p, 0, cols) {
                            if blocks[by * cols + bx].is_some() {
                                reached[by * cols + bx].push(k as u32);
                            }
                        }
                    }
                }
                for (index, block) in blocks.iter_mut().enumerate() {
                    let Some(nodes) = block else { continue };
                    let (bx, by) = (index % cols, index / cols);
                    for (k, out) in nodes.iter_mut().enumerate() {
                        let x = ((bx * BLOCK + k % BLOCK) as f64) * node;
                        let y = ((by * BLOCK + k / BLOCK) as f64) * node;
                        let (mut sum, mut weight, mut top) = ([0.0f64; 2], 0.0, 0.0f64);
                        for &p in &reached[index] {
                            let (p, v) = &points[p as usize];
                            let t2 = ((x - p[0]).powi(2) + (y - p[1]).powi(2)) / (fade * fade);
                            if t2 < 1.0 {
                                let f = (1.0 - t2) * (1.0 - t2);
                                let e = t2 + 0.002;
                                let g = f / (e * e);
                                sum[0] += g * v[0];
                                sum[1] += g * v[1];
                                weight += g;
                                top = top.max(f);
                            }
                        }
                        if weight > 0.0 {
                            let s = top / weight;
                            *out = [(s * sum[0]) as f32, (s * sum[1]) as f32];
                        }
                    }
                    nodes
                        .iter_mut()
                        .filter(|v| v[0].abs().max(v[1].abs()) < 0.02)
                        .for_each(|v| *v = [0.0; 2]);
                }
                keep_covered(&mut blocks, i, (cols, rows), (w, h), frames);
                blocks
            })
            .collect();
        Self { cols, blocks }
    }
}

/// Bend of one frame inside one cell of the field.
pub(crate) struct Bend {
    x0: u32,
    y0: u32,
    nodes: [[f32; 2]; 4],
}

impl Bend {
    /// Corner pixels of the cell, as the warp grid places them.
    pub(crate) fn corners(&self, w: u32, h: u32) -> [(u32, u32); 4] {
        let (x1, y1) = ((self.x0 + NODE).min(w - 1), (self.y0 + NODE).min(h - 1));
        [(self.x0, self.y0), (x1, self.y0), (self.x0, y1), (x1, y1)]
    }

    /// Canvas position whose content the frame shows at pixel `(x, y)`.
    #[inline]
    pub(crate) fn source_of(&self, x: u32, y: u32) -> (f64, f64) {
        let tx = f64::from(x.wrapping_sub(self.x0) as i32) / f64::from(NODE);
        let ty = f64::from(y.wrapping_sub(self.y0) as i32) / f64::from(NODE);
        let at = |c: usize| {
            let v = |k: usize| f64::from(self.nodes[k][c]);
            (v(0) * (1.0 - tx) + v(1) * tx) * (1.0 - ty) + (v(2) * (1.0 - tx) + v(3) * tx) * ty
        };
        (f64::from(x) + at(0), f64::from(y) + at(1))
    }
}

/// Shrinks bends that would reach past the edge of the frame or of the canvas
/// (whose left and right edge can be the same place): at most a third of the
/// distance to that edge, so the bend also stays smooth.
fn keep_covered(
    blocks: &mut [Option<Box<Block>>],
    i: usize,
    (cols, rows): (usize, usize),
    (w, h): (u32, u32),
    frames: &dyn Frames,
) {
    let used = |b: &[Option<Box<Block>>], x: usize, y: usize| b[y * cols + x].is_some();
    let (mut lo, mut hi) = ((cols, rows), (0, 0));
    for y in 0..rows {
        for x in 0..cols {
            if used(blocks, x, y) {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x + 1), hi.1.max(y + 1));
            }
        }
    }
    if lo.0 >= hi.0 {
        return;
    }
    let (nx, ny) = ((hi.0 - lo.0) * BLOCK, (hi.1 - lo.1) * BLOCK);
    let node = NODE as f32;
    let far = (w.max(h)) as f32;
    let mut distance = vec![far; nx * ny];
    for by in lo.1..hi.1 {
        for bx in lo.0..hi.0 {
            if !used(blocks, bx, by) {
                continue;
            }
            for k in 0..BLOCK * BLOCK {
                let (x, y) = (bx * BLOCK + k % BLOCK, by * BLOCK + k / BLOCK);
                let (px, py) = ((x * NODE as usize) as f64, (y * NODE as usize) as f64);
                let to = &mut distance[(y - lo.1 * BLOCK) * nx + x - lo.0 * BLOCK];
                *to = px
                    .min(py)
                    .min(f64::from(w) - 1.0 - px)
                    .min(f64::from(h) - 1.0 - py)
                    .max(0.0) as f32;
                if *to > 0.0 && frames.sample(i, px, py).is_none() {
                    *to = 0.0;
                }
            }
        }
    }
    let diagonal = node * std::f32::consts::SQRT_2;
    let relax = |d: &mut Vec<f32>, x: usize, y: usize, from: &[(isize, isize, f32)]| {
        let mut best = d[y * nx + x];
        for &(dx, dy, step) in from {
            let (u, v) = (x as isize + dx, y as isize + dy);
            if u >= 0 && v >= 0 && (u as usize) < nx && (v as usize) < ny {
                best = best.min(d[v as usize * nx + u as usize] + step);
            }
        }
        d[y * nx + x] = best;
    };
    for y in 0..ny {
        for x in 0..nx {
            relax(
                &mut distance,
                x,
                y,
                &[
                    (-1, 0, node),
                    (0, -1, node),
                    (-1, -1, diagonal),
                    (1, -1, diagonal),
                ],
            );
        }
    }
    for y in (0..ny).rev() {
        for x in (0..nx).rev() {
            relax(
                &mut distance,
                x,
                y,
                &[
                    (1, 0, node),
                    (0, 1, node),
                    (1, 1, diagonal),
                    (-1, 1, diagonal),
                ],
            );
        }
    }
    for by in lo.1..hi.1 {
        for bx in lo.0..hi.0 {
            let Some(nodes) = &mut blocks[by * cols + bx] else {
                continue;
            };
            for (k, v) in nodes.iter_mut().enumerate() {
                let (x, y) = (
                    (bx - lo.0) * BLOCK + k % BLOCK,
                    (by - lo.1) * BLOCK + k / BLOCK,
                );
                // The edge can lie anywhere up to one node nearer.
                let limit = (distance[y * nx + x] - diagonal).max(0.0) / 3.0;
                let length = v[0].hypot(v[1]);
                if length > limit {
                    let s = limit / length;
                    *v = [v[0] * s, v[1] * s];
                }
            }
        }
    }
}

/// Seam between two frames as a run of pixel corners.
struct Crack {
    pair: (u16, u16),
    ends: [Option<u64>; 2],
    corners: Vec<(u32, u32)>,
}

impl Crack {
    fn into_chain(self, unit: f64) -> Option<Chain> {
        let len = self.corners.len();
        // A closed seam this short has no room for a bend.
        if self.ends[0].is_none() && (len as f64) < 8.0 * STEP * unit {
            return None;
        }
        let count = ((len as f64 / (STEP * unit)).round() as usize + 1).max(2);
        // Mean over a stretch of the seam: the labels are staircases.
        let radius = ((1.5 * STEP * unit) as usize).min(len - 1);
        let points = (0..count)
            .map(|k| {
                let at = k * (len - 1) / (count - 1);
                let r = radius.min(at).min(len - 1 - at);
                let run = &self.corners[at - r..=at + r];
                let mean = |f: fn(&(u32, u32)) -> u32| {
                    run.iter().map(|c| f64::from(f(c))).sum::<f64>() / run.len() as f64 - 0.5
                };
                [mean(|c| c.0), mean(|c| c.1)]
            })
            .collect::<Vec<_>>();
        Some(Chain {
            a: self.pair.0.into(),
            b: self.pair.1.into(),
            ends: self.ends,
            shift: vec![[0.0; 2]; points.len()],
            common: vec![[0.0; 2]; points.len()],
            points,
        })
    }
}

/// Follows the pixel corners between two labels from junction to junction.
fn crack_chains(labels: &[u16], w: usize, h: usize, n: usize) -> Vec<Crack> {
    type Edge = (u64, u64, (u16, u16));
    let stride = w as u64 + 1;
    let pair = |a: u16, b: u16| {
        (a != b && usize::from(a) < n && usize::from(b) < n).then(|| (a.min(b), a.max(b)))
    };
    let mut edges: Vec<Edge> = (0..h)
        .into_par_iter()
        .flat_map_iter(|y| {
            let row = &labels[y * w..(y + 1) * w];
            let mut out: Vec<Edge> = Vec::new();
            let corner = |x: usize, y: usize| y as u64 * stride + x as u64;
            for x in 1..w {
                if let Some(p) = pair(row[x - 1], row[x]) {
                    out.push((corner(x, y), corner(x, y + 1), p));
                }
            }
            if y + 1 < h {
                let below = &labels[(y + 1) * w..(y + 2) * w];
                for x in 0..w {
                    if let Some(p) = pair(row[x], below[x]) {
                        out.push((corner(x, y + 1), corner(x + 1, y + 1), p));
                    }
                }
            }
            out
        })
        .collect();
    let mut arms: HashMap<u64, Vec<usize>> = HashMap::with_capacity(edges.len());
    // Sorted, so the seams come out in the same order on every run.
    edges.par_sort_unstable();
    for (k, e) in edges.iter().enumerate() {
        arms.entry(e.0).or_default().push(k);
        arms.entry(e.1).or_default().push(k);
    }
    let junction = |c: u64| {
        let arms = &arms[&c];
        arms.len() != 2 || edges[arms[0]].2 != edges[arms[1]].2
    };
    let mut used = vec![false; edges.len()];
    let mut out = Vec::new();
    let mut follow = |start: u64, first: usize, used: &mut Vec<bool>| {
        let at = |c: u64| ((c % stride) as u32, (c / stride) as u32);
        let mut corners = vec![at(start)];
        let (mut corner, mut edge) = (start, first);
        loop {
            used[edge] = true;
            let e = &edges[edge];
            corner = if e.0 == corner { e.1 } else { e.0 };
            corners.push(at(corner));
            if corner == start || junction(corner) {
                break;
            }
            match arms[&corner].iter().find(|&&k| !used[k]) {
                Some(&next) => edge = next,
                None => break,
            }
        }
        let open = |c: u64| junction(c).then_some(c);
        out.push(Crack {
            pair: edges[first].2,
            ends: [open(start), open(corner)],
            corners,
        });
    };
    for closed in [false, true] {
        for k in 0..edges.len() {
            for start in [edges[k].0, edges[k].1] {
                if !used[k] && (closed || junction(start)) {
                    follow(start, k, &mut used);
                }
            }
        }
    }
    out
}

fn median(values: &mut [f64]) -> Option<f64> {
    let mid = values.len() / 2;
    (!values.is_empty()).then(|| *values.select_nth_unstable_by(mid, f64::total_cmp).1)
}

/// Canvas pixels per unit.
fn unit_px(cracks: &[Crack], frames: &dyn Frames) -> Option<f64> {
    let mut extents: Vec<f64> = cracks
        .iter()
        .flat_map(|c| c.corners.iter().step_by(97).map(move |p| (c.pair, *p)))
        .flat_map(|((a, b), (x, y))| {
            [a, b].map(|i| frames.extent(i.into(), f64::from(x), f64::from(y)))
        })
        .flatten()
        .collect();
    median(&mut extents).map(|e| (e / UNITS_PER_FRAME).clamp(1.0 / 16.0, 4.0))
}

/// Median brightness at the seams: RAW frames are linear sensor values far
/// below white, and differences must weigh what they weigh in the picture.
fn grey_level(chains: &[Chain], frames: &dyn Frames) -> Option<f32> {
    let mut values: Vec<f64> = chains
        .par_iter()
        .flat_map_iter(|c| {
            c.points
                .iter()
                .filter_map(|p| frames.sample(c.a, p[0], p[1]))
        })
        .map(|c| f64::from(c[0] + c[1] + c[2]) / 3.0)
        .collect();
    median(&mut values).map(|m| m.max(1e-4) as f32)
}

struct Look<'a> {
    frames: &'a dyn Frames,
    /// Canvas pixels per unit.
    unit: f64,
    white: f32,
}

/// Square window of samples around a seam point; `NaN` where there are none.
struct Window {
    half: i32,
    rgb: Vec<f32>,
}

impl Window {
    fn darken(&mut self, by: [f32; 3]) {
        for c in self.rgb.as_chunks_mut::<3>().0 {
            c.iter_mut().zip(by).for_each(|(c, by)| *c -= by);
        }
    }
}

impl Look<'_> {
    /// Perceived brightness, 0..1: about the square root of the light in the
    /// shadows, compressed toward white.
    fn tone(&self, c: [f32; 3]) -> [f32; 3] {
        c.map(|v| {
            let v = v.max(0.0) * (0.3 / self.white);
            (v / (v + 1.0)).sqrt()
        })
    }

    fn window(&self, i: usize, centre: Vec2, half: i32, pitch: f64) -> Window {
        let reach = f64::from(half) * pitch;
        let rgb = self.square(
            i,
            [centre[0] - reach, centre[1] - reach],
            pitch,
            2 * half + 1,
        );
        Window { half, rgb }
    }

    fn square(&self, i: usize, from: Vec2, pitch: f64, side: i32) -> Vec<f32> {
        self.frames
            .samples(i, from[0], from[1], pitch, side)
            .into_iter()
            .flat_map(|c| c.map_or([f32::NAN; 3], |c| self.tone(c)))
            .collect()
    }

    /// Shift along the whole chain; zero where bending does not pay.
    fn match_chain(&self, chain: &Chain) -> Vec<Vec2> {
        let len = chain.points.len();
        let zero = vec![[0.0; 2]; len];
        if len < 3 {
            return zero;
        }
        // Each frame moves half of a label, so one coarse sample.
        let pitch = COARSE * 0.5 * self.unit;
        let half = REACH + WINDOW;
        let mut a = Strip::new(self, chain.a, pitch);
        let mut b = Strip::new(self, chain.b, pitch);
        let mut pairs: Vec<(Window, Window)> = chain
            .points
            .iter()
            .map(|&p| (a.window(p, half), b.window(p, half)))
            .collect();
        let bias = offset(pairs.iter());
        pairs.iter_mut().for_each(|(a, _)| a.darken(bias));
        let labels = |reach: i32, size: f64, centre: &[Vec2]| {
            // price of each label at each point
            let side = (2 * reach + 1) as usize;
            let mut price = vec![0.0f32; len * side * side];
            for (k, price) in price.chunks_exact_mut(side * side).enumerate() {
                for (label, price) in price.iter_mut().enumerate() {
                    let x = centre[k][0] + f64::from(label as i32 % side as i32 - reach) * size;
                    let y = centre[k][1] + f64::from(label as i32 / side as i32 - reach) * size;
                    let length = x.hypot(y);
                    *price = if length > f64::from(REACH) * COARSE {
                        f32::INFINITY
                    } else {
                        (SHIFT_PRICE * length) as f32
                    };
                }
            }
            price
        };
        let mut cost = labels(REACH, COARSE, &zero);
        let side = (2 * REACH + 1) as usize;
        for (k, (a, b)) in pairs.iter().enumerate() {
            for (label, cost) in cost[k * side * side..(k + 1) * side * side]
                .iter_mut()
                .enumerate()
            {
                let d = [
                    label as i32 % side as i32 - REACH,
                    label as i32 / side as i32 - REACH,
                ];
                if cost.is_finite() {
                    *cost += difference(a, b, d, [-d[0], -d[1]]);
                }
            }
        }
        let path = cheapest_path(&cost, side, CHANGE_PRICE as f32, 1, |_| [0; 2]);
        if path.iter().all(|&l| l == side * side / 2) {
            return zero;
        }
        let coarse: Vec<Vec2> = path
            .iter()
            .map(|&l| {
                [
                    f64::from(l as i32 % side as i32 - REACH) * COARSE,
                    f64::from(l as i32 / side as i32 - REACH) * COARSE,
                ]
            })
            .collect();
        drop(pairs);
        self.refine(chain, &coarse)
    }

    /// The same search in single units around the coarse result, then a smooth
    /// curve through the places that really tie the shift down.
    fn refine(&self, chain: &Chain, coarse: &[Vec2]) -> Vec<Vec2> {
        const R: i32 = 4;
        const HALF: i32 = R / 2 + WINDOW + 1;
        let len = coarse.len();
        let side = (2 * R + 1) as usize;
        let active: Vec<bool> = (0..len)
            .map(|k| {
                coarse[k.saturating_sub(4)..(k + 5).min(len)]
                    .iter()
                    .any(|d| *d != [0.0; 2])
            })
            .collect();
        // Whole even units, so that both halves are whole units too.
        let centre: Vec<[i32; 2]> = (0..len)
            .map(|k| {
                let run = &coarse[k.saturating_sub(1)..(k + 2).min(len)];
                [0, 1].map(|c| {
                    let mean = run.iter().map(|d| d[c]).sum::<f64>() / run.len() as f64;
                    2 * (mean * 0.5).round() as i32
                })
            })
            .collect();
        let at = |k: usize, d: [i32; 2], sign: f64| {
            let p = chain.points[k];
            [
                p[0] + sign * 0.5 * f64::from(d[0]) * self.unit,
                p[1] + sign * 0.5 * f64::from(d[1]) * self.unit,
            ]
        };
        let windows = |k: usize, d: [i32; 2], half: i32| {
            (
                self.window(chain.a, at(k, d, 1.0), half, self.unit),
                self.window(chain.b, at(k, d, -1.0), half, self.unit),
            )
        };
        // Measured where the coarse search already lines the frames up:
        // displaced texture has a false offset, which a wrong shift would
        // then make up for.
        let bias = {
            let aligned: Vec<_> = (0..len)
                .filter(|&k| active[k])
                .map(|k| windows(k, centre[k], WINDOW))
                .collect();
            offset(aligned.iter())
        };
        // Difference at point `k` with the frames shifted by `d`, `beside`
        // units off the seam, and the part of the window that one of the
        // frames does not cover.
        let compare = |k: usize, d: [i32; 2], beside: f64| {
            let q = &chain.points;
            let (p, n) = (q[k.saturating_sub(1)], q[(k + 1).min(len - 1)]);
            let along = [n[0] - p[0], n[1] - p[1]];
            let s = beside * self.unit / along[0].hypot(along[1]).max(1e-6);
            let off = |p: Vec2| [p[0] - s * along[1], p[1] + s * along[0]];
            let mut a = self.window(chain.a, off(at(k, d, 1.0)), WINDOW, self.unit);
            let b = self.window(chain.b, off(at(k, d, -1.0)), WINDOW, self.unit);
            a.darken(bias);
            let blind = a.rgb.iter().zip(&b.rgb).filter(|(a, b)| (*a - *b).is_nan());
            let blind = blind.count() as f64 / a.rgb.len() as f64;
            (f64::from(difference(&a, &b, [0, 0], [0, 0])), blind)
        };
        let mut cost = vec![0.0f32; len * side * side];
        for k in 0..len {
            if !active[k] {
                continue;
            }
            let (mut a, b) = windows(k, centre[k], HALF);
            a.darken(bias);
            for l in 0..side * side {
                let r = [l as i32 % side as i32 - R, l as i32 / side as i32 - R];
                let to_a = r.map(|v| (v + 1).div_euclid(2));
                let to_b = [to_a[0] - r[0], to_a[1] - r[1]];
                let d = [0, 1].map(|c| f64::from(centre[k][c] + r[c]));
                cost[k * side * side + l] =
                    difference(&a, &b, to_a, to_b) + (SHIFT_PRICE * d[0].hypot(d[1])) as f32;
            }
        }
        let price = (CHANGE_PRICE / COARSE) as f32;
        let path = cheapest_path(&cost, side, price, COARSE as i32, |k| {
            [0, 1].map(|c| centre[k][c] - centre[k - 1][c])
        });
        // How firmly each place holds its shift: the rise of the cost around
        // it. Flat places take the shift of their neighbours.
        let mut wanted = vec![[0.0f64; 2]; len];
        let mut firm = vec![0.0f64; len];
        for k in 0..len {
            if !active[k] {
                firm[k] = 1.0;
                continue;
            }
            let here = &cost[k * side * side..(k + 1) * side * side];
            let (x, y) = ((path[k] % side) as i32, (path[k] / side) as i32);
            wanted[k] = [
                f64::from(centre[k][0] + x - R),
                f64::from(centre[k][1] + y - R),
            ];
            let mut rise = 0.0;
            for (dx, dy) in [(3, 0), (-3, 0), (0, 3), (0, -3)] {
                let (u, v) = (x + dx, y + dy);
                let side = side as i32;
                let (u, v) = if (0..side).contains(&u) && (0..side).contains(&v) {
                    (u, v)
                } else {
                    (x - dx, y - dy)
                };
                rise += f64::from(here[(v * side + u) as usize] - here[path[k]]).max(0.0) / 4.0;
            }
            firm[k] = (rise / 0.02).clamp(0.02, 2.0);
        }
        let mut shift = smooth_curve(&wanted, &firm, 1.0);
        for d in &mut shift {
            let length = d[0].hypot(d[1]);
            let t = ((length - 0.5) / 1.0).clamp(0.0, 1.0);
            let s = t * t * (3.0 - 2.0 * t);
            *d = [d[0] * s, d[1] * s];
        }
        // Keep a stretch only if it removes a good part of the visible
        // difference there, and also helps beside the seam, where the search
        // did not look: something that moved or that one frame alone shows can
        // match by chance.
        let mut start = 0;
        while start < len {
            if shift[start] == [0.0; 2] {
                start += 1;
                continue;
            }
            let end = (start..len).find(|&k| shift[k] == [0.0; 2]).unwrap_or(len);
            let (mut old, mut new, mut top, mut best) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            let (mut old_beside, mut new_beside, mut seen_beside) = (0.0f64, 0.0f64, 0);
            let mut votes = Vec::with_capacity(end - start);
            for (k, d) in shift.iter().enumerate().take(end).skip(start) {
                top = top.max(d[0].hypot(d[1]));
                let d = d.map(|v| v.round() as i32);
                let (before, after) = (compare(k, [0, 0], 0.0).0, compare(k, d, 0.0).0);
                old += before;
                new += after;
                best = best.max(before - after);
                votes.push(before - after + NOISE - LEFT_PRICE * (after - PLAIN).max(0.0));
                for beside in [-BESIDE, BESIDE] {
                    let (before, blind_before) = compare(k, [0, 0], beside);
                    let (after, blind_after) = compare(k, d, beside);
                    // What a frame does not cover says nothing about the
                    // shift, and a shift must not win by covering more.
                    if blind_before.max(blind_after) <= 0.5 {
                        let covered = |mean: f64, blind: f64| {
                            (mean - blind * f64::from(TRUNCATE)) / (1.0 - blind)
                        };
                        old_beside += covered(before, blind_before);
                        new_beside += covered(after, blind_after);
                        seen_beside += 1;
                    }
                }
            }
            let gain = old - new;
            let thin = gain >= MIN_THIN_GAIN && best >= MIN_THIN_BEST && new <= MAX_THIN_LEFT * old;
            let keep = top >= MIN_SHIFT
                && (gain >= MIN_GAIN || thin)
                && new <= MAX_LEFT * old
                && seen_beside >= end - start
                && new_beside <= MAX_LEFT * old_beside;
            if keep {
                release_ends(&mut shift[start..end], &votes);
            }
            let scale = if keep { self.unit } else { 0.0 };
            for d in &mut shift[start..end] {
                *d = d.map(|v| v * scale);
            }
            start = end;
        }
        shift
    }
}

/// Lets the shift of a stretch fade out toward an end where it lines nothing
/// up (negative `votes`). The path carries a shift on to there because letting
/// go has a price, and that would bend what is straight beside the seam.
fn release_ends(shift: &mut [Vec2], votes: &[f64]) {
    // The run of points with the highest sum of votes.
    let (mut from, mut sum, mut top, mut run) = (0, 0.0, 0.0, 0..votes.len());
    for (k, vote) in votes.iter().enumerate() {
        sum += vote;
        if sum > top {
            (top, run) = (sum, from..k + 1);
        } else if sum < 0.0 {
            (from, sum) = (k + 1, 0.0);
        }
    }
    // Each frame moves half, so its bend changes by at most `MAX_STRAIN`.
    let step = 2.0 * MAX_STRAIN * STEP;
    for (k, d) in shift.iter_mut().enumerate() {
        let past = run.start.saturating_sub(k) + (k + 1).saturating_sub(run.end);
        let length = d[0].hypot(d[1]);
        if past > 0 && length > 0.0 {
            let s = (1.0 - step * past as f64 / length).max(0.0);
            *d = [d[0] * s, d[1] * s];
        }
    }
}

/// Samples of one frame along a seam on a fixed grid, taken once although the
/// windows of neighbouring seam points overlap.
struct Strip<'a> {
    look: &'a Look<'a>,
    frame: usize,
    pitch: f64,
    blocks: HashMap<(i32, i32), Vec<f32>>,
}

impl<'a> Strip<'a> {
    const SIDE: i32 = 16;

    fn new(look: &'a Look<'a>, frame: usize, pitch: f64) -> Self {
        Self {
            look,
            frame,
            pitch,
            blocks: HashMap::new(),
        }
    }

    /// Window around the grid point nearest to `centre`.
    fn window(&mut self, centre: Vec2, half: i32) -> Window {
        let [cx, cy] = centre.map(|v| (v / self.pitch).round() as i32);
        let side = (2 * half + 1) as usize;
        let mut rgb = vec![0.0; side * side * 3];
        let (x0, y0) = (cx - half, cy - half);
        for by in y0.div_euclid(Self::SIDE)..=(cy + half).div_euclid(Self::SIDE) {
            for bx in x0.div_euclid(Self::SIDE)..=(cx + half).div_euclid(Self::SIDE) {
                let (look, frame, pitch) = (self.look, self.frame, self.pitch);
                let (ox, oy) = (bx * Self::SIDE, by * Self::SIDE);
                let block = self.blocks.entry((bx, by)).or_insert_with(|| {
                    let from = [f64::from(ox) * pitch, f64::from(oy) * pitch];
                    look.square(frame, from, pitch, Self::SIDE)
                });
                let (from, to) = (ox.max(x0), (ox + Self::SIDE).min(cx + half + 1));
                let len = (to - from) as usize * 3;
                for y in oy.max(y0)..(oy + Self::SIDE).min(cy + half + 1) {
                    let s = ((y - oy) * Self::SIDE + from - ox) as usize * 3;
                    let d = ((y - y0) as usize * side + (from - x0) as usize) * 3;
                    rgb[d..d + len].copy_from_slice(&block[s..s + len]);
                }
            }
        }
        Window { half, rgb }
    }
}

/// Median difference of the two frames per channel: an exposure step is not a
/// shift.
fn offset<'a>(pairs: impl Iterator<Item = &'a (Window, Window)> + Clone) -> [f32; 3] {
    [0, 1, 2].map(|c| {
        let mut values: Vec<f64> = pairs
            .clone()
            .flat_map(|(a, b)| {
                a.rgb
                    .iter()
                    .zip(&b.rgb)
                    .skip(c)
                    .step_by(3 * 7)
                    .map(|(a, b)| f64::from(a - b))
            })
            .filter(|v| v.is_finite())
            .collect();
        median(&mut values).unwrap_or(0.0) as f32
    })
}

/// Mean difference of the windows around `to_a` in `a` and `to_b` in `b`.
fn difference(a: &Window, b: &Window, to_a: [i32; 2], to_b: [i32; 2]) -> f32 {
    const ROW: usize = (2 * WINDOW + 1) as usize;
    let side = 2 * a.half + 1;
    let start =
        |to: [i32; 2], y: i32| ((a.half + to[1] + y) * side + a.half + to[0] - WINDOW) as usize * 3;
    // One sum per column: the compiler can only add those in parallel.
    let mut sums = [0.0f32; 3 * ROW];
    for y in -WINDOW..=WINDOW {
        let a = &a.rgb[start(to_a, y)..][..3 * ROW];
        let b = &b.rgb[start(to_b, y)..][..3 * ROW];
        for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
            let d = (a - b).abs();
            // `NaN` (no sample) compares false and costs the most.
            *sum += if d < TRUNCATE { d } else { TRUNCATE };
        }
    }
    sums.iter().sum::<f32>() / (3 * ROW * ROW) as f32
}

/// One label per point with the lowest total cost, where the shift of
/// neighbours differs by at most `reach` in x and in y and each such step costs
/// `lam`. `drift(k)` is how much further the middle label of point `k` shifts
/// than that of point `k - 1`, at most `reach`.
fn cheapest_path(
    cost: &[f32],
    side: usize,
    lam: f32,
    reach: i32,
    drift: impl Fn(usize) -> [i32; 2],
) -> Vec<usize> {
    let count = side * side;
    let len = cost.len() / count;
    let mut total = cost[..count].to_vec();
    let mut from: Vec<u16> = vec![0; cost.len()];
    let mut next = vec![0.0f32; count];
    let range = |at: i32| (at - reach).max(0)..=(at + reach).min(side as i32 - 1);
    for k in 1..len {
        let drift = drift(k);
        for label in 0..count {
            // The label with the same shift at the point before.
            let x = (label % side) as i32 + drift[0];
            let y = (label / side) as i32 + drift[1];
            // Staying wins ties, then the order below.
            let inside = |v: i32| (0..side as i32).contains(&v);
            let (mut best, mut arg) = if inside(x) && inside(y) {
                let stay = y as usize * side + x as usize;
                (total[stay], stay)
            } else {
                (f32::INFINITY, label)
            };
            for v in range(y) {
                for u in range(x) {
                    let steps = u.abs_diff(x) + v.abs_diff(y);
                    let (u, v) = (u as usize, v as usize);
                    let c = total[v * side + u] + lam * steps as f32;
                    if c < best {
                        (best, arg) = (c, v * side + u);
                    }
                }
            }
            next[label] = best + cost[k * count + label];
            from[k * count + label] = arg as u16;
        }
        std::mem::swap(&mut total, &mut next);
    }
    // The smallest shift wins ties.
    let far = |l: usize| (l % side).abs_diff(side / 2) + (l / side).abs_diff(side / 2);
    let mut label = (0..count)
        .min_by(|&a, &b| total[a].total_cmp(&total[b]).then(far(a).cmp(&far(b))))
        .unwrap_or(count / 2);
    let mut path = vec![label; len];
    for k in (1..len).rev() {
        label = from[k * count + label].into();
        path[k - 1] = label;
    }
    path
}

/// Minimum of `sum firm (u - wanted)^2 + stiff sum (u' - u)^2`.
fn smooth_curve(wanted: &[Vec2], firm: &[f64], stiff: f64) -> Vec<Vec2> {
    let n = wanted.len();
    let mut out = vec![[0.0; 2]; n];
    // Thomas algorithm; the matrix is the same for x and y.
    let mut ratio = vec![0.0; n];
    for k in 0..n {
        let links = f64::from(u8::from(k > 0) + u8::from(k + 1 < n));
        let left = if k > 0 { stiff * ratio[k - 1] } else { 0.0 };
        let pivot = firm[k] + stiff * links - left;
        ratio[k] = stiff / pivot;
        for c in 0..2 {
            let carry = if k > 0 { stiff * out[k - 1][c] } else { 0.0 };
            out[k][c] = (firm[k] * wanted[k][c] + carry) / pivot;
        }
    }
    for k in (0..n - 1).rev() {
        let next = out[k + 1];
        out[k] = [
            out[k][0] + ratio[k] * next[0],
            out[k][1] + ratio[k] * next[1],
        ];
    }
    out
}

/// Two seams of one frame can ask for different bends close to each other.
/// Weakens both until the bend changes by at most [`MAX_STRAIN`] per pixel.
fn limit_strain(chains: &mut [Chain], n: usize, unit: f64) {
    let index: Vec<(usize, usize)> = chains
        .iter()
        .enumerate()
        .flat_map(|(c, chain)| (0..chain.points.len()).map(move |k| (c, k)))
        .collect();
    // Per frame: seam points with the bend of that frame.
    let mut frames: Vec<Vec<(usize, Vec2, Vec2)>> = vec![Vec::new(); n];
    for (id, &(c, k)) in index.iter().enumerate() {
        let c = &chains[c];
        let (d, o) = (c.shift[k], c.common[k]);
        for (i, half) in [(c.a, 0.5), (c.b, -0.5)] {
            let v = [half * d[0] + o[0], half * d[1] + o[1]];
            frames[i].push((id, c.points[k], v));
        }
    }
    let slack = STEP * 0.5 * unit;
    // Pairs that could tear: closer than their full bends allow.
    let pairs: Vec<_> = frames
        .par_iter()
        .flat_map_iter(|points| {
            let mut out = Vec::new();
            for (k, a) in points.iter().enumerate() {
                let reach = |v: Vec2| v[0].hypot(v[1]);
                for b in &points[..k] {
                    let room = MAX_STRAIN * ((a.1[0] - b.1[0]).hypot(a.1[1] - b.1[1]) + slack);
                    if reach(a.2) + reach(b.2) > room {
                        out.push((a.0, b.0, a.2, b.2, room));
                    }
                }
            }
            out
        })
        .collect();
    let mut keep = vec![1.0f64; index.len()];
    for _ in 0..50 {
        let mut next = keep.clone();
        let mut done = true;
        for &(a, b, u, v, room) in &pairs {
            let (s, t) = (keep[a], keep[b]);
            let gap = (s * u[0] - t * v[0]).hypot(s * u[1] - t * v[1]);
            if gap > room * 1.001 {
                done = false;
                next[a] = next[a].min(s * room / gap);
                next[b] = next[b].min(t * room / gap);
            }
        }
        keep = next;
        if done {
            break;
        }
    }
    for (&(c, k), keep) in index.iter().zip(keep) {
        for v in [&mut chains[c].shift[k], &mut chains[c].common[k]] {
            *v = [v[0] * keep, v[1] * keep];
        }
    }
}

/// Where three frames meet, the three shifts must add up to zero. Finds one
/// position per frame that fits the seams best and leads every seam there.
fn settle_junctions(chains: &mut [Chain]) {
    const TAPER: usize = 10;
    let mut ends: HashMap<u64, Vec<(usize, usize)>> = HashMap::new();
    for (k, chain) in chains.iter().enumerate() {
        for (side, end) in chain.ends.iter().enumerate() {
            if let Some(corner) = end {
                ends.entry(*corner).or_default().push((k, side));
            }
        }
    }
    // Per chain end: change of the shift and common part there.
    let mut settled = vec![[[[0.0f64; 2]; 2]; 2]; chains.len()];
    for ends in ends.values() {
        let mut frames: Vec<usize> = ends
            .iter()
            .flat_map(|&(k, _)| [chains[k].a, chains[k].b])
            .collect();
        frames.sort_unstable();
        frames.dedup();
        let slot = |i: usize| frames.binary_search(&i).expect("frame of this junction");
        let value = |(k, side): (usize, usize)| {
            let c = &chains[k];
            c.shift[if side == 0 { 0 } else { c.shift.len() - 1 }]
        };
        if ends.iter().all(|&e| value(e) == [0.0; 2]) {
            continue;
        }
        for c in [0, 1] {
            let size = frames.len();
            let mut m = nalgebra::DMatrix::<f64>::from_diagonal_element(size, size, 1e-3);
            let mut r = nalgebra::DVector::<f64>::zeros(size);
            for &e in ends {
                let chain = &chains[e.0];
                let w = chain.points.len().min(TAPER) as f64;
                let (a, b, d) = (slot(chain.a), slot(chain.b), value(e)[c]);
                m[(a, a)] += w;
                m[(b, b)] += w;
                m[(a, b)] -= w;
                m[(b, a)] -= w;
                r[a] += w * d;
                r[b] -= w * d;
            }
            let Some(x) = m.cholesky().map(|m| m.solve(&r)) else {
                continue;
            };
            for &(k, side) in ends {
                let (a, b) = (x[slot(chains[k].a)], x[slot(chains[k].b)]);
                let [shift, common] = &mut settled[k][side];
                shift[c] = a - b - value((k, side))[c];
                common[c] = (a + b) * 0.5;
            }
        }
    }
    for (chain, settled) in chains.iter_mut().zip(&settled) {
        let len = chain.points.len();
        let taper = TAPER.min(len - 1) as f64;
        for k in 0..len {
            for (side, change) in settled.iter().enumerate() {
                let steps = if side == 0 { k } else { len - 1 - k } as f64;
                let t = (1.0 - steps / taper).max(0.0);
                let t = t * t * (3.0 - 2.0 * t);
                for (to, change) in [&mut chain.shift[k], &mut chain.common[k]]
                    .into_iter()
                    .zip(change)
                {
                    *to = [to[0] + t * change[0], to[1] + t * change[1]];
                }
            }
        }
    }
}

/// The frames as the quality warp reads them.
pub(crate) struct WarpFrames<'a> {
    pub editor: &'a crate::panorama::EditorState,
    /// Canvas size of a plain full-sphere view, which has no editor transform.
    pub legacy_view: Option<(u32, u32)>,
    pub rot_inv: &'a nalgebra::Matrix3<f64>,
    pub rots: &'a [nalgebra::Matrix3<f64>],
    pub cameras: &'a [crate::types::CameraPose],
    pub dims: &'a [(u32, u32)],
    pub plane_axis: &'a str,
    pub sources: &'a [crate::sample::SampleImage<'a>],
    pub input_decode: crate::color::InputDecodePolicy,
    pub gains: Vec<crate::photometric::clip::SampleGain>,
    pub vignetting: Vec<
        Option<(
            crate::photometric::vignetting::VignettingParams,
            crate::photometric::vignetting::RadiusNorm,
        )>,
    >,
    pub masks: &'a std::collections::BTreeMap<u32, super::MaskImage>,
}

impl WarpFrames<'_> {
    fn project(&self, i: usize, x: f64, y: f64) -> Option<(f64, f64)> {
        let dir = match self.legacy_view {
            Some((w, h)) => {
                super::world_direction_for_output_f64(self.editor.projection, w, h, x, y)
            }
            None => {
                super::world_direction_for_output_with_editor_f64(self.editor, self.rot_inv, x, y)
            }
        };
        let (w, h) = self.dims[i];
        super::project_world_dir_to_pixel(
            &self.rots[i],
            &self.cameras[i],
            w,
            h,
            dir,
            self.plane_axis,
        )
        .filter(|&(x, y)| {
            x >= 0.0 && y >= 0.0 && x <= f64::from(w) - 1.0 && y <= f64::from(h) - 1.0
        })
    }
}

impl WarpFrames<'_> {
    /// Whether a frame goes on at the left edge of the canvas where it leaves
    /// the right one (a full turn).
    pub(crate) fn canvas_wraps(&self, n: usize, width: u32, height: u32) -> bool {
        let last = f64::from(width) - 1.0;
        (0..n).any(|i| {
            (0..16).any(|k| {
                let y = (f64::from(k) + 0.5) / 16.0 * f64::from(height);
                let at = |x: f64| self.project(i, x, y);
                match (at(0.0), at(1.0), at(last)) {
                    (Some(a), Some(b), Some(c)) => {
                        let step = (a.0 - b.0).hypot(a.1 - b.1);
                        (a.0 - c.0).hypot(a.1 - c.1) < 2.0 * step
                    }
                    _ => false,
                }
            })
        })
    }

    /// The frame at source position `(sx, sy)`.
    fn read(&self, i: usize, (sx, sy): (f64, f64)) -> Option<[f32; 3]> {
        if let Some(mask) = self.masks.get(&(i as u32)) {
            if mask.sample_weights(sx, sy).0 > 0.0 {
                return None;
            }
        }
        let (rgb, alpha) = self.sources[i].sample_bilinear_linear_rgba(sx, sy, self.input_decode);
        if !crate::sample::alpha_is_coverage(alpha) {
            return None;
        }
        let corrected = match &self.vignetting[i] {
            Some((params, radius)) => crate::photometric::vignetting::apply_vignetting_correction(
                rgb,
                *params,
                radius.at(sx, sy),
            ),
            None => rgb,
        };
        Some(self.gains[i].apply(rgb, corrected))
    }
}

impl Frames for WarpFrames<'_> {
    fn sample(&self, i: usize, x: f64, y: f64) -> Option<[f32; 3]> {
        self.read(i, self.project(i, x, y)?)
    }

    fn samples(&self, i: usize, x: f64, y: f64, pitch: f64, side: i32) -> Vec<Option<[f32; 3]>> {
        // The projection is nearly linear over so small a square.
        let end = f64::from(side - 1) * pitch;
        let at = |u: f64, v: f64| self.project(i, x + u * end, y + v * end);
        let corners = [at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0)];
        let mix = |c: [(f64, f64); 4], u: f64, v: f64| {
            let line = |a: (f64, f64), b: (f64, f64), t: f64| {
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
            };
            line(line(c[0], c[1], u), line(c[2], c[3], u), v)
        };
        let linear = match corners {
            [Some(a), Some(b), Some(c), Some(d)] => {
                let corners = [a, b, c, d];
                let (m, exact) = (mix(corners, 0.5, 0.5), at(0.5, 0.5));
                exact
                    .is_some_and(|e| (e.0 - m.0).hypot(e.1 - m.1) < 0.25)
                    .then_some(corners)
            }
            _ => None,
        };
        (0..side * side)
            .map(|k| {
                let (u, v) = (f64::from(k % side), f64::from(k / side));
                match linear {
                    Some(corners) => {
                        let n = f64::from(side - 1);
                        self.read(i, mix(corners, u / n, v / n))
                    }
                    None => self.sample(i, x + u * pitch, y + v * pitch),
                }
            })
            .collect()
    }

    fn extent(&self, i: usize, x: f64, y: f64) -> Option<f64> {
        let (a, b) = (self.project(i, x, y)?, self.project(i, x + 4.0, y)?);
        let step = (a.0 - b.0).hypot(a.1 - b.1);
        let (w, h) = self.dims[i];
        (step > 0.0).then(|| 4.0 * f64::from(w.max(h)) / step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 1200;
    const H: u32 = 800;

    /// Repeatable noise without a visible grid, about `size` pixels coarse.
    fn texture(x: f64, y: f64, size: f64, seed: u32) -> f32 {
        let (u, v) = (x / size, y / size);
        let (i, j) = (u.floor(), v.floor());
        let value = |i: f64, j: f64| {
            let mut h = (i as i64 as u32).wrapping_mul(0x9E37_79B1)
                ^ (j as i64 as u32).wrapping_mul(0x85EB_CA77)
                ^ seed.wrapping_mul(0xC2B2_AE3D);
            h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
            h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
            f64::from((h ^ (h >> 15)) & 0xFFFF) / 65535.0
        };
        let (s, t) = (u - i, v - j);
        let (s, t) = (s * s * (3.0 - 2.0 * s), t * t * (3.0 - 2.0 * t));
        let top = value(i, j) * (1.0 - s) + value(i + 1.0, j) * s;
        let low = value(i, j + 1.0) * (1.0 - s) + value(i + 1.0, j + 1.0) * s;
        (top * (1.0 - t) + low * t) as f32
    }

    /// Frames given by a function of `(frame, x, y)`.
    struct Scene<F>(F);

    impl<F: Fn(usize, f64, f64) -> Option<[f32; 3]> + Sync> Frames for Scene<F> {
        fn sample(&self, i: usize, x: f64, y: f64) -> Option<[f32; 3]> {
            (self.0)(i, x, y)
        }
        fn extent(&self, _: usize, _: f64, _: f64) -> Option<f64> {
            Some(UNITS_PER_FRAME)
        }
    }

    fn labels(f: impl Fn(u32, u32) -> u16) -> SeamMap {
        SeamMap::LabelMap {
            width: W,
            height: H,
            labels: (0..W * H).map(|p| f(p % W, p / W)).collect(),
        }
    }

    /// A far background that both frames show in the same place, and a near
    /// post that frame 1 shows `shift` pixels away from where frame 0 has it.
    fn post(i: usize, x: f64, y: f64, shift: Vec2) -> [f32; 3] {
        let (px, py) = if i == 1 {
            (x - shift[0], y - shift[1])
        } else {
            (x, y)
        };
        if (560.0..620.0).contains(&px) {
            let v = 0.02 + 0.10 * texture(px, py, 9.0, 1);
            [v, v * 0.8, v * 0.5]
        } else {
            let v = 0.45 + 0.03 * texture(x, y, 40.0, 2);
            [v, v, v * 1.1]
        }
    }

    fn bend_at(align: &SeamAlign, i: usize, x: u32, y: u32) -> Vec2 {
        align.cell(i, x, y).map_or([0.0; 2], |bend| {
            let (u, v) = bend.source_of(x, y);
            [u - f64::from(x), v - f64::from(y)]
        })
    }

    #[test]
    fn a_near_post_with_known_parallax_meets_at_the_seam() {
        let seam = labels(|_, y| u16::from(y >= 400));
        for shift in [[14.0, 0.0], [-30.0, 6.0], [5.0, -11.0]] {
            let align = SeamAlign::estimate(&seam, 2, &Scene(|i, x, y| Some(post(i, x, y, shift))))
                .expect("the post leaves a step");
            let x = (590.0 + shift[0] / 2.0) as u32;
            let (a, b) = (bend_at(&align, 0, x, 400), bend_at(&align, 1, x, 400));
            for c in 0..2 {
                // The same point of the post, shown by both frames here.
                let error = a[c] - b[c] + shift[c];
                assert!(error.abs() < 1.5, "{shift:?}: {a:?} {b:?}");
                assert!((a[c] + b[c]).abs() < 0.1, "both move by half");
            }
            // The background, which already agreed, away from the post and
            // away from the seam.
            for i in 0..2 {
                assert_eq!(bend_at(&align, i, 100, 400), [0.0; 2]);
                assert_eq!(bend_at(&align, i, 1100, 400), [0.0; 2]);
                assert_eq!(bend_at(&align, i, x, 400 - 170), [0.0; 2]);
                assert_eq!(bend_at(&align, i, x, 400 + 170), [0.0; 2]);
            }
            assert!(max_strain(&align) < 0.4, "{}", max_strain(&align));
        }
    }

    fn max_strain(align: &SeamAlign) -> f64 {
        let mut worst = 0.0f64;
        for i in 0..align.blocks.len() {
            for y in 0..(H / NODE) as usize {
                for x in 0..(W / NODE) as usize {
                    let v = align.node(i, x, y);
                    for w in [align.node(i, x + 1, y), align.node(i, x, y + 1)] {
                        let d = f64::from((w[0] - v[0]).hypot(w[1] - v[1]));
                        worst = worst.max(d / f64::from(NODE));
                    }
                }
            }
        }
        worst
    }

    #[test]
    fn nothing_bends_without_a_step_to_remove() {
        let seam = labels(|x, y| u16::from(y >= 400 + x / 9));
        let none = |frames: &dyn Frames| SeamAlign::estimate(&seam, 2, frames).is_none();
        // The same picture, brighter and with its own noise in one frame.
        assert!(none(&Scene(|i, x, y| {
            let noise = 0.01 * texture(x, y, 1.0, 7 + i as u32);
            let gain = [1.0, 1.2][i];
            Some(post(0, x, y, [0.0; 2]).map(|v| v * gain + noise))
        })));
        // Plain sky with noise.
        assert!(none(&Scene(|i, x, y| {
            let v = 0.6 + 0.02 * texture(x, y, 1.0, i as u32) + (y * 1e-4) as f32;
            Some([v * 0.8, v * 0.9, v])
        })));
        // Something that only one frame shows.
        assert!(none(&Scene(|i, x, y| {
            let there = i == 0 || !(560.0..620.0).contains(&x);
            Some(if there {
                post(0, x, y, [0.0; 2])
            } else {
                [0.45, 0.45, 0.5]
            })
        })));
        // Two textures that have nothing to do with each other.
        assert!(none(&Scene(|i, x, y| {
            Some([0.1 + 0.5 * texture(x, y, 12.0, 20 + i as u32); 3])
        })));
    }

    /// Plain wall and a dark bar of width `w` that frame 1 shows 10 px further
    /// right; frame 0 ends at row `edge`.
    fn bar(w: f64, edge: f64) -> impl Fn(usize, f64, f64) -> Option<[f32; 3]> {
        move |i, x, y| {
            let px = if i == 1 { x - 10.0 } else { x };
            let v = if (600.0..600.0 + w).contains(&px) {
                0.05 + 0.05 * texture(px, y, 9.0, 1)
            } else {
                0.45 + 0.004 * texture(x, y, 3.0, 2)
            };
            (i == 1 || y < edge).then_some([v; 3])
        }
    }

    /// What a frame does not cover beside the seam is no evidence against a
    /// shift, and none for it.
    #[test]
    fn a_frame_edge_beside_the_seam_neither_blocks_nor_allows_a_bend() {
        let seam = labels(|_, y| u16::from(y >= 400));
        let align = SeamAlign::estimate(&seam, 2, &Scene(bar(16.0, 410.0)));
        assert!(bend_at(&align.expect("a step"), 1, 613, 400)[0].abs() > 1.0);
        let unrelated = |i: usize, x: f64, y: f64| {
            let v = 0.1 + 0.5 * texture(x, y, 12.0, 20 + i as u32);
            (i == 1 || y < 410.0).then_some([v; 3])
        };
        assert!(SeamAlign::estimate(&seam, 2, &Scene(unrelated)).is_none());
    }

    #[test]
    fn a_thin_line_meets_at_the_seam() {
        let seam = labels(|_, y| u16::from(y >= 400));
        let align = SeamAlign::estimate(&seam, 2, &Scene(bar(4.0, 800.0))).expect("a step");
        let (a, b) = (bend_at(&align, 0, 607, 400), bend_at(&align, 1, 607, 400));
        assert!((a[0] - b[0] + 10.0).abs() < 2.0, "{a:?} {b:?}");
    }

    /// The ground is off by 16 px. At the end of the seam something moved in
    /// front of a wall, whose top edge both frames show in the same place.
    #[test]
    fn a_straight_edge_past_the_last_match_stays_straight() {
        let seam = labels(|_, y| u16::from(y >= 400));
        let align = SeamAlign::estimate(
            &seam,
            2,
            &Scene(|i, x, y| {
                let ground = 0.05 + 0.5 * texture(x, y - [0.0, 16.0][i], 14.0, 3);
                let moved = 0.3 + 0.3 * texture(x, y, 12.0, 20 + i as u32);
                let wall = if y < 350.0 { 0.1 } else { 0.5 };
                let front = if y < 380.0 { wall } else { moved };
                Some([if x < 1060.0 { ground } else { front }; 3])
            }),
        )
        .expect("the ground is off");
        let (a, b) = (bend_at(&align, 0, 900, 400), bend_at(&align, 1, 900, 400));
        assert!((a[1] - b[1] + 16.0).abs() < 1.5, "{a:?} {b:?}");
        for x in (1130..1200).step_by(10) {
            let d = bend_at(&align, 0, x, 350);
            assert!(d[1].abs() < 1.0, "{x}: {d:?}");
        }
    }

    #[test]
    fn three_frames_agree_where_they_meet() {
        let seam = labels(|x, y| if y < 400 { 0 } else { 1 + u16::from(x >= 600) });
        let offset = [[0.0, 0.0], [9.0, 4.0], [-7.0, 6.0]];
        let align = SeamAlign::estimate(
            &seam,
            3,
            &Scene(|i, x, y| {
                let o: Vec2 = offset[i];
                Some([0.05 + 0.5 * texture(x - o[0], y - o[1], 14.0, 3); 3])
            }),
        )
        .expect("every frame is off");
        // The point of the scene that each frame shows at the junction.
        let shown = [0, 1, 2].map(|i| {
            let d = bend_at(&align, i, 600, 400);
            [d[0] - offset[i][0], d[1] - offset[i][1]]
        });
        for i in 1..3 {
            for c in 0..2 {
                assert!((shown[i][c] - shown[0][c]).abs() < 1.0, "{shown:?}");
            }
        }
        assert!(max_strain(&align) < 0.4, "{}", max_strain(&align));
    }

    /// A bend never asks a frame for something outside of it, and fades to
    /// nothing at the canvas edge, whose two sides can be the same place.
    #[test]
    fn bends_stay_inside_the_frame_and_the_canvas() {
        let seam = labels(|_, y| u16::from(y >= 400));
        let covered = |i: usize, x: f64, y: f64| {
            let edge = 640.0 + 0.2 * y;
            i == 1 || x < edge && y < 440.0
        };
        let align = SeamAlign::estimate(
            &seam,
            2,
            &Scene(|i, x, y| {
                let x0 = if i == 1 { x - 20.0 } else { x };
                let v = 0.05 + 0.5 * texture(x0, y, 14.0, 3);
                covered(i, x, y).then_some([v; 3])
            }),
        )
        .expect("the frames are 20 px apart");
        let mut bent = 0;
        for y in 0..H {
            for x in 0..W {
                for i in 0..2 {
                    let d = bend_at(&align, i, x, y);
                    if d != [0.0; 2] && covered(i, f64::from(x), f64::from(y)) {
                        let (u, v) = (f64::from(x) + d[0], f64::from(y) + d[1]);
                        assert!(covered(i, u, v), "{i} ({x}, {y}) {d:?}");
                        assert!(u >= 0.0 && u <= f64::from(W - 1));
                        bent += 1;
                    }
                }
            }
        }
        assert!(bent > 10_000);
        assert_eq!(bend_at(&align, 1, 0, 400), [0.0; 2]);
        assert_eq!(bend_at(&align, 1, W - 1, 400), [0.0; 2]);
    }

    #[test]
    fn neighbouring_seams_that_disagree_cannot_tear_a_frame() {
        let line = |y: f64, a: usize, b: usize, d: Vec2| Chain {
            a,
            b,
            ends: [None; 2],
            points: (0..20).map(|k| [f64::from(k) * 16.0, y]).collect(),
            shift: vec![d; 20],
            common: vec![[0.0; 2]; 20],
        };
        // Frame 1 is a strip 40 px high, pulled left above and right below.
        let mut chains = vec![
            line(100.0, 0, 1, [40.0, 0.0]),
            line(140.0, 1, 2, [40.0, 0.0]),
        ];
        limit_strain(&mut chains, 3, 1.0);
        let above = -0.5 * chains[0].shift[10][0];
        let below = 0.5 * chains[1].shift[10][0];
        assert!((below - above) <= MAX_STRAIN * (40.0 + STEP) + 0.1);
        assert!(below > 1.0);
    }

    #[test]
    fn seams_are_followed_from_junction_to_junction() {
        // Frame 2 sits in a corner of the border between 0 and 1; 3 is an
        // island in 1; the last column belongs to no frame.
        let (w, h) = (12usize, 9usize);
        let mut map = vec![0u16; w * h];
        for y in 0..h {
            for x in 0..w {
                map[y * w + x] = match (x, y) {
                    (11, _) => u16::MAX,
                    (8..=9, 6..=7) => 3,
                    (4.., 5..) => 1,
                    (_, 5..) => 0,
                    (6.., _) => 2,
                    _ => 0,
                };
            }
        }
        let mut found: Vec<_> = crack_chains(&map, w, h, 4)
            .into_iter()
            .map(|c| (c.pair, c.corners.len() - 1, c.ends.map(|e| e.is_some())))
            .collect();
        found.sort_unstable();
        assert_eq!(
            found,
            [
                // Bottom edge to the corner, then along to frame 2.
                ((0, 1), 4 + 2, [true, true]),
                ((0, 2), 5, [true, true]),
                ((1, 2), 5, [true, true]),
                ((1, 3), 8, [false, false]),
            ]
        );
    }

    #[test]
    fn the_path_is_the_cheapest_one() {
        // `drift` moves the middle label of each point; steps count in shifts.
        for (reach, drift) in [(1, [[0; 2]; 4]), (2, [[0, 0], [2, 0], [-1, 1], [0, -2]])] {
            let (side, len, lam) = (3usize, 4usize, 0.07f32);
            let cost: Vec<f32> = (0..side * side * len)
                .map(|k| texture(k as f64, 0.0, 0.7, 5))
                .collect();
            let price = |path: &[usize]| -> f32 {
                let step = |k: usize| {
                    let at = |l: usize| [(l % side) as i32, (l / side) as i32];
                    let (a, b) = (at(path[k - 1]), at(path[k]));
                    let [dx, dy] = [0, 1].map(|c| (b[c] + drift[k][c] - a[c]).abs());
                    if dx.max(dy) > reach {
                        f32::INFINITY
                    } else {
                        lam * (dx + dy) as f32
                    }
                };
                path.iter()
                    .enumerate()
                    .map(|(k, &l)| cost[k * side * side + l])
                    .sum::<f32>()
                    + (1..len).map(step).sum::<f32>()
            };
            let best = (0..(side * side).pow(len as u32))
                .map(|code| {
                    let path: Vec<usize> = (0..len as u32)
                        .map(|k| code / (side * side).pow(k) % (side * side))
                        .collect();
                    price(&path)
                })
                .fold(f32::INFINITY, f32::min);
            let path = cheapest_path(&cost, side, lam, reach, |k| drift[k]);
            assert!((price(&path) - best).abs() < 1e-5);
        }
    }
}
