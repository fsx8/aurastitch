//! Per-pixel data cost of the initial labeling and the warp grid it uses.

use super::*;

/// Prefer source pixels away from the frame edge before considering local
/// image detail. Unlike `feather_weight`, this stays graded throughout the
/// frame, giving the discrete label solver a spatially coherent prior.
pub(super) fn interior_support(img_w: u32, img_h: u32, x: f64, y: f64) -> f32 {
    if img_w < 2 || img_h < 2 {
        return 0.0;
    }
    let dx = x.min((img_w - 1) as f64 - x).max(0.0);
    let dy = y.min((img_h - 1) as f64 - y).max(0.0);
    let half_short_edge = ((img_w.min(img_h) - 1) as f64 * 0.5).max(1.0);
    (dx.min(dy) / half_short_edge).clamp(0.0, 1.0) as f32
}

pub(super) const INTERIOR_SUPPORT_WEIGHT: f32 = 4.0;

/// Tie-break weight for the Sobel gradient magnitude in the seam data term.
///
/// The data term is deliberately geometric-first (`interior_support`): a
/// source's local gradient must not drive label choice, or the label map
/// follows image texture. But purely geometric costs tie exactly on
/// degenerate inputs (e.g. duplicate cameras projecting identically), which
/// yields uniform label maps with no adjacent pairs for the min-cut refine
/// stage to improve. This epsilon keeps texture strictly as a tie-breaker:
/// it decides only (near-)exact geometric ties and is negligible next to
/// real support differentials.
pub(super) const GRAD_TIE_BREAK_WEIGHT: f32 = 1e-5;

/// Rows per band for the grid-accelerated per-pixel seam loops.
pub(super) const GRID_BAND_ROWS: usize = 64;

/// The render's canvas-aligned warp grid (`render::warp_grid`, ADR-0043) for
/// rows `[y0, y0 + rows)` of an `out_w x out_h` seam canvas, built for the
/// images with `wanted(i)`. Its coverage decision (`source_xy_at` is `Some`)
/// is the exact bounded projection's at every pixel, so the per-pixel seam
/// loops use it to skip images that cannot cover a pixel. Valid only where
/// the source map depends on the output pixel alone ([`seam_grid_valid`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn seam_band_grid(
    ctx: &SeamContext<'_>,
    rots: &[nalgebra::Matrix3<f64>],
    dims: &[(u32, u32)],
    n: usize,
    default_axis: PlaneAxis,
    editor: &crate::panorama::EditorState,
    rot_inv: &nalgebra::Matrix3<f64>,
    (y0, rows): (u32, u32),
    (out_w, out_h): (u32, u32),
    wanted: impl Fn(usize) -> bool,
) -> crate::render::warp_grid::WarpGrid {
    crate::render::warp_grid::WarpGrid::build_subset(
        &crate::render::warp_grid::WarpGridInputs {
            rots,
            cameras: &ctx.cameras[..n],
            dims,
            plane_axis: default_axis.as_str(),
        },
        n,
        wanted,
        0,
        y0,
        out_w,
        rows,
        out_w,
        out_h,
        |x, y| world_direction_for_output_with_editor(editor, rot_inv, x, y),
    )
}

/// No localwarp displacement and no per-pixel parallax plane: the condition
/// under which the render uses the warp grid too.
pub(super) fn seam_grid_valid(ctx: &SeamContext<'_>, has_localwarp: bool) -> bool {
    !has_localwarp && !ctx.parallax.is_some_and(|p| p.enabled())
}

/// Per-label data cost shared by the greedy and watershed initializations:
/// `None` = the source does not visibly cover the output pixel (projection
/// failure or `feather_weight <= 0`), and mask errors propagate. The ICM sweeps
/// keep their own inlined copy of the same term.
pub(super) struct InitCostModel<'a> {
    pub(super) ctx: &'a SeamContext<'a>,
    pub(super) editor: &'a crate::panorama::EditorState,
    pub(super) rgba: &'a [Option<image::RgbaImage>],
    pub(super) grads: &'a [Vec<f32>],
    pub(super) dims: &'a [(u32, u32)],
    pub(super) rots: &'a [nalgebra::Matrix3<f64>],
    pub(super) rot_inv: &'a nalgebra::Matrix3<f64>,
    pub(super) default_axis: PlaneAxis,
    pub(super) depth_hints: Option<&'a crate::parallax::DepthHintAxisMap>,
    pub(super) priorities: Option<&'a [i32]>,
    pub(super) priority_weight: f32,
    pub(super) has_localwarp: bool,
    pub(super) out_w: u32,
    pub(super) out_h: u32,
}

