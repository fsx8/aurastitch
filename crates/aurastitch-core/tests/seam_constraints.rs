//! Seam-editing E1 end-to-end gates: paint-based hard label pins through the
//! public `OptimumSeamFinder` surface (greedy init + ICM sweeps + cleanup +
//! optional min-cut refine).
//!
//! Fixture: two identical flat images with identical cameras and a priority
//! differential. Every per-label cost term except `priorities` is then
//! label-independent, so the free solve covers a deterministic region with
//! the high-priority image 1, and the constrained energy is exactly
//! `C - priority_weight * sum(priority[label])`. The pin set is derived from
//! the free solve's covered region (every other covered pixel), so pins and
//! free pixels interleave deterministically regardless of the projection's
//! exact coverage shape.

use aurastitch_core::seam::{
    optimum::OptimumSeamFinder, SeamConstraintsField, SeamContext, SeamFinder, SeamMap, SeamParams,
};
use aurastitch_core::{panorama::EditorState, types::CameraPose, types::Projection};
use std::collections::BTreeMap;

const W: u32 = 64;
const H: u32 = 32;

fn cam_identity(focal: f64) -> CameraPose {
    CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    }
}

struct Fixture {
    images: [image::DynamicImage; 2],
    cameras: [CameraPose; 2],
    editor: EditorState,
    masks: BTreeMap<u32, aurastitch_core::render::MaskImage>,
    gains: Vec<aurastitch_core::photometric::exposure::ImageGain>,
}

impl Fixture {
    fn new() -> Self {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            W,
            H,
            image::Rgba([128, 96, 64, 255]),
        ));
        // Short focal keeps the (small) output fully inside the source
        // coverage; see the projection notes in `seam/optimum.rs` tests.
        let focal = (W as f64) / 4.0;
        Self {
            images: [img.clone(), img],
            cameras: [cam_identity(focal), cam_identity(focal)],
            editor: EditorState {
                projection: Projection::Spherical,
                output_width: W,
                output_height: H,
                ..Default::default()
            },
            masks: BTreeMap::new(),
            gains: vec![Default::default(); 2],
        }
    }

    fn ctx<'a>(
        &'a self,
        constraints: Option<&'a SeamConstraintsField>,
        mincut_band: u32,
    ) -> SeamContext<'a> {
        SeamContext {
            images: &self.images,
            cameras: &self.cameras,
            editor: &self.editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &self.masks,
            gains: &self.gains,
            priorities: Some(&[0, 10]),
            seam_params: Some(SeamParams {
                priority_weight: 10.0,
                smoothness_weight: 0.1,
                levels: 1,
                mincut_band,
                precision_log2: 0,
                init: aurastitch_core::seam::SeamInit::Greedy,
                mask_seam_only: false,
            }),
            localwarp: None,
            deghost: None,
            input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            constraints,
        }
    }

    fn solve(&self, constraints: Option<&SeamConstraintsField>, mincut_band: u32) -> Vec<u16> {
        match OptimumSeamFinder
            .compute_seam(&self.ctx(constraints, mincut_band))
            .unwrap()
        {
            SeamMap::LabelMap { labels, .. } => labels,
        }
    }
}

