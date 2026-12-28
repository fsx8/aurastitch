//! Global hole-component area analysis.
//!
//! The restored `hole_fill_max_area` product policy decides fill eligibility
//! per CONNECTED hole component over the full output canvas, so the decision
//! for a pixel is independent of the render chunk schedule. This module
//! carries the two pieces that make that possible inside the tiled quality
//! render:
//!
//! - [`classify_hole_components_by_area`]: a deterministic, cancellation-
//!   aware, bounded-work flood-fill classifier over a byte hole mask.
//!   Mask byte conventions after classification: `0` = covered (valid)
//!   pixel, `Self::HOLE_INELIGIBLE` = hole pixel whose component area
//!   exceeds the limit (must stay unfilled), `Self::HOLE_ELIGIBLE` = hole
//!   pixel whose component may be filled.
//! - [`HoleAreaStaging`]: the full-canvas (1 byte/px) eligibility staging
//!   the quality render inners consult. It is built by a schedule-ordered
//!   analysis pass (each work tile records its CENTER-crop hole bits —
//!   center crops tile the canvas exactly, so the staging is a pure
//!   function of the canvas and therefore schedule-independent), then
//!   classified once. Domain notes (documented policy):
//!   4-connectivity matching the diffusion's own 4-neighbor structure, no
//!   projection-wrap joins (the diffusion does not wrap either), and
//!   border-connected components count like any other component.
//!
//! ## Bounded work and memory
//!
//! The classifier performs ONE row-major canvas seed scan plus, per
//! component, TWO component-local traversals (flood-mark BFS, then a
//! verdict-assignment re-traversal of the same marked component): the total
//! mask-cell work is `O(P + 2·H)` (P canvas pixels, H hole pixels) and is
//! independent of the component count.
//!
//! Every allocation, with its exact cost and failure mode:
//!
//! | Allocation | Cost | Worst case | Failure mode |
//! |---|---|---|---|
//! | staging mask (`HoleAreaStaging`) | `Vec<u8>`, P bytes | 1 B/px of canvas (~450 MB at 450 MP) | `vec!` growth **aborts the process** on OOM — that is the honest behavior (not a recoverable error). Dimension multiplication uses checked math (`u64` product; fits `usize` on all 64-bit targets) and the documented [`HoleAreaStaging::MAX_STAGING_PIXELS`] bound turns oversized requests into an explicit [`StagingDimensionsError`] via `try_new` — the constructor the render path uses. |
//! | classifier wavefront queues | 2 × `Vec<usize>` (8 B/element), allocated once per classification and reused across components and wavefronts (`mem::swap`; capacity retained) | the largest BFS wavefront of the largest component; a wavefront never exceeds its component's pixel count, so the transient bound is **≤ 16 B/px of the LARGEST component** (typically far less: grid BFS wavefronts are anti-diagonal-shaped, ~`min(w,h)` for solid components) | `Vec::push` growth **aborts the process** on OOM — documented, not claimed recoverable. |
//! | `reachable_hole_mask` (fill/mod.rs) queues | 2 × `Vec<usize>` | same wavefront bound | same abort note |
//!
//! There is no per-canvas auxiliary buffer beyond the staging itself and no
//! union-find table. The CI
//! guard for the work bound is the deterministic touch-count regression in
//! this module's tests, not wall time.
//!
//! ## Cancellation contract
//!
//! Classification polls the optional `cancel` callback between components,
//! per BFS wavefront inside BOTH traversals of a component (so one giant
//! component cancels within one wavefront of the callback firing), during
//! verdict assignment (pass 2 IS the assignment), and per 64K-cell chunk in
//! the constant-time fast paths. Cancellation is a DISTINCT outcome
//! ([`ClassificationCancelled`]) — it is never confusable with a legitimate
//! empty or all-covered mask — and on cancellation the mask is RESET to the
//! all-covered state: a cancelled classification is never left half-marked
//! and can never be consumed as a valid analysis. The render inners map the
//! outcome to `Error::Cancelled` before any pixel is committed.
//!
//! The staging is O(canvas) memory (1 byte/px) for renders with the area
//! limit active — bounded; it is
//! recomputed deterministically at the start of every render, which makes
//! interrupted/resumed renders consistent without any checkpoint schema
//! change.

/// How a quality render obtains its hole-area eligibility staging.
///
/// The area rule is a full-canvas property: a component's pixel area is only
/// known once every tile's hole bits are recorded. The render inners resolve
/// this through one of the following sources.
#[derive(Debug)]
pub enum HoleAreaSource<'a> {
    /// Compute the staging inside this render: run the schedule-ordered
    /// analysis pass (a coverage-only render pass) over the FULL canvas,
    /// classify, then render with the area rule. The default for
    /// whole-output renders — correct for every caller, and the analysis is
    /// recomputed deterministically each render, which keeps
    /// interrupted/resumed renders consistent without checkpoint schema
    /// changes. Cost: one extra coverage pass for renders with the area
    /// limit active.
    Auto,
    /// A staging computed for THIS exact canvas (w/h) — e.g. cached by the
    /// caller across repeated renders of identical inputs. The render
    /// consults it directly.
    Staged(&'a HoleAreaStaging),
    /// Skip the area gate entirely: reach-only eligibility. For
    /// region-limited preview renders, where a full-canvas analysis pass
    /// per viewport update would defeat the region limit (documented
    /// preview divergence — previews are already approximate, the same tier
    /// as undithered previews), and for the internal analysis pass itself.
    ReachOnly,
    /// INTERNAL (analysis pass): record center-crop hole bits into the
    /// staging and commit nothing to the output.
    Record(&'a mut HoleAreaStaging),
}

/// Outcome of a hole-area analysis request
/// ([`crate::final_render_quality::compute_hole_area_staging_with_cancel`]).
#[derive(Debug)]
pub enum HoleAreaAnalysis {
    /// The full-canvas staging, classified under `params.hole_fill.max_area`.
    Staged(HoleAreaStaging),
    /// The area gate is inactive for these params (fill off, `max_area == 0`,
    /// or `max_area == u32::MAX`): the reach rule alone applies — callers
    /// fall back to [`HoleAreaSource::ReachOnly`].
    GateInactive,
}

/// Dimension/allocation-bound error of [`HoleAreaStaging::try_new`] — the
/// explicit, actionable failure the render path surfaces instead of an
/// oversized (aborting) allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StagingDimensionsError {
    /// `w * h` does not fit the platform `usize`. Unreachable on 64-bit
    /// targets (`u32 * u32` always fits `usize` there — stated, not
    /// assumed); reachable on 32-bit where the product would otherwise wrap.
    PixelCountOverflow { w: u32, h: u32 },
    /// `w * h` exceeds the documented staging bound
    /// ([`HoleAreaStaging::MAX_STAGING_PIXELS`]).
    PixelCountBeyondBound {
        w: u32,
        h: u32,
        pixels: u64,
        bound: u64,
    },
}

impl std::fmt::Display for StagingDimensionsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PixelCountOverflow { w, h } => {
                write!(
                    f,
                    "hole-area staging {w}x{h} exceeds the addressable pixel count"
                )
            }
            Self::PixelCountBeyondBound {
                w,
                h,
                pixels,
                bound,
            } => {
                write!(
                    f,
                    "hole-area staging {w}x{h} = {pixels} px exceeds the {bound} px bound"
                )
            }
        }
    }
}

/// Distinct cancellation outcome of hole-area classification. Never
/// confusable with a legitimate empty/all-covered mask (which classifies
/// successfully), and on cancellation the mask is reset to the all-covered
/// state, so a cancelled classification can never be consumed as a valid
/// analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassificationCancelled;

