//! The canvas-wide composite that gradient seam blending corrects after the
//! tile loop.

/// Full-canvas staging for the gradient-seam post-pass (in-memory RGBA8
/// path only): blended center tiles are collected in linear RGB plus a
/// coverage mask, the correction field is solved once over the whole
/// canvas, and only then are the tiles tonemapped/encoded and written.
/// Memory cost ~15 bytes per output pixel on top of the normal render
/// (12 rgb + 1 coverage + 2 owner).
///
/// The `owner` map records the image that ACTUALLY supplied each staged
/// pixel's color: the seam owner where its sample is valid, otherwise the
/// ownership-fallback donor (see `gradient_ownership_fallback`). The
/// corrector's region model follows it so constraints are always measured
/// between the images whose colors really meet there — at fallback pixels
/// the seam label map names an owner whose sample does not exist, and
/// solving against that label would apply the wrong image's field to the
/// donor's color.
pub(super) struct GradientSeamStaging {
    w: u32,
    /// Linear RGB, `w * h * 3`.
    pub(super) rgb: Vec<f32>,
    /// Coverage per pixel (post hole-fill), `w * h`.
    pub(super) coverage: Vec<u8>,
    /// Actual-source label per pixel, [`crate::blend::gradient::NONE`] where
    /// nothing was staged, `w * h`.
    pub(super) owner: Vec<u16>,
}

impl GradientSeamStaging {
    pub(super) fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            rgb: vec![0.0; w as usize * h as usize * 3],
            coverage: vec![0; w as usize * h as usize],
            owner: vec![crate::blend::gradient::NONE; w as usize * h as usize],
        }
    }

    /// Store a blended work tile's center crop (linear RGBA + coverage +
    /// actual-source owner) at its output position.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage(
        &mut self,
        x0: u32,
        y0: u32,
        tw: u32,
        th: u32,
        work_w: u32,
        work_x0: u32,
        work_y0: u32,
        rgba: &[f32],
        coverage: &[u8],
        owner: &[u16],
    ) {
        let crop_x = (x0 - work_x0) as usize;
        let crop_y = (y0 - work_y0) as usize;
        let stride = work_w as usize;
        for row in 0..th as usize {
            let dst = ((y0 as usize + row) * self.w as usize + x0 as usize) * 3;
            let src = ((crop_y + row) * stride + crop_x) * 4;
            let dst_cov = (y0 as usize + row) * self.w as usize + x0 as usize;
            let src_cov = (crop_y + row) * stride + crop_x;
            let n = tw as usize;
            for col in 0..n {
                self.rgb[dst + col * 3] = rgba[src + col * 4];
                self.rgb[dst + col * 3 + 1] = rgba[src + col * 4 + 1];
                self.rgb[dst + col * 3 + 2] = rgba[src + col * 4 + 2];
                self.coverage[dst_cov + col] = coverage[src_cov + col];
                self.owner[dst_cov + col] = owner[src_cov + col];
            }
        }
    }
}

/// Gradient-seam ownership fallback (pure-ownership sampling-hole fix): for
/// every work-tile pixel, record which image actually supplies the color —
/// the highest-weighted contributor, or, when NO image carries weight there
/// (the seam owner's warp sample missed and the hard cut left the pixel with
/// nothing), the lowest-index image holding a valid donor sample. Donor
/// pixels are promoted to full weight so the feather-0 blend emits exactly
/// the donor's sample. Deterministic: the scan runs in ascending pixel order
/// with a lowest-index tie-break. Returns the per-pixel actual-source map
/// (`NONE` where nothing covers).
pub(super) fn gradient_ownership_fallback(
    weight_tiles: &mut [Vec<f32>],
    donor_valid: &[Vec<u8>],
    len: usize,
) -> Vec<u16> {
    let mut owner = vec![crate::blend::gradient::NONE; len];
    for p in 0..len {
        let mut best_w = 0.0f32;
        let mut best_i = u16::MAX;
        for (i, wt) in weight_tiles.iter().enumerate() {
            let w = wt[p];
            // Strict >: an exact tie keeps the lower image index.
            if w > best_w {
                best_w = w;
                best_i = i as u16;
            }
        }
        if best_w > 0.0 {
            owner[p] = best_i;
            continue;
        }
        if let Some(i) = donor_valid
            .iter()
            .position(|v| v.get(p).copied().unwrap_or(0) != 0)
        {
            weight_tiles[i][p] = 1.0;
            owner[p] = i as u16;
        }
    }
    owner
}

/// The per-render gradient-seam staging shared behind one mutex by parallel
/// tile workers (`staged` is the per-chunk completion flags the post-pass
/// checks). Tiles write disjoint center crops; only the mutex ordering of
/// the short copies differs from the sequential loop.
pub(super) struct GradientTileShared<'a> {
    pub(super) staging: &'a mut GradientSeamStaging,
    pub(super) staged: &'a mut Option<Vec<bool>>,
}
