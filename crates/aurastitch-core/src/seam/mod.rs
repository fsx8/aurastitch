pub mod cost;
pub mod graphcut;
pub mod label;
pub mod optimum;
pub mod refine_mincut;
pub mod simple;
pub mod utils;
pub mod watershed;

use serde::{Deserialize, Serialize};

use crate::Error;

/// Width of the cross-fade applied around a discrete seam boundary before
/// feather or multiband compositing. This preserves the seam finder's source
/// ownership while avoiding a one-pixel hard cut in the final panorama.
pub const DEFAULT_TRANSITION_RADIUS_PX: u32 = 8;

/// Output-resolution hard seam constraints (ADR-0032).
///
/// Row-major over the seam solve's full output resolution (`width x height`,
/// which must equal `editor.output_size()` for the solve). Pixel values encode
/// hard label pins:
///
/// - `0` = unconstrained (the solver is free there),
/// - `v >= 1` pins the output pixel to image index `v - 1`.
///
/// The `+1` offset keeps image 0 from colliding with "no constraint". Pins
/// referencing an image index at or beyond the image count are ignored by the
/// solver (deterministically treated as unconstrained). The field is authored
/// in base-canvas coordinates and resampled to the solve resolution by the
/// caller (see `aurastitch_project::load_seam_constraints_field`); the solver
/// additionally nearest-downsamples it per pyramid level.
///
/// Constraint semantics: pins are hard constraints enforced at every solver
/// stage (greedy init, ICM sweeps, small-region cleanup, majority filter, and
/// the min-cut refine). An all-zero field is fully inert and byte-identical to
/// `None` on every path.
#[derive(Debug, Clone)]
pub struct SeamConstraintsField {
    pub width: u32,
    pub height: u32,
    /// Row-major pin values (`0` = free, `v >= 1` = pinned to image `v - 1`).
    pub pins: Vec<u16>,
}

#[derive(Debug, Clone)]
pub struct SeamContext<'a> {
    pub images: &'a [image::DynamicImage],
    pub cameras: &'a [crate::types::CameraPose],
    pub editor: &'a crate::panorama::EditorState,
    /// Default viewpoint plane axis used when camera translations are present.
    ///
    /// This is the same axis used by viewpoint correction when parallax guidance is
    /// disabled or unconfident.
    pub viewpoint_plane_axis: &'a str,
    /// Optional parallax guidance settings.
    pub parallax: Option<&'a crate::parallax::ParallaxSettingsV1>,
    pub masks: &'a std::collections::BTreeMap<u32, crate::render::MaskImage>,
    pub gains: &'a [crate::photometric::exposure::ImageGain],
    pub priorities: Option<&'a [i32]>,
    pub seam_params: Option<SeamParams>,
    pub localwarp: Option<&'a crate::localwarp::LocalWarpSet>,
    pub deghost: Option<&'a crate::deghost::DeghostBias>,
    pub input_decode: crate::color::InputDecodePolicy,
    /// Optional hard seam constraints (ADR-0032), at the solve's full
    /// output resolution. `None` and all-zero fields are byte-identical on
    /// every solver path.
    ///
    /// Plugin contract: seam-finder plugins receive this field and MAY ignore
    /// it (the `simple` finder does, by design — constraints require the
    /// optimum seam mode). Adding the field is source-breaking for out-of-tree
    /// constructors, which is why `SEAM_FINDER_API_MAJOR` moved to 2.
    pub constraints: Option<&'a SeamConstraintsField>,
}

/// Nearest-neighbor downsample of a pin field from `(src_w, src_h)` to
/// `(dst_w, dst_h)`, using the same floor-mapping as the label pyramid's
/// `upscale_labels` (source index = floor(dst * src / dst), clamped). With
/// `src == dst` this is the identity, so one call serves every pyramid level.
///
/// Deterministic by construction: pure function of the input field.
pub fn downsample_pin_field(
    src: &[u16],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u16> {
    let mut dst = vec![0u16; (dst_w as usize) * (dst_h as usize)];
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return dst;
    }
    for y in 0..dst_h {
        let sy = (((y as u64) * (src_h as u64)) / (dst_h as u64)) as u32;
        let sy = sy.min(src_h - 1);
        for x in 0..dst_w {
            let sx = (((x as u64) * (src_w as u64)) / (dst_w as u64)) as u32;
            let sx = sx.min(src_w - 1);
            dst[(y as usize) * (dst_w as usize) + (x as usize)] =
                src[(sy as usize) * (src_w as usize) + (sx as usize)];
        }
    }
    dst
}

