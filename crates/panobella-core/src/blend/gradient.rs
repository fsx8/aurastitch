//! Gradient-domain seam corrector (opt-in).
//!
//! Instead of blending overlaps, this mode keeps hard seam ownership and
//! solves a smooth per-image color-correction field that cancels the color
//! discontinuities across the seams, from the composited output plus the
//! seam owner map.
//!
//! # Model
//!
//! With hard seam ownership every output pixel shows its owner image's
//! color; the visible seams are the color discontinuities between adjacent
//! owners. We solve one correction field `C_i(x, y)` per source image
//! (label) and channel, and apply `corrected = composite + C_owner`:
//!
//! - **Interface constraints** (the actual seam condition): for every
//!   4-neighbor pixel edge `(p, q)` whose owners `a != b` differ,
//!   `C_a(p) - C_b(q) = composite(q) - composite(p)`, i.e. the corrected
//!   difference across the seam is driven to zero.
//! - **Membrane smoothness**: inside each label's region the field is a
//!   membrane (first-order smoothness, weight `smoothness_weight`), so
//!   corrections vary slowly instead of forming bands.
//! - **Gauge anchor**: the field of the *reference* label — the image
//!   owning the largest covered area (ties broken by the smaller label id,
//!   deterministic) — is eliminated and fixed at exactly zero, anchoring
//!   global exposure to the dominant image. (Alternative anchoring such as
//!   a zero-mean constraint would let the whole panorama float; the
//!   dominant-image anchor is the exposure-stable choice.)
//!
//! Junction equivalence: where three (or more) regions meet, a cell hosts
//! all of their fields and receives interface rows from every pairwise
//! seam; the least-squares solution has a single value per (label, cell),
//! so the corrections are automatically consistent at the junction.
//!
//! Islands and uncovered pixels: uncovered pixels (`owner == NONE`)
//! contribute no constraints and receive no correction. A label present in
//! disconnected patches (islands) still shares one field per label; the
//! field is label-indexed, not connected-component-indexed.
//!
//! # Locality
//!
//! A localized seam artifact must not leak into a region's far interior. A
//! global membrane does leak: the coarse pyramid levels average a localized
//! boundary bump into a small global offset that the membrane then extends
//! constantly into the region (~half the artifact in the unit test).
//!
//! Corrections are therefore confined by a per-node locality weight. Let `d` be
//! the BFS graph distance (4-neighbor steps over present cells of the same
//! label, per solved level) from the nearest interface-constraint cell. With
//! `radius` = `locality_fraction` × the level's SHORT side in coarse cells (the
//! same fraction at every pyramid level, so the physical decay distance is
//! canvas-sized and level-independent; the short side is the seam-spacing scale
//! of typical panoramas — a long-side-relative radius was evaluated and
//! exceeded the 521 px height of the 2149 px wide real-boat render, i.e.
//! stopped being local), the weight ramps linearly `w(d) = max(0, 1 − d /
//! radius)`:
//!
//! - Interface constraint rows keep full weight at every distance (they
//!   define the jumps and always sit at `d = 0`, `w = 1`).
//! - Membrane smoothness edges are scaled by `w(center) · w(neighbor)` —
//!   the symmetric edge weight of a weighted-least-squares membrane, so
//!   Gauss-Seidel converges to the minima of the corresponding energy: a
//!   resistor-network potential injected at the seams and grounded where
//!   `w` reaches 0.
//! - Nodes with `w = 0` keep `C` exactly 0: far interiors of every region
//!   keep their measured color (this also restores an exact gauge-anchored
//!   dominance region for non-reference labels). Cells with no constraint
//!   in reach (unreachable in the BFS) are treated as `w = 0`.
//!
//! `locality_fraction <= 0` disables the decay (every weight 1 — the
//! legacy global membrane, bit-identical to the pre-locality solver).
//!
//! # Solver
//!
//! Multigrid-like coarse-to-fine on a factor-2 pyramid:
//!
//! 1. Choose solved levels: the finest solved level is the smallest shift
//!    whose grid fits `solve_max_long_side` (2048) on the long side; the
//!    coarsest is the smallest shift fitting `coarsest_long_side` (256).
//! 2. Interface constraints are measured at **full resolution** (exact
//!    composite differences across each seam pixel edge) and accumulated
//!    into coarse cell pairs at every solved level; the row weight is the
//!    accumulated edge count, so more evidence is a stronger constraint.
//! 3. Each level is solved with a fixed number of Gauss-Seidel sweeps
//!    (`coarse_sweeps` at the coarsest level, `refine_sweeps` per finer
//!    level) in a fixed row-major cell order with labels visited in
//!    ascending id order — fully deterministic, single-threaded.
//! 4. The coarser solution prolongates into the next finer level
//!    (nearest-cell copy) as its initial state.
//!
//! # Application
//!
//! `corrected(p) = composite(p) + C_owner(p)` where `C_owner` is sampled
//! bilinearly from the finest solved level grid (cell-center aligned).
//! Stencil cells where the owner label is absent drop out with renormalized
//! weights, so corrections stay exact at cell centers and remain defined at
//! region borders; a fully absent stencil samples zero.
//!
//! **Gamut headroom scaling** (dark-region clipping mitigation
//! follow-up): the correction is applied as
//! `corrected(p) = composite(p) + s(p) · C_owner(p)` where
//! `s(p) = min(1, min over channels k of headroom_k(p))` and `headroom_k` is
//! the largest scale in *that pixel's correction direction* that keeps
//! channel k inside `[0, 1]` linear with a small reserved absolute floor
//! `gamut_floor` (default 0.004 linear, ≈13 sRGB u8 levels — the u8 encode
//! collapses everything below ~0.0032 linear to byte 0):
//! `(v_k − floor) / −c_k` for a negative `c_k`,
//! `(1 − floor − v_k) / c_k` for a positive `c_k` (no constraint when
//! `c_k = 0`). The scale engages ONLY where the unscaled correction would
//! leave the gamut — the constraint-driven field can exceed a dark pixel's
//! headroom when a seam mismatch must be canceled over near-zero content
//! (measured ~5.7k clipped pixels on the real-boat canvas) — so every
//! in-gamut application is bit-identical to the unscaled addition (s = 1;
//! flat-sky / exposure-step cancellation is exact) and only provably
//! out-of-gamut corrections are attenuated, down to the floor rather than
//! onto the encode's black-collapse point.
//!
//! Why an absolute floor instead of scaling to the exact gamut boundary: with
//! headroom `(v_k)/−c_k` a clipped channel lands at exactly 0 — byte-identical
//! to the encoder's clamp, so the visible black dropout would not improve at
//! all (measured: identical dark-pixel counts, the
//! correction magnitude and the clamp agree at 0). Reserving the floor turns
//! the crushed pixel into a dim-but-present one. And why not a RELATIVE
//! keep-fraction instead: a fraction of the pixel's value attenuates strong
//! but perfectly in-gamut corrections on bright pixels too (a 0.7 → 0.1
//! anchor halves to 0.35), meaningfully weakening legitimate cancellation;
//! the absolute floor leaves every correction untouched until the encode's
//! black-collapse region is actually at risk. Scaling the whole 3-channel
//! vector (instead of clipping per channel) preserves the correction's
//! chromatic direction — no hue shift — and keeps the application
//! deterministic (pure f32 arithmetic in fixed channel order). A
//! perceptual-domain solve was rejected: the interface constraints are
//! measured and solved in linear RGB, and re-solving in an encoded domain
//! moves the clip problem rather than removing it (a correction larger than
//! the local value clips in any additive domain), while breaking the exact
//! flat-sky cancellation the mode is verified against.
//!
//! This prototype is deliberately in-memory and CPU-only (the render path
//! stages the composite, solves once, and applies before encode). Tiled /
//! out-of-core streaming, a finer contour/BSP-based solve, GPU execution,
//! and preview-tier support are the follow-up epic
//! (`epics/GRADIENT_SEAM.md`).

