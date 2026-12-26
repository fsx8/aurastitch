//! Hole-fill area-policy integration tests, exercising
//! ONLY the public API (`aurastitch_core::fill::area` +
//! `aurastitch_core::render::RenderChunkSchedule`) from outside the crate.
//!
//! The crate-internal unit suite lives in `fill/area.rs` (14 tests) and
//! `fill/mod.rs` (oracle tests); this file pins the same contracts
//! through the exported API a reviewer can call directly, adds the
//! extreme-halo schedule-arithmetic check and the staging-level cancellation contract through
//! `classify_with_cancel`.
//!
//! The remaining cases (asymmetric X/Y halo offsets, clipping/non-dividing
//! dims/recording orders, staged-vs-oracle + threshold decisions) are covered
//! by the `fill::area::tests::s1_*` unit tests; those are repeated here at
//! integration scope (public API, real schedule) rather than trusted on trust.
//! The production RENDER regression lives in `tests/fill_tile_invariance.rs`
//! (`s1_production_render_regression_*`).

use aurastitch_core::fill::area::{ClassificationCancelled, HoleAreaStaging};

const HOLE_ELIGIBLE: u8 = HoleAreaStaging::HOLE_ELIGIBLE;
const HOLE_INELIGIBLE: u8 = HoleAreaStaging::HOLE_INELIGIBLE;
use aurastitch_core::render::{RenderChunk, RenderChunkSchedule};

/// Deterministic, asymmetric-in-both-axes coverage oracle: NOT
/// translation-invariant and NOT symmetric under transposition, so offset
/// cancellation and axis swaps cannot pass by accident.
fn coverage_oracle(w: u32, h: u32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    (0..w * h)
        .map(|p| {
            let x = p % w;
            let y = p / w;
            u8::from((x * 5 + y * 3 + (x / 2) * y) % 7 < 4)
        })
        .collect()
}

/// Hole bits the staging records: 1 where the coverage oracle is 0.
fn hole_bits_of(coverage: &[u8]) -> Vec<u8> {
    coverage.iter().map(|&c| u8::from(c == 0)).collect()
}

/// Build one chunk's work-rect coverage buffer from the full-canvas oracle.
fn work_coverage_for(chunk: &RenderChunk, canvas: &[u8], w: u32) -> Vec<u8> {
    let mut work = vec![0u8; (chunk.work_w * chunk.work_h) as usize];
    for wy in chunk.work_y0..chunk.work_y0 + chunk.work_h {
        for wx in chunk.work_x0..chunk.work_x0 + chunk.work_w {
            let p = ((wy - chunk.work_y0) * chunk.work_w + (wx - chunk.work_x0)) as usize;
            work[p] = canvas[(wy * w + wx) as usize];
        }
    }
    work
}

/// Independent full-canvas component oracle (per-pixel BFS labeling with an
/// explicit visited map): verdict byte per cell for a raw hole mask.
fn oracle_classify(mask: &[u8], w: usize, h: usize, max_area: u32) -> Vec<u8> {
    let len = w * h;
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
            let (x, y) = (p % w, p / w);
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
    (0..len)
        .map(|p| match comp[p] {
            usize::MAX => 0,
            id if areas[id] <= u64::from(max_area) => HOLE_ELIGIBLE,
            _ => HOLE_INELIGIBLE,
        })
        .collect()
}

// ---- Recording through the public API ----

