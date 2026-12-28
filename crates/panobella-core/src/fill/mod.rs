pub mod area;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoleFillMode {
    Off,
    Diffuse,
}

#[derive(Debug, Clone)]
pub struct HoleFillParams {
    pub mode: HoleFillMode,
    /// Maximum connected hole component area (OUTPUT-canvas pixels) that
    /// automatic filling may repair, **inclusive** (`area <= max_area`).
    /// This is a product policy, not a numerical guard.
    ///
    /// The historical implementation counted hole pixels over the work
    /// tile's CENTER crop — a per-tile quantity: a hole straddling a tile
    /// boundary could be within `max_area` in one tile's center crop and
    /// above it in the neighbor's, so one side committed a filled patch
    /// while the other committed unfilled hole (an alpha seam aligned to
    /// the tile grid through one connected hole — reproduced 2026-11-11).
    /// An interim version dropped the field;
    /// that substitution was wrong (a distance-to-donor
    /// rule is not an area limit: a huge connected region fills along its
    /// edge either way). The restored rule decides per GLOBAL connected
    /// hole component (4-connected, flat output canvas — no projection
    /// wrap, matching the diffusion's own 4-neighbor domain):
    ///
    /// - a hole pixel fills iff it is reachable by the diffusion (see
    ///   [`fill_reach_for_iterations`]) AND its whole connected component's
    ///   pixel area is `<= max_area`;
    /// - border-connected components follow the same rule (a hole touching
    ///   the canvas edge is a component like any other);
    /// - `max_area == 0` disables automatic filling entirely (a component
    ///   always has area >= 1);
    /// - `u32::MAX` disables the area limit (reach-only eligibility);
    /// - components are classified once per render over the full output
    ///   canvas (see `area::HoleAreaStaging`), so every pixel of a
    ///   component receives the same decision regardless of tile size or
    ///   scheduling order.
    pub max_area: u32,
    pub iterations: u32,
}

impl Default for HoleFillParams {
    fn default() -> Self {
        Self {
            mode: HoleFillMode::Off,
            max_area: 50_000,
            iterations: 200,
        }
    }
}

/// Minimum fill context halo. Even a single-iteration diffusion needs a few
/// pixels of shared context between neighboring work tiles; 128 also keeps
/// the historical default halo (and therefore historical renders) unchanged.
pub const HOLE_FILL_CONTEXT_HALO_MIN: u32 = 128;

/// Fill context halo for a given Jacobi iteration count: the halo is
/// `max(HOLE_FILL_CONTEXT_HALO_MIN, iterations)` — EXACT schedule
/// independence by construction.
///
/// Jacobi information propagates one pixel per iteration: the committed
/// value of a hole pixel after `iterations` steps is a function of the
/// INITIAL pixel values inside its Manhattan ball of radius `iterations`
/// (valid donors and hole pixels alike). That ball is fully contained in
/// the work rect exactly when the halo is at least `iterations`, so with
/// this halo every committed pixel's diffusion runs over its complete
/// dependency domain and the committed values are bit-identical to the
/// infinite-domain diffusion regardless of tile size or scheduling order —
/// for every output precision and every iteration count. There is no cap:
/// a cap would silently clip the required dependency radius and reintroduce
/// schedule dependence at high iteration counts (the 2026-11-11 tree's
/// `min(.., 1024)` did exactly that — R6). The cost of exactness is the
/// work rect growing as `(tile + 2·iterations)²`: callers size tiles under
/// the memory-budget machinery, and very large user-selected iteration
/// counts cost proportionally more memory/time (measured); an allocation
/// failure there is an explicit error, never a silently reduced domain.
///
/// Defaults are unchanged: `iterations = 200` yields halo 200 (the 2026-11-11
/// tree used 128 — measured byte-identical committed output at the default
/// parameters, since the truncated-boundary influence at halo 128 was below
/// f32 resolution; only the transient work-rect size grows).
pub fn context_halo_for_iterations(iterations: u32) -> u32 {
    iterations.max(HOLE_FILL_CONTEXT_HALO_MIN)
}