use crate::Error;
use std::collections::{BTreeMap, HashMap};

/// Owner label used for pixels without source coverage.
pub const NONE: u16 = u16::MAX;

/// Tuning constants for [`GradientSeamCorrection::solve`]. All fields have
/// documented defaults; the prototype intentionally exposes no project/CLI
/// knobs yet (the mode itself is opt-in).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientSeamParams {
    /// Long-side grid size targeted by the coarsest solved pyramid level.
    pub coarsest_long_side: u32,
    /// Long-side grid size cap for the finest solved pyramid level. The
    /// correction field is solved at grids up to this size and bilinearly
    /// sampled at full resolution; larger canvases solve at effectively
    /// lower resolution (cell size = `long_side / grid`). 2048 measured
    /// 3.2 s solve + 0.7 s apply on the biggest real-photo canvas
    /// (10881x2639, six labels) vs 1.4 s at 1024 — cheap enough for a
    /// final-quality opt-in render, so the cap was raised from 1024.
    pub solve_max_long_side: u32,
    /// Gauss-Seidel sweeps at the coarsest level.
    pub coarse_sweeps: u32,
    /// Gauss-Seidel sweeps per refinement level.
    pub refine_sweeps: u32,
    /// Membrane smoothness weight (per adjacent same-label cell pair).
    pub smoothness_weight: f64,
    /// Scale applied to interface-constraint weights (a cell pair's edge
    /// count × this). Interface rows must dominate the membrane locally or
    /// the solve smears localized seam mismatches into the regions; 16
    /// keeps a single-cell constraint ~84% intact against two λ=1
    /// smoothness neighbors while still averaging along-seam noise.
    pub interface_weight_scale: f64,
    /// Locality decay distance as a fraction of the solved grid's SHORT
    /// side in coarse cells: the membrane smoothness weight ramps linearly
    /// from 1 at interface-constraint cells to 0 at
    /// `fraction × short side` graph-distance steps away (see the module
    /// docs). Nodes that reach 0 keep their correction
    /// exactly 0. `<= 0` disables the decay (legacy global membrane).
    /// 0.25 (a quarter of the solved short side, i.e. of the typical
    /// seam-to-seam span) fixed the reported localized-bump spread in the
    /// unit tests and kept corrections seam-hugging on the real-boat
    /// evaluation; a long-side-relative radius was evaluated and rejected
    /// (it exceeded the 521 px canvas height on the 2149 px wide
    /// real-boat render and stopped being local).
    pub locality_fraction: f64,
    /// Reserved absolute linear-RGB floor for the correction application
    /// (see the module docs' `# Application` section): where the unscaled
    /// correction would push a channel out of `[0, 1]`, the whole correction
    /// vector is scaled so the corrected value stays in gamut but not below
    /// `gamut_floor` (nor above `1 - gamut_floor`) instead of being crushed
    /// onto the gamut boundary. 0.004 linear is just above the u8 sRGB
    /// encode's black-collapse point (everything below ~0.0032 linear
    /// encodes to byte 0, so scaling to the exact boundary is byte-identical
    /// to the encoder clamp and fixes nothing visible). In-gamut corrections
    /// are unaffected for any value; `0.0` reproduces the
    /// scale-to-the-exact-boundary behavior.
    pub gamut_floor: f64,
}

impl Default for GradientSeamParams {
    fn default() -> Self {
        Self {
            coarsest_long_side: 256,
            solve_max_long_side: 2048,
            coarse_sweeps: 200,
            refine_sweeps: 40,
            smoothness_weight: 1.0,
            interface_weight_scale: 16.0,
            locality_fraction: 0.25,
            gamut_floor: 0.004,
        }
    }
}

/// One interface constraint row for cell `(label, cell)` of a solved level:
/// `field[label][cell] <- field[other_label][other_cell] + d`, weight `w`.
#[derive(Debug, Clone, Copy)]
struct ConstraintRow {
    other_cell: u32,
    other_label: u16,
    /// Accumulated channel deltas for this cell pair (see module docs for
    /// the sign convention).
    d: [f64; 3],
    w: f64,
}

/// One solved pyramid level: per-label field grids plus the constraint rows,
/// presence masks, and locality weights the sweeps relax against.
#[derive(Debug, Clone)]
struct SolveLevel {
    shift: u32,
    gw: u32,
    gh: u32,
    sweeps: u32,
    /// Label -> presence mask (`gw * gh`). The reference label is absent by
    /// construction (its field is the fixed zero gauge).
    present: HashMap<u16, Vec<bool>>,
    /// Label -> locality weight per cell (`gw * gh`, 1.0 when the decay is
    /// disabled); see the module docs' locality section.
    weights: HashMap<u16, Vec<f64>>,
    fields: HashMap<u16, Vec<[f64; 3]>>,
    /// (label, cell) -> interface rows (deterministic order).
    rows: HashMap<(u16, u32), Vec<ConstraintRow>>,
}

/// Solved correction field: sample per pixel with
/// [`GradientSeamCorrection::sample`] or apply wholesale with
/// [`GradientSeamCorrection::apply`].
#[derive(Debug, Clone)]
pub struct GradientSeamCorrection {
    w: u32,
    h: u32,
    ref_label: u16,
    /// Reserved absolute gamut floor carried from the solve params
    /// (`gamut_floor`); the application-time policy must match the
    /// documented solve, so it travels with the solved field.
    gamut_floor: f32,
    /// Solved pyramid levels ordered coarsest-first; the last entry is the
    /// application (finest solved) grid.
    levels: Vec<SolveLevel>,
}

/// Accumulator for one (label_a, label_b, cell_a, cell_b) interface pair.
#[derive(Debug, Default, Clone, Copy)]
struct EdgeAcc {
    d: [f64; 3],
    n: u64,
}

fn level_dims(w: u32, h: u32, shift: u32) -> (u32, u32) {
    (w.div_ceil(1 << shift).max(1), h.div_ceil(1 << shift).max(1))
}

fn shift_for_long_side(long: u32, cap: u32) -> u32 {
    let long = long.max(1);
    let cap = cap.max(1);
    if long <= cap {
        return 0;
    }
    // Smallest shift with ceil(long / 2^shift) <= cap.
    long.div_ceil(cap).next_power_of_two().trailing_zeros()
}

