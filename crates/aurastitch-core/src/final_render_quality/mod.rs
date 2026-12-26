//! The quality render: warps, blends and encodes the panorama tile by tile.

mod context;
mod detail_pass;
mod diagnostics;
mod entry;
mod gpu_setup;
mod gpu_stages;
#[cfg(feature = "gpu")]
mod gpu_tile;
#[cfg(feature = "gpu")]
mod gpu_warp;
mod gradient_pass;
mod output;
mod panorama;
mod params;
mod plan;
mod render;
mod sample_weight;
mod tile;
mod tile_loop;
mod tiling;
mod warp;
mod warp_cache;

#[cfg(test)]
mod dither_render_tests;
#[cfg(test)]
mod tests;

pub use diagnostics::{
    GpuBlendDiagnostics, GpuPixelStageDiagnostics, GpuWarpDiagnostics, GpuWarpParityDiagnostics,
    QualityRenderDiagnostics,
};
pub use entry::{
    render_quality_to_output, render_quality_to_output_filtered,
    render_quality_to_output_filtered_with_diagnostics,
    render_quality_to_output_ordered_tiles_with_cancel,
    render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics,
    render_quality_to_output_rgb16, render_quality_to_output_rgb16_filtered,
    render_quality_to_output_rgb_f32, render_quality_to_output_rgb_f32_filtered,
    render_quality_to_output_with_diagnostics,
};
pub use panorama::{
    render_quality_panorama, render_quality_panorama_to_output, QualityRenderDebug,
};
pub use params::{
    blend_mode_from_project_str, default_render_threads, effective_seam_enabled,
    seam_enabled_from_str, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable, SeamMode,
    DEFAULT_RENDER_THREADS_CAP,
};
pub use render::compute_hole_area_staging_with_cancel;
pub use tiling::{
    final_render_tile_size_for, mosaic_halo_for_levels, render_workers_for, RenderTileId,
    DEFAULT_FINAL_RENDER_TILE_SIZE, LARGE_TILE_MIN_TILES, SMALL_OUTPUT_FINAL_RENDER_TILE_SIZE,
    WORK_PIXELS_IN_FLIGHT,
};