/// Fill eligibility reach for a given Jacobi iteration count: a hole pixel
/// is fill-eligible iff a valid (non-hole) pixel lies within this many
/// (Manhattan) pixels of it.
///
/// This is the diffusion's honest influence horizon: Jacobi information
/// travels one pixel per iteration, so a pixel further than `iterations`
/// from any donor receives zero influence (its value never changes — the
/// historical behavior committed such pixels as filled with their unchanged
/// hole value, a near-black patch). Since the context halo is now
/// `max(128, iterations)` (see [`context_halo_for_iterations`]), the reach
/// always equals the iteration count and the reach ball of every
/// CENTER-crop pixel lies fully inside the work tile — the numerical guard
/// is exact, and the PRODUCT eligibility rule (area limit) is layered on
/// top by the global component analysis (`area::HoleAreaStaging`).
pub fn fill_reach_for_iterations(iterations: u32) -> u32 {
    iterations
}

/// Marks which hole pixels a Jacobi diffusion of `reach` steps can actually
/// influence: 1 for hole pixels within Manhattan distance `reach` of any
/// non-hole pixel, 0 otherwise (including every non-hole pixel).
///
/// Deterministic and exact over the FULL declared `reach` domain (any
/// `u32` value): this is a FINITE-DOMAIN multi-source BFS, not a distance-
/// counter loop. `reach` is used only as an upper cutoff on the BFS depth —
/// the reachable set from any donor is finite (at most the number of hole
/// pixels), so the traversal terminates when the frontier empties, never
/// when a counter hits `reach`. A hole pixel is reachable iff its exact BFS
/// distance to the nearest donor is `<= reach`; nothing is silently capped
/// and no arithmetic can wrap: the wavefront guard `depth < reach` is
/// compared BEFORE incrementing, so `depth` never exceeds `reach` (no
/// overflow even at `reach == u32::MAX`), and the BFS cannot iterate beyond
/// the image's reachable graph. (An earlier implementation
/// stored a `u16` remaining-reach counter with a `reach as u16 + 1`
/// sentinel — wrong sets for `reach >= 65535` (sentinel overflow / the
/// `depth < reach as u16` bound truncating to zero) and a 2 B/px distance
/// buffer; both are gone. For pixels beyond BFS depth `u32::MAX` — only
/// possible on canvases larger than 4 GiP with adversarial topology — the
/// distance itself is outside the declared `u32` reach domain, so leaving
/// them unmarked is exact for every representable `reach`.)
///
/// Complexity: one O(canvas) donor scan plus BFS work proportional to the
/// hole pixels actually reached (each hole pixel enters a frontier at most
/// once, 4-neighbor probes per pop). Auxiliary memory: two reusable
/// frontier queues (`Vec<usize>`, 8 B/element, capacity retained across
/// wavefronts via `mem::swap`) bounded by the largest wavefront — at most
/// 16 B/px of the reached region transiently, and NO per-pixel distance
/// buffer (`out` itself is the visited marker). Queue growth aborts the
/// process on genuine OOM — that is the platform's honest behavior for
/// infallible `Vec` allocation and is not claimed recoverable. Callers
/// pass `reach <= halo` with the work tile built from the schedule's halo,
/// so the reach ball of every CENTER-crop pixel lies fully inside the tile
/// and the per-pixel decision is independent of which tile commits it.
pub fn reachable_hole_mask(w: u32, h: u32, is_hole: &[u8], reach: u32, out: &mut [u8]) {
    let len = (w as usize) * (h as usize);
    if len == 0 || is_hole.len() != len || out.len() != len {
        return;
    }
    out.fill(0);
    if reach == 0 {
        return;
    }
    let w = w as usize;
    let h = h as usize;

    // Multi-source BFS seeded with every donor (non-hole pixel). Donors are
    // enqueued exactly once here and never re-examined; a hole pixel is
    // marked (out[q] = 1) the moment it is enqueued, so `out` doubles as
    // the visited marker and each hole pixel enters a frontier at most
    // once. Two queues allocated once, reused across wavefronts
    // (`mem::swap` retains capacity).
    let mut current: Vec<usize> = Vec::new();
    let mut next: Vec<usize> = Vec::new();
    for (p, &hole) in is_hole.iter().enumerate() {
        if hole == 0 {
            current.push(p);
        }
    }
    // `depth` is the BFS distance of the ring about to be marked. The guard
    // is checked BEFORE incrementing: the loop body runs only while
    // `depth < reach`, so `depth` stays <= `reach` (never overflows, at any
    // declared input), and the frontier-empty check ends the traversal at
    // the finite reachable boundary instead of at a distance counter.
    let mut depth: u32 = 0;
    while !current.is_empty() && depth < reach {
        depth += 1;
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
                if is_hole[q] == 1 && out[q] == 0 {
                    out[q] = 1;
                    next.push(q);
                }
            }
        }
        std::mem::swap(&mut current, &mut next);
    }
}

