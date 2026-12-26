#[derive(Debug, Clone, Copy)]
pub struct GpuWarpVramBudgetRequest {
    pub cap_bytes: Option<u64>,
    pub overhead_bytes: u64,
    /// Bytes required to keep all inputs resident (sum across images) in the chosen representation.
    pub cached_inputs_bytes: u64,
    /// Worst-case per-dispatch input bytes when streaming (max across images).
    pub worst_streaming_input_bytes: u64,
    /// Fixed per-dispatch bytes not accounted for by per-pixel cost.
    pub per_dispatch_fixed_bytes: u64,
    /// Per-output-pixel bytes for all per-dispatch buffers.
    pub per_pixel_bytes: u64,
    /// Requested pixels in the dispatch tile.
    pub requested_pixels: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuWarpInputResidency {
    CacheAll,
    StreamPerDispatch,
}

#[derive(Debug, Clone, Copy)]
pub struct GpuWarpVramBudgetDecision {
    pub cap_bytes: Option<u64>,
    pub overhead_bytes: u64,
    pub residency: GpuWarpInputResidency,
    pub within_budget: bool,
    pub max_dispatch_pixels: u32,
    pub effective_dispatch_pixels: u32,
    pub estimated_peak_bytes: u64,
}

pub fn plan_gpu_warp_vram_budget(req: GpuWarpVramBudgetRequest) -> GpuWarpVramBudgetDecision {
    let requested_pixels = req.requested_pixels.max(1);

    let Some(cap) = req.cap_bytes else {
        return GpuWarpVramBudgetDecision {
            cap_bytes: None,
            overhead_bytes: req.overhead_bytes,
            residency: GpuWarpInputResidency::CacheAll,
            within_budget: true,
            max_dispatch_pixels: u32::MAX,
            effective_dispatch_pixels: requested_pixels,
            estimated_peak_bytes: req
                .cached_inputs_bytes
                .saturating_add(req.per_dispatch_fixed_bytes)
                .saturating_add((requested_pixels as u64).saturating_mul(req.per_pixel_bytes))
                .saturating_add(req.overhead_bytes),
        };
    };

    // Reserve some headroom for wgpu internal allocations / alignment.
    let usable = cap.saturating_sub(req.overhead_bytes);

    let stream_fixed = req
        .worst_streaming_input_bytes
        .saturating_add(req.per_dispatch_fixed_bytes);
    let cache_fixed = req
        .cached_inputs_bytes
        .saturating_add(req.per_dispatch_fixed_bytes);

    let can_stream = stream_fixed < usable;
    let can_cache = cache_fixed < usable;

    // Compute max pixels such that fixed + per_pixel*px <= usable.
    let max_px_stream = if can_stream {
        ((usable - stream_fixed) / req.per_pixel_bytes.max(1)).min(u32::MAX as u64) as u32
    } else {
        0
    };
    let max_px_cache = if can_cache {
        ((usable - cache_fixed) / req.per_pixel_bytes.max(1)).min(u32::MAX as u64) as u32
    } else {
        0
    };

    // Prefer caching if it is feasible at all; it avoids per-tile re-uploads.
    let (residency, max_dispatch_pixels, fixed_bytes) = if can_cache && max_px_cache > 0 {
        (GpuWarpInputResidency::CacheAll, max_px_cache, cache_fixed)
    } else if can_stream && max_px_stream > 0 {
        (
            GpuWarpInputResidency::StreamPerDispatch,
            max_px_stream,
            stream_fixed,
        )
    } else {
        (GpuWarpInputResidency::StreamPerDispatch, 0u32, stream_fixed)
    };

    let within_budget = max_dispatch_pixels > 0;
    let effective_dispatch_pixels = if within_budget {
        requested_pixels.min(max_dispatch_pixels).max(1)
    } else {
        0
    };

    let estimated_peak_bytes = if within_budget {
        fixed_bytes
            .saturating_add((effective_dispatch_pixels as u64).saturating_mul(req.per_pixel_bytes))
            .saturating_add(req.overhead_bytes)
    } else {
        // Report an estimate for the *minimum* feasible dispatch (1 pixel) so callers can
        // surface an actionable message instead of echoing the configured cap.
        fixed_bytes
            .saturating_add(req.per_pixel_bytes.max(1))
            .saturating_add(req.overhead_bytes)
    };

    GpuWarpVramBudgetDecision {
        cap_bytes: Some(cap),
        overhead_bytes: req.overhead_bytes,
        residency,
        within_budget,
        max_dispatch_pixels,
        effective_dispatch_pixels,
        estimated_peak_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_cap_prefers_cache_and_does_not_tile() {
        let d = plan_gpu_warp_vram_budget(GpuWarpVramBudgetRequest {
            cap_bytes: None,
            overhead_bytes: 64,
            cached_inputs_bytes: 10_000,
            worst_streaming_input_bytes: 5_000,
            per_dispatch_fixed_bytes: 100,
            per_pixel_bytes: 32,
            requested_pixels: 256,
        });
        assert!(d.within_budget);
        assert_eq!(d.residency, GpuWarpInputResidency::CacheAll);
        assert_eq!(d.max_dispatch_pixels, u32::MAX);
        assert_eq!(d.effective_dispatch_pixels, 256);
    }

    #[test]
    fn cap_chooses_streaming_when_cache_exceeds() {
        let d = plan_gpu_warp_vram_budget(GpuWarpVramBudgetRequest {
            cap_bytes: Some(10_000),
            overhead_bytes: 1_000,
            cached_inputs_bytes: 20_000,
            worst_streaming_input_bytes: 2_000,
            per_dispatch_fixed_bytes: 100,
            per_pixel_bytes: 32,
            requested_pixels: 256,
        });
        assert!(d.within_budget);
        assert_eq!(d.residency, GpuWarpInputResidency::StreamPerDispatch);
        assert!(d.max_dispatch_pixels > 0);
    }

    #[test]
    fn cap_can_force_tiling_due_to_output_buffers() {
        // Usable = 5000 - 1000 = 4000
        // stream_fixed = 2000 + 100 = 2100
        // remaining = 1900 -> max_px = floor(1900/32)=59
        let d = plan_gpu_warp_vram_budget(GpuWarpVramBudgetRequest {
            cap_bytes: Some(5_000),
            overhead_bytes: 1_000,
            // Force streaming by making caching infeasible.
            cached_inputs_bytes: 10_000,
            worst_streaming_input_bytes: 2_000,
            per_dispatch_fixed_bytes: 100,
            per_pixel_bytes: 32,
            requested_pixels: 256,
        });
        assert!(d.within_budget);
        assert_eq!(d.residency, GpuWarpInputResidency::StreamPerDispatch);
        assert!(d.max_dispatch_pixels <= 59);
        assert_eq!(d.effective_dispatch_pixels, d.max_dispatch_pixels);
    }

    #[test]
    fn cap_too_small_disables_gpu() {
        let d = plan_gpu_warp_vram_budget(GpuWarpVramBudgetRequest {
            cap_bytes: Some(1_000),
            overhead_bytes: 900,
            // Make both caching and streaming infeasible.
            cached_inputs_bytes: 200,
            worst_streaming_input_bytes: 200,
            per_dispatch_fixed_bytes: 50,
            per_pixel_bytes: 32,
            requested_pixels: 16,
        });
        assert!(!d.within_budget);
        assert_eq!(d.max_dispatch_pixels, 0);
    }
}