impl GradientSeamCorrection {
    /// Solve the correction field for a composited canvas.
    ///
    /// `composite_rgb` is full-canvas linear RGB (`w * h * 3`); `owner` is
    /// the per-pixel owner label (`w * h`, `NONE` where uncovered). The
    /// reference gauge label is the owner with the largest covered pixel
    /// count (ties: smaller label id); its field is fixed at zero.
    pub fn solve(
        w: u32,
        h: u32,
        composite_rgb: &[f32],
        owner: &[u16],
        params: &GradientSeamParams,
    ) -> Result<Self, Error> {
        if w == 0 || h == 0 {
            return Err(Error::InvalidControlPoints {
                message: "gradient seam solve: canvas is empty".to_string(),
            });
        }
        let np = w as usize * h as usize;
        if composite_rgb.len() != np * 3 || owner.len() != np {
            return Err(Error::InvalidControlPoints {
                message: format!(
                    "gradient seam solve: buffer size mismatch (rgb {}, owner {}, canvas {np})",
                    composite_rgb.len(),
                    owner.len()
                ),
            });
        }
        let long = w.max(h);

        // Covered-area histogram for the gauge anchor (BTreeMap: ascending
        // label ids make the tie-break deterministic).
        let mut area: BTreeMap<u16, u64> = BTreeMap::new();
        for &a in owner {
            if a != NONE {
                *area.entry(a).or_insert(0) += 1;
            }
        }
        let ref_label = area
            .iter()
            .max_by_key(|(label, count)| (**count, std::cmp::Reverse(**label)))
            .map(|(label, _)| *label)
            .unwrap_or(NONE);

        // Solved shifts, finest-first. The pyramid always extends deep
        // enough for Gauss-Seidel to kill the low-frequency error modes:
        // plain GS stagnates on coarse modes unless the hierarchy reaches a
        // ~8-cell grid, so the coarsest target is capped at long/8 for
        // small canvases (large canvases use the configured 256 target).
        let finest = shift_for_long_side(long, params.solve_max_long_side);
        let coarse_cap = params.coarsest_long_side.min(long / 8).max(4);
        let coarsest = shift_for_long_side(long, coarse_cap).max(finest);
        let mut levels = Vec::new();
        for shift in (finest..=coarsest).rev() {
            let sweeps = if shift == coarsest {
                params.coarse_sweeps
            } else {
                params.refine_sweeps
            };
            levels.push(SolveLevel {
                shift,
                sweeps,
                ..SolveLevel::empty(w, h, shift)
            });
        }

        // Presence masks per level (monotone: a label present in a fine cell
        // is present in all its coarser ancestors).
        for (pixel_idx, a) in owner.iter().enumerate() {
            if *a == NONE || *a == ref_label {
                continue;
            }
            let a = *a;
            let x = (pixel_idx % w as usize) as u32;
            let y = (pixel_idx / w as usize) as u32;
            for level in &mut levels {
                let cell = (y >> level.shift) * level.gw + (x >> level.shift);
                let mask = level
                    .present
                    .entry(a)
                    .or_insert_with(|| vec![false; (level.gw * level.gh) as usize]);
                mask[cell as usize] = true;
            }
        }

        // Interface constraints: one full-resolution pass over 4-neighbor
        // edges (right and down), accumulating the measured composite delta
        // into every solved level's coarse cell pair. BTreeMap keeps the
        // row-emission order deterministic.
        let mut accum: Vec<BTreeMap<(u16, u16, u32, u32), EdgeAcc>> =
            levels.iter().map(|_| BTreeMap::new()).collect();
        for y in 0..h {
            for x in 0..w {
                let p = y as usize * w as usize + x as usize;
                let a = owner[p];
                if a == NONE {
                    continue;
                }
                // (dx, dy) neighbors: right, down.
                for (dx, dy) in [(1u32, 0u32), (0, 1)] {
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx >= w || ny >= h {
                        continue;
                    }
                    let q = ny as usize * w as usize + nx as usize;
                    let b = owner[q];
                    if b == NONE || b == a {
                        continue;
                    }
                    let ci = (p * 3, q * 3);
                    let d = [
                        (composite_rgb[ci.1] - composite_rgb[ci.0]) as f64,
                        (composite_rgb[ci.1 + 1] - composite_rgb[ci.0 + 1]) as f64,
                        (composite_rgb[ci.1 + 2] - composite_rgb[ci.0 + 2]) as f64,
                    ];
                    for (li, level) in levels.iter().enumerate() {
                        let ax = x >> level.shift;
                        let ay = y >> level.shift;
                        let bx = nx >> level.shift;
                        let by = ny >> level.shift;
                        let ca = ay * level.gw + ax;
                        let cb = by * level.gw + bx;
                        let acc = accum[li].entry((a, b, ca, cb)).or_default();
                        acc.d[0] += d[0];
                        acc.d[1] += d[1];
                        acc.d[2] += d[2];
                        acc.n += 1;
                    }
                }
            }
        }

        // Emit constraint rows in both orientations (deterministic
        // BTreeMap order), skipping the zero-gauge reference. The row's
        // delta is the accumulated MEAN over the cell pair's edges; its
        // weight is the count scaled by `interface_weight_scale`.
        let iw = params.interface_weight_scale.max(0.0);
        for (li, level) in levels.iter_mut().enumerate() {
            for (&(a, b, ca, cb), acc) in &accum[li] {
                let n = acc.n as f64 * iw;
                let d = [
                    acc.d[0] / acc.n as f64,
                    acc.d[1] / acc.n as f64,
                    acc.d[2] / acc.n as f64,
                ];
                if a != ref_label && a != NONE {
                    level.rows.entry((a, ca)).or_default().push(ConstraintRow {
                        other_cell: cb,
                        other_label: b,
                        d,
                        w: n,
                    });
                }
                if b != ref_label && b != NONE {
                    level.rows.entry((b, cb)).or_default().push(ConstraintRow {
                        other_cell: ca,
                        other_label: a,
                        d: [-d[0], -d[1], -d[2]],
                        w: n,
                    });
                }
            }
            // Fields zero-initialized; the coarsest solve starts from zero,
            // finer levels prolongate below.
            for (&a, mask) in &level.present {
                let n = mask.len();
                level.fields.insert(a, vec![[0.0f64; 3]; n]);
            }
            // Locality ramp: radius in this level's coarse cells; the same
            // short-side fraction at every level ⇒ the same physical distance
            // (each level's grid covers the whole canvas). The SHORT side is
            // the seam-spacing scale of typical panoramas (single-row panos
            // are wide and short): a long-side-relative radius exceeded the
            // canvas height on the real-boat evaluation canvas (25% of 2149
            // = 538 px on a 521 px tall canvas) and stopped being local at
            // all, so the decay is anchored to the short side.
            let radius = if params.locality_fraction > 0.0 {
                (params.locality_fraction * level.gw.min(level.gh) as f64)
                    .ceil()
                    .max(1.0) as u32
            } else {
                0
            };
            level.weights = locality_weights(level, radius);
        }

        // Coarse-to-fine V-cycle: the vector is ordered coarsest-first; each
        // level is solved right after it receives the prolongated coarse
        // solution (interleaving matters — a separate prolongation pass
        // would copy pre-solve zeros into every finer level).
        let smooth = params.smoothness_weight.max(0.0);
        for li in 0..levels.len() {
            if li > 0 {
                let (coarser, finer) = levels.split_at_mut(li);
                prolongate(&coarser[li - 1], &mut finer[0]);
            }
            gauss_seidel(&mut levels[li], ref_label, smooth);
        }

        Ok(Self {
            w,
            h,
            ref_label,
            gamut_floor: params.gamut_floor.clamp(0.0, 0.5) as f32,
            levels,
        })
    }

