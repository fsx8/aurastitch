use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderPixelLayout {
    Rgba8,
    Rgb16,
    RgbF32,
}

impl RenderPixelLayout {
    pub fn bytes_per_pixel(self) -> u64 {
        match self {
            Self::Rgba8 => 4,
            Self::Rgb16 => 6,
            Self::RgbF32 => 12,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryBudgetRequest {
    pub width: u32,
    pub height: u32,
    pub pixel_layout: RenderPixelLayout,
    pub requested_tile_size: u32,
    pub min_tile_size: u32,
    pub scratch_tiles: u32,
    pub prefer_spill_to_disk: bool,
    pub cap_bytes: Option<u64>,
    /// Concurrent tile workers the render will run (the quality render's
    /// `render_threads`). Each worker holds its own halo-expanded tile
    /// working set, so the estimate scales with this. `0` is treated as `1`
    /// (the historical single-threaded render).
    pub threads: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryBudgetDecision {
    pub cap_bytes: Option<u64>,
    pub requested_tile_size: u32,
    pub effective_tile_size: u32,
    pub spill_to_disk: bool,
    pub estimated_peak_bytes: u64,
    pub within_budget: bool,
    pub reason: String,
}

/// Per-image working-set bytes per work-tile pixel in the quality-render
/// inners: 3x f32 RGB plates + 1x f32 weight + 1x u8 validity.
const BYTES_PER_WORK_PX_PER_IMAGE: u64 = 3 * 4 + 4 + 1;

/// Blend halo assumed by [`plan_memory_budget`] when the caller does not
/// supply one: the mid-band quality-render value (`2^(L+1)` at the typical
/// L~=5). Callers that know their composed halo (multiband levels, feather
/// radius, the fusion halo) should prefer [`plan_memory_budget_with_halo`].
pub const DEFAULT_BUDGET_HALO_PX: u32 = 64;

fn estimate_peak_bytes(
    req: &MemoryBudgetRequest,
    tile: u32,
    spill_to_disk: bool,
    halo_px: u32,
) -> u64 {
    let bpp = req.pixel_layout.bytes_per_pixel();
    let tile = tile.max(1) as u64;
    let scratch_tiles = req.scratch_tiles.max(1) as u64;
    let threads = u64::from(req.threads.max(1));
    let tile_bytes = tile
        .saturating_mul(tile)
        .saturating_mul(bpp)
        .saturating_mul(scratch_tiles)
        .saturating_mul(threads);
    // The quality-render inners warp and blend a halo-expanded work tile
    // ((tile + 2*halo) per edge) and hold one buffer set per image: three
    // f32 RGB plates, one f32 weight plane and one u8 validity plane
    // (17 bytes per work pixel per image). `scratch_tiles` doubles as the
    // per-image count here (callers pass 6-12, the same order as the
    // concurrent image count). Parallel tile workers multiply the whole
    // per-worker set (each holds its own tile of buffers).
    let work_span = tile.saturating_add(2 * u64::from(halo_px));
    let per_image_bytes = work_span
        .saturating_mul(work_span)
        .saturating_mul(BYTES_PER_WORK_PX_PER_IMAGE);
    let working_set = per_image_bytes
        .saturating_mul(scratch_tiles)
        .saturating_mul(threads);
    let output_bytes = if spill_to_disk {
        0
    } else {
        (req.width as u64)
            .saturating_mul(req.height as u64)
            .saturating_mul(bpp)
    };
    // Conservative fixed overhead for row caches + miscellaneous allocations.
    let overhead = 8 * 1024 * 1024;
    tile_bytes
        .saturating_add(working_set)
        .saturating_add(output_bytes)
        .saturating_add(overhead)
}

fn tile_candidates_desc(requested: u32, min_tile: u32) -> Vec<u32> {
    let requested = requested.max(1);
    let min_tile = min_tile.max(1);
    if requested <= min_tile {
        return vec![min_tile];
    }
    let mut out = Vec::new();
    let mut t = requested;
    loop {
        if out.last().copied() != Some(t) {
            out.push(t);
        }
        if t <= min_tile {
            break;
        }
        let next = (t / 2).max(min_tile);
        if next == t {
            break;
        }
        t = next;
    }
    if out.last().copied() != Some(min_tile) {
        out.push(min_tile);
    }
    out
}

/// Plan tile size / spill behavior against an optional RAM cap.
///
/// Advisory heuristic, not an allocator contract: it models the quality
/// render's per-tile working set — the halo-expanded work tile
/// (`(tile + 2*halo)^2`) holding a per-image buffer set (3x f32 RGB plates +
/// f32 weight + u8 validity, [`BYTES_PER_WORK_PX_PER_IMAGE`] bytes per work
/// pixel per image) on top of the tiled output planes (`tile^2 * bpp *
/// scratch_tiles`), the full canvas when not spilling, and a fixed overhead
/// allowance. It exists for fail-fast "this cap cannot fit" guards; a
/// decision that passes is not a memory-safety guarantee.
///
/// The blend halo is assumed to be [`DEFAULT_BUDGET_HALO_PX`]; pass the
/// render's actual composed halo via [`plan_memory_budget_with_halo`] when
/// known (the halo scales the working set quadratically).
pub fn plan_memory_budget(req: MemoryBudgetRequest) -> MemoryBudgetDecision {
    plan_memory_budget_with_halo(req, DEFAULT_BUDGET_HALO_PX)
}

/// [`plan_memory_budget`] with an explicit blend halo in px. `halo_px`
/// should be the quality render's composed halo (multiband `2^(L+1)`,
/// max'ed with the feather radius and the fusion halo); it only sharpens
/// the working-set estimate — the decision structure is identical.
pub fn plan_memory_budget_with_halo(
    req: MemoryBudgetRequest,
    halo_px: u32,
) -> MemoryBudgetDecision {
    let requested = req.requested_tile_size.max(1);
    let min_tile = req.min_tile_size.max(1).min(requested);
    let tiles = tile_candidates_desc(requested, min_tile);
    let spill_order = if req.prefer_spill_to_disk {
        [true, false]
    } else {
        [false, true]
    };

    if let Some(cap) = req.cap_bytes {
        for spill in spill_order {
            for &tile in &tiles {
                let est = estimate_peak_bytes(&req, tile, spill, halo_px);
                if est <= cap {
                    return MemoryBudgetDecision {
                        cap_bytes: Some(cap),
                        requested_tile_size: requested,
                        effective_tile_size: tile,
                        spill_to_disk: spill,
                        estimated_peak_bytes: est,
                        within_budget: true,
                        reason: format!(
                            "cap respected via tile_size={} spill_to_disk={}",
                            tile, spill
                        ),
                    };
                }
            }
        }

        let fallback_tile = min_tile;
        let fallback_spill = true;
        let est = estimate_peak_bytes(&req, fallback_tile, fallback_spill, halo_px);
        MemoryBudgetDecision {
            cap_bytes: Some(cap),
            requested_tile_size: requested,
            effective_tile_size: fallback_tile,
            spill_to_disk: fallback_spill,
            estimated_peak_bytes: est,
            within_budget: false,
            reason: format!(
                "cap too low for minimum tile_size={} (estimated_peak={} bytes)",
                fallback_tile, est
            ),
        }
    } else {
        let spill = req.prefer_spill_to_disk;
        let est = estimate_peak_bytes(&req, requested, spill, halo_px);
        MemoryBudgetDecision {
            cap_bytes: None,
            requested_tile_size: requested,
            effective_tile_size: requested,
            spill_to_disk: spill,
            estimated_peak_bytes: est,
            within_budget: true,
            reason: "no memory cap configured".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(cap_bytes: Option<u64>) -> MemoryBudgetRequest {
        MemoryBudgetRequest {
            width: 8192,
            height: 4096,
            pixel_layout: RenderPixelLayout::Rgba8,
            requested_tile_size: 512,
            min_tile_size: 16,
            scratch_tiles: 10,
            prefer_spill_to_disk: false,
            cap_bytes,
            threads: 1,
        }
    }

    #[test]
    fn no_cap_keeps_requested_tile_size() {
        let d = plan_memory_budget(req(None));
        assert_eq!(d.effective_tile_size, 512);
        assert!(!d.spill_to_disk);
        assert!(d.within_budget);
    }

    #[test]
    fn tight_cap_uses_spill_and_smaller_tiles() {
        let mut r = req(Some(12 * 1024 * 1024));
        r.prefer_spill_to_disk = false;
        let d = plan_memory_budget(r);
        assert!(d.within_budget);
        assert!(d.spill_to_disk);
        assert!(d.effective_tile_size <= 256);
    }

    #[test]
    fn extreme_dimensions_do_not_overflow_and_spill_fits() {
        // A gigapixel-class canvas: 4294967295^2 * 4 bytes would overflow u64
        // without saturating math when not spilling; with spill the estimate
        // is tile-only and the planner must still find a fitting candidate.
        let r = MemoryBudgetRequest {
            width: u32::MAX,
            height: u32::MAX,
            pixel_layout: RenderPixelLayout::RgbF32,
            requested_tile_size: 512,
            min_tile_size: 16,
            scratch_tiles: 12,
            prefer_spill_to_disk: true,
            cap_bytes: Some(64 * 1024 * 1024),
            threads: 1,
        };
        let d = plan_memory_budget(r);
        assert!(d.within_budget, "spill path must fit: {:?}", d);
        assert!(d.spill_to_disk);
        // Non-spilling estimate for the same canvas saturates but must report
        // over-budget rather than falsely fitting.
        let mut r2 = r;
        r2.prefer_spill_to_disk = false;
        let d2 = plan_memory_budget(r2);
        assert!(!d2.within_budget || d2.spill_to_disk);
    }

    #[test]
    fn impossible_cap_reports_not_within_budget() {
        let d = plan_memory_budget(req(Some(1024)));
        assert!(!d.within_budget);
        assert_eq!(d.effective_tile_size, 16);
        assert!(d.spill_to_disk);
    }

    #[test]
    fn halo_grows_the_estimate_and_shrinks_the_fitted_tile() {
        // The halo-expanded work tile dominates the working set, so a bigger
        // modeled halo must raise the estimate and can push a tight cap from
        // "fits at a mid tile" to "cannot fit at all" (the estimate is
        // advisory: the fallback still reports honestly).
        let r = req(Some(12 * 1024 * 1024));
        let small = plan_memory_budget_with_halo(r, 8);
        let large = plan_memory_budget_with_halo(r, 128);
        assert!(
            large.estimated_peak_bytes > small.estimated_peak_bytes,
            "halo 128 estimate {} must exceed halo 8 estimate {}",
            large.estimated_peak_bytes,
            small.estimated_peak_bytes
        );
        assert!(large.effective_tile_size <= small.effective_tile_size);
        assert!(small.within_budget);
        assert!(!large.within_budget);
    }

    #[test]
    fn threads_multiply_the_estimate_and_shrink_the_fitted_tile() {
        // Parallel tile workers each hold their own tile working set. With
        // no cap the requested tile stays fixed and the estimate strictly
        // grows; under a tight cap, four workers cannot fit what one worker
        // fits (the planner answers with a smaller tile, a spill, or an
        // honest not-within-budget — the deliberate threads-aware budget).
        let mut single = req(None);
        single.threads = 1;
        let mut four = single;
        four.threads = 4;
        let d1 = plan_memory_budget(single);
        let d4 = plan_memory_budget(four);
        assert_eq!(d1.effective_tile_size, d4.effective_tile_size);
        assert!(
            d4.estimated_peak_bytes > d1.estimated_peak_bytes,
            "4-thread estimate {} must exceed 1-thread estimate {}",
            d4.estimated_peak_bytes,
            d1.estimated_peak_bytes
        );
        // threads = 0 is treated as 1.
        let mut zero = single;
        zero.threads = 0;
        assert_eq!(
            plan_memory_budget(zero).estimated_peak_bytes,
            d1.estimated_peak_bytes
        );
        // Tight cap: what fits one worker does not fit four.
        let mut tight1 = req(Some(12 * 1024 * 1024));
        tight1.threads = 1;
        let mut tight4 = tight1;
        tight4.threads = 4;
        let t1 = plan_memory_budget(tight1);
        let t4 = plan_memory_budget(tight4);
        assert!(t1.within_budget);
        assert!(
            !t4.within_budget
                || t4.effective_tile_size < t1.effective_tile_size
                || t4.spill_to_disk,
            "4 workers must fit worse than 1 under the same cap: {t1:?} vs {t4:?}"
        );
    }
}