/// Full-canvas hole-area eligibility staging for one render.
#[derive(Debug, Clone)]
pub struct HoleAreaStaging {
    w: u32,
    h: u32,
    /// Per output pixel: `0` covered, [`Self::HOLE_INELIGIBLE`],
    /// [`Self::HOLE_ELIGIBLE`].
    mask: Vec<u8>,
}

impl HoleAreaStaging {
    /// Documented staging bound: 4 GiP (4 GiB at 1 B/px). Rationale: the
    /// RGBA8 output of such a canvas alone needs 16 GiB, so this bound can
    /// never be the binding practical constraint of a real render — it
    /// exists to turn an absurd request into an explicit
    /// [`StagingDimensionsError`] instead of an aborting `vec!` allocation.
    pub const MAX_STAGING_PIXELS: u64 = 1 << 32;

    /// Fallible constructor: checked dimension math and the documented
    /// [`Self::MAX_STAGING_PIXELS`] bound. This is the constructor the
    /// render path uses so an oversized/overflowing request surfaces as an
    /// explicit error. The `mask` allocation itself (`vec![0u8; pixels]`)
    /// still aborts the process on genuine OOM — that is the platform's
    /// honest behavior for infallible `Vec` allocation and is NOT claimed
    /// as a recoverable error.
    pub fn try_new(w: u32, h: u32) -> Result<Self, StagingDimensionsError> {
        // Dimension multiplication in checked math: `u32 * u32` always fits
        // `u64`; it fits `usize` on every 64-bit target (stated). On 32-bit
        // targets the product can exceed `usize` — explicit error, never a
        // wrapped count.
        let pixels = u64::from(w) * u64::from(h);
        if pixels > usize::MAX as u64 {
            return Err(StagingDimensionsError::PixelCountOverflow { w, h });
        }
        if pixels > Self::MAX_STAGING_PIXELS {
            return Err(StagingDimensionsError::PixelCountBeyondBound {
                w,
                h,
                pixels,
                bound: Self::MAX_STAGING_PIXELS,
            });
        }
        Ok(Self {
            w,
            h,
            mask: vec![0u8; pixels as usize], // OOM aborts (documented above)
        })
    }

    /// Legacy infallible-signature constructor. The `mask` allocation is
    /// infallible in signature only: `vec!` growth aborts the process on
    /// OOM, it does NOT return an error. Dimensions outside the documented
    /// bound panic through `expect` — production callers use
    /// [`Self::try_new`].
    pub fn new(w: u32, h: u32) -> Self {
        Self::try_new(w, h)
            .expect("HoleAreaStaging::new: dimensions within the documented bound (use try_new)")
    }

