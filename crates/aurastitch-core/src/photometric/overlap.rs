use crate::{
    types::{CameraPose, Projection},
    Error,
};

#[allow(clippy::too_many_arguments)]
fn fraction_a_visible_in_b(
    cam_a: &CameraPose,
    cam_b: &CameraPose,
    img_a_w: u32,
    img_a_h: u32,
    img_b_w: u32,
    img_b_h: u32,
    sample_grid: u32,
    plane_axis: &str,
) -> Result<f64, Error> {
    // Shared even-grid sampler. The
    // legacy `sample_grid` knob now selects the sample BUDGET: roughly
    // `sample_grid²` grid points of A are examined (32 -> ~1024, the same
    // order as the old n×n cell-center grid). Every returned sample landed
    // inside B with a valid A bearing, so hits == samples.len().
    //
    // `plane_axis` must match the render path's viewpoint plane axis: it
    // only matters for translated (viewpoint-corrected) cameras, where the
    // world point a sample corresponds to is defined by the plane
    // intersection. Translation-free cameras ignore it entirely.
    let budget = (sample_grid.max(1) as usize) * (sample_grid.max(1) as usize);
    let pair = crate::photometric::sampling::pair_correspondence_samples(
        cam_a,
        cam_b,
        (img_a_w, img_a_h),
        (img_b_w, img_b_h),
        budget,
        usize::MAX,
        plane_axis,
    );

    Ok((pair.samples.len() as f64) / (pair.total_valid_a as f64).max(1.0))
}

/// Estimate approximate pairwise overlap between two camera views, based on deterministic sampling.
///
/// Returns a fraction in `[0.0, 1.0]` where `1.0` indicates near-complete mutual visibility.
///
/// Note: `projection` does not affect the overlap of two camera FOVs, but is included for API
/// stability and potential future use. `plane_axis` must match the render
/// path's viewpoint plane axis ("x"/"y"/"z"); it only affects translated
/// (viewpoint-corrected) cameras.
pub fn estimate_pairwise_overlap(
    cam_a: &CameraPose,
    cam_b: &CameraPose,
    img_size: (u32, u32),
    _projection: Projection,
    sample_grid: u32,
    plane_axis: &str,
) -> Result<f64, Error> {
    let (w, h) = img_size;
    let ab = fraction_a_visible_in_b(cam_a, cam_b, w, h, w, h, sample_grid, plane_axis)?;
    let ba = fraction_a_visible_in_b(cam_b, cam_a, w, h, w, h, sample_grid, plane_axis)?;
    Ok(0.5 * (ab + ba))
}

/// Like [`estimate_pairwise_overlap`], but supports cameras backed by differently-sized images.
pub fn estimate_pairwise_overlap_sized(
    cam_a: &CameraPose,
    cam_b: &CameraPose,
    img_a_size: (u32, u32),
    img_b_size: (u32, u32),
    projection: Projection,
    sample_grid: u32,
    plane_axis: &str,
) -> Result<f64, Error> {
    let _ = projection;
    let (aw, ah) = img_a_size;
    let (bw, bh) = img_b_size;
    let ab = fraction_a_visible_in_b(cam_a, cam_b, aw, ah, bw, bh, sample_grid, plane_axis)?;
    let ba = fraction_a_visible_in_b(cam_b, cam_a, bw, bh, aw, ah, sample_grid, plane_axis)?;
    Ok(0.5 * (ab + ba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam_yaw(yaw: f64, focal: f64) -> CameraPose {
        let (s, c) = yaw.sin_cos();
        let r = nalgebra::Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    #[test]
    fn overlap_is_high_for_identical_cameras_and_low_for_opposite() {
        let a = cam_yaw(0.0, 50.0);
        let b = cam_yaw(0.0, 50.0);
        let o =
            estimate_pairwise_overlap(&a, &b, (100, 50), Projection::Spherical, 32, "z").unwrap();
        assert!(o > 0.95, "overlap={o}");

        let c = cam_yaw(std::f64::consts::PI, 50.0);
        let o2 =
            estimate_pairwise_overlap(&a, &c, (100, 50), Projection::Spherical, 32, "z").unwrap();
        assert!(o2 < 0.1, "overlap={o2}");
    }
}