/// Initial labeling strategy for the optimum seam solver.
///
/// The `Watershed` variant runs a compact deterministic marker-based
/// watershed over the same per-pixel data cost the greedy init evaluates; see
/// `seam::watershed` for the exact algorithm and its determinism contract.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeamInit {
    /// Historical initialization: per-pixel argmin of the data cost (the
    /// default; byte-identical to the pre-knob behavior).
    #[default]
    Greedy,
    /// Opt-in marker-based watershed initialization over the same per-pixel
    /// data cost. Feeds the existing pipeline
    /// (upscale, ICM, cleanup, optional min-cut) exactly like `Greedy`.
    Watershed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SeamParams {
    pub priority_weight: f32,
    pub smoothness_weight: f32,
    pub levels: u32,
    /// Reach of the min-cut refine to either side of the seam, in solve
    /// pixels; 0 = off. It first runs twice on coarse cells (sides of 16 and
    /// 8 pixels, less for a band under 8) with the band counted in cells, so
    /// that the seam can go around objects wider than the band.
    #[serde(default)]
    pub mincut_band: u32,
    /// Negative log2 downscale of the whole seam solve.
    ///
    /// Constraint: `<= 0`. `0` (the default) solves at full output
    /// resolution; `-3` solves at 1/8 resolution and upscales the
    /// label map back to full resolution.
    ///
    /// Scale compensation: the data/smoothness costs need none:
    /// `interior_support` is normalized to `[0, 1]` against the source
    /// dimensions, the smoothness term samples luma from the ORIGINAL source
    /// images (bilinear through the projection) at every solve scale, and there
    /// are no fixed-pixel thresholds anywhere in the energy — the same reason
    /// the existing `levels` pyramid already shares one `smoothness_weight`
    /// across all scales.
    ///
    /// Solve/apply split: every solver stage — greedy init, the 2-pass final
    /// ICM, small-region cleanup, majority filter, and the min-cut refine —
    /// runs at the solved finest scale (`full / 2^(-precision_log2)`, with
    /// the `levels` pyramid steps extending coarser from there); the final
    /// label map is then nearest-upscaled to full resolution. Hard seam
    /// constraints keep their full-resolution contract: pins are
    /// nearest-downsampled for the solve and re-enforced exactly on the
    /// upscaled map (the same re-enforcement the old level-0 stop performed).
    #[serde(default)]
    pub precision_log2: i32,
    /// Initial labeling for the optimum seam solver. `Greedy` (default) is the
    /// historical per-pixel argmin; `Watershed` is the opt-in
    /// segmented-watershed init over the same per-pixel data cost (see
    /// `seam::watershed`).
    #[serde(default)]
    pub init: SeamInit,
    /// Permit a red-masked source as a last resort when it is the only
    /// source covering a pixel. Red masks still steer ownership in overlaps.
    #[serde(default)]
    pub mask_seam_only: bool,
}