    pub fn dims(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    /// Raw staging bytes (`0` covered, `1` recorded hole,
    /// [`Self::HOLE_ELIGIBLE`]/[`Self::HOLE_INELIGIBLE`] after
    /// classification). Read-only access for diagnostics and tests.
    pub fn raw_mask(&self) -> &[u8] {
        &self.mask
    }

    /// Record one work tile's CENTER-crop hole bits into the staging.
    ///
    /// `work_coverage` is the work tile's coverage buffer (work-rect sized,
    /// width `work_w`), indexed `(wy - chunk.work_y0) * work_w +
    /// (wx - chunk.work_x0)` — the render's coverage convention
    /// (`final_render_quality/tile.rs`).
    /// The center crop is `chunk`'s tile rect, addressed through BOTH
    /// work-rect offsets. Center crops of the chunk schedule tile the
    /// canvas exactly, so recording in any order yields the same staging.
    ///
    /// The chunk schedule contract (`render::chunk_schedule`) guarantees
    /// `work_x0 <= tile_x0`, `work_y0 <= tile_y0` and work rects clamped to
    /// the canvas, so the offsets below are in range for every scheduled
    /// chunk.
    pub fn record_tile_center(
        &mut self,
        chunk: &crate::render::RenderChunk,
        work_w: u32,
        work_coverage: &[u8],
    ) {
        debug_assert_eq!(
            work_coverage.len(),
            (work_w as usize) * (chunk.work_h as usize),
            "work_coverage must be the chunk's work-rect-sized coverage buffer"
        );
        let sw = self.w as usize;
        let work_w = work_w as usize;
        for row in 0..chunk.tile_h {
            let oy = chunk.tile_y0 + row;
            if oy >= self.h {
                break;
            }
            // Work-rect-relative row of this center row: the coverage buffer
            // is indexed `(wy - work_y0) * work_w + (wx - work_x0)`, so BOTH
            // axes need the work offset. (`row * work_w` alone read the
            // tile's top halo rows for every tile below the first row.)
            let cy = (chunk.tile_y0 + row - chunk.work_y0) as usize;
            let src_row_base = cy * work_w;
            let dst_base = oy as usize * sw;
            for col in 0..chunk.tile_w {
                let ox = chunk.tile_x0 + col;
                if ox >= self.w {
                    break;
                }
                // Work-rect-relative column (the coverage buffer is
                // work-rect sized; the center crop sits at the work rect's
                // (tile_x0 - work_x0) offset).
                let cx = (chunk.tile_x0 + col - chunk.work_x0) as usize;
                let hole = work_coverage[src_row_base + cx] == 0;
                self.mask[dst_base + ox as usize] = u8::from(hole);
            }
        }
    }

    /// Classify every recorded hole pixel by its connected component's
    /// pixel area under the inclusive `area <= max_area` rule.
    ///
    /// `max_area == 0` marks every hole pixel ineligible (fill disabled);
    /// `u32::MAX` marks every hole pixel eligible (area limit disabled).
    /// Deterministic: row-major seed order, fixed neighbor order. See the
    /// module docs for the bounded-work/memory contract and the
    /// cancellation semantics (a cancelled staging resets to the
    /// all-covered state and is never usable as an analysis).
    pub fn classify(&mut self, max_area: u32) -> Result<(), ClassificationCancelled> {
        self.classify_with_cancel(max_area, None)
    }

    /// [`Self::classify`] with a cancellation callback. Polled between
    /// components, per BFS wavefront inside both traversals, during verdict
    /// assignment, and per 64K-cell chunk in the fast paths. On
    /// `Err(ClassificationCancelled)` the staging is reset to the
    /// all-covered state — a cancelled partial staging must never be
    /// published or consulted as a valid analysis.
    pub fn classify_with_cancel(
        &mut self,
        max_area: u32,
        cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<(), ClassificationCancelled> {
        classify_hole_components_by_area(&mut self.mask, self.w, self.h, max_area, cancel)
    }

    /// Fill eligibility of the hole pixel at canvas (`x`, `y`).
    ///
    /// Returns `true` (may fill) when the staging carries no area
    /// information for the pixel (covered in the analysis pass, or outside
    /// the canvas) — the render-time hole test remains the authority, so
    /// this only ever widens toward the reach-only rule, never silently
    /// blocks a fill the reach rule allows.
    pub fn area_eligible(&self, x: u32, y: u32) -> bool {
        if x >= self.w || y >= self.h {
            return true;
        }
        self.mask[y as usize * self.w as usize + x as usize] != Self::HOLE_INELIGIBLE
    }

    /// Statistics for diagnostics/evidence: (components, eligible
    /// components under `max_area`, eligible hole pixels, ineligible hole
    /// pixels).
    pub fn stats(&self, max_area: u32) -> (u64, u64, u64, u64) {
        let mut components = 0u64;
        let mut eligible_components = 0u64;
        let mut eligible_px = 0u64;
        let mut ineligible_px = 0u64;
        // Component count/area via a flood fill over the raw hole bits.
        let mut work = self.mask.clone();
        for v in work.iter_mut() {
            if *v == Self::HOLE_INELIGIBLE || *v == Self::HOLE_ELIGIBLE {
                *v = 1;
            }
        }
        let len = work.len();
        let mut visited = vec![false; len];
        let w = self.w as usize;
        let h = self.h as usize;
        for start in 0..len {
            if work[start] != 1 || visited[start] {
                continue;
            }
            components += 1;
            let mut area = 0u64;
            let mut frontier = vec![start];
            visited[start] = true;
            while let Some(p) = frontier.pop() {
                area += 1;
                let x = p % w;
                let y = p / w;
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let q = ny as usize * w + nx as usize;
                    if work[q] == 1 && !visited[q] {
                        visited[q] = true;
                        frontier.push(q);
                    }
                }
            }
            if area <= u64::from(max_area) {
                eligible_components += 1;
            }
        }
        for &v in self.mask.iter() {
            match v {
                Self::HOLE_ELIGIBLE => eligible_px += 1,
                Self::HOLE_INELIGIBLE => ineligible_px += 1,
                _ => {}
            }
        }
        (components, eligible_components, eligible_px, ineligible_px)
    }
}

/// Byte values used in a classified staging mask.
impl HoleAreaStaging {
    pub const HOLE_INELIGIBLE: u8 = 2;
    pub const HOLE_ELIGIBLE: u8 = 3;
}

/// Flood-fill classifier over a raw hole mask (`0` covered, `1` hole).
///
/// After the call every `1` becomes [`HoleAreaStaging::HOLE_ELIGIBLE`] or
/// [`HoleAreaStaging::HOLE_INELIGIBLE`] per its 4-connected component's
/// pixel area under the inclusive threshold. Bounded work/memory and the
/// cancellation semantics are documented at the module level: `O(P + 2·H)`
/// mask-cell touches (one canvas seed scan + two component-local
/// traversals), wavefront-queue auxiliary memory only (≤ 16 B/px of the
/// largest component transiently; growth aborts on OOM — documented), and
/// cancellation as a distinct outcome that resets the mask to the
/// all-covered state. A `mask.len() != w*h` mismatch is a caller bug and is
/// ignored silently (historical behavior, unchanged).
pub fn classify_hole_components_by_area(
    mask: &mut [u8],
    w: u32,
    h: u32,
    max_area: u32,
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<(), ClassificationCancelled> {
    classify_impl(mask, w, h, max_area, cancel, &mut || {})
}

/// TEST-ONLY counting variant of
/// [`classify_hole_components_by_area`]: returns the number of mask-cell
/// touches (every read or write of a mask cell in the seed scan and both
/// traversals). Backs the deterministic operation-count regression (the CI
/// guard for the S2 work bound); not part of the production API.
#[cfg(test)]
pub(crate) fn classify_hole_components_by_area_counted(
    mask: &mut [u8],
    w: u32,
    h: u32,
    max_area: u32,
) -> (Result<(), ClassificationCancelled>, u64) {
    let mut touches = 0u64;
    let res = classify_impl(mask, w, h, max_area, None, &mut || touches += 1);
    (res, touches)
}

fn classify_impl(
    mask: &mut [u8],
    w: u32,
    h: u32,
    max_area: u32,
    cancel: Option<&dyn Fn() -> bool>,
    mut touch: impl FnMut(),
) -> Result<(), ClassificationCancelled> {
    let cancelled = || cancel.is_some_and(|c| c());
    let len = (w as usize) * (h as usize);
    if mask.len() != len {
        return Ok(());
    }
    // Fast paths: constant per-pixel work (fill disabled / area limit
    // disabled) — one linear scan, polled per 64K-cell chunk.
    if max_area == 0 || max_area == u32::MAX {
        let verdict = if max_area == 0 {
            HoleAreaStaging::HOLE_INELIGIBLE
        } else {
            HoleAreaStaging::HOLE_ELIGIBLE
        };
        for chunk in mask.chunks_mut(1 << 16) {
            if cancelled() {
                mask.fill(0);
                return Err(ClassificationCancelled);
            }
            for v in chunk.iter_mut() {
                touch();
                if *v == 1 {
                    *v = verdict;
                }
            }
        }
        return Ok(());
    }
    let w = w as usize;
    let h = h as usize;
    // Temporary in-place flood mark (distinct from the final verdicts, so
    // pass 2 can re-traverse exactly the one marked component).
    const FLOOD_MARK: u8 = 4;
    // Two wavefront queues allocated ONCE for the whole classification and
    // reused across components and wavefronts (mem::swap; capacity is
    // retained, so the allocation history is two grow-to-max Vecs, not one
    // allocation per wavefront). Worst case = the largest BFS wavefront of
    // the largest component (≤ its pixel count) — ≤ 16 B/px of the largest
    // component transiently; `push` growth aborts on OOM (documented).
    let mut current: Vec<usize> = Vec::new();
    let mut next: Vec<usize> = Vec::new();

    for start in 0..len {
        // Covered regions still cost a full seed scan. Poll even when no
        // component is found, so cancellation cannot stall on clear canvases.
        if start % (1 << 16) == 0 && cancelled() {
            mask.fill(0);
            return Err(ClassificationCancelled);
        }
        touch();
        if mask[start] != 1 {
            continue;
        }
        if cancelled() {
            mask.fill(0);
            return Err(ClassificationCancelled);
        }
        // Pass 1: flood the component, marking visited pixels with
        // FLOOD_MARK while counting the area (two-queue BFS; per-wavefront
        // cancellation polls — a giant component cancels within one
        // wavefront of the callback firing).
        mask[start] = FLOOD_MARK;
        touch();
        current.clear();
        current.push(start);
        let mut area: u64 = 0;
        while !current.is_empty() {
            if cancelled() {
                mask.fill(0);
                return Err(ClassificationCancelled);
            }
            next.clear();
            for &p in &current {
                area += 1;
                let x = p % w;
                let y = p / w;
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let q = ny as usize * w + nx as usize;
                    touch();
                    if mask[q] == 1 {
                        mask[q] = FLOOD_MARK;
                        touch();
                        next.push(q);
                    }
                }
            }
            std::mem::swap(&mut current, &mut next);
        }
        // Pass 2: verdict assignment — re-traverse ONLY the marked
        // component from the same seed, overwriting FLOOD_MARK with the
        // verdict as each pixel is visited (each marked pixel is visited
        // exactly once, so this terminates and touches the component once).
        let verdict = if area > u64::from(max_area) {
            HoleAreaStaging::HOLE_INELIGIBLE
        } else {
            HoleAreaStaging::HOLE_ELIGIBLE
        };
        mask[start] = verdict;
        touch();
        current.clear();
        current.push(start);
        while !current.is_empty() {
            if cancelled() {
                mask.fill(0);
                return Err(ClassificationCancelled);
            }
            next.clear();
            for &p in &current {
                let x = p % w;
                let y = p / w;
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let q = ny as usize * w + nx as usize;
                    touch();
                    if mask[q] == FLOOD_MARK {
                        mask[q] = verdict;
                        touch();
                        next.push(q);
                    }
                }
            }
            std::mem::swap(&mut current, &mut next);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn cancellation_is_observed_when_the_canvas_has_no_holes() {
        let mut mask = vec![0; 512 * 512];
        assert!(
            super::classify_hole_components_by_area(&mut mask, 512, 512, 100, Some(&|| true))
                .is_err()
        );
        assert!(mask.iter().all(|&v| v == 0));
    }

    use super::*;

    fn mask_from(w: u32, h: u32, holes: &[(u32, u32)]) -> Vec<u8> {
        let mut m = vec![0u8; (w * h) as usize];
        for (x, y) in holes {
            m[(y * w + x) as usize] = 1;
        }
        m
    }

    /// Independent oracle: straightforward per-pixel-BFS component
    /// labeling with an explicit visited bitmap; returns the verdict byte
    /// per cell (0 covered / ELIGIBLE / INELIGIBLE).
    fn oracle_classify(mask: &[u8], w: usize, h: usize, max_area: u32) -> Vec<u8> {
        let len = w * h;
        let mut out = vec![0u8; len];
        let mut comp = vec![usize::MAX; len];
        let mut areas: Vec<u64> = Vec::new();
        for start in 0..len {
            if mask[start] != 1 || comp[start] != usize::MAX {
                continue;
            }
            let id = areas.len();
            let mut frontier = vec![start];
            comp[start] = id;
            let mut area = 0u64;
            while let Some(p) = frontier.pop() {
                area += 1;
                let x = p % w;
                let y = p / w;
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let q = ny as usize * w + nx as usize;
                    if mask[q] == 1 && comp[q] == usize::MAX {
                        comp[q] = id;
                        frontier.push(q);
                    }
                }
            }
            areas.push(area);
        }
        for p in 0..len {
            out[p] = match comp[p] {
                usize::MAX => 0,
                id if areas[id] <= u64::from(max_area) => HoleAreaStaging::HOLE_ELIGIBLE,
                _ => HoleAreaStaging::HOLE_INELIGIBLE,
            };
        }
        out
    }

    // ---- Record_tile_center records the correct rows/columns ----

    /// Top-halo reproduction:
    /// canvas 2 wide x 4 high, ONE tile (tile 0,2 size 2x2) whose work rect
    /// is the full canvas (0,0,2,4) — the tile has a TOP HALO of 2 rows.
    /// Coverage: work rows 0,1 covered (1), work rows 2,3 holes (0) => a
    /// 4-pixel hole at canvas y=2..4. At max_area=1 every staged hole pixel
    /// must be HOLE_INELIGIBLE. The starting implementation read work rows
    /// 0..2 for the center rows (the top halo), so the hole was never
    /// recorded and everything reported eligible.
    ///
    /// Coverage diagram (work == canvas here; C=covered, h=hole):
    /// ```text
    /// canvas y=0  C C   <- tile's top halo (work row 0)
    /// canvas y=1  C C   <- tile's top halo (work row 1)
    /// canvas y=2  h h   <- tile CENTER row 0  (4-px hole component)
    /// canvas y=3  h h   <- tile CENTER row 1
    /// ```
    #[test]
    fn s1_two_by_four_top_halo_reproduction() {
        let chunk = crate::render::RenderChunk {
            tile_x0: 0,
            tile_y0: 2,
            tile_w: 2,
            tile_h: 2,
            work_x0: 0,
            work_y0: 0,
            work_w: 2,
            work_h: 4,
        };
        let mut staging = HoleAreaStaging::new(2, 4);
        staging.record_tile_center(&chunk, 2, &[1, 1, 1, 1, 0, 0, 0, 0]);

        // Raw staging BEFORE classification: exactly the canvas rows 2..4
        // (the tile's center rows) are holes; the halo rows 0..1 and the
        // already-covered work rows stay covered.
        assert_eq!(staging.raw_mask(), &[0, 0, 0, 0, 1, 1, 1, 1]);

        staging.classify(1).expect("classified");
        // The 4-px component exceeds max_area=1: every hole pixel stays
        // ineligible.
        for y in 2..4u32 {
            for x in 0..2u32 {
                assert!(
                    !staging.area_eligible(x, y),
                    "({x},{y}) must be ineligible at max_area=1"
                );
                assert_eq!(
                    staging.raw_mask()[(y * 2 + x) as usize],
                    HoleAreaStaging::HOLE_INELIGIBLE
                );
            }
        }
        // The halo rows carry no hole verdicts (covered).
        assert!(staging.area_eligible(0, 0) && staging.area_eligible(1, 1));
    }

    /// Simultaneous nonzero X and Y halo offsets with ASYMMETRIC coverage
    /// (distinct per-row AND per-column structure, offsets differ: x offset
    /// 4, y offset 1) so neither transposition nor offset cancellation can
    /// pass. The staged raw coverage must equal the tile crop of an
    /// independently constructed full-canvas coverage oracle.
    #[test]
    fn s1_asymmetric_halo_offsets_record_both_axes_correctly() {
        let (w, h) = (9u32, 8u32);
        let chunk = crate::render::RenderChunk {
            tile_x0: 5,
            tile_y0: 3,
            tile_w: 3,
            tile_h: 2,
            work_x0: 1,
            work_y0: 2,
            work_w: 7,
            work_h: 5,
        };
        // Deterministic full-canvas coverage oracle: asymmetric in x and y,
        // NOT translation-invariant (so offset cancellation cannot pass).
        let oracle: Vec<u8> = (0..w * h)
            .map(|p| {
                let x = p % w;
                let y = p / w;
                u8::from((x * 5 + y * 3 + (x / 2)) % 7 < 4)
            })
            .collect();
        // The staging records HOLE bits (1 = coverage == 0): invert.
        let oracle_holes: Vec<u8> = oracle.iter().map(|&c| u8::from(c == 0)).collect();
        let mut work = vec![0u8; (chunk.work_w * chunk.work_h) as usize];
        for wy in chunk.work_y0..chunk.work_y0 + chunk.work_h {
            for wx in chunk.work_x0..chunk.work_x0 + chunk.work_w {
                let p = ((wy - chunk.work_y0) * chunk.work_w + (wx - chunk.work_x0)) as usize;
                work[p] = oracle[(wy * w + wx) as usize];
            }
        }
        let mut staging = HoleAreaStaging::new(w, h);
        staging.record_tile_center(&chunk, chunk.work_w, &work);

        // Raw staging == oracle restricted to the tile rect (and only the
        // tile rect was written).
        for y in 0..h {
            for x in 0..w {
                let in_tile = x >= chunk.tile_x0
                    && x < chunk.tile_x0 + chunk.tile_w
                    && y >= chunk.tile_y0
                    && y < chunk.tile_y0 + chunk.tile_h;
                let staged = staging.raw_mask()[(y * w + x) as usize];
                if in_tile {
                    assert_eq!(
                        staged,
                        oracle_holes[(y * w + x) as usize],
                        "({x},{y}) staged hole bit must equal the canvas oracle"
                    );
                } else {
                    assert_eq!(staged, 0, "({x},{y}) outside the tile must be untouched");
                }
            }
        }
        // Transposition defense: staging a TRANSPOSED chunk with the same
        // buffer must NOT reproduce the same staging (the fixture is not
        // symmetric under transposition).
        let t_chunk = crate::render::RenderChunk {
            tile_x0: 3,
            tile_y0: 5,
            tile_w: 2,
            tile_h: 3,
            work_x0: 2,
            work_y0: 1,
            work_w: 5,
            work_h: 7,
        };
        let mut t_work = vec![0u8; (t_chunk.work_w * t_chunk.work_h) as usize];
        for wy in t_chunk.work_y0..t_chunk.work_y0 + t_chunk.work_h {
            for wx in t_chunk.work_x0..t_chunk.work_x0 + t_chunk.work_w {
                let p = ((wy - t_chunk.work_y0) * t_chunk.work_w + (wx - t_chunk.work_x0)) as usize;
                t_work[p] = oracle[(wy * w + wx) as usize];
            }
        }
        let mut t_staging = HoleAreaStaging::new(w, h);
        t_staging.record_tile_center(&t_chunk, t_chunk.work_w, &t_work);
        assert_ne!(
            staging.raw_mask(),
            t_staging.raw_mask(),
            "asymmetric fixture must distinguish transposed recordings"
        );
    }

    /// Top/left clipping (tile at 0,0 with halo), bottom/right clipping
    /// (tile at the canvas edge), and a non-dividing 7x5 canvas with tile 3
    /// — all through the REAL chunk schedule, each chunk's staged raw bits
    /// equal to the full-canvas oracle.
    #[test]
    fn s1_clipped_work_rects_and_nondedividing_canvas_match_the_oracle() {
        let oracle = |w: u32, h: u32| -> Vec<u8> {
            (0..w * h)
                .map(|p| {
                    let x = p % w;
                    let y = p / w;
                    u8::from((x * 3 + y * 5 + x * y) % 7 < 3)
                })
                .collect()
        };
        let cases = [
            // (canvas w, h, tile, halo) — top/left clip, bottom/right clip,
            // non-dividing both axes.
            (8u32, 8u32, 4u32, 2u32),
            (8, 8, 4, 3),
            (7, 5, 3, 2),
            (7, 5, 3, 4),
        ];
        for (w, h, tile, halo) in cases {
            let sched =
                crate::render::RenderChunkSchedule::new(w, h, tile, halo).expect("schedule builds");
            let cov = oracle(w, h);
            // The staging records HOLE bits (1 = coverage == 0): invert.
            let hole_bits: Vec<u8> = cov.iter().map(|&c| u8::from(c == 0)).collect();
            let mut staging = HoleAreaStaging::new(w, h);
            for chunk in sched.chunks() {
                let mut work = vec![0u8; (chunk.work_w * chunk.work_h) as usize];
                for wy in chunk.work_y0..chunk.work_y0 + chunk.work_h {
                    for wx in chunk.work_x0..chunk.work_x0 + chunk.work_w {
                        let p =
                            ((wy - chunk.work_y0) * chunk.work_w + (wx - chunk.work_x0)) as usize;
                        work[p] = cov[(wy * w + wx) as usize];
                    }
                }
                staging.record_tile_center(&chunk, chunk.work_w, &work);
            }
            // Work rects of the schedule clamp to the canvas and contain
            // their tiles (the contract record_tile_center relies on).
            for chunk in sched.chunks() {
                assert!(chunk.work_x0 <= chunk.tile_x0);
                assert!(chunk.work_y0 <= chunk.tile_y0);
                assert!(chunk.work_x0 + chunk.work_w <= w);
                assert!(chunk.work_y0 + chunk.work_h <= h);
            }
            assert_eq!(
                staging.raw_mask(),
                hole_bits.as_slice(),
                "staged hole bits must equal the canvas oracle for {w}x{h} tile={tile} halo={halo}"
            );
        }
    }

    /// Multi-tile grid recorded in three different orders (schedule order,
    /// reversed, rotated) — identical staging, equal to the oracle. Then
    /// component decisions below / equal / above each component's area.
    #[test]
    fn s1_recording_order_is_irrelevant_and_threshold_decisions_follow_the_oracle() {
        let (w, h, tile, halo) = (7u32, 5u32, 3u32, 2u32);
        let sched = crate::render::RenderChunkSchedule::new(w, h, tile, halo).expect("schedule");
        let chunks: Vec<_> = sched.chunks().collect();
        assert!(chunks.len() >= 6, "fixture: a real multi-tile grid");
        let cov: Vec<u8> = (0..w * h)
            .map(|p| {
                let x = p % w;
                let y = p / w;
                // Holes: a 2x2 block and an L-shaped 4-px block, the rest
                // covered — asymmetric per row and column.
                let hole = ((1..=2).contains(&x) && y == 1) || (x >= 4 && y >= 3);
                u8::from(!hole)
            })
            .collect();
        let record_all = |order: &[usize]| -> HoleAreaStaging {
            let mut staging = HoleAreaStaging::new(w, h);
            for &ci in order {
                let chunk = &chunks[ci];
                let mut work = vec![0u8; (chunk.work_w * chunk.work_h) as usize];
                for wy in chunk.work_y0..chunk.work_y0 + chunk.work_h {
                    for wx in chunk.work_x0..chunk.work_x0 + chunk.work_w {
                        let p =
                            ((wy - chunk.work_y0) * chunk.work_w + (wx - chunk.work_x0)) as usize;
                        work[p] = cov[(wy * w + wx) as usize];
                    }
                }
                staging.record_tile_center(chunk, chunk.work_w, &work);
            }
            staging
        };
        let orders: Vec<Vec<usize>> = vec![
            (0..chunks.len()).collect(),
            (0..chunks.len()).rev().collect(),
            {
                let mut o: Vec<usize> = (0..chunks.len()).collect();
                o.rotate_left(1);
                o
            },
        ];
        let stagings: Vec<HoleAreaStaging> = orders.iter().map(|o| record_all(o)).collect();
        for s in &stagings[1..] {
            assert_eq!(
                s.raw_mask(),
                stagings[0].raw_mask(),
                "order must not matter"
            );
        }
        // The staging records HOLE bits (1 = coverage == 0).
        let hole_bits: Vec<u8> = cov.iter().map(|&c| u8::from(c == 0)).collect();
        assert_eq!(
            stagings[0].raw_mask(),
            hole_bits.as_slice(),
            "recorded staging must equal the full-canvas oracle"
        );

        // Component decisions below/equal/above each component's area.
        // Components: the 2x1 block at (1..2, 1) [area 2] and the 1x2 block
        // at (4..5? , 3..4) columns — derive them from the oracle instead
        // of trusting the hand count.
        let raw = stagings[0].raw_mask().to_vec();
        let comp_of = |seed: usize| -> u64 {
            let mut seen = vec![false; raw.len()];
            let mut frontier = vec![seed];
            seen[seed] = true;
            let mut n = 0u64;
            while let Some(p) = frontier.pop() {
                n += 1;
                let x = p % w as usize;
                let y = p / w as usize;
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let q = ny as usize * w as usize + nx as usize;
                    if raw[q] == 1 && !seen[q] {
                        seen[q] = true;
                        frontier.push(q);
                    }
                }
            }
            n
        };
        let seed_a = (w + 1) as usize; // first hole pixel of the small block
        let seed_b = (3 * w + 4) as usize; // first hole pixel of the lower block
        assert_eq!(raw[seed_a], 1, "fixture: seed_a is a hole");
        assert_eq!(raw[seed_b], 1, "fixture: seed_b is a hole");
        let (area_a, area_b) = (comp_of(seed_a), comp_of(seed_b));
        assert!(area_a < area_b, "fixture: distinct sized components");
        for max_area in [
            0u32,
            1,
            area_a as u32 - 1,
            area_a as u32,
            area_b as u32 - 1,
            area_b as u32,
            u32::MAX,
        ] {
            let mut s = record_all(&orders[0]);
            s.classify(max_area).expect("classified");
            let expect = oracle_classify(&raw, w as usize, h as usize, max_area);
            assert_eq!(
                s.raw_mask(),
                expect.as_slice(),
                "threshold decisions must match the oracle at max_area={max_area}"
            );
        }
    }