    /// Long-side shift of the application (finest solved) grid.
    pub fn floor_shift(&self) -> u32 {
        self.levels.last().map(|l| l.shift).unwrap_or(0)
    }

    /// Reference (gauge) label: its correction is exactly zero everywhere.
    pub fn reference_label(&self) -> u16 {
        self.ref_label
    }

    /// Correction for one pixel (bilinear from the finest solved grid,
    /// absent-label stencil cells renormalized; zero for the reference,
    /// uncovered, or absent labels).
    pub fn sample(&self, x: u32, y: u32, owner_label: u16) -> [f32; 3] {
        let Some(level) = self.levels.last() else {
            return [0.0; 3];
        };
        if owner_label == NONE || owner_label == self.ref_label {
            return [0.0; 3];
        }
        let Some(mask) = level.present.get(&owner_label) else {
            return [0.0; 3];
        };
        let Some(field) = level.fields.get(&owner_label) else {
            return [0.0; 3];
        };
        let shift = f64::from(1u32 << level.shift);
        // Cell-center aligned position in cell coordinates.
        let gx = ((f64::from(x) + 0.5) / shift - 0.5).clamp(0.0, f64::from(level.gw - 1));
        let gy = ((f64::from(y) + 0.5) / shift - 0.5).clamp(0.0, f64::from(level.gh - 1));
        let x0 = gx.floor() as u32;
        let y0 = gy.floor() as u32;
        let x1 = (x0 + 1).min(level.gw - 1);
        let y1 = (y0 + 1).min(level.gh - 1);
        let fx = gx - f64::from(x0);
        let fy = gy - f64::from(y0);

        let mut acc = [0.0f64; 3];
        let mut wsum = 0.0f64;
        for (cx, cy, wt) in [
            (x0, y0, (1.0 - fx) * (1.0 - fy)),
            (x1, y0, fx * (1.0 - fy)),
            (x0, y1, (1.0 - fx) * fy),
            (x1, y1, fx * fy),
        ] {
            let cell = (cy * level.gw + cx) as usize;
            if !mask.get(cell).copied().unwrap_or(false) {
                continue;
            }
            let v = &field[cell];
            acc[0] += wt * v[0];
            acc[1] += wt * v[1];
            acc[2] += wt * v[2];
            wsum += wt;
        }
        if wsum <= 0.0 {
            return [0.0; 3];
        }
        [
            (acc[0] / wsum) as f32,
            (acc[1] / wsum) as f32,
            (acc[2] / wsum) as f32,
        ]
    }

    /// Apply the correction to a composited canvas in place.
    ///
    /// Per pixel the sampled correction vector is scaled by the gamut
    /// headroom factor documented in the module docs (`# Application`) so
    /// the corrected value stays in gamut without crossing the reserved
    /// absolute floor; where the unscaled correction is in-gamut with
    /// margin the scale is exactly 1 and the application is bit-identical
    /// to the plain addition.
    pub fn apply(&self, composite_rgb: &mut [f32], owner: &[u16]) {
        let np = self.w as usize * self.h as usize;
        if composite_rgb.len() < np * 3 || owner.len() < np {
            return;
        }
        for (p, o) in owner.iter().take(np).enumerate() {
            let x = (p % self.w as usize) as u32;
            let y = (p / self.w as usize) as u32;
            let c = self.sample(x, y, *o);
            let i = p * 3;
            let s = gamut_headroom_scale(
                [composite_rgb[i], composite_rgb[i + 1], composite_rgb[i + 2]],
                c,
                self.gamut_floor,
            );
            composite_rgb[i] += s * c[0];
            composite_rgb[i + 1] += s * c[1];
            composite_rgb[i + 2] += s * c[2];
        }
    }
}

/// Gamut headroom scale for one pixel's correction application: the largest
/// `s ∈ [0, 1]` with `v + s·c` staying in `[floor, 1 − floor]` on every
/// channel (see the module docs' `# Application` section for the rule, the
/// reason the whole vector is scaled rather than clipped per channel, and
/// why the absolute floor is what actually removes the visible black
/// dropout). `s = 1` unless the unscaled correction would cross the
/// reserved region, so in-gamut applications are bit-identical to the plain
/// addition. Deterministic: f32 arithmetic in fixed channel order.
fn gamut_headroom_scale(v: [f32; 3], c: [f32; 3], floor: f32) -> f32 {
    let mut s = 1.0f32;
    for k in 0..3 {
        // Headroom in the channel's own correction direction, down to the
        // reserved absolute floor instead of the gamut boundary; a zero
        // correction imposes no constraint on the scale.
        let headroom = if c[k] < 0.0 {
            (v[k] - floor) / -c[k]
        } else if c[k] > 0.0 {
            (1.0 - floor - v[k]) / c[k]
        } else {
            continue;
        };
        if headroom < s {
            s = headroom;
        }
    }
    // v outside [0, 1] (degenerate input) yields a negative headroom; clamp
    // so the application never amplifies an out-of-gamut state.
    s.clamp(0.0, 1.0)
}

impl SolveLevel {
    fn empty(_w: u32, _h: u32, shift: u32) -> Self {
        let (gw, gh) = level_dims(_w, _h, shift);
        Self {
            shift,
            gw,
            gh,
            sweeps: 0,
            present: HashMap::new(),
            weights: HashMap::new(),
            fields: HashMap::new(),
            rows: HashMap::new(),
        }
    }

    #[inline]
    fn field_or_zero(&self, label: u16, cell: usize) -> [f64; 3] {
        match self.fields.get(&label) {
            Some(f) => f.get(cell).copied().unwrap_or([0.0; 3]),
            None => [0.0; 3],
        }
    }
}

/// Nearest-cell prolongation of a coarser solved level into the next finer
/// one (as its initial state; the finer sweeps take it from there).
fn prolongate(coarse: &SolveLevel, fine: &mut SolveLevel) {
    debug_assert!(coarse.shift >= fine.shift);
    let ds = 1u32 << (coarse.shift - fine.shift);
    for (&a, fine_field) in fine.fields.iter_mut() {
        let Some(coarse_field) = coarse.fields.get(&a) else {
            continue;
        };
        for cy in 0..fine.gh {
            for cx in 0..fine.gw {
                let cc = ((cy / ds).min(coarse.gh - 1) * coarse.gw + (cx / ds).min(coarse.gw - 1))
                    as usize;
                fine_field[(cy * fine.gw + cx) as usize] = coarse_field[cc];
            }
        }
    }
}