impl Default for SeamParams {
    fn default() -> Self {
        Self {
            priority_weight: 1.0,
            smoothness_weight: 0.1,
            levels: 1,
            mincut_band: 0,
            precision_log2: 0,
            init: SeamInit::Greedy,
            mask_seam_only: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SeamMap {
    LabelMap {
        width: u32,
        height: u32,
        labels: Vec<u16>,
    },
}

impl SeamMap {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            SeamMap::LabelMap { width, height, .. } => (*width, *height),
        }
    }

    pub fn label_at(&self, x: u32, y: u32) -> u16 {
        match self {
            SeamMap::LabelMap {
                width,
                height,
                labels,
            } => {
                if *width == 0 || *height == 0 {
                    return u16::MAX;
                }
                if x >= *width || y >= *height {
                    return u16::MAX;
                }
                labels[(y as usize) * (*width as usize) + (x as usize)]
            }
        }
    }

    /// Returns whether the owning label changes close enough to require a
    /// soft transition. Call this once per output pixel, then use
    /// [`Self::transition_weight`] for each contributing image.
    pub fn has_transition_near(&self, x: u32, y: u32, radius: u32) -> bool {
        let owner = self.label_at(x, y);
        owner != u16::MAX && self.nearest_other_distance(x, y, owner, radius).is_some()
    }

    /// Soft ownership for one image at a discrete seam boundary.
    ///
    /// The owner and its neighboring label cross-fade symmetrically over the
    /// requested radius. Away from boundaries this remains exactly a binary
    /// ownership mask, so graph-cut's choice still prevents ghosting across
    /// the bulk of an overlap.
    pub fn transition_weight(&self, label: u16, x: u32, y: u32, radius: u32) -> f32 {
        let owner = self.label_at(x, y);
        if owner == u16::MAX || label == u16::MAX {
            return 0.0;
        }
        if radius == 0 {
            return f32::from(owner == label);
        }

        if owner == label {
            return self
                .nearest_other_distance(x, y, owner, radius)
                .map(|distance| 0.5 + 0.5 * (distance as f32 / radius as f32))
                .unwrap_or(1.0);
        }

        self.nearest_label_distance(x, y, label, radius)
            .map(|distance| 0.5 * (1.0 - distance as f32 / radius as f32))
            .unwrap_or(0.0)
    }

    pub(crate) fn nearest_other_distance(
        &self,
        x: u32,
        y: u32,
        owner: u16,
        radius: u32,
    ) -> Option<u32> {
        self.nearest_distance(x, y, radius, |candidate| {
            candidate != u16::MAX && candidate != owner
        })
    }

    pub(crate) fn nearest_label_distance(
        &self,
        x: u32,
        y: u32,
        label: u16,
        radius: u32,
    ) -> Option<u32> {
        self.nearest_distance(x, y, radius, |candidate| candidate == label)
    }

    fn nearest_distance(
        &self,
        x: u32,
        y: u32,
        radius: u32,
        matches: impl Fn(u16) -> bool,
    ) -> Option<u32> {
        const DIRECTIONS: [(i32, i32); 8] = [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ];

        for distance in 1..=radius {
            for (dx, dy) in DIRECTIONS {
                let nx = x as i64 + (dx as i64) * distance as i64;
                let ny = y as i64 + (dy as i64) * distance as i64;
                if nx < 0 || ny < 0 || nx > u32::MAX as i64 || ny > u32::MAX as i64 {
                    continue;
                }
                if matches(self.label_at(nx as u32, ny as u32)) {
                    return Some(distance);
                }
            }
        }
        None
    }
}

pub trait SeamFinder: Send + Sync {
    fn compute_seam(&self, ctx: &SeamContext) -> Result<SeamMap, Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_weights_crossfade_at_a_label_boundary() {
        let seam = SeamMap::LabelMap {
            width: 7,
            height: 1,
            labels: vec![0, 0, 0, 1, 1, 1, 1],
        };

        assert!(!seam.has_transition_near(0, 0, 2));
        assert!(seam.has_transition_near(2, 0, 2));
        assert_eq!(seam.transition_weight(0, 0, 0, 2), 1.0);
        assert_eq!(seam.transition_weight(1, 0, 0, 2), 0.0);

        let left = (
            seam.transition_weight(0, 2, 0, 2),
            seam.transition_weight(1, 2, 0, 2),
        );
        let right = (
            seam.transition_weight(0, 3, 0, 2),
            seam.transition_weight(1, 3, 0, 2),
        );
        assert_eq!(left, (0.75, 0.25));
        assert_eq!(right, (0.25, 0.75));
        assert!((left.0 + left.1 - 1.0).abs() < f32::EPSILON);
        assert!((right.0 + right.1 - 1.0).abs() < f32::EPSILON);
    }
}