/// Asymmetric nonzero X AND Y halo offsets with coverage that differs per
/// row AND per column (anti-transposition / anti-offset-cancellation),
/// recorded through the exported staging API. Raw staged hole bits must
/// equal the full-canvas oracle inside the tile rect and stay 0 outside it;
/// a transposed recording of the same fixture must NOT reproduce the same
/// staging.
#[test]
fn s1_asymmetric_halo_offsets_record_both_axes_through_the_pub_api() {
    let (w, h) = (11u32, 9u32);
    let canvas = coverage_oracle(w, h);
    let holes = hole_bits_of(&canvas);
    let chunk = RenderChunk {
        tile_x0: 6,
        tile_y0: 4,
        tile_w: 3,
        tile_h: 2,
        work_x0: 2,
        work_y0: 1,
        work_w: 8,
        work_h: 5,
    };
    assert!(
        chunk.work_x0 > 0 && chunk.work_y0 > 0,
        "fixture: both offsets nonzero"
    );
    let work = work_coverage_for(&chunk, &canvas, w);
    let mut staging = HoleAreaStaging::new(w, h);
    staging.record_tile_center(&chunk, chunk.work_w, &work);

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
                    holes[(y * w + x) as usize],
                    "({x},{y}) staged hole bit must equal the canvas oracle"
                );
            } else {
                assert_eq!(staged, 0, "({x},{y}) outside the tile must be untouched");
            }
        }
    }

    // Transposition defense: the fixture is not symmetric under transposing
    // the chunk, so a transposed recording must differ.
    let t_chunk = RenderChunk {
        tile_x0: 4,
        tile_y0: 6,
        tile_w: 2,
        tile_h: 3,
        work_x0: 1,
        work_y0: 2,
        work_w: 5,
        work_h: 7,
    };
    let t_work = work_coverage_for(&t_chunk, &canvas, w);
    let mut t_staging = HoleAreaStaging::new(w, h);
    t_staging.record_tile_center(&t_chunk, t_chunk.work_w, &t_work);
    assert_ne!(
        staging.raw_mask(),
        t_staging.raw_mask(),
        "asymmetric fixture must distinguish transposed recordings"
    );
}