/// Per-label locality weights for one level: the linear decay ramp
/// `w(d) = max(0, 1 − d / radius)` over the BFS graph distance `d` (4-neighbor
/// steps through present cells of the label) from the nearest
/// interface-constraint cell. Same fraction at every pyramid level ⇒ the same
/// physical decay distance (each level's grid covers the whole canvas). Cells
/// without a constraint in reach get weight 0. `radius == 0` means the decay
/// is disabled and every cell gets 1.0 (legacy global membrane).
fn locality_weights(level: &SolveLevel, radius: u32) -> HashMap<u16, Vec<f64>> {
    let n = (level.gw * level.gh) as usize;
    if radius == 0 {
        return level
            .present
            .keys()
            .map(|&a| (a, vec![1.0f64; n]))
            .collect();
    }
    let mut out = HashMap::new();
    for (&a, mask) in &level.present {
        let mut dist = vec![u32::MAX; n];
        let mut queue = std::collections::VecDeque::new();
        // Seeds: the label's interface-constraint cells, ascending cell order
        // (distances are BFS-unique, so the seed order only pins iteration
        // determinism, not the values).
        let mut seeds: Vec<u32> = level
            .rows
            .keys()
            .filter(|(l, _)| *l == a)
            .map(|(_, c)| *c)
            .collect();
        seeds.sort_unstable();
        for c in seeds {
            let i = c as usize;
            if i < n && mask[i] && dist[i] == u32::MAX {
                dist[i] = 0;
                queue.push_back(i);
            }
        }
        while let Some(cell) = queue.pop_front() {
            let d1 = dist[cell] + 1;
            let cx = (cell as u32) % level.gw;
            let cy = (cell as u32) / level.gw;
            for (nx, ny) in [
                (cx.saturating_sub(1), cy),
                ((cx + 1).min(level.gw - 1), cy),
                (cx, cy.saturating_sub(1)),
                (cx, (cy + 1).min(level.gh - 1)),
            ] {
                let nc = (ny * level.gw + nx) as usize;
                if nc != cell && mask[nc] && dist[nc] == u32::MAX {
                    dist[nc] = d1;
                    queue.push_back(nc);
                }
            }
        }
        let weights = dist
            .into_iter()
            .map(|d| {
                if d == u32::MAX {
                    0.0
                } else {
                    (1.0 - d as f64 / radius as f64).max(0.0)
                }
            })
            .collect();
        out.insert(a, weights);
    }
    out
}

/// In-place weighted Gauss-Seidel relaxation of one level. Labels are swept
/// in ascending id order and cells in row-major order; every read sees the
/// sweep's already-written values, so the iteration is true Gauss-Seidel in
/// a fixed order — bit-deterministic for identical inputs.
///
/// Interface rows relax at full weight (they define the jumps and only exist
/// at weight-1 cells); smoothness edges are scaled by the symmetric
/// `w(center) · w(neighbor)` locality product. A cell whose total relaxation
/// weight is zero (no rows, no weighted smoothness — the `w = 0` far field)
/// keeps its correction at exactly zero.
fn gauss_seidel(level: &mut SolveLevel, ref_label: u16, smooth: f64) {
    if level.sweeps == 0 {
        return;
    }
    let mut labels: Vec<u16> = level.present.keys().copied().collect();
    labels.sort_unstable();
    // Per-label presence masks and locality weights are sweep-invariant;
    // clone them once per label so the inner loops only borrow.
    let per_label: Vec<(u16, Vec<bool>, Vec<f64>)> = labels
        .iter()
        .filter_map(|&a| {
            if a == ref_label {
                return None;
            }
            let mask = level.present.get(&a)?.clone();
            let weights = level.weights.get(&a)?.clone();
            Some((a, mask, weights))
        })
        .collect();
    for _ in 0..level.sweeps {
        for (a, mask, weights) in &per_label {
            let a = *a;
            for cy in 0..level.gh {
                for cx in 0..level.gw {
                    let cell = (cy * level.gw + cx) as usize;
                    if !mask[cell] {
                        continue;
                    }
                    let wn = weights[cell];
                    let mut wsum = 0.0f64;
                    let mut acc = [0.0f64; 3];
                    if let Some(list) = level.rows.get(&(a, cell as u32)) {
                        for row in list {
                            let other =
                                level.field_or_zero(row.other_label, row.other_cell as usize);
                            acc[0] += row.w * (other[0] + row.d[0]);
                            acc[1] += row.w * (other[1] + row.d[1]);
                            acc[2] += row.w * (other[2] + row.d[2]);
                            wsum += row.w;
                        }
                    }
                    // Membrane smoothness against present same-label
                    // neighbors (left/right/up/down), scaled by the locality
                    // edge weight w(center) · w(neighbor).
                    if smooth > 0.0 && wn > 0.0 {
                        for (nx, ny) in [
                            (cx.saturating_sub(1), cy),
                            ((cx + 1).min(level.gw - 1), cy),
                            (cx, cy.saturating_sub(1)),
                            (cx, (cy + 1).min(level.gh - 1)),
                        ] {
                            let nc = (ny * level.gw + nx) as usize;
                            if nc != cell && mask[nc] {
                                let wq = weights[nc];
                                let we = smooth * wn * wq;
                                if we <= 0.0 {
                                    continue;
                                }
                                let v = level.field_or_zero(a, nc);
                                acc[0] += we * v[0];
                                acc[1] += we * v[1];
                                acc[2] += we * v[2];
                                wsum += we;
                            }
                        }
                    }
                    if wsum > 0.0 {
                        if let Some(field) = level.fields.get_mut(&a) {
                            field[cell] = [acc[0] / wsum, acc[1] / wsum, acc[2] / wsum];
                        }
                    } else if let Some(field) = level.fields.get_mut(&a) {
                        // No constraint in reach: keep the correction exactly
                        // zero (the grounded far field of the locality ramp).
                        field[cell] = [0.0; 3];
                    }
                }
            }
        }
    }
}

/// Build a full-canvas owner map from a seam label map (`NONE` where the
/// seam map has no label or is missing entirely).
pub fn owner_map_from_seam(seam: Option<&crate::seam::SeamMap>, w: u32, h: u32) -> Vec<u16> {
    let np = w as usize * h as usize;
    let mut owner = vec![NONE; np];
    if let Some(seam) = seam {
        for y in 0..h {
            for x in 0..w {
                let label = seam.label_at(x, y);
                if label != NONE {
                    owner[y as usize * w as usize + x as usize] = label;
                }
            }
        }
    }
    owner
}