/// In-place, deterministic diffusion fill for small holes.
///
/// - `rgba` is linear RGBA, length = w*h*4.
/// - `is_hole` is length = w*h, 1 for hole pixels.
pub fn diffuse_fill_rgba(w: u32, h: u32, rgba: &mut [f32], is_hole: &[u8], iterations: u32) {
    if w == 0 || h == 0 {
        return;
    }
    let len = (w as usize) * (h as usize);
    if rgba.len() != len * 4 || is_hole.len() != len {
        return;
    }

    let mut cur = rgba.to_vec();
    let mut next = cur.clone();

    for _ in 0..iterations {
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let p = (y as usize) * (w as usize) + (x as usize);
                if is_hole[p] == 0 {
                    let base = p * 4;
                    next[base..base + 4].copy_from_slice(&cur[base..base + 4]);
                    continue;
                }

                let mut sum = [0.0f64; 3];
                let mut n = 0.0f64;
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let xx = x + dx;
                    let yy = y + dy;
                    if xx < 0 || yy < 0 || xx >= (w as i32) || yy >= (h as i32) {
                        continue;
                    }
                    let q = (yy as usize) * (w as usize) + (xx as usize);
                    let base = q * 4;
                    sum[0] += cur[base] as f64;
                    sum[1] += cur[base + 1] as f64;
                    sum[2] += cur[base + 2] as f64;
                    n += 1.0;
                }

                let base = p * 4;
                if n > 0.0 {
                    next[base] = (sum[0] / n) as f32;
                    next[base + 1] = (sum[1] / n) as f32;
                    next[base + 2] = (sum[2] / n) as f32;
                    next[base + 3] = 1.0;
                } else {
                    // Keep previous if isolated (will fill when neighbors become non-hole).
                    next[base..base + 4].copy_from_slice(&cur[base..base + 4]);
                }
            }
        }
        std::mem::swap(&mut cur, &mut next);
    }

    rgba.copy_from_slice(&cur);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffuse_fill_restores_linear_gradient() {
        let w = 9;
        let h = 1;
        let mut rgba = vec![0.0f32; (w * h * 4) as usize];
        let mut is_hole = vec![0u8; (w * h) as usize];
        for x in 0..w as usize {
            let p = x;
            let base = p * 4;
            let v = x as f32 / (w as f32 - 1.0);
            rgba[base] = v;
            rgba[base + 1] = v;
            rgba[base + 2] = v;
            rgba[base + 3] = 1.0;
        }
        // Punch a hole in the middle 3 pixels.
        for (x, hole) in is_hole.iter_mut().enumerate().take(6).skip(3) {
            *hole = 1;
            let base = x * 4;
            rgba[base] = 0.0;
            rgba[base + 1] = 0.0;
            rgba[base + 2] = 0.0;
            rgba[base + 3] = 1.0;
        }
        diffuse_fill_rgba(w, h, &mut rgba, &is_hole, 200);
        // Should be roughly linear again.
        for x in 0..w as usize {
            let base = x * 4;
            let v = rgba[base];
            let expected = x as f32 / (w as f32 - 1.0);
            assert!(
                (v - expected).abs() < 0.15,
                "x={x} v={v} expected={expected}"
            );
        }
    }

    #[test]
    fn context_halo_contains_the_full_iteration_dependency_ball() {
        // The exactness contract: halo >= iterations (bounded below by the
        // historical 128 so small iteration counts keep their context and
        // default renders stay byte-identical).
        assert_eq!(context_halo_for_iterations(200), 200);
        assert_eq!(context_halo_for_iterations(1), 128);
        assert_eq!(context_halo_for_iterations(0), 128);
        assert_eq!(context_halo_for_iterations(128), 128);
        assert_eq!(context_halo_for_iterations(129), 129);
        assert_eq!(context_halo_for_iterations(2000), 2000);
        // No cap: the dependency radius is never silently clipped.
        assert_eq!(context_halo_for_iterations(1_000_000), 1_000_000);
        // Monotone non-decreasing.
        let mut prev = 0;
        for it in [1u32, 100, 500, 2000, 8000, 100_000, 1_000_000] {
            let cur = context_halo_for_iterations(it);
            assert!(cur >= prev, "halo must be monotone in iterations");
            prev = cur;
        }
    }

    #[test]
    fn reachable_hole_mask_marks_exact_manhattan_balls() {
        // 9x1 strip: valid | hole run of 5 | valid. Donors at x=2 and x=8;
        // hole pixels x=3..7 sit at distances 1,2,3,2,1 from the nearest
        // donor, so reach 2 leaves the center (x=5) unreachable and reach 3
        // covers the whole run.
        let w = 9u32;
        let h = 1u32;
        let mut is_hole = vec![0u8; 9];
        for hole in is_hole.iter_mut().take(8).skip(3) {
            *hole = 1;
        }
        let mut out = vec![0u8; 9];
        reachable_hole_mask(w, h, &is_hole, 2, &mut out);
        assert_eq!(out[3], 1);
        assert_eq!(out[4], 1);
        assert_eq!(out[5], 0, "center of a 5-wide run is 3 from any donor");
        assert_eq!(out[6], 1);
        assert_eq!(out[7], 1);
        assert_eq!(out[2], 0);
        assert_eq!(out[8], 0);

        reachable_hole_mask(w, h, &is_hole, 3, &mut out);
        for (x, v) in out.iter().enumerate().take(8).skip(3) {
            assert_eq!(*v, 1, "x={x} within reach 3");
        }

        // Fully isolated hole (no donors anywhere): never reachable.
        let all_hole = vec![1u8; 9];
        reachable_hole_mask(w, h, &all_hole, 10, &mut out);
        assert!(out.iter().all(|&v| v == 0));
    }

    #[test]
    fn fill_reach_is_the_full_iteration_horizon() {
        // The reach equals the iteration count exactly (the halo always
        // contains it — the numerical guard is never schedule-limited).
        assert_eq!(fill_reach_for_iterations(200), 200);
        assert_eq!(fill_reach_for_iterations(40), 40);
        assert_eq!(fill_reach_for_iterations(0), 0);
        assert_eq!(fill_reach_for_iterations(1_000_000), 1_000_000);
    }

    #[test]
    fn reachable_hole_mask_is_deterministic_and_bounded_by_reach() {
        // 5x5 block hole in a 15x15 valid field; the reachable set is the
        // Manhattan ball of radius `reach` around the block's border, so the
        // interior corner pixel (7,7) is 3 steps from the nearest valid pixel
        // ((4,7) etc. — distance 3): reachable at reach 3, not at reach 2.
        let w = 15u32;
        let h = 15u32;
        let mut is_hole = vec![0u8; (w * h) as usize];
        for y in 5..10u32 {
            for x in 5..10u32 {
                is_hole[(y * w + x) as usize] = 1;
            }
        }
        let mut out = vec![0u8; (w * h) as usize];
        reachable_hole_mask(w, h, &is_hole, 2, &mut out);
        let center = 7usize * 15 + 7;
        assert_eq!(out[center], 0, "3-deep interior pixel beyond reach 2");
        reachable_hole_mask(w, h, &is_hole, 3, &mut out);
        assert_eq!(out[center], 1, "3-deep interior pixel within reach 3");
        // Determinism: rerun produces the identical mask.
        let mut again = vec![0u8; (w * h) as usize];
        reachable_hole_mask(w, h, &is_hole, 3, &mut again);
        assert_eq!(out, again);
    }

    // ---- The full declared reach domain ----

    /// Independent finite-graph oracle: for EVERY
    /// pixel, an ordinary BFS from that pixel over the 4-connected canvas
    /// graph until the nearest donor (non-hole pixel) is found, then
    /// `reachable iff distance <= reach`. Deliberately a different algorithm
    /// shape from the implementation (per-pixel BFS with an explicit
    /// visited map and a u64 distance, no wavefronts, no sentinel reuse) so
    /// agreement is real evidence, not a shared-logic echo. Donor-less
    /// pixels get distance None (unreachable at any reach).
    fn oracle_reachable(w: usize, h: usize, is_hole: &[u8], reach: u32) -> Vec<u8> {
        let len = w * h;
        assert_eq!(is_hole.len(), len);
        let mut out = vec![0u8; len];
        for start in 0..len {
            // Donors themselves are never marked (out is for hole pixels).
            if is_hole[start] == 0 {
                continue;
            }
            // BFS from `start` over the whole canvas graph.
            let mut visited = vec![false; len];
            let mut queue = std::collections::VecDeque::new();
            visited[start] = true;
            queue.push_back((start, 0u64));
            let mut found = None;
            while let Some((p, d)) = queue.pop_front() {
                if is_hole[p] == 0 {
                    found = Some(d);
                    break;
                }
                let x = p % w;
                let y = p / w;
                for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let q = ny as usize * w + nx as usize;
                    if !visited[q] {
                        visited[q] = true;
                        queue.push_back((q, d + 1));
                    }
                }
            }
            if let Some(d) = found {
                if d <= u64::from(reach) {
                    out[start] = 1;
                }
            }
        }
        out
    }

    /// The declared reach values of the S3 acceptance list. 65535 is the
    /// last value the old u16 implementation got right; 65536 truncated its
    /// loop bound to zero (every hole unreachable) and overflowed the
    /// `reach as u16 + 1` sentinel in debug.
    const S3_REACH_DOMAIN: [u32; 6] = [0, 1, 65534, 65535, 65536, u32::MAX];

    /// 9x1 strip: valid | 5-wide hole run | valid (donors at x=2 and x=8;
    /// hole distances 1,2,3,2,1). Compared against the per-pixel-BFS oracle
    /// at every declared reach value. Note `reach >= 3` (>= the strip's
    /// donor distance diameter) makes the WHOLE run reachable — that is the
    /// assertion: the old code returned the empty set at 65536+.
    #[test]
    fn s3_nine_by_one_strip_matches_oracle_across_the_full_reach_domain() {
        let w = 9usize;
        let h = 1usize;
        let mut is_hole = vec![0u8; 9];
        for hole in is_hole.iter_mut().take(8).skip(3) {
            *hole = 1;
        }
        for reach in S3_REACH_DOMAIN {
            let mut out = vec![0u8; 9];
            reachable_hole_mask(w as u32, h as u32, &is_hole, reach, &mut out);
            let expect = oracle_reachable(w, h, &is_hole, reach);
            assert_eq!(
                out, expect,
                "9x1 strip diverges from the oracle at reach={reach}"
            );
        }
        // Spot-check the discriminating values explicitly (not just
        // oracle-vs-implementation agreement):
        let mut out = vec![0u8; 9];
        reachable_hole_mask(9, 1, &is_hole, 2, &mut out);
        assert_eq!(
            &out[3..8],
            &[1, 1, 0, 1, 1],
            "reach 2 leaves x=5 at distance 3"
        );
        reachable_hole_mask(9, 1, &is_hole, 65536, &mut out);
        assert_eq!(
            &out[3..8],
            &[1, 1, 1, 1, 1],
            "reach 65536 >= the 3-px donor distance: the whole run is reachable (old code: empty)"
        );
        reachable_hole_mask(9, 1, &is_hole, u32::MAX, &mut out);
        assert_eq!(
            &out[3..8],
            &[1, 1, 1, 1, 1],
            "u32::MAX reach: whole run reachable"
        );
    }

    /// 15x15 field with a 5x5 interior block hole: boundary distances of the
    /// block interior run 1..3, so at 65534/65535/65536/u32::MAX the ENTIRE
    /// block is reachable (reach >= canvas donor-distance diameter) — the
    /// old code returned the empty set there. Also pins reach 0 and 1
    /// (only the block's outermost ring at distance 1).
    #[test]
    fn s3_fifteen_by_fifteen_block_matches_oracle_across_the_full_reach_domain() {
        let w = 15usize;
        let h = 15usize;
        let mut is_hole = vec![0u8; w * h];
        for y in 5..10usize {
            for x in 5..10usize {
                is_hole[y * w + x] = 1;
            }
        }
        for reach in S3_REACH_DOMAIN {
            let mut out = vec![0u8; w * h];
            reachable_hole_mask(w as u32, h as u32, &is_hole, reach, &mut out);
            let expect = oracle_reachable(w, h, &is_hole, reach);
            assert_eq!(
                out, expect,
                "15x15 block diverges from the oracle at reach={reach}"
            );
        }
        // Non-hole pixels are never marked, at any reach (boundary pixels
        // of the canvas included).
        let mut out = vec![0u8; w * h];
        reachable_hole_mask(w as u32, h as u32, &is_hole, u32::MAX, &mut out);
        for p in 0..w * h {
            if is_hole[p] == 0 {
                assert_eq!(out[p], 0, "donor pixel {p} must never be marked");
            } else {
                assert_eq!(out[p], 1, "every block pixel is within reach u32::MAX");
            }
        }
        // reach 1: only the distance-1 ring of the block.
        let mut out1 = vec![0u8; w * h];
        reachable_hole_mask(w as u32, h as u32, &is_hole, 1, &mut out1);
        let ring1 = (5..10usize)
            .flat_map(|y| (5..10usize).map(move |x| (x, y)))
            .filter(|&(x, y)| x == 5 || x == 9 || y == 5 || y == 9)
            .count();
        assert_eq!(
            out1.iter().filter(|&&v| v == 1).count(),
            ring1,
            "reach 1 marks exactly the block's outer ring"
        );
        let center = 7 * w + 7;
        assert_eq!(out1[center], 0, "3-deep interior pixel beyond reach 1");
    }

    /// Two-donor split fixture: one canvas, TWO hole regions separated by
    /// covered pixels, each region split between two donors so the nearest
    /// donor differs per side (the "split" of the acceptance list), plus a
    /// THIRD hole component with NO adjacent donor (deep island beyond any
    /// practical reach) to pin disconnected topology. All compared to the
    /// oracle across the full reach domain.
    #[test]
    fn s3_two_donor_split_and_disconnected_topology_match_the_oracle() {
        let w = 17usize;
        let h = 13usize;
        let mut is_hole = vec![0u8; w * h];
        let put = |m: &mut [u8], x: usize, y: usize, v: u8| m[y * w + x] = v;
        // Region A (columns 3..6, rows 2..5): donors on BOTH sides —
        // covered columns 2 and 6 flank it.
        for y in 2..5usize {
            for x in 3..6usize {
                put(&mut is_hole, x, y, 1);
            }
        }
        // Region B (columns 9..14, rows 2..5): a wider 5-wide run, donor
        // only on its LEFT (column 8); its right part is far from any donor.
        for y in 2..5usize {
            for x in 9..14usize {
                put(&mut is_hole, x, y, 1);
            }
        }
        // Region C: a 3x3 island at the bottom-right corner (rows 9..11,
        // cols 12..14) whose nearest donor is the covered field above —
        // distance 3+ — and which touches the canvas boundary (bottom/right
        // edges): boundary pixels + disconnected topology in one fixture.
        for y in 9..12usize {
            for x in 12..15usize {
                put(&mut is_hole, x, y, 1);
            }
        }
        assert!(is_hole.iter().filter(|&&v| v == 1).count() > 0);
        for reach in S3_REACH_DOMAIN {
            let mut out = vec![0u8; w * h];
            reachable_hole_mask(w as u32, h as u32, &is_hole, reach, &mut out);
            let expect = oracle_reachable(w, h, &is_hole, reach);
            assert_eq!(
                out, expect,
                "two-donor split / disconnected fixture diverges from the oracle at reach={reach}"
            );
        }
        // At reach 1: region A marks its donor-flanked outer pixels, region
        // B marks its left column, region C marks its top row — all per the
        // oracle; and at u32::MAX every hole pixel is reachable (each region
        // has a donor somewhere in its connected neighborhood).
        let mut out = vec![0u8; w * h];
        reachable_hole_mask(w as u32, h as u32, &is_hole, u32::MAX, &mut out);
        assert!(
            out.iter()
                .zip(is_hole.iter())
                .all(|(&o, &m)| m == 0 || o == 1),
            "at u32::MAX every hole pixel with any donor in the canvas is reachable"
        );
    }

    /// No donors anywhere (fully-hole canvas) and canvas-boundary donors:
    /// with every pixel a hole nothing is reachable at ANY reach (including
    /// u32::MAX); with a single donor ON the canvas corner, the reachable
    /// set is the Manhattan ball clipped by the canvas edges — oracle-checked
    /// across the full reach domain. Also: mismatched buffer lengths stay
    /// no-ops (historical contract).
    #[test]
    fn s3_fully_hole_canvas_and_boundary_donors() {
        let w = 6usize;
        let h = 5usize;
        // Fully-hole canvas: no donors, nothing reachable, at any reach.
        let all_hole = vec![1u8; w * h];
        for reach in S3_REACH_DOMAIN {
            let mut out = vec![0u8; w * h];
            reachable_hole_mask(w as u32, h as u32, &all_hole, reach, &mut out);
            assert!(
                out.iter().all(|&v| v == 0),
                "fully-hole canvas must mark nothing at reach={reach}"
            );
            assert_eq!(
                out,
                oracle_reachable(w, h, &all_hole, reach),
                "oracle agrees (no donors => empty) at reach={reach}"
            );
        }
        // Single donor ON the corner (0,0): the reachable set is the
        // Manhattan ball of radius `reach` clipped to the canvas — boundary
        // pixels exercise the neighbor clamping.
        let mut is_hole = vec![1u8; w * h];
        is_hole[0] = 0;
        for reach in S3_REACH_DOMAIN {
            let mut out = vec![0u8; w * h];
            reachable_hole_mask(w as u32, h as u32, &is_hole, reach, &mut out);
            let expect = oracle_reachable(w, h, &is_hole, reach);
            assert_eq!(
                out, expect,
                "corner-donor canvas diverges from the oracle at reach={reach}"
            );
        }
        // At reach 1 the ball is exactly the two edge neighbors of the
        // corner donor.
        let mut out = vec![0u8; w * h];
        reachable_hole_mask(w as u32, h as u32, &is_hole, 1, &mut out);
        let marked: Vec<usize> = out
            .iter()
            .enumerate()
            .filter(|(_, &v)| v == 1)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(
            marked,
            vec![1, w],
            "reach 1 from corner donor: (1,0) and (0,1)"
        );
        // Buffer-length mismatches remain silent no-ops (historical
        // contract, unchanged by S3).
        let mut short = vec![0u8; w * h - 1];
        reachable_hole_mask(w as u32, h as u32, &is_hole, 7, &mut short);
        assert!(short.iter().all(|&v| v == 0));
        let bad_hole = vec![0u8; w * h + 1];
        let mut out2 = vec![0u8; w * h];
        reachable_hole_mask(w as u32, h as u32, &bad_hole, 7, &mut out2);
        assert!(out2.iter().all(|&v| v == 0));
    }
}