/// Top/left clipping, bottom/right clipping, non-dividing canvas
/// dimensions, and three different recording orders — through the REAL
/// `RenderChunkSchedule`, every chunk recorded via the public API: the
/// assembled raw staging must equal the full-canvas oracle regardless of
/// order, and then classify to the oracle's verdicts at below / equal /
/// above thresholds.
#[test]
fn s1_clipping_nondedividing_dims_and_orders_match_the_pub_api_oracle() {
    for (w, h, tile, halo) in [(8u32, 8u32, 4u32, 2u32), (7u32, 5u32, 3u32, 4u32)] {
        let sched = RenderChunkSchedule::new(w, h, tile, halo).expect("schedule builds");
        let chunks: Vec<_> = sched.chunks().collect();
        assert!(chunks.len() >= 4, "fixture: multi-tile grid");
        let canvas = coverage_oracle(w, h);
        let holes = hole_bits_of(&canvas);

        let record_all = |order: &[usize]| -> HoleAreaStaging {
            let mut staging = HoleAreaStaging::new(w, h);
            for &ci in order {
                let chunk = &chunks[ci];
                let work = work_coverage_for(chunk, &canvas, w);
                staging.record_tile_center(chunk, chunk.work_w, &work);
            }
            staging
        };
        let mut orders: Vec<Vec<usize>> = vec![(0..chunks.len()).collect()];
        orders.push((0..chunks.len()).rev().collect());
        let mut rotated: Vec<usize> = (0..chunks.len()).collect();
        rotated.rotate_left(2);
        orders.push(rotated);

        let stagings: Vec<HoleAreaStaging> = orders.iter().map(|o| record_all(o)).collect();
        for s in &stagings[1..] {
            assert_eq!(
                s.raw_mask(),
                stagings[0].raw_mask(),
                "order must not matter"
            );
        }
        assert_eq!(
            stagings[0].raw_mask(),
            holes.as_slice(),
            "recorded staging must equal the full-canvas hole-bit oracle ({w}x{h} tile={tile} halo={halo})"
        );

        // Component decisions at below/equal/above thresholds: classify the
        // recorded staging at each max_area and compare to the independent
        // oracle (thresholds derived from the fixture's OWN components).
        let raw = stagings[0].raw_mask().to_vec();
        let comp_area = |seed: usize| -> u64 {
            let mut seen = vec![false; raw.len()];
            let mut frontier = vec![seed];
            seen[seed] = true;
            let mut n = 0u64;
            while let Some(p) = frontier.pop() {
                n += 1;
                let (x, y) = (p % w as usize, p / w as usize);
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
        let first_hole = raw.iter().position(|&v| v == 1).expect("fixture has holes");
        let mut areas: Vec<u64> = {
            let mut seen = vec![false; raw.len()];
            let mut out = Vec::new();
            for start in 0..raw.len() {
                if raw[start] != 1 || seen[start] {
                    continue;
                }
                let mut frontier = vec![start];
                seen[start] = true;
                let mut n = 0u64;
                while let Some(p) = frontier.pop() {
                    n += 1;
                    let (x, y) = (p % w as usize, p / w as usize);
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
                out.push(n);
            }
            let _ = comp_area(first_hole);
            out
        };
        areas.sort();
        areas.dedup();
        let mut thresholds: Vec<u32> = vec![0];
        for &a in &areas {
            thresholds.push(a as u32);
            thresholds.push(a as u32 + 1);
            if a > 1 {
                thresholds.push(a as u32 - 1);
            }
        }
        thresholds.push(u32::MAX);
        for max_area in thresholds {
            let mut s = HoleAreaStaging::new(w, h);
            for chunk in &chunks {
                let work = work_coverage_for(chunk, &canvas, w);
                s.record_tile_center(chunk, chunk.work_w, &work);
            }
            s.classify(max_area).expect("classification succeeds");
            let expect = oracle_classify(&holes, w as usize, h as usize, max_area);
            assert_eq!(
                s.raw_mask(),
                expect.as_slice(),
                "threshold decisions must match the oracle at max_area={max_area} ({w}x{h})"
            );
        }
    }
}

// ---- Cancellation through the staging API ----

/// Cancellation through the PUBLIC staging API (`classify_with_cancel`) is
/// a DISTINCT outcome (never a legitimate empty-mask success), resets the
/// staging to all-covered (never consumable as a valid analysis), and a
/// retry without cancellation produces the oracle's verdicts.
#[test]
fn s2_staging_cancellation_is_distinct_and_retry_succeeds_pub_api() {
    let (w, h) = (16u32, 16u32);
    // Checkerboard holes: MANY components (so the poll budget is exhausted
    // between components) and one 8x8 giant block (the "giant component").
    let mut holes = vec![0u8; (w * h) as usize];
    for y in 0..8u32 {
        for x in 0..8u32 {
            holes[(y * w + x) as usize] = 1;
        }
    }
    for y in 9..16u32 {
        for x in 9..16u32 {
            if (x + y) % 2 == 0 {
                holes[(y * w + x) as usize] = 1;
            }
        }
    }
    let oracle = |max_area: u32| oracle_classify(&holes, w as usize, h as usize, max_area);

    // Seed a staging with the hole bits through the PUBLIC recording path:
    // one chunk whose center crop IS the full canvas (work rect == tile
    // rect == canvas; coverage byte 0 = hole, matching the render's
    // coverage convention).
    let new_staging = || {
        let chunk = RenderChunk {
            tile_x0: 0,
            tile_y0: 0,
            tile_w: w,
            tile_h: h,
            work_x0: 0,
            work_y0: 0,
            work_w: w,
            work_h: h,
        };
        let coverage: Vec<u8> = holes.iter().map(|&v| if v == 1 { 0 } else { 1 }).collect();
        let mut staging = HoleAreaStaging::new(w, h);
        staging.record_tile_center(&chunk, w, &coverage);
        staging
    };

    // Cancel after N polls, N swept from "first poll" upward: at every N
    // the outcome is the distinct Err, the staging is fully reset, and a
    // retry (no cancel) matches the oracle.
    for cancel_after in [0u64, 1, 2, 5, 20] {
        let mut staging = new_staging();
        let polls = std::cell::Cell::new(0u64);
        let fire = || {
            polls.set(polls.get() + 1);
            polls.get() > cancel_after
        };
        let res = staging.classify_with_cancel(3, Some(&fire));
        assert_eq!(
            res,
            Err(ClassificationCancelled),
            "cancel_after={cancel_after}: distinct cancellation outcome"
        );
        assert!(
            staging.raw_mask().iter().all(|&v| v == 0),
            "cancel_after={cancel_after}: cancelled staging reset to all-covered"
        );
        // Retry with a FRESH recording (a classified/reset staging holds
        // verdict/all-covered bytes, not raw hole bits — the classifier's
        // contract takes a raw 0/1 mask, so re-recording is the retry path,
        // exactly like the render's deterministic per-render re-analysis):
        // succeeds and matches the oracle.
        let mut retried = new_staging();
        retried
            .classify_with_cancel(3, None)
            .expect("retry after cancellation must succeed");
        assert_eq!(
            retried.raw_mask(),
            oracle(3).as_slice(),
            "retry verdicts match"
        );
    }

    // Covered pixels are scanned too, so cancellation during that scan
    // stays distinct from a successful classification with no holes.
    let mut staging = HoleAreaStaging::new(4, 4);
    let res = staging.classify_with_cancel(2, Some(&|| true));
    assert_eq!(res, Err(ClassificationCancelled));
    assert!(staging.raw_mask().iter().all(|&v| v == 0));
    assert_eq!(staging.classify_with_cancel(2, None), Ok(()));
    assert!(staging.raw_mask().iter().all(|&v| v == 0));
}

// ---- Schedule/halo arithmetic at extreme values ----

/// A `halo` of `u32::MAX` (the extreme of the declared input domain, e.g.
/// from an extreme `hole_fill.iterations` selection) must produce
/// CLAMPED-to-canvas work rects — never wrapped dimensions — on both
/// schedule constructors, for every chunk; the work-rect invariants
/// `record_tile_center` relies on hold; and recording those chunks into a
/// staging panics nowhere. (Source audit: `render/chunk_schedule.rs`
/// `chunks()` uses `saturating_sub` / `saturating_add(..).min(full)`.)
#[test]
fn s3_extreme_halo_schedule_work_rects_are_clamped_not_wrapped() {
    let (w, h, tile) = (97u32, 61u32, 32u32);
    for halo in [u32::MAX, u32::MAX - 1, 1 << 31, 0] {
        let sched = RenderChunkSchedule::new(w, h, tile, halo).expect("schedule builds");
        for c in sched.chunks() {
            assert!(c.work_x0 <= c.tile_x0 && c.work_y0 <= c.tile_y0);
            assert!(c.work_x0 + c.work_w >= c.tile_x0 + c.tile_w);
            assert!(c.work_y0 + c.work_h >= c.tile_y0 + c.tile_h);
            assert!(
                c.work_x0 + c.work_w <= w && c.work_y0 + c.work_h <= h,
                "work rect must clamp to the canvas at halo={halo}"
            );
            if halo == u32::MAX {
                // Extreme halo: every work rect IS the full canvas.
                assert_eq!((c.work_x0, c.work_y0, c.work_w, c.work_h), (0, 0, w, h));
            }
            // The record path consumes these rects without panicking.
            let mut staging = HoleAreaStaging::new(w, h);
            let work = vec![1u8; (c.work_w * c.work_h) as usize];
            staging.record_tile_center(&c, c.work_w, &work);
        }
        // The pixel-budget constructor: same clamping, band height stays
        // >= 1 and inside the canvas.
        let sched = RenderChunkSchedule::with_pixel_budget(w, h, tile, halo, 4096)
            .expect("budget schedule builds");
        for c in sched.chunks() {
            assert!(c.work_x0 + c.work_w <= w && c.work_y0 + c.work_h <= h);
            assert!(c.tile_h >= 1 && c.tile_w >= 1);
        }
    }
}