/// Convenience: solve and apply the correction to a composited canvas.
pub fn apply_gradient_seam_correction(
    w: u32,
    h: u32,
    composite_rgb: &mut [f32],
    owner: &[u16],
    params: &GradientSeamParams,
) -> Result<(), Error> {
    let correction = GradientSeamCorrection::solve(w, h, composite_rgb, owner, params)?;
    correction.apply(composite_rgb, owner);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 64;
    const H: u32 = 16;

    /// Flat two-region composite: left half label 1, right half label 2 with
    /// a constant per-channel offset `step`.
    fn two_region(step: [f32; 3]) -> (Vec<f32>, Vec<u16>) {
        let mut rgb = Vec::with_capacity((W * H * 3) as usize);
        let mut owner = Vec::with_capacity((W * H) as usize);
        for _y in 0..H {
            for x in 0..W {
                let base = [0.5f32, 0.4, 0.3];
                let s = if x < W / 2 { [0.0; 3] } else { step };
                rgb.extend_from_slice(&[base[0] + s[0], base[1] + s[1], base[2] + s[2]]);
                owner.push(if x < W / 2 { 1 } else { 2 });
            }
        }
        (rgb, owner)
    }

    fn composite_diff_at_seam(rgb: &[f32], w: u32, x: u32, y: u32) -> [f32; 3] {
        let l = ((y * w + x - 1) * 3) as usize;
        let r = ((y * w + x) * 3) as usize;
        [
            rgb[r] - rgb[l],
            rgb[r + 1] - rgb[l + 1],
            rgb[r + 2] - rgb[l + 2],
        ]
    }

    #[test]
    fn two_region_step_is_canceled_and_gauge_is_exact() {
        let step = [0.20f32, 0.12, -0.08];
        let (mut rgb, owner) = two_region(step);
        let corr = GradientSeamCorrection::solve(W, H, &rgb, &owner, &Default::default()).unwrap();
        // Equal areas tie -> smaller label id (1) is the reference gauge.
        assert_eq!(corr.reference_label(), 1);
        corr.apply(&mut rgb, &owner);

        // Seam discontinuity canceled on every row.
        for y in 0..H {
            let after = composite_diff_at_seam(&rgb, W, W / 2, y);
            for c in after {
                assert!(c.abs() < 1e-3, "corrected seam step at y={y}: {c}");
            }
        }
        // Reference region untouched, exactly (gauge anchor).
        for y in 0..H {
            for x in 0..W / 2 {
                let i = ((y * W + x) * 3) as usize;
                assert_eq!(rgb[i], 0.5);
                assert_eq!(rgb[i + 1], 0.4);
                assert_eq!(rgb[i + 2], 0.3);
            }
        }
        // The non-reference region is pulled back to the reference level
        // near the seam: corrected = composite + C = (0.5 + step) + (-step)
        // = 0.5, fading over the locality ramp (0.25 x 64 = 16 cells).
        let near = ((H / 2 * W + W / 2 + 2) * 3) as usize;
        assert!(
            (rgb[near] - 0.5).abs() < 5e-2,
            "right-side red near seam: {}",
            rgb[near]
        );
        // Beyond the ramp the field is exactly zero — a full-seam exposure
        // step is corrected AT the seam and fades out into the region; the
        // far interior keeps its measured (uncorrected) color bit-exactly.
        // note: its corrections also live along the contour and
        // decay away from it; global exposure belongs to the upstream
        // exposure-compensation stage, not this local corrector.
        for y in 0..H {
            let i = ((y * W + W - 2) * 3) as usize;
            assert_eq!(rgb[i], 0.5 + step[0]);
            assert_eq!(rgb[i + 1], 0.4 + step[1]);
            assert_eq!(rgb[i + 2], 0.3 + step[2]);
        }
    }

    #[test]
    fn three_region_junction_is_consistent() {
        // Quadrants around a center junction: ref (1), +R (2), +G (3),
        // +R+G (4). After correction, every corrected difference across all
        // four interfaces meeting at the junction must be ~0.
        let w = 64u32;
        let h = 64u32;
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        let mut owner = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let base = [0.5f32, 0.5, 0.5];
                let (label, s): (u16, [f32; 2]) = match (x < w / 2, y < h / 2) {
                    (true, true) => (1, [0.0, 0.0]),
                    (false, true) => (2, [0.2, 0.0]),
                    (true, false) => (3, [0.0, 0.1]),
                    (false, false) => (4, [0.2, 0.1]),
                };
                rgb.extend_from_slice(&[base[0] + s[0], base[1] + s[1], base[2]]);
                owner.push(label);
            }
        }
        let corr = GradientSeamCorrection::solve(w, h, &rgb, &owner, &Default::default()).unwrap();
        assert_eq!(corr.reference_label(), 1);
        corr.apply(&mut rgb, &owner);

        let at = |x: i64, y: i64| -> [f32; 3] {
            let i = (y as u32 * w + x as u32) as usize * 3;
            [rgb[i], rgb[i + 1], rgb[i + 2]]
        };
        let jx = w as i64 / 2;
        let jy = h as i64 / 2;
        // Horizontal interface above and below the junction.
        for y in [jy - 3, jy + 3] {
            let l = at(jx - 1, y);
            let r = at(jx, y);
            for k in 0..3 {
                assert!(
                    (l[k] - r[k]).abs() < 1e-2,
                    "horizontal interface at y={y} ch={k}: {} vs {}",
                    l[k],
                    r[k]
                );
            }
        }
        // Vertical interface left and right of the junction.
        for x in [jx - 3, jx + 3] {
            let u = at(x, jy - 1);
            let d = at(x, jy);
            for k in 0..3 {
                assert!(
                    (u[k] - d[k]).abs() < 1e-2,
                    "vertical interface at x={x} ch={k}: {} vs {}",
                    u[k],
                    d[k]
                );
            }
        }
        // At the junction the four quadrants agree (no triple point).
        let quad = [
            at(jx - 1, jy - 1),
            at(jx, jy - 1),
            at(jx - 1, jy),
            at(jx, jy),
        ];
        for q in &quad {
            for k in 0..3 {
                assert!(
                    (q[k] - quad[0][k]).abs() < 2e-2,
                    "junction mismatch ch={k}: {q:?} vs {:?}",
                    quad[0]
                );
            }
        }
    }

    #[test]
    fn local_seam_artifact_preserves_interiors() {
        // Both regions show the same content except a bright band LIMITED
        // TO PART OF THE SEAM (right-side seam columns on rows 4..12 get
        // +0.3 R). Locality along the seam is what makes interior
        // preservation possible at all: a mismatch that runs the whole seam
        // is indistinguishable from a global exposure difference (the
        // membrane extends it constantly into the region — the two-region
        // test documents that). After correction the bright band is pulled
        // back to the reference level; the correction decays over the
        // locality ramp (0.25 x short side 16 = 4 cells from the seam) and
        // the interior keeps its measured color EXACTLY beyond it (w = 0).
        // The seam spans the full height, so graph distance to the nearest
        // interface cell is the horizontal distance x - (w/2 - 1).
        let w = 96u32;
        let h = 16u32;
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        let mut owner = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let mut r = 0.5f32;
                if x >= w / 2 && x < w / 2 + 2 && (4..12).contains(&y) {
                    r += 0.3;
                }
                rgb.extend_from_slice(&[r, 0.4, 0.3]);
                owner.push(if x < w / 2 { 1 } else { 2 });
            }
        }
        let corr = GradientSeamCorrection::solve(w, h, &rgb, &owner, &Default::default()).unwrap();
        corr.apply(&mut rgb, &owner);
        // The bright seam band is corrected back to ~0.5 (sample the band's
        // seam column mid-band).
        let band = ((8 * w + w / 2 + 1) * 3) as usize;
        assert!(
            (rgb[band] - 0.5).abs() < 5e-2,
            "band seam column after correction: {}",
            rgb[band]
        );
        // Outside the band the seam shows no residual step.
        let out = ((w + w / 2) * 3) as usize;
        assert!(
            (rgb[out] - rgb[out - 3]).abs() < 2e-2,
            "outside-band seam step: {} vs {}",
            rgb[out - 3],
            rgb[out]
        );
        // Beyond the ramp (graph distance >= 4 cells from the seam) the
        // field is exactly zero: no drift at all, where the pre-locality
        // solver bled ~half the artifact (~-0.15) into the whole region.
        for x in [w / 2 + 4, w - 2] {
            for y in [2u32, 8, h - 2] {
                let i = ((y * w + x) * 3) as usize;
                assert_eq!(
                    rgb[i], 0.5,
                    "interior red must be exactly preserved at x={x},y={y}: {}",
                    rgb[i]
                );
            }
        }
        // Inside the ramp (the ~3 cells next to the seam) the residual
        // drift stays bounded by the membrane bulge of the -0.3 anchor
        // (measured max 0.281 two cells out on the bump's rows) — the
        // documented remaining weakness; contour refinement is the
        // cure. It must stay at/below the artifact amplitude (0.3) and,
        // above all, confined: everything past the ramp is exact
        // (assertions above).
        for x in [w / 2 + 2, w / 2 + 3] {
            for y in [2u32, 8, h - 2] {
                let i = ((y * w + x) * 3) as usize;
                assert!(
                    (rgb[i] - 0.5).abs() <= 0.29,
                    "ramped interior drift too large at x={x},y={y}: {}",
                    rgb[i]
                );
            }
        }
    }

    #[test]
    fn islands_and_uncovered_pixels_are_handled() {
        // Label 2 forms an island inside label 1; some pixels are uncovered.
        // Uncovered pixels must be untouched; the outer interface must be
        // corrected.
        let w = 64u32;
        let h = 32u32;
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        let mut owner = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let island = (24..40).contains(&x) && (12..20).contains(&y);
                // 0.25 brighter island image.
                rgb.extend_from_slice(&[0.5 + 0.25, 0.4 + 0.25, 0.3 + 0.25]);
                owner.push(if island { 2 } else { 1 });
            }
        }
        // Punch uncovered holes.
        let uncovered = [(0u32, 0u32), (5, 7), (50, 25), (63, 31)];
        for (x, y) in uncovered {
            let p = (y * w + x) as usize;
            owner[p] = NONE;
        }
        let uncovered_before: Vec<[f32; 3]> = uncovered
            .iter()
            .map(|&(x, y)| {
                let i = ((y * w + x) * 3) as usize;
                [rgb[i], rgb[i + 1], rgb[i + 2]]
            })
            .collect();
        let corr = GradientSeamCorrection::solve(w, h, &rgb, &owner, &Default::default()).unwrap();
        corr.apply(&mut rgb, &owner);
        // Uncovered pixels bit-identical.
        for (n, &(x, y)) in uncovered.iter().enumerate() {
            let i = ((y * w + x) * 3) as usize;
            assert_eq!(rgb[i], uncovered_before[n][0]);
            assert_eq!(rgb[i + 1], uncovered_before[n][1]);
            assert_eq!(rgb[i + 2], uncovered_before[n][2]);
        }
        // The island boundary step is corrected (sample across the island's
        // left interface, mid rows).
        let y = 16;
        let l = ((y * w + 23) * 3) as usize;
        let r = ((y * w + 24) * 3) as usize;
        for k in 0..3 {
            assert!(
                (rgb[r + k] - rgb[l + k]).abs() < 5e-2,
                "island step ch={k}: {} vs {}",
                rgb[l + k],
                rgb[r + k]
            );
        }
    }

    #[test]
    fn no_overshoot_and_smoothing_property() {
        let step = [0.4f32, 0.0, 0.0];
        let (mut rgb, owner) = two_region(step);
        // Corrected values must stay within the composite's measured
        // extremes (a membrane correction cannot overshoot its anchors).
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for v in &rgb {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
        let corr = GradientSeamCorrection::solve(W, H, &rgb, &owner, &Default::default()).unwrap();
        corr.apply(&mut rgb, &owner);
        let mut lo2 = f32::INFINITY;
        let mut hi2 = f32::NEG_INFINITY;
        for v in &rgb {
            lo2 = lo2.min(*v);
            hi2 = hi2.max(*v);
        }
        assert!(lo2 >= lo - 1e-3, "undershoot {lo2} < {lo}");
        assert!(hi2 <= hi + 1e-3, "overshoot {hi2} > {hi}");
        // And the seam is actually smoothed (no residual step).
        let after = composite_diff_at_seam(&rgb, W, W / 2, H / 2);
        assert!(after[0].abs() < 1e-2);
    }

    #[test]
    fn single_label_and_all_uncovered_are_no_ops() {
        let params = GradientSeamParams::default();
        // Single label: no interfaces -> correction is zero everywhere.
        let (mut rgb, mut owner) = two_region([0.0; 3]);
        for o in owner.iter_mut() {
            *o = 1;
        }
        let before = rgb.clone();
        apply_gradient_seam_correction(W, H, &mut rgb, &owner, &params).unwrap();
        assert_eq!(rgb, before);

        // All uncovered: identity.
        let (mut rgb2, mut owner2) = two_region([0.3; 3]);
        for o in owner2.iter_mut() {
            *o = NONE;
        }
        let before2 = rgb2.clone();
        apply_gradient_seam_correction(W, H, &mut rgb2, &owner2, &params).unwrap();
        assert_eq!(rgb2, before2);
    }

    #[test]
    fn determinism_golden() {
        // Irregular steps; run the solve twice and require bit-identical
        // output plus a stable digest.
        let w = 48u32;
        let h = 24u32;
        let build = || {
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            let mut owner = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    let (label, off): (u16, f32) = if x < 16 {
                        (1, 0.0)
                    } else if x < 32 {
                        (2, 0.11 + (y as f32) * 0.003)
                    } else {
                        (3, 0.23 - (x as f32) * 0.002)
                    };
                    rgb.extend_from_slice(&[0.5 + off, 0.4, 0.3]);
                    owner.push(label);
                }
            }
            (rgb, owner)
        };
        let (mut a, owner) = build();
        let corr = GradientSeamCorrection::solve(w, h, &a, &owner, &Default::default()).unwrap();
        corr.apply(&mut a, &owner);
        let (mut b, owner2) = build();
        let corr2 = GradientSeamCorrection::solve(w, h, &b, &owner2, &Default::default()).unwrap();
        corr2.apply(&mut b, &owner2);
        assert_eq!(a, b, "two solves must be bit-identical");

        // FNV-1a over the f32 bit patterns.
        let mut hash = 0xcbf29ce484222325u64;
        for v in &a {
            hash ^= f32::to_bits(*v) as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        // Not a cross-machine golden — a regression tripwire for
        // unintentional numeric changes in this module.
        assert_eq!(format!("{hash:016x}"), "42cf72d888983c66", "golden digest");
    }

    #[test]
    fn locality_off_reproduces_legacy_numerics() {
        // `locality_fraction = 0` must be bit-identical to the pre-locality
        // solver (all weights 1): the original prototype's golden digest.
        let w = 48u32;
        let h = 24u32;
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        let mut owner = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let (label, off): (u16, f32) = if x < 16 {
                    (1, 0.0)
                } else if x < 32 {
                    (2, 0.11 + (y as f32) * 0.003)
                } else {
                    (3, 0.23 - (x as f32) * 0.002)
                };
                rgb.extend_from_slice(&[0.5 + off, 0.4, 0.3]);
                owner.push(label);
            }
        }
        let params = GradientSeamParams {
            locality_fraction: 0.0,
            ..Default::default()
        };
        let corr = GradientSeamCorrection::solve(w, h, &rgb, &owner, &params).unwrap();
        corr.apply(&mut rgb, &owner);
        let mut hash = 0xcbf29ce484222325u64;
        for v in &rgb {
            hash ^= f32::to_bits(*v) as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        assert_eq!(format!("{hash:016x}"), "52b48a0521879af3", "legacy digest");
    }

    #[test]
    fn solve_rejects_bad_sizes() {
        let params = GradientSeamParams::default();
        let rgb = vec![0.0f32; 3];
        let owner = vec![1u16; 1];
        assert!(GradientSeamCorrection::solve(0, 0, &rgb, &owner, &params).is_err());
        assert!(GradientSeamCorrection::solve(2, 2, &rgb, &owner, &params).is_err());
    }

    #[test]
    fn gamut_headroom_scale_only_engages_out_of_gamut() {
        let s = |v: [f32; 3], c: [f32; 3], floor: f32| gamut_headroom_scale(v, c, floor);
        // In-gamut in every direction: exact 1, application bit-identical to
        // the plain addition (the step-cancellation tests rely on this).
        assert_eq!(s([0.5, 0.4, 0.3], [0.2, -0.1, 0.0], 0.004), 1.0);
        // Exactly-at-boundary is in gamut but crosses the reserved floor:
        // the scale lands the constraining channel ON the floor.
        let got = s([0.3, 0.5, 0.5], [-0.3, 0.5, 0.0], 0.004);
        let corrected = 0.3 - got * 0.3;
        assert!(
            (corrected - 0.004).abs() < 1e-6,
            "s={got} corrected={corrected}"
        );
        // floor = 0 scales to the exact gamut boundary (legacy clamp parity).
        assert_eq!(s([0.3, 0.5, 0.5], [-0.3, 0.5, 0.0], 0.0), 1.0);
        // Bright-pixel strong correction with a comfortable margin: exact 1
        // (an absolute floor must not attenuate legitimate anchors).
        assert_eq!(s([0.7, 0.5, 0.5], [-0.6, 0.0, 0.0], 0.004), 1.0);
        // Darkest channel dictates the scale.
        let got = s([0.1, 0.5, 0.5], [-0.4, 0.4, 0.0], 0.004);
        assert!((got - 0.24).abs() < 1e-4, "{got}");
        // Positive direction: reserved headroom below 1.
        let got = s([0.99, 0.5, 0.5], [0.02, 0.0, 0.0], 0.004);
        assert!((got - 0.3).abs() < 1e-4, "{got}");
        // Degenerate out-of-gamut base clamps to 0 (never amplifies).
        assert_eq!(s([-0.1, 0.5, 0.5], [-0.4, 0.0, 0.0], 0.004), 0.0);
        assert_eq!(s([1.2, 0.5, 0.5], [0.4, 0.0, 0.0], 0.004), 0.0);
    }

    #[test]
    fn dark_region_correction_stays_in_gamut_and_keeps_in_gamut_cancellation() {
        // The dark-clipping mechanism: a localized bright band on ONE
        // side of the seam anchors a strong negative correction that decays
        // over dark content — pixels whose value is smaller than the local
        // correction magnitude would clip below 0 under a plain addition.
        // With the headroom scaling every corrected value stays in gamut AND
        // never below the reserved absolute floor (dim-but-present instead
        // of an encoded black dropout), while in-gamut cancellation — the
        // band anchor itself — is bit-identical to the unscaled application.
        let w = 96u32;
        let h = 16u32;
        let base = [0.1f32, 0.1, 0.1];
        let band = 0.7f32; // +0.6 artifact limited to label 1's seam columns
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        let mut owner = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                // Label 1 is the smaller region so label 2 (dark) is the
                // zero gauge and label 1's correction is negative.
                let band_px = (30..32).contains(&x) && (4..12).contains(&y);
                let v = [if band_px { band } else { base[0] }, base[1], base[2]];
                rgb.extend_from_slice(&v);
                owner.push(if x < 32 { 1 } else { 2 });
            }
        }
        let params = GradientSeamParams::default();
        assert_eq!(
            GradientSeamCorrection::solve(w, h, &rgb, &owner, &params)
                .unwrap()
                .reference_label(),
            2,
            "the larger dark region must be the gauge"
        );
        let before = rgb.clone();
        let corr = GradientSeamCorrection::solve(w, h, &rgb, &owner, &params).unwrap();
        corr.apply(&mut rgb, &owner);
        let floor = params.gamut_floor as f32;

        // 1) Gamut: no corrected channel below 0 or above 1 anywhere.
        for &v in &rgb {
            assert!(v >= -1e-6, "corrected value below gamut: {v}");
            assert!(v <= 1.0 + 1e-6, "corrected value above gamut: {v}");
        }
        // 2) In-gamut cancellation is untouched: the band anchor (0.7 -> 0.1,
        //    far above the floor) is pulled back to the dark level exactly as
        //    the unscaled application would.
        let band_col = ((8 * w + 31) * 3) as usize;
        assert!(
            (rgb[band_col] - base[0]).abs() < 6e-2,
            "band seam column after correction: {}",
            rgb[band_col]
        );
        // 3) The floor property: every visible dark pixel (>= 4x the floor)
        //    that the plain application would crush toward/below 0 keeps at
        //    least the reserved floor instead of collapsing onto the encode's
        //    black point.
        for (p, (&after, &b)) in rgb.iter().zip(before.iter()).enumerate() {
            if b >= 4.0 * floor {
                assert!(
                    after >= floor - 1e-6,
                    "visible dark pixel crushed below the floor at {p}: {after} (before {b})"
                );
            }
        }
        // 4) The scaled dark pixels near the band are dim-but-present, not
        //    black: some pixel in the decay zone sits in the floor band.
        let scaled = ((4 * w + 29) * 3) as usize; // off-band, in the decay
        assert!(
            rgb[scaled] >= floor - 1e-6 && rgb[scaled] < 5e-2,
            "scaled dark pixel near the band: {}",
            rgb[scaled]
        );
    }
}