/// A solid rectangle pinned to image 0, centered in the free solve's covered
/// bounding box (deterministic for this fixture). Solid, not interleaved:
/// cleanup (small-region reassign + majority) legitimately reworks *free*
/// pixels near the pins, and a solid block leaves the remaining free region
/// large and connected, so the far field is a clean locality probe.
fn center_rect_pins(free: &[u16]) -> (SeamConstraintsField, (u32, u32, u32, u32)) {
    let mut min_x = u32::MAX;
    let mut max_x = 0u32;
    let mut min_y = u32::MAX;
    let mut max_y = 0u32;
    for (i, &l) in free.iter().enumerate() {
        if l != u16::MAX {
            let (x, y) = ((i as u32) % W, (i as u32) / W);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    assert!(
        max_x > min_x + 8 && max_y > min_y + 8,
        "covered region too small"
    );
    // Center ± 1/8 of the covered extent: a small solid block that pins a
    // meaningful area while leaving thick free rings around it, so the
    // majority-filter rework of *free* pixels stays local (probed: the
    // constrained diff is exactly the pinned set on this fixture).
    let (cx, cy) = ((min_x + max_x) / 2, (min_y + max_y) / 2);
    let (rx0, rx1) = (cx - (max_x - min_x) / 8, cx + (max_x - min_x) / 8);
    let (ry0, ry1) = (cy - (max_y - min_y) / 8, cy + (max_y - min_y) / 8);
    let mut pins = vec![0u16; (W * H) as usize];
    for y in ry0..=ry1 {
        for x in rx0..=rx1 {
            pins[(y * W + x) as usize] = 1; // pinned to image 0
        }
    }
    (
        SeamConstraintsField {
            width: W,
            height: H,
            pins,
        },
        (rx0, ry0, rx1, ry1),
    )
}

fn assert_pins_hold(labels: &[u16], field: &SeamConstraintsField) {
    let (w, h) = (field.width, field.height);
    for (i, &p) in field.pins.iter().enumerate() {
        if p != 0 {
            assert_eq!(
                labels[i],
                p - 1,
                "pin at ({}, {}) must hold in the final map",
                i as u32 % w,
                i as u32 / h
            );
        }
    }
}

/// The seam re-solves locally: labels far (Chebyshev) from the pinned rect
/// match the free solve exactly.
fn assert_far_field_untouched(
    constrained: &[u16],
    free: &[u16],
    rect: (u32, u32, u32, u32),
    margin: i64,
) {
    let (rx0, ry0, rx1, ry1) = rect;
    for (i, (&c, &fr)) in constrained.iter().zip(free.iter()).enumerate() {
        let (x, y) = ((i as u32 % W) as i64, (i as u32 / W) as i64);
        let dx = (x - rx0 as i64).max((rx1 as i64) - x).max(0);
        let dy = (y - ry0 as i64).max((ry1 as i64) - y).max(0);
        if dx.max(dy) > margin {
            assert_eq!(
                c, fr,
                "label changed far from the pin at ({x},{y}): free={fr} constrained={c}"
            );
        }
    }
}

#[test]
fn pinning_a_region_flips_ownership_and_reroutes_locally() {
    let f = Fixture::new();

    // Free solve: priority favors image 1 on every covered pixel.
    let free = f.solve(None, 0);
    assert!(
        free.contains(&1),
        "free solve must cover pixels with image 1"
    );

    // Constrained solve: the pinned rect must render from image 0 while the
    // seam re-solves locally around it.
    let (field, rect) = center_rect_pins(&free);
    let constrained = f.solve(Some(&field), 0);
    assert_pins_hold(&constrained, &field);
    assert!(
        constrained
            .iter()
            .zip(free.iter())
            .any(|(&c, &fr)| c == 0 && fr == 1),
        "constrained solve must contain pixels flipped to image 0"
    );
    // Cleanup may grow the constrained region by the majority radius; keep
    // the locality probe beyond that margin.
    assert_far_field_untouched(&constrained, &free, rect, 8);

    // Determinism: the constrained solve repeated is byte-identical.
    let again = f.solve(Some(&field), 0);
    assert_eq!(constrained, again);
}

#[test]
fn pins_survive_the_mincut_refine() {
    // Same fixture with `seam_mincut_band > 0`: the constrained solve with
    // the band enabled must still respect every pin after the saturated
    // min-cut refinement (pins survive the min-cut).
    let f = Fixture::new();
    let free = f.solve(None, 0);
    let (field, rect) = center_rect_pins(&free);

    let with_band = f.solve(Some(&field), 8);
    assert_pins_hold(&with_band, &field);
    assert!(
        with_band
            .iter()
            .zip(free.iter())
            .any(|(&c, &fr)| c == 0 && fr == 1),
        "min-cut constrained solve must retain flipped pixels"
    );
    assert_far_field_untouched(&with_band, &free, rect, 8);
}

#[test]
fn erasing_pins_restores_the_free_solve() {
    // Eraser semantics: removing pins (all-zero field) restores the free
    // labeling byte-for-byte — the integration-level empty-constraints
    // byte-identity gate, on both the plain and the min-cut-refined paths.
    let f = Fixture::new();
    for band in [0u32, 8] {
        let free = f.solve(None, band);
        let (field, _rect) = center_rect_pins(&free);
        let constrained = f.solve(Some(&field), band);
        assert_ne!(
            constrained, free,
            "constrained solve must differ from the free solve (band={band})"
        );

        let erased = SeamConstraintsField {
            width: W,
            height: H,
            pins: vec![0u16; (W * H) as usize],
        };
        let after_erase = f.solve(Some(&erased), band);
        assert_eq!(
            after_erase, free,
            "erasing all pins must restore the free solve byte-for-byte (band={band})"
        );
    }
}

#[test]
fn pins_hold_through_the_multi_resolution_pyramid() {
    // Solver-integration gate (seam-editing E1 §4): with seam_levels > 1 the
    // pin field is nearest-downsampled per level, the upscaled guess is
    // re-enforced with the level's pins before refinement, and the level-0
    // sweep re-enforces them exactly — so every pin holds in the final map
    // even when a coarse level drops parts of the stroke.
    let f = Fixture::new();
    let free = f.solve(None, 0);
    let (field, _rect) = center_rect_pins(&free);
    assert!(
        field.pins.iter().filter(|&&p| p != 0).count() >= 4,
        "fixture must pin a meaningful region"
    );

    // levels = 3: solves at 1/4, 1/2, then full resolution.
    let mut ctx = f.ctx(Some(&field), 0);
    ctx.seam_params = Some(SeamParams {
        priority_weight: 10.0,
        smoothness_weight: 0.1,
        levels: 3,
        mincut_band: 0,
        precision_log2: 0,
        init: aurastitch_core::seam::SeamInit::Greedy,
        mask_seam_only: false,
    });
    let pyramid = match OptimumSeamFinder.compute_seam(&ctx).unwrap() {
        SeamMap::LabelMap { labels, .. } => labels,
    };
    assert_pins_hold(&pyramid, &field);
    // Determinism of the constrained pyramid solve.
    let again = match OptimumSeamFinder.compute_seam(&ctx).unwrap() {
        SeamMap::LabelMap { labels, .. } => labels,
    };
    assert_eq!(pyramid, again);
}