    // ---- Bounded classification, cancellation, allocation honesty ----

    /// Correctness against an independent oracle across topologies:
    /// checkerboard isolated holes, one large connected hole, a long thin
    /// spiral corridor, mixed component sizes, fully covered, fully
    /// uncovered, and zero-sized inputs.
    #[test]
    fn classification_matches_independent_oracle_across_topologies() {
        // Fixture sanity: the spiral is ONE connected thin component (its
        // area is a small fraction of the canvas — a corridor, not a fill).
        {
            let m = spiral_mask(21);
            let hole_px = m.iter().filter(|&&v| v == 1).count();
            let mut seen = vec![false; 21 * 21];
            let mut components = 0usize;
            for start in 0..21 * 21 {
                if m[start] != 1 || seen[start] {
                    continue;
                }
                components += 1;
                let mut frontier = vec![start];
                seen[start] = true;
                while let Some(p) = frontier.pop() {
                    let (x, y) = (p % 21, p / 21);
                    for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                        let nx = x as isize + dx;
                        let ny = y as isize + dy;
                        if nx < 0 || ny < 0 || nx >= 21 || ny >= 21 {
                            continue;
                        }
                        let q = ny as usize * 21 + nx as usize;
                        if m[q] == 1 && !seen[q] {
                            seen[q] = true;
                            frontier.push(q);
                        }
                    }
                }
            }
            assert_eq!(components, 1, "spiral must be one connected component");
            assert!(
                hole_px > 100,
                "spiral must be a substantial corridor network ({hole_px} px)"
            );
            // Thin corridors: no 2x2 all-hole block anywhere.
            for y in 0..20usize {
                for x in 0..20usize {
                    assert!(
                        !(m[y * 21 + x] == 1
                            && m[y * 21 + x + 1] == 1
                            && m[(y + 1) * 21 + x] == 1
                            && m[(y + 1) * 21 + x + 1] == 1),
                        "spiral corridors must be 1 px thin at ({x},{y})"
                    );
                }
            }
        }
        let cases: Vec<(String, u32, u32, Vec<u8>)> = vec![
            (
                "checkerboard-isolated".into(),
                16,
                16,
                (0..16 * 16)
                    .map(|p| u8::from((p / 16 + p % 16) % 2 == 0))
                    .collect(),
            ),
            (
                "one-large-block".into(),
                20,
                20,
                (0..20 * 20)
                    .map(|p| {
                        let (x, y) = (p % 20, p / 20);
                        u8::from((4..16).contains(&x) && (4..16).contains(&y))
                    })
                    .collect(),
            ),
            ("spiral-corridor".into(), 21, 21, spiral_mask(21)),
            (
                "mixed-sizes".into(),
                12,
                9,
                mask_from(
                    12,
                    9,
                    &[
                        (0, 0),
                        (1, 0),
                        (3, 0),
                        (3, 1),
                        (3, 2),
                        (5, 4),
                        (6, 4),
                        (7, 4),
                        (8, 4),
                        (9, 4),
                        (10, 4),
                        (6, 5),
                        (7, 5),
                        (8, 5),
                        (11, 8),
                    ],
                ),
            ),
            ("fully-covered".into(), 6, 4, vec![0u8; 24]),
            ("fully-uncovered".into(), 6, 4, vec![1u8; 24]),
            ("single-covered-pixel".into(), 1, 1, vec![0u8]),
            ("single-hole-pixel".into(), 1, 1, vec![1u8]),
        ];
        for (name, w, h, mask) in cases {
            for max_area in [0u32, 1, 3, 8, 60, u32::MAX] {
                let mut m = mask.clone();
                classify_hole_components_by_area(&mut m, w, h, max_area, None).expect("classified");
                let expect = oracle_classify(&mask, w as usize, h as usize, max_area);
                assert_eq!(
                    m, expect,
                    "topology {name} diverges from the oracle at max_area={max_area}"
                );
            }
        }
        // Zero-sized inputs: trivially classified, mask untouched.
        let mut m: Vec<u8> = Vec::new();
        classify_hole_components_by_area(&mut m, 0, 0, 5, None).expect("classified");
        assert!(m.is_empty());
        let mut m: Vec<u8> = Vec::new();
        classify_hole_components_by_area(&mut m, 5, 0, 5, None).expect("classified");
        let mut m: Vec<u8> = Vec::new();
        classify_hole_components_by_area(&mut m, 0, 5, 5, None).expect("classified");
    }

    /// A 21x21 true 1-px spiral path: rectangular windings inset by two
    /// (1-px corridor, 1-px gap between windings), connected at the
    /// winding corners — one single connected component of long thin
    /// corridors with small BFS wavefronts.
    fn spiral_mask(n: u32) -> Vec<u8> {
        let size = n as usize;
        let mut m = vec![0u8; size * size];
        let mut x0 = 0usize;
        let mut x1 = size - 1;
        let mut y0 = 0usize;
        let mut y1 = size - 1;
        loop {
            // top row of this winding
            for x in x0..=x1 {
                m[y0 * size + x] = 1;
            }
            if y0 == y1 {
                break;
            }
            // right column
            for y in y0 + 1..=y1 {
                m[y * size + x1] = 1;
            }
            if x1 == x0 + 1 {
                break;
            }
            // bottom row (right to left, stopping before the winding's
            // left column at x0+1)
            for x in (x0 + 1..x1).rev() {
                m[y1 * size + x] = 1;
            }
            if y1 == y0 + 1 {
                break;
            }
            // left column of this winding, ending one row above the NEXT
            // winding's top row so the spiral continues inward connected.
            for y in (y0 + 2..y1).rev() {
                m[y * size + x0 + 1] = 1;
            }
            if x0 + 2 > x1 - 2 || y0 + 2 > y1 - 2 {
                break;
            }
            x0 += 2;
            x1 -= 2;
            y0 += 2;
            y1 -= 2;
        }
        m
    }

    /// Deterministic operation-count structural regression (S2 acceptance
    /// 2): MANY isolated holes (checkerboard with 128 components on a
    /// 4096-px canvas) must classify within `c1*canvas + c2*hole_pixels`
    /// mask-cell touches. Under the STARTING implementation the work was
    /// one full-mask scan per component (>= canvas*components); the test
    /// embeds a verbatim transcription of that starting algorithm's touch
    /// count and asserts it exceeds the same bound, so the regression
    /// fails under the old algorithm shape without needing wall time.
    #[test]
    fn classification_work_is_bounded_operation_count_regression() {
        let (w, h) = (64u32, 64u32);
        let p = (w * h) as u64;
        // 128 isolated single-pixel components, checkerboard-placed.
        let mut m = vec![0u8; p as usize];
        let mut placed = 0u64;
        for y in 0..h as usize {
            for x in 0..w as usize {
                if (x + y) % 2 == 0 && (x / 2 + y / 2) % 8 == 0 && placed < 128 {
                    m[y * w as usize + x] = 1;
                    placed += 1;
                }
            }
        }
        assert_eq!(placed, 128, "fixture: 128 isolated components");
        let hole_px: u64 = m.iter().filter(|&&v| v == 1).count() as u64;
        let components = 128u64;

        let (res, ops) = {
            let mut m = m.clone();
            let (res, ops) = classify_hole_components_by_area_counted(&mut m, w, h, 1);
            (res, ops)
        };
        res.expect("classified");
        // Bound: seed scan (<= P) + per-hole-pixel traversal probes
        // (<= 8 touches/pixel/traversal, two traversals) + small per-
        // component constant. Generous slack on both constants so the guard
        // pins the SHAPE (linear), not tuning.
        let bound = 2 * p + 24 * hole_px + 8 * components;
        println!(
            "bounded classifier: canvas={p} holes={hole_px} components={components} ops={ops} bound={bound}"
        );
        assert!(
            ops <= bound,
            "classification work {ops} exceeds the linear bound {bound}"
        );

        // The STARTING algorithm (the original
        // classifier): after EVERY component it re-scanned the full mask to
        // replace FLOOD_MARK — ops >= P * components for this fixture.
        let old_ops = starting_impl_touch_count(&m, w, h);
        println!(
            "starting per-component-full-scan transcription: ops={old_ops} (= canvas x components shape)"
        );
        assert!(
            old_ops >= p * components,
            "fixture sanity: the starting shape must exceed the linear bound"
        );
        assert!(
            old_ops > bound,
            "the starting algorithm must FAIL this same regression bound"
        );
    }

    /// Touch count of the original implementation: per component, a flood pass +
    /// a FULL-mask `FLOOD_MARK` replacement scan.
    fn starting_impl_touch_count(raw_mask: &[u8], w: u32, h: u32) -> u64 {
        let mut mask = raw_mask.to_vec();
        let len = (w as usize) * (h as usize);
        let mut touches = 0u64;
        let w = w as usize;
        let h = h as usize;
        const FLOOD_MARK: u8 = 4;
        for start in 0..len {
            touches += 1; // seed scan read
            if mask[start] != 1 {
                continue;
            }
            let mut area = 0u64;
            let mut frontier = vec![start];
            mask[start] = FLOOD_MARK;
            touches += 1;
            while let Some(p) = frontier.pop() {
                area += 1;
                let x = p % w;
                let y = p / w;
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let q = ny as usize * w + nx as usize;
                    touches += 1;
                    if mask[q] == 1 {
                        mask[q] = FLOOD_MARK;
                        touches += 1;
                        frontier.push(q);
                    }
                }
            }
            let _ = area;
            for v in mask.iter_mut() {
                touches += 1;
                if *v == FLOOD_MARK {
                    *v = HoleAreaStaging::HOLE_ELIGIBLE;
                }
            }
        }
        touches
    }

    /// `try_new` dimension guards: zero-sized inputs supported, normal
    /// sizes fine, beyond-bound/overflowing products surface the explicit
    /// error (never a wrapped count, never an aborting allocation).
    #[test]
    fn try_new_dimension_guards_and_documented_failure_modes() {
        // Zero-sized inputs are supported (empty staging).
        let s = HoleAreaStaging::try_new(0, 0).expect("0x0 supported");
        assert_eq!(s.dims(), (0, 0));
        assert!(s.raw_mask().is_empty());
        assert!(HoleAreaStaging::try_new(5, 0).is_ok());
        assert!(HoleAreaStaging::try_new(0, 5).is_ok());
        // A realistic size allocates.
        let s = HoleAreaStaging::try_new(1024, 1024).expect("1 MiP fine");
        assert_eq!(s.raw_mask().len(), 1024 * 1024);
        // Beyond the documented 4 GiP bound: explicit error.
        let err = HoleAreaStaging::try_new(2, 2_200_000_000).unwrap_err();
        assert_eq!(
            err,
            StagingDimensionsError::PixelCountBeyondBound {
                w: 2,
                h: 2_200_000_000,
                pixels: 4_400_000_000,
                bound: HoleAreaStaging::MAX_STAGING_PIXELS
            }
        );
        // u32::MAX * u32::MAX: fits u64 (checked math), exceeds the bound —
        // explicit error, no wrap (and on 32-bit targets the usize overflow
        // arm fires instead).
        let err = HoleAreaStaging::try_new(u32::MAX, u32::MAX).unwrap_err();
        if usize::MAX as u64 >= u64::from(u32::MAX) * u64::from(u32::MAX) {
            assert!(matches!(
                err,
                StagingDimensionsError::PixelCountBeyondBound { .. }
            ));
        } else {
            assert!(matches!(
                err,
                StagingDimensionsError::PixelCountOverflow { .. }
            ));
        }
        #[cfg(target_pointer_width = "32")]
        {
            // 32-bit: a product beyond usize must hit the overflow arm.
            let err = HoleAreaStaging::try_new(u32::MAX, 4).unwrap_err();
            assert!(matches!(
                err,
                StagingDimensionsError::PixelCountOverflow { .. }
            ));
        }
        // The documented failure modes are stated at the allocation sites:
        // `new`/`vec!` growth abort on OOM (never claimed recoverable);
        // see the module docs table.
        let s = HoleAreaStaging::new(4, 3);
        assert_eq!(s.raw_mask().len(), 12);
    }

    /// Cancellation is a DISTINCT outcome (never an empty-mask success) and
    /// a cancelled classification leaves the mask reset to the all-covered
    /// state; a retry without cancellation succeeds correctly.
    #[test]
    fn cancelled_classification_is_distinct_and_resets_the_mask() {
        let (w, h) = (12u32, 12u32);
        let raw = mask_from(
            w,
            h,
            &[
                // one 2x2 block, three isolated pixels, one 1x3 run
                (0, 0),
                (1, 0),
                (0, 1),
                (1, 1), //
                (5, 5),
                (8, 8),
                (11, 11), //
                (3, 10),
                (4, 10),
                (5, 10),
            ],
        );
        let oracle_at = |max_area: u32, cancel_after: Option<u64>| {
            let mut m = raw.clone();
            let polls = std::cell::Cell::new(0u64);
            // Fires once the poll count passes `cancel_after`
            // (u64::MAX = never fires).
            let fire = || {
                polls.set(polls.get() + 1);
                polls.get() > cancel_after.unwrap_or(u64::MAX)
            };
            let res = classify_hole_components_by_area(&mut m, w, h, max_area, Some(&fire));
            (res, m)
        };

        // Never cancels: succeeds, matches the oracle.
        let (res, m) = oracle_at(2, None);
        res.expect("no-cancel classification succeeds");
        assert_eq!(m, oracle_classify(&raw, w as usize, h as usize, 2));

        // Fires mid-classification (after the first component's traversal
        // started): distinct Err outcome, mask fully reset to covered.
        let (res, m) = oracle_at(2, Some(1));
        assert_eq!(res, Err(ClassificationCancelled));
        assert!(
            m.iter().all(|&v| v == 0),
            "a cancelled classification must leave the mask all-covered"
        );

        // Fires inside the fast path scan (max_area=0): same contract. The
        // 144-cell mask is a single 64K-cell chunk, so the first per-chunk
        // poll must already fire (threshold 0).
        let mut m = raw.clone();
        let polls = std::cell::Cell::new(0u64);
        let fire = || {
            polls.set(polls.get() + 1);
            polls.get() > 0
        };
        let res = classify_hole_components_by_area(&mut m, w, h, 0, Some(&fire));
        assert_eq!(res, Err(ClassificationCancelled));
        assert!(m.iter().all(|&v| v == 0));

        // Cancellation applies to the seed scan even when no holes exist.
        // Only a non-cancelled all-covered scan is a successful empty result.
        let mut m = vec![0u8; 16];
        let res = classify_hole_components_by_area(&mut m, 4, 4, 2, Some(&|| true));
        assert_eq!(res, Err(ClassificationCancelled));
        assert_eq!(
            classify_hole_components_by_area(&mut m, 4, 4, 2, None),
            Ok(())
        );
        assert!(m.iter().all(|&v| v == 0));

        // Retry after a cancellation with the same inputs and no cancel:
        // correct verdicts, identical to a never-cancelled run.
        let (res2, cancelled_mask) = oracle_at(2, Some(1));
        assert_eq!(res2, Err(ClassificationCancelled));
        let (_, retried) = oracle_at(2, None);
        assert_eq!(retried, oracle_classify(&raw, w as usize, h as usize, 2));
        assert_ne!(cancelled_mask, retried, "the cancelled attempt must differ");
    }

    // ---- pre-existing suite (updated for the Result-returning classify) ----

    #[test]
    fn components_below_at_and_above_the_threshold() {
        // A 3-px component, a 4-px component, and a 5-px component on one
        // row (gaps of valid pixels between them).
        let w = 14;
        let h = 1;
        let mut m = mask_from(
            w,
            h,
            &[
                (0, 0),
                (1, 0),
                (2, 0),
                (4, 0),
                (5, 0),
                (6, 0),
                (7, 0),
                (9, 0),
                (10, 0),
                (11, 0),
                (12, 0),
                (13, 0),
            ],
        );
        classify_hole_components_by_area(&mut m, w, h, 4, None).expect("classified");
        assert_eq!(m[0], HoleAreaStaging::HOLE_ELIGIBLE);
        assert_eq!(m[1], HoleAreaStaging::HOLE_ELIGIBLE);
        assert_eq!(m[2], HoleAreaStaging::HOLE_ELIGIBLE);
        // 4-px component: exactly AT the inclusive threshold -> eligible.
        assert_eq!(m[4], HoleAreaStaging::HOLE_ELIGIBLE);
        assert_eq!(m[7], HoleAreaStaging::HOLE_ELIGIBLE);
        // 5-px component: above -> every pixel ineligible.
        for (x, v) in m.iter().enumerate().take(14).skip(9) {
            assert_eq!(*v, HoleAreaStaging::HOLE_INELIGIBLE, "x={x}");
        }
    }

    #[test]
    fn zero_limit_disables_filling_and_max_disables_the_area_gate() {
        let w = 4;
        let h = 1;
        let mut m = mask_from(w, h, &[(0, 0), (1, 0)]);
        classify_hole_components_by_area(&mut m, w, h, 0, None).expect("classified");
        assert_eq!(m[0], HoleAreaStaging::HOLE_INELIGIBLE);
        assert_eq!(m[1], HoleAreaStaging::HOLE_INELIGIBLE);

        let mut m = mask_from(w, h, &[(0, 0), (1, 0)]);
        classify_hole_components_by_area(&mut m, w, h, u32::MAX, None).expect("classified");
        assert_eq!(m[0], HoleAreaStaging::HOLE_ELIGIBLE);
        assert_eq!(m[1], HoleAreaStaging::HOLE_ELIGIBLE);
    }

    #[test]
    fn connectivity_is_four_way_and_border_connected_components_count() {
        // Two diagonal pixels are NOT one component (4-connectivity, same
        // as the diffusion's neighbor structure): at limit 1 both are
        // eligible singletons.
        let w = 3;
        let h = 3;
        let mut m = mask_from(w, h, &[(0, 0), (1, 1)]);
        classify_hole_components_by_area(&mut m, w, h, 1, None).expect("classified");
        assert_eq!(m[0], HoleAreaStaging::HOLE_ELIGIBLE);
        assert_eq!(m[4], HoleAreaStaging::HOLE_ELIGIBLE);

        // A component touching the canvas border counts like any other.
        let mut m = mask_from(w, h, &[(0, 0), (0, 1), (0, 2)]);
        classify_hole_components_by_area(&mut m, w, h, 2, None).expect("classified");
        assert_eq!(m[0], HoleAreaStaging::HOLE_INELIGIBLE);
        assert_eq!(m[3], HoleAreaStaging::HOLE_INELIGIBLE);
        assert_eq!(m[6], HoleAreaStaging::HOLE_INELIGIBLE);
    }

    #[test]
    fn classification_is_deterministic_and_frontier_bounded() {
        let w = 64;
        let h = 64;
        let holes: Vec<(u32, u32)> = (0..64)
            .flat_map(|x| (0..64).map(move |y| (x, y)))
            .filter(|(x, y)| (x + y) % 3 == 0)
            .collect();
        let mut a = mask_from(w, h, &holes);
        let mut b = mask_from(w, h, &holes);
        classify_hole_components_by_area(&mut a, w, h, 100, None).expect("classified");
        classify_hole_components_by_area(&mut b, w, h, 100, None).expect("classified");
        assert_eq!(a, b, "classification must be deterministic");
    }

    #[test]
    fn staging_record_is_order_independent_and_lookup_is_canvas_addressed() {
        // A 4x2 canvas of two tiles; record tile (0,0) 2x2 and tile (2,0)
        // 2x2 in both orders; the staging must match.
        let mut s1 = HoleAreaStaging::new(4, 2);
        let mut s2 = HoleAreaStaging::new(4, 2);
        let chunk0 = crate::render::RenderChunk {
            tile_x0: 0,
            tile_y0: 0,
            tile_w: 2,
            tile_h: 2,
            work_x0: 0,
            work_y0: 0,
            work_w: 2,
            work_h: 2,
        };
        let chunk1 = crate::render::RenderChunk {
            tile_x0: 2,
            work_x0: 2,
            ..chunk0
        };
        // Coverage: work tile 0 (work rect == center, 2x2): left column hole.
        let cov0 = [0u8, 0, 1, 1];
        // Work tile 1: all covered.
        let cov1 = [1u8, 1, 1, 1];
        s1.record_tile_center(&chunk0, 2, &cov0);
        s1.record_tile_center(&chunk1, 2, &cov1);
        s2.record_tile_center(&chunk1, 2, &cov1);
        s2.record_tile_center(&chunk0, 2, &cov0);
        assert_eq!(
            format!("{:?}", s1.mask),
            format!("{:?}", s2.mask),
            "recording order must not matter"
        );
        s1.classify(1).expect("classified");
        // (0,0) and (1,0) are a 2-px component: eligible at limit 1? No —
        // area 2 > 1: ineligible.
        assert!(!s1.area_eligible(0, 0));
        assert!(!s1.area_eligible(1, 0));
        // Covered pixels are "eligible" (the render-time hole test governs).
        assert!(s1.area_eligible(2, 0));
        // Outside the canvas: permissive.
        assert!(s1.area_eligible(99, 99));
    }

    #[test]
    fn staging_classifies_a_large_component_over_the_limit() {
        // 4x1 canvas, all hole: one 4-px component. classify() expects a
        // RAW (0/1) staging, so each threshold gets a fresh staging.
        let chunk_all = crate::render::RenderChunk {
            tile_x0: 0,
            tile_y0: 0,
            tile_w: 4,
            tile_h: 1,
            work_x0: 0,
            work_y0: 0,
            work_w: 4,
            work_h: 1,
        };
        let build = || {
            let mut s = HoleAreaStaging::new(4, 1);
            let cov = [0u8, 0, 0, 0];
            s.record_tile_center(&chunk_all, 4, &cov);
            s
        };
        let mut s = build();
        s.classify(3).expect("classified");
        for x in 0..4 {
            assert!(!s.area_eligible(x, 0), "x={x} must be ineligible");
        }
        let mut s = build();
        s.classify(4).expect("classified");
        for x in 0..4 {
            assert!(s.area_eligible(x, 0), "x={x} must be eligible at 4");
        }
    }
}