impl InitCostModel<'_> {
    pub(super) fn cost(&self, x: u32, y: u32, i: usize) -> Result<Option<f32>, Error> {
        let plane_axis = axis_for_output_pixel(
            self.ctx.parallax,
            self.default_axis,
            x,
            y,
            self.out_w,
            self.out_h,
            self.depth_hints,
        );
        let wdir = if self.has_localwarp {
            let (dx, dy) = self
                .ctx
                .localwarp
                .and_then(|lw| lw.get(i as u32))
                .map(|m| m.disp_at(x as f64, y as f64))
                .unwrap_or((0.0, 0.0));
            world_direction_for_output_with_editor_f64(
                self.editor,
                self.rot_inv,
                (x as f64) + dx,
                (y as f64) + dy,
            )
        } else {
            world_direction_for_output_with_editor(self.editor, self.rot_inv, x, y)
        };
        self.cost_at(x, y, i, plane_axis, Some(wdir))
    }

    /// [`Self::cost`] with the caller-precomputed pixel-only plane axis and
    /// (no-localwarp) world direction: both are pure functions of the OUTPUT
    /// pixel — label-independent unless `has_localwarp` — so the greedy
    /// label loop computes them once per pixel instead of once per label
    /// (byte-identical; 2026-12-03 render-speed work). `wdir_no_lw` must be
    /// `None` only when `has_localwarp`, in which case it is derived here
    /// per label.
    pub(super) fn cost_at(
        &self,
        x: u32,
        y: u32,
        i: usize,
        plane_axis: PlaneAxis,
        wdir_no_lw: Option<nalgebra::Vector3<f64>>,
    ) -> Result<Option<f32>, Error> {
        let wdir = if self.has_localwarp {
            let (dx, dy) = self
                .ctx
                .localwarp
                .and_then(|lw| lw.get(i as u32))
                .map(|m| m.disp_at(x as f64, y as f64))
                .unwrap_or((0.0, 0.0));
            world_direction_for_output_with_editor_f64(
                self.editor,
                self.rot_inv,
                (x as f64) + dx,
                (y as f64) + dy,
            )
        } else {
            wdir_no_lw.expect("no-localwarp direction required when has_localwarp is false")
        };
        let (img_w, img_h) = self.dims[i];
        let Some((sx, sy)) = project_world_dir_to_pixel(
            &self.rots[i],
            &self.ctx.cameras[i],
            img_w,
            img_h,
            wdir,
            plane_axis.as_str(),
        ) else {
            return Ok(None);
        };
        let vis = feather_weight(img_w, img_h, sx, sy);
        if vis <= 0.0 {
            return Ok(None);
        }
        let (exclude, include) = mask_weights_or_zero(self.ctx.masks, i, img_w, img_h, sx, sy)?;

        // A source's local gradient is not a valid per-pixel label
        // preference: choosing the locally flattest source makes the
        // label map follow image texture. Keep the data term geometric;
        // gradient/color disagreement belongs on label boundaries below.
        let mut cost = -interior_support(img_w, img_h, sx, sy) * INTERIOR_SUPPORT_WEIGHT
            + sample_bilinear_f32(&self.grads[i], img_w, img_h, sx, sy) * GRAD_TIE_BREAK_WEIGHT;
        if let Some(p) = self.priorities {
            cost -= (p[i] as f32) * self.priority_weight;
        }
        cost += (exclude as f32) * 1000.0;
        // A transparent sample is not a sample — the same exclusion the
        // mask term applies (the `sample::alpha_is_coverage` contract, which
        // the render path uses too).
        if !seam_sample_has_coverage(
            &self.ctx.images[i],
            self.rgba[i].as_ref(),
            sx,
            sy,
            self.ctx.input_decode,
        ) {
            cost += 1000.0;
        }
        cost -= (include as f32) * 10.0;
        if let Some(deghost) = self.ctx.deghost {
            cost += deghost.bias_cost_at_size(i, x, y, self.out_w, self.out_h);
        }
        Ok(Some(cost))
    }
}
