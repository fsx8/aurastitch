//! Render targets of every depth and the encoding of finished pixels.

use crate::render::TiledOutput;
use crate::Error;

use super::params::QualityRenderParams;

pub(super) fn encode_rgb_to_u8(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [u8; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_u8(rgb)
}

pub(super) fn encode_rgb_to_u16(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [u16; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_u16(rgb)
}

/// f32 output encoding: identical tonemap + view-transform treatment as the u8/u16
/// paths so all quality variants produce consistent pixels for the same params.
pub(super) fn encode_rgb_to_f32(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [f32; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_f32(rgb)
}

/// The quality render's output target. One driver and one tile body serve
/// every output depth: the 8-bit path owns the GPU blend/pixel stages, the
/// gradient-seam post-pass and the hole-area analysis; the 16-bit and float
/// outputs share everything up to the final per-tile tonemap/encode/write
/// (GPU warp on 16-bit only, as before the merge).
pub(super) enum QualityOutput<'o> {
    Rgba8(&'o mut dyn TiledOutput),
    Rgb16(&'o mut dyn crate::render::TiledOutputRgb16),
    RgbF32(&'o mut dyn crate::render::TiledOutputRgbF32),
}

impl QualityOutput<'_> {
    pub(super) fn is_wide(&self) -> bool {
        !matches!(self, Self::Rgba8(_))
    }

    pub(super) fn init(&mut self, w: u32, h: u32) -> Result<(), crate::render::TiledOutputError> {
        match self {
            Self::Rgba8(o) => o.init(w, h),
            Self::Rgb16(o) => o.init(w, h),
            Self::RgbF32(o) => o.init(w, h),
        }
    }

    pub(super) fn dimensions(&self) -> Option<(u32, u32)> {
        match self {
            Self::Rgba8(o) => o.dimensions(),
            Self::Rgb16(o) => o.dimensions(),
            Self::RgbF32(o) => o.dimensions(),
        }
    }

    pub(super) fn write_tile_rgba8(
        &mut self,
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        data: &[u8],
    ) -> Result<(), crate::render::TiledOutputError> {
        match self {
            Self::Rgba8(o) => o.write_tile_rgba8(x0, y0, w, h, data),
            _ => unreachable!("8-bit tile written to a wide-precision output"),
        }
    }

    /// Tonemap + encode + write the center crop of a linear RGBA work tile
    /// for the 16-bit / float outputs (the 8-bit tail lives in the tile body:
    /// it carries the GPU fused encode and the dither stages). The tonemap
    /// stays CPU here: these outputs have no byte encode to absorb the GPU
    /// kernel's transcendental residual, so their goldens stay exact.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn write_wide_tile(
        &mut self,
        params: &QualityRenderParams,
        output_view: crate::color::ViewTransform,
        rgba: &[f32],
        work_w: u32,
        crop_x: usize,
        crop_y: usize,
        x0: u32,
        y0: u32,
        tw: u32,
        th: u32,
    ) -> Result<(), Error> {
        let pixel = |row: usize, col: usize| {
            let si = ((crop_y + row) * (work_w as usize) + crop_x + col) * 4;
            let mut rgb = [rgba[si], rgba[si + 1], rgba[si + 2]];
            if let Some(tm) = &params.tonemap {
                rgb = crate::hdr::apply_tonemap_to_pixel_with_mode(rgb, tm, params.tonemap_mode);
            }
            rgb
        };
        let px = (tw as usize) * (th as usize);
        match self {
            Self::Rgba8(_) => unreachable!("wide tile written to an 8-bit output"),
            Self::Rgb16(o) => {
                let mut out_tile = vec![0u16; px * 3];
                for row in 0..th as usize {
                    for col in 0..tw as usize {
                        let c =
                            encode_rgb_to_u16(pixel(row, col), params.color_policy, output_view);
                        let di = (row * (tw as usize) + col) * 3;
                        out_tile[di..di + 3].copy_from_slice(&c);
                    }
                }
                o.write_tile_rgb16(x0, y0, tw, th, &out_tile)
            }
            Self::RgbF32(o) => {
                let mut out_tile = vec![0.0f32; px * 3];
                for row in 0..th as usize {
                    for col in 0..tw as usize {
                        let c =
                            encode_rgb_to_f32(pixel(row, col), params.color_policy, output_view);
                        let di = (row * (tw as usize) + col) * 3;
                        out_tile[di..di + 3].copy_from_slice(&c);
                    }
                }
                o.write_tile_rgb_f32(x0, y0, tw, th, &out_tile)
            }
        }
        .map_err(map_tiled_output_error)
    }
}

/// A work window and the committed crop inside it.
#[derive(Clone, Copy)]
pub(super) struct TileWindow {
    pub(super) work_w: u32,
    pub(super) work_h: u32,
    pub(super) crop_x: u32,
    pub(super) crop_y: u32,
    pub(super) x0: u32,
    pub(super) y0: u32,
    pub(super) tw: u32,
    pub(super) th: u32,
}

/// Map output-write failures into core errors, keeping caller-driven
/// cancellation / stop requests structured instead of stringly-typed.
fn map_tiled_output_error(e: crate::render::TiledOutputError) -> Error {
    match e {
        crate::render::TiledOutputError::Cancelled => Error::Cancelled,
        crate::render::TiledOutputError::StoppedEarly => Error::StoppedEarly,
        other => Error::InvalidControlPoints {
            message: format!("tile write failed: {other}"),
        },
    }
}
