//! Public entry points of the tile render, one per output depth and tile
//! selection.

use std::collections::BTreeMap;

use image::DynamicImage;

use crate::photometric::exposure::ExposureResult;
use crate::photometric::vignetting::VignettingResult;
use crate::render::{MaskImage, TiledOutput};
use crate::seam::SeamMap;
use crate::types::CameraPose;
use crate::Error;

use super::diagnostics::QualityRenderDiagnostics;
use super::output::QualityOutput;
use super::params::QualityRenderParams;
use super::render::render_quality_to_output_inner;
use super::tiling::RenderTileId;

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        None,
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_with_diagnostics(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    diagnostics: &mut QualityRenderDiagnostics,
    tile_progress: Option<&mut dyn FnMut(usize, usize)>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        None,
        None,
        None,
        true,
        Some(diagnostics),
        tile_progress,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_filtered(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        Some(tile_filter),
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_filtered_with_diagnostics(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
    diagnostics: &mut QualityRenderDiagnostics,
    tile_progress: Option<&mut dyn FnMut(usize, usize)>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        Some(tile_filter),
        None,
        None,
        true,
        Some(diagnostics),
        tile_progress,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

/// Render a subset of tiles in the provided order, with optional cancellation.
///
/// If `init_output` is true, the output is initialized. If false, the output must already be
/// initialized and match the editor output size; only the requested tiles are updated.
#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_ordered_tiles_with_cancel(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tiles: &[RenderTileId],
    cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    init_output: bool,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        None,
        Some(tiles),
        cancel,
        init_output,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

/// [`render_quality_to_output_ordered_tiles_with_cancel`] plus the GPU/CPU
/// diagnostics sink (the preview tier's ROI-ordered path): identical pixels,
/// but the caller can observe the requested/used/fallback telemetry the same
/// way the whole-output diagnostics variants report it.
///
/// Takes the hole-area eligibility source explicitly: the preview tier passes
/// [`crate::fill::area::HoleAreaSource::ReachOnly`] (a full-canvas analysis
/// pass per viewport update would defeat the region limit — documented
/// preview divergence); whole-output callers use
/// [`crate::fill::area::HoleAreaSource::Auto`].
#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_ordered_tiles_with_cancel_and_diagnostics(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn TiledOutput,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tiles: &[RenderTileId],
    cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    init_output: bool,
    diagnostics: &mut QualityRenderDiagnostics,
    tile_progress: Option<&mut dyn FnMut(usize, usize)>,
    hole_area: crate::fill::area::HoleAreaSource<'_>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(output),
        exposure,
        seam,
        vignetting,
        None,
        Some(tiles),
        cancel,
        init_output,
        Some(diagnostics),
        tile_progress,
        hole_area,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_rgb16(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn crate::render::TiledOutputRgb16,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgb16(output),
        exposure,
        seam,
        vignetting,
        None,
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_rgb16_filtered(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn crate::render::TiledOutputRgb16,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgb16(output),
        exposure,
        seam,
        vignetting,
        Some(tile_filter),
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_rgb_f32(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn crate::render::TiledOutputRgbF32,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::RgbF32(output),
        exposure,
        seam,
        vignetting,
        None,
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_quality_to_output_rgb_f32_filtered(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    output: &mut dyn crate::render::TiledOutputRgbF32,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
) -> Result<(), Error> {
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::RgbF32(output),
        exposure,
        seam,
        vignetting,
        Some(tile_filter),
        None,
        None,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Auto,
    )
}
