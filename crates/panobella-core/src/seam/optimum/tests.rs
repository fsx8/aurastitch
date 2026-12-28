use super::*;
use crate::photometric::exposure::ImageGain;

#[test]
fn mincut_pair_waves_keep_shared_label_order_and_disjoint_waves() {
    let pairs = vec![(0u16, 1u16), (0, 2), (1, 2), (3, 4), (1, 3), (5, 6), (2, 5)];
    let waves = mincut_pair_waves(&pairs);
    assert_eq!(
        waves,
        vec![
            vec![(0, 1), (3, 4), (5, 6)],
            vec![(0, 2)],
            vec![(1, 2)],
            // (1, 3) follows (1, 2); (2, 5) follows (1, 2) and (5, 6).
            vec![(1, 3), (2, 5)],
        ]
    );
    for wave in &waves {
        let mut seen = std::collections::BTreeSet::new();
        for &(a, b) in wave {
            assert!(
                seen.insert(a) && seen.insert(b),
                "labels shared inside {wave:?}"
            );
        }
    }
}

fn cam_identity(focal: f64) -> crate::types::CameraPose {
    crate::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    }
}

#[test]
fn cropped_output_keeps_graphcut_labels_in_source_coverage() {
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([128, 96, 64, 255]),
    ));
    let images = vec![image];
    let cameras = vec![cam_identity(50.0)];
    let editor = crate::panorama::EditorState {
        global_yaw_deg: 0.0,
        global_pitch_deg: 0.0,
        global_roll_deg: 0.0,
        projection: crate::types::Projection::Spherical,
        projection_settings: Default::default(),
        crop_rect: Some(crate::panorama::CropRect {
            x: 16,
            y: 8,
            width: 32,
            height: 16,
        }),
        view_offset_u: 0.0,
        view_offset_v: 0.0,
        output_width: 64,
        output_height: 32,
        rectilinear_hfov_deg: Some(90.0),
    };
    let masks = BTreeMap::new();
    let gains = vec![ImageGain::default()];
    let ctx = SeamContext {
        images: &images,
        cameras: &cameras,
        editor: &editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &masks,
        gains: &gains,
        priorities: None,
        seam_params: None,
        localwarp: None,
        deghost: None,
        input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };

    let seam = OptimumSeamFinder.compute_seam(&ctx).unwrap();
    assert_eq!(seam.dimensions(), (32, 16));
    assert_ne!(seam.label_at(16, 8), u16::MAX);
}

/// Two identical flat images with identical cameras: every per-label cost
/// term except `priorities` is label-independent, so the constrained
/// field energy is exactly `C - priority_weight * sum(priority[label])`
/// and ICM's per-stage descent is observable through that sum.
struct IdenticalPairFixture {
    images: [image::DynamicImage; 2],
    cameras: [crate::types::CameraPose; 2],
    editor: crate::panorama::EditorState,
    masks: std::collections::BTreeMap<u32, crate::render::MaskImage>,
    gains: Vec<ImageGain>,
    priorities: [i32; 2],
}

impl IdenticalPairFixture {
    fn new(out_w: u32, out_h: u32) -> Self {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            out_w,
            out_h,
            image::Rgba([128, 96, 64, 255]),
        ));
        // Spherical output rays follow the fixed 90° hfov convention and
        // the pinhole projection spans `focal` output pixels per side, so
        // a short focal keeps the whole (small) output inside the source
        // coverage: the covered half-width is ~16*15.5/focal output px.
        let focal = (out_w as f64) / 4.0;
        Self {
            images: [image.clone(), image],
            cameras: [cam_identity(focal), cam_identity(focal)],
            editor: crate::panorama::EditorState {
                projection: crate::types::Projection::Spherical,
                output_width: out_w,
                output_height: out_h,
                ..Default::default()
            },
            masks: BTreeMap::new(),
            gains: vec![ImageGain::default(); 2],
            priorities: [0, 10],
        }
    }

    fn ctx(&self) -> SeamContext<'_> {
        SeamContext {
            images: &self.images,
            cameras: &self.cameras,
            editor: &self.editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &self.masks,
            gains: &self.gains,
            priorities: Some(&self.priorities),
            seam_params: Some(crate::seam::SeamParams {
                priority_weight: 10.0,
                smoothness_weight: 0.1,
                levels: 1,
                mincut_band: 0,
                precision_log2: 0,
                init: crate::seam::SeamInit::Greedy,
                mask_seam_only: false,
            }),
            localwarp: None,
            deghost: None,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            constraints: None,
        }
    }
}

#[test]
fn pins_survive_greedy_and_every_icm_pass() {
    // Stage-boundary gate (ADR-0032): pinned pixels hold their pin
    // after greedy init and after each ICM pass; free pixels descend on
    // the constrained energy (here: the priority sum never decreases).
    //
    // The pin set is derived from the free solve's covered region
    // (deterministic for this fixture): every other covered pixel is
    // pinned to image 0 while the priority favors image 1, so pins and
    // free pixels interleave and every pin keeps free neighbors.
    let (out_w, out_h) = (32u32, 16u32);
    let f = IdenticalPairFixture::new(out_w, out_h);

    let rgba: Vec<Option<image::RgbaImage>> =
        f.ctx().images.iter().map(|i| Some(i.to_rgba8())).collect();
    let grads: Vec<Vec<f32>> = rgba
        .iter()
        .map(|img| {
            compute_sobel_grad_mag_with_decode(
                img.as_ref().unwrap(),
                crate::color::InputDecodePolicy::AssumeSRGB,
            )
        })
        .collect();
    let dims: Vec<(u32, u32)> = rgba
        .iter()
        .map(|i| i.as_ref().unwrap().dimensions())
        .collect();
    let rots: Vec<nalgebra::Matrix3<f64>> =
        f.ctx().cameras.iter().map(camera_rotation_matrix).collect();
    let rot_inv = nalgebra::Matrix3::identity();
    let seam_params = f.ctx().seam_params.unwrap();

    let priority_sum = |labels: &[u16]| -> i64 {
        labels
            .iter()
            .filter(|&&l| l != u16::MAX)
            .map(|&l| f.priorities[l as usize] as i64)
            .sum()
    };

    // Greedy stage without pins: the deterministic covered region.
    let finder = OptimumSeamFinder;
    let mut base = vec![u16::MAX; (out_w * out_h) as usize];
    finder
        .refine_seams(
            &mut base,
            out_w,
            out_h,
            2,
            &rgba,
            &grads,
            &dims,
            &rots,
            &rot_inv,
            &f.ctx(),
            PlaneAxis::Z,
            None,
            None,
            Some(&f.priorities),
            &seam_params,
            false,
            None,
            true,
            true,
        )
        .unwrap();
    let covered: Vec<usize> = (0..base.len()).filter(|&i| base[i] != u16::MAX).collect();
    assert!(covered.len() >= 4, "fixture must cover some pixels");
    let mut pins = vec![0u16; (out_w * out_h) as usize];
    for (k, &i) in covered.iter().enumerate() {
        if k % 2 == 0 {
            pins[i] = 1; // pinned to image 0
        }
    }

    // Greedy init with pins.
    let mut labels = vec![u16::MAX; (out_w * out_h) as usize];
    finder
        .refine_seams(
            &mut labels,
            out_w,
            out_h,
            2,
            &rgba,
            &grads,
            &dims,
            &rots,
            &rot_inv,
            &f.ctx(),
            PlaneAxis::Z,
            None,
            None,
            Some(&f.priorities),
            &seam_params,
            false,
            Some(&pins),
            true,
            true,
        )
        .unwrap();
    for (i, &p) in pins.iter().enumerate() {
        if p != 0 {
            assert_eq!(labels[i], 0, "pin must hold after greedy at {i}");
        }
    }
    let s0 = priority_sum(&labels);

    // ICM passes (is_final_res = true → 2 passes).
    finder
        .refine_seams(
            &mut labels,
            out_w,
            out_h,
            2,
            &rgba,
            &grads,
            &dims,
            &rots,
            &rot_inv,
            &f.ctx(),
            PlaneAxis::Z,
            None,
            None,
            Some(&f.priorities),
            &seam_params,
            false,
            Some(&pins),
            true,
            false,
        )
        .unwrap();
    for (i, &p) in pins.iter().enumerate() {
        if p != 0 {
            assert_eq!(labels[i], 0, "pin must hold after ICM at {i}");
        }
    }
    let s1 = priority_sum(&labels);
    assert!(
        s1 >= s0,
        "ICM must not decrease the constrained energy proxy ({s1} < {s0})"
    );

    // The priority favors image 1: every covered free pixel takes label 1
    // while the interleaved pins survive as label 0.
    let mut pinned_count = 0usize;
    for (i, (&l, &p)) in labels.iter().zip(pins.iter()).enumerate() {
        if p != 0 {
            assert_eq!(l, 0, "pinned pixel {i} stays image 0");
            pinned_count += 1;
        } else if base[i] != u16::MAX {
            assert_eq!(l, 1, "free covered pixel {i} takes the high-priority label");
        }
    }
    assert!(pinned_count >= 2, "fixture must pin a meaningful subset");
}

#[test]
fn constrained_icm_descends_per_pass_on_the_priority_energy() {
    // Energy-descent gate (ADR-0032: "each recorded
    // stage boundary is non-increasing on the constrained problem"). ICM
    // is a per-site descent, so every pass is a descent step on the
    // constrained energy; here the identical-pair fixture makes that
    // energy exactly observable through the priority sum (data costs are
    // label-independent except priorities; the boundary-count term is
    // bounded by ~2 energy units on 512 pixels and cannot mask a 100-unit
    // priority flip).
    let (out_w, out_h) = (32u32, 16u32);
    let f = IdenticalPairFixture::new(out_w, out_h);

    let rgba: Vec<Option<image::RgbaImage>> =
        f.ctx().images.iter().map(|i| Some(i.to_rgba8())).collect();
    let grads: Vec<Vec<f32>> = rgba
        .iter()
        .map(|img| {
            compute_sobel_grad_mag_with_decode(
                img.as_ref().unwrap(),
                crate::color::InputDecodePolicy::AssumeSRGB,
            )
        })
        .collect();
    let dims: Vec<(u32, u32)> = rgba
        .iter()
        .map(|i| i.as_ref().unwrap().dimensions())
        .collect();
    let rots: Vec<nalgebra::Matrix3<f64>> =
        f.ctx().cameras.iter().map(camera_rotation_matrix).collect();
    let rot_inv = nalgebra::Matrix3::identity();
    let seam_params = f.ctx().seam_params.unwrap();

    let priority_sum = |labels: &[u16]| -> i64 {
        labels
            .iter()
            .filter(|&&l| l != u16::MAX)
            .map(|&l| f.priorities[l as usize] as i64)
            .sum()
    };

    // Pin set from the free covered region, as in the boundary test.
    let finder = OptimumSeamFinder;
    let mut base = vec![u16::MAX; (out_w * out_h) as usize];
    finder
        .refine_seams(
            &mut base,
            out_w,
            out_h,
            2,
            &rgba,
            &grads,
            &dims,
            &rots,
            &rot_inv,
            &f.ctx(),
            PlaneAxis::Z,
            None,
            None,
            Some(&f.priorities),
            &seam_params,
            false,
            None,
            true,
            true,
        )
        .unwrap();
    let covered: Vec<usize> = (0..base.len()).filter(|&i| base[i] != u16::MAX).collect();
    let mut pins = vec![0u16; (out_w * out_h) as usize];
    for (k, &i) in covered.iter().enumerate() {
        if k % 2 == 0 {
            pins[i] = 1;
        }
    }

    // Stage boundaries: greedy init, then single ICM passes
    // (is_final_res = false → exactly one pass per call).
    let mut labels = vec![u16::MAX; (out_w * out_h) as usize];
    let mut energies = Vec::new();
    for pass in 0..4u32 {
        finder
            .refine_seams(
                &mut labels,
                out_w,
                out_h,
                2,
                &rgba,
                &grads,
                &dims,
                &rots,
                &rot_inv,
                &f.ctx(),
                PlaneAxis::Z,
                None,
                None,
                Some(&f.priorities),
                &seam_params,
                false,
                Some(&pins),
                false,
                pass == 0,
            )
            .unwrap();
        for (i, &p) in pins.iter().enumerate() {
            if p != 0 {
                assert_eq!(labels[i], 0, "pin must hold after pass {pass} at {i}");
            }
        }
        energies.push(priority_sum(&labels));
    }
    for w in energies.windows(2) {
        assert!(
            w[1] >= w[0],
            "each ICM pass must be a descent step on the constrained energy: {:?}",
            energies
        );
    }
}

#[test]
fn empty_constraints_are_byte_identical_to_none() {
    // Byte-identity gate (ADR-0032): an all-zero constraint field
    // must produce exactly the seam map of the unconstrained solve, on a
    // fixture that also exercises the min-cut and pyramid paths.
    let mut img0_raw = image::RgbaImage::new(64, 32);
    let mut img1_raw = image::RgbaImage::new(64, 32);
    for y in 0..32 {
        for x in 0..64 {
            let v0 = if (10..50).contains(&x) { 220 } else { 60 };
            let v1 = if (24..40).contains(&x) { 20 } else { 200 };
            img0_raw.put_pixel(x, y, image::Rgba([v0, v0, v0, 255]));
            img1_raw.put_pixel(x, y, image::Rgba([v1, v1, v1, 255]));
        }
    }
    let images = [
        image::DynamicImage::ImageRgba8(img0_raw),
        image::DynamicImage::ImageRgba8(img1_raw),
    ];
    let editor = crate::panorama::EditorState {
        projection: crate::types::Projection::Spherical,
        output_width: 64,
        output_height: 32,
        ..Default::default()
    };
    let masks = BTreeMap::new();
    let gains = vec![ImageGain::default(); 2];
    let run = |constraints: Option<&crate::seam::SeamConstraintsField>,
               band: u32,
               levels: u32|
     -> Vec<u16> {
        let ctx = SeamContext {
            images: &images,
            cameras: &[cam_identity(100.0), cam_identity(100.0)],
            editor: &editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &masks,
            gains: &gains,
            priorities: None,
            seam_params: Some(crate::seam::SeamParams {
                priority_weight: 1.0,
                smoothness_weight: 0.1,
                levels,
                mincut_band: band,
                precision_log2: 0,
                init: crate::seam::SeamInit::Greedy,
                mask_seam_only: false,
            }),
            localwarp: None,
            deghost: None,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            constraints,
        };
        match OptimumSeamFinder.compute_seam(&ctx).unwrap() {
            SeamMap::LabelMap { labels, .. } => labels,
        }
    };

    for (band, levels) in [(0u32, 1u32), (8, 1), (0, 3), (8, 3)] {
        let free = run(None, band, levels);
        let zeros = crate::seam::SeamConstraintsField {
            width: 64,
            height: 32,
            pins: vec![0u16; 64 * 32],
        };
        let empty = run(Some(&zeros), band, levels);
        assert_eq!(
            free, empty,
            "all-zero constraints must be byte-identical (band={band} levels={levels})"
        );
    }
}

#[test]
fn dimension_mismatch_constraints_are_an_error() {
    let f = IdenticalPairFixture::new(32, 16);
    let bad = crate::seam::SeamConstraintsField {
        width: 31,
        height: 16,
        pins: vec![0u16; 31 * 16],
    };
    let mut ctx = f.ctx();
    ctx.constraints = Some(&bad);
    assert!(OptimumSeamFinder.compute_seam(&ctx).is_err());
}

#[test]
fn out_of_range_pins_are_ignored_deterministically() {
    // Pins referencing an image index at or beyond the image count are
    // treated as unconstrained; the solve stays deterministic and error-free.
    let f = IdenticalPairFixture::new(32, 16);
    let mut pins = vec![0u16; 32 * 16];
    pins[8 * 32 + 16] = 5; // image index 4 >= n=2 → dropped
    pins[9 * 32 + 16] = 2; // image index 1 → valid
    let field = crate::seam::SeamConstraintsField {
        width: 32,
        height: 16,
        pins,
    };
    let mut ctx = f.ctx();
    ctx.constraints = Some(&field);
    let a = OptimumSeamFinder.compute_seam(&ctx).unwrap();
    let b = OptimumSeamFinder.compute_seam(&ctx).unwrap();
    assert_eq!(a.dimensions(), b.dimensions());
    assert_eq!(
        a.label_at(16, 8),
        1,
        "valid pin (image 1) must hold even next to a dropped pin"
    );
    assert_eq!(a.label_at(16, 9), b.label_at(16, 9));
}

#[test]
fn constrained_solve_is_deterministic() {
    let mut img0_raw = image::RgbaImage::new(48, 24);
    let mut img1_raw = image::RgbaImage::new(48, 24);
    for y in 0..24 {
        for x in 0..48 {
            let v0 = (((x * 7 + y * 13) % 64) * 4) as u8;
            let v1 = (((x * 11 + y * 5) % 64) * 4) as u8;
            img0_raw.put_pixel(x, y, image::Rgba([v0, v0, v0, 255]));
            img1_raw.put_pixel(x, y, image::Rgba([v1, v1, v1, 255]));
        }
    }
    let images = [
        image::DynamicImage::ImageRgba8(img0_raw),
        image::DynamicImage::ImageRgba8(img1_raw),
    ];
    let editor = crate::panorama::EditorState {
        projection: crate::types::Projection::Spherical,
        output_width: 48,
        output_height: 24,
        ..Default::default()
    };
    let masks = BTreeMap::new();
    let gains = vec![ImageGain::default(); 2];
    let mut pins = vec![0u16; 48 * 24];
    for y in 6..18 {
        for x in 12..36 {
            if (x + y) % 3 == 0 {
                pins[y * 48 + x] = 1 + ((x / 12) % 2) as u16;
            }
        }
    }
    let field = crate::seam::SeamConstraintsField {
        width: 48,
        height: 24,
        pins,
    };
    let labels = (0..2)
        .map(|_| {
            let ctx = SeamContext {
                images: &images,
                cameras: &[cam_identity(100.0), cam_identity(100.0)],
                editor: &editor,
                viewpoint_plane_axis: "z",
                parallax: None,
                masks: &masks,
                gains: &gains,
                priorities: None,
                seam_params: Some(crate::seam::SeamParams {
                    priority_weight: 1.0,
                    smoothness_weight: 0.1,
                    levels: 1,
                    mincut_band: 8,
                    precision_log2: 0,
                    init: crate::seam::SeamInit::Greedy,
                    mask_seam_only: false,
                }),
                localwarp: None,
                deghost: None,
                input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
                constraints: Some(&field),
            };
            match OptimumSeamFinder.compute_seam(&ctx).unwrap() {
                SeamMap::LabelMap { labels, .. } => labels,
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        labels[0], labels[1],
        "constrained solve must be deterministic"
    );
    for (i, &p) in field.pins.iter().enumerate() {
        if p != 0 {
            assert_eq!(labels[0][i], p - 1, "pin must hold in the final map at {i}");
        }
    }
}

/// Textured two-image fixture exercising the pyramid, ICM, and min-cut
/// stages on a canvas whose dims divide evenly by 8 (so a 1/8 solve
/// upscales to exact 8x8 blocks).
struct TexturedPairFixture {
    images: [image::DynamicImage; 2],
    cameras: [crate::types::CameraPose; 2],
    editor: crate::panorama::EditorState,
    masks: BTreeMap<u32, crate::render::MaskImage>,
    gains: Vec<ImageGain>,
}

impl TexturedPairFixture {
    fn new() -> Self {
        let (out_w, out_h) = (64u32, 32u32);
        let mut img0_raw = image::RgbaImage::new(out_w, out_h);
        let mut img1_raw = image::RgbaImage::new(out_w, out_h);
        for y in 0..out_h {
            for x in 0..out_w {
                let v0 = (((x * 7 + y * 13) % 64) * 4) as u8;
                let v1 = (((x * 11 + y * 5) % 64) * 4) as u8;
                img0_raw.put_pixel(x, y, image::Rgba([v0, v0, v0, 255]));
                img1_raw.put_pixel(x, y, image::Rgba([v1, v1, v1, 255]));
            }
        }
        Self {
            images: [
                image::DynamicImage::ImageRgba8(img0_raw),
                image::DynamicImage::ImageRgba8(img1_raw),
            ],
            // Spherical output rays follow the fixed 90 deg hfov
            // convention; focal = out_w/4 keeps the whole small canvas
            // inside both sources' feather > 0 coverage.
            cameras: [cam_identity(16.0), cam_identity(16.0)],
            editor: crate::panorama::EditorState {
                projection: crate::types::Projection::Spherical,
                output_width: out_w,
                output_height: out_h,
                ..Default::default()
            },
            masks: BTreeMap::new(),
            gains: vec![ImageGain::default(); 2],
        }
    }

    fn run(
        &self,
        precision_log2: i32,
        pins: Option<crate::seam::SeamConstraintsField>,
    ) -> (u32, u32, Vec<u16>) {
        self.run_init(precision_log2, SeamInit::Greedy, pins)
    }

    fn run_init(
        &self,
        precision_log2: i32,
        init: SeamInit,
        pins: Option<crate::seam::SeamConstraintsField>,
    ) -> (u32, u32, Vec<u16>) {
        let constraints = pins.as_ref();
        let ctx = SeamContext {
            images: &self.images,
            cameras: &self.cameras,
            editor: &self.editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &self.masks,
            gains: &self.gains,
            priorities: None,
            seam_params: Some(crate::seam::SeamParams {
                priority_weight: 1.0,
                smoothness_weight: 0.1,
                levels: 3,
                mincut_band: 8,
                precision_log2,
                init,
                mask_seam_only: false,
            }),
            localwarp: None,
            deghost: None,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            constraints,
        };
        match OptimumSeamFinder.compute_seam(&ctx).unwrap() {
            SeamMap::LabelMap {
                width,
                height,
                labels,
            } => (width, height, labels),
        }
    }
}

fn fnv1a_labels(labels: &[u16]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for l in labels {
        for b in l.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

#[test]
fn opaque_wide_coverage_matches_full_sampler() {
    let images = [
        image::DynamicImage::ImageRgb16(image::ImageBuffer::from_pixel(
            3,
            2,
            image::Rgb([42u16, 1000, 65535]),
        )),
        image::DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(
            3,
            2,
            image::Rgb([0.1f32, 1.0, 2.0]),
        )),
        image::DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(3, 2, |x, _| {
            image::Rgba([42u16, 1000, 65535, if x == 0 { 0 } else { 65535 }])
        })),
    ];
    for img in &images {
        for (x, y) in [
            (-0.1, 0.0),
            (0.0, 0.0),
            (0.5, 0.5),
            (2.0, 1.0),
            (2.01, 1.0),
            (1.0, 1.01),
        ] {
            let decode = crate::color::InputDecodePolicy::AssumeSRGB;
            assert_eq!(
                seam_sample_has_coverage(img, None, x, y, decode),
                crate::sample::alpha_is_coverage(seam_sample(img, None, x, y, decode).1),
                "{} at ({x},{y})",
                img.color().channel_count()
            );
        }
    }
}

#[test]
fn seam_wide_samples_keep_linear_highlights_and_sub_byte_gradients() {
    let mut hdr = image::Rgb32FImage::new(3, 1);
    hdr.put_pixel(0, 0, image::Rgb([0.5, 0.5, 0.5]));
    hdr.put_pixel(1, 0, image::Rgb([1.5, 1.5, 1.5]));
    hdr.put_pixel(2, 0, image::Rgb([3.0, 3.0, 3.0]));
    let img = image::DynamicImage::ImageRgb32F(hdr);
    let decode = crate::color::InputDecodePolicy::AssumeSRGB;
    assert!((seam_sample(&img, None, 1.0, 0.0, decode).0[0] - 1.5).abs() < 1e-6);
    assert!(seam_gradients(&img, None, decode)[1] > 5.0);
    let mut wide = image::ImageBuffer::from_pixel(3, 1, image::Rgb([10000u16; 3]));
    wide.put_pixel(2, 0, image::Rgb([10020u16; 3]));
    let img = image::DynamicImage::ImageRgb16(wide);
    assert!(seam_gradients(&img, None, crate::color::InputDecodePolicy::AssumeLinear)[1] > 0.0);
}

#[test]
fn precision_zero_is_byte_identical_to_the_legacy_solve() {
    // Commit gate for the `seamfindingprecision` knob: `precision_log2 = 0`
    // must keep the loop bounds `(0..levels)`, the full-resolution cleanup,
    // and the min-cut stage exactly as before the knob existed. The
    // constant below is the FNV-1a digest of the label field produced by
    // the pre-knob implementation on this fixture (captured before the
    // change landed); the dataset suite proves the same at pixel level.
    let f = TexturedPairFixture::new();
    let (w0, h0, a) = f.run(0, None);
    let (_, _, b) = f.run(0, None);
    assert_eq!((w0, h0), (64, 32));
    assert_eq!(a, b, "p=0 solve must be deterministic");
    const GOLDEN_P0_LABELS_FNV1A: u64 = 0xdee2de0b52097cc5;
    assert_eq!(
        fnv1a_labels(&a),
        GOLDEN_P0_LABELS_FNV1A,
        "p=0 must reproduce the legacy label field byte-for-byte"
    );
}

#[test]
fn precision_minus_three_solves_coarse_and_upscales_valid_labels() {
    // The solved finest scale is 1/8 (an 8x4 solve); full-resolution
    // validity repair can change labels within an upscaled 8x8 block.
    let f = TexturedPairFixture::new();
    let (w, h, a) = f.run(-3, None);
    let (_, _, b) = f.run(-3, None);
    assert_eq!((w, h), (64, 32), "the applied map must be full resolution");
    assert_eq!(a, b, "p=-3 solve must be deterministic");
    assert!(a.iter().any(|&label| label != u16::MAX));
}

#[test]
fn coarse_seam_samples_motion_bias_in_the_same_panorama_region() {
    use crate::deghost::{DeghostBias, DeghostMode, DeghostParams};

    let mut fixture = IdenticalPairFixture::new(128, 96);
    fixture.editor.projection = crate::types::Projection::Rectilinear;
    fixture.editor.rectilinear_hfov_deg = Some(75.0);
    let bias = DeghostBias {
        out_w: 128,
        out_h: 96,
        w: 4,
        h: 1,
        ghost: vec![0.0, 0.0, 0.0, 1.0],
        preferred_label: vec![u16::MAX, u16::MAX, u16::MAX, 1],
        capture_pass: None,
        dev: vec![vec![0.0; 4]; 2],
        params: DeghostParams {
            enabled: true,
            mode: DeghostMode::Hard,
            bias_weight: 10.0,
            ..Default::default()
        },
    };
    for precision_log2 in [0, -1, -2] {
        let mut ctx = fixture.ctx();
        ctx.priorities = None;
        ctx.deghost = Some(&bias);
        ctx.seam_params = Some(crate::seam::SeamParams {
            precision_log2,
            levels: 2,
            mincut_band: 3,
            ..Default::default()
        });
        let seam = OptimumSeamFinder.compute_seam(&ctx).unwrap();
        assert_eq!(seam.label_at(40, 48), 0);
        assert_eq!(seam.label_at(107, 48), 1, "precision {precision_log2}");
    }
}

#[test]
fn coarse_repair_respects_transparency_and_conflicting_pins() {
    let mut f = TexturedPairFixture::new();
    // Image 0 is wholly transparent; image 1 is the only eligible donor.
    // The coarse cost still assigns labels in uncovered areas, so the
    // full-resolution repair must never retain image 0 where 1 covers.
    if let image::DynamicImage::ImageRgba8(img) = &mut f.images[0] {
        for p in img.pixels_mut() {
            p.0[3] = 0;
        }
    }
    let (_, _, labels) = f.run(-3, None);
    assert!(labels.contains(&1));
    assert!(!labels.contains(&0));
    let mut pins = vec![0; 64 * 32];
    let covered = labels.iter().position(|&p| p == 1).unwrap();
    pins[covered] = 1;
    let field = crate::seam::SeamConstraintsField {
        width: 64,
        height: 32,
        pins,
    };
    let ctx = SeamContext {
        images: &f.images,
        cameras: &f.cameras,
        editor: &f.editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &f.masks,
        gains: &f.gains,
        priorities: None,
        seam_params: Some(crate::seam::SeamParams {
            precision_log2: -3,
            ..Default::default()
        }),
        localwarp: None,
        deghost: None,
        input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
        constraints: Some(&field),
    };
    let err = OptimumSeamFinder
        .compute_seam(&ctx)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("seam pin") && err.contains("eligible coverage"),
        "{err}"
    );
}

#[test]
fn coarse_repair_uses_wide_alpha_at_coverage_threshold() {
    let mut f = TexturedPairFixture::new();
    // 258/65535 is above 1/255, but conversion to u8 quantizes it
    // to 1/255, which would incorrectly discard this donor.
    f.images[0] = image::DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(
        64,
        32,
        image::Rgba([5000u16, 5000, 5000, 258]),
    ));
    f.images[1] = image::DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(
        64,
        32,
        image::Rgba([5000u16, 5000, 5000, 0]),
    ));
    let (_, _, labels) = f.run(-3, None);
    assert!(
        labels.contains(&0),
        "wide alpha above the render threshold must provide coverage"
    );
    assert!(!labels.contains(&1));
}

#[test]
fn coarse_repair_does_not_choose_fully_excluded_donors() {
    let mut f = TexturedPairFixture::new();
    let mut mask = crate::render::MaskImage::new_empty(64, 32);
    for rgb in mask.values.as_chunks_mut::<3>().0 {
        rgb[0] = 255;
        rgb[1] = 255; // exclusion wins even when preference is also set
    }
    f.masks.insert(0, mask);
    let (_, _, labels) = f.run(-3, None);
    assert!(labels.contains(&1));
    assert!(!labels.contains(&0));
}

#[test]
fn coarse_seam_only_keeps_red_sole_coverage_but_prefers_unmasked_overlap() {
    let mut f = IdenticalPairFixture::new(64, 32);
    f.priorities = [0, 0];
    let mut mask = crate::render::MaskImage::new_empty(64, 32);
    for rgb in mask.values.as_chunks_mut::<3>().0 {
        rgb[0] = 255;
    }
    f.masks.insert(0, mask);
    // Image 1 has no coverage, leaving red-masked image 0 as the only
    // possible source. Full precision is the existing behavior oracle.
    f.cameras[1].rotation = [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];
    let run = |f: &IdenticalPairFixture, precision, seam_only| {
        let mut ctx = f.ctx();
        let mut params = ctx.seam_params.unwrap();
        params.precision_log2 = precision;
        params.mask_seam_only = seam_only;
        ctx.seam_params = Some(params);
        OptimumSeamFinder.compute_seam(&ctx).unwrap()
    };
    let full = run(&f, 0, true);
    let coarse = run(&f, -2, true);
    let transparent = run(&f, -2, false);
    let red_mask = f.masks.remove(&0).unwrap();
    let reference = run(&f, -2, false);
    f.masks.insert(0, red_mask);
    let mut covered = 0;
    for y in 0..32 {
        for x in 0..64 {
            if reference.label_at(x, y) == 0 {
                covered += 1;
                assert_eq!(full.label_at(x, y), 0);
                assert_eq!(coarse.label_at(x, y), 0);
                assert_eq!(transparent.label_at(x, y), u16::MAX);
            }
        }
    }
    assert!(covered > 100);

    // In an overlap, red still steers the seam to image 1.
    f.cameras[1] = f.cameras[0].clone();
    let overlap = run(&f, -2, true);
    assert_eq!(overlap.label_at(32, 16), 1);

    // An explicit pin remains authoritative even on a red seam-only
    // source; transparent mode still rejects the same pin.
    let mut pins = vec![0; 64 * 32];
    pins[16 * 64 + 32] = 1;
    let field = crate::seam::SeamConstraintsField {
        width: 64,
        height: 32,
        pins,
    };
    let mut ctx = f.ctx();
    let mut params = ctx.seam_params.unwrap();
    params.precision_log2 = -2;
    params.mask_seam_only = true;
    ctx.seam_params = Some(params);
    ctx.constraints = Some(&field);
    assert_eq!(
        OptimumSeamFinder
            .compute_seam(&ctx)
            .unwrap()
            .label_at(32, 16),
        0
    );
    params.mask_seam_only = false;
    ctx.seam_params = Some(params);
    assert!(OptimumSeamFinder.compute_seam(&ctx).is_err());
}

#[test]
fn precision_coarse_solve_keeps_the_full_resolution_pin_contract() {
    // Hard seam constraints are authored at full resolution and the
    // returned map is full resolution, so pins must hold exactly even
    // when the solve happened at 1/8 and was nearest-upscaled.
    let f = TexturedPairFixture::new();
    let (_, _, coverage) = f.run(-3, None);
    let mut pins = vec![0u16; 64 * 32];
    for y in 4..28 {
        for x in 4..60 {
            if (x + y) % 5 == 0 && coverage[y * 64 + x] != u16::MAX {
                pins[y * 64 + x] = 1 + ((x / 30) % 2) as u16;
            }
        }
    }
    let field = crate::seam::SeamConstraintsField {
        width: 64,
        height: 32,
        pins,
    };
    let (_, _, labels) = f.run(-3, Some(field.clone()));
    assert_eq!(labels.len(), 64 * 32);
    for (i, &p) in field.pins.iter().enumerate() {
        if p != 0 {
            assert_eq!(labels[i], p - 1, "pin must hold in the upscaled map at {i}");
        }
    }
}

// ---- Min-cut edge-weight source ----

/// Standard IEC 61966-2-1 sRGB transfer function, the exact inverse of
/// the `AssumeSRGB` decode used by `sample_rgb`, so tests can author
/// images with a prescribed LINEAR luma.
fn srgb_encode(linear: f32) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let v = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Gray u8 image from a per-pixel linear luma closure.
fn gray_image_from_linear(w: u32, h: u32, luma: impl Fn(u32, u32) -> f32) -> image::DynamicImage {
    let mut img = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = srgb_encode(luma(x, y));
            img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
        }
    }
    image::DynamicImage::ImageRgba8(img)
}

/// Shared harness for the edge-weight tests: two identity cameras on a
/// small spherical canvas (focal = w/4 keeps the whole canvas inside both
/// sources' coverage, as in `TexturedPairFixture`). The fixture owns its
/// data; `ctx`/`pieces` lend it to a `MincutCostModel` built in the test.
struct EdgeWeightFixture {
    images: [image::DynamicImage; 2],
    cameras: [crate::types::CameraPose; 2],
    editor: crate::panorama::EditorState,
    masks: BTreeMap<u32, crate::render::MaskImage>,
    gains: Vec<ImageGain>,
}

impl EdgeWeightFixture {
    fn new(a: image::DynamicImage, b: image::DynamicImage) -> Self {
        Self {
            images: [a, b],
            cameras: [cam_identity(16.0), cam_identity(16.0)],
            editor: crate::panorama::EditorState {
                projection: crate::types::Projection::Spherical,
                output_width: 64,
                output_height: 32,
                ..Default::default()
            },
            masks: BTreeMap::new(),
            gains: vec![ImageGain::default(); 2],
        }
    }

    fn ctx(&self) -> SeamContext<'_> {
        SeamContext {
            images: &self.images,
            cameras: &self.cameras,
            editor: &self.editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &self.masks,
            gains: &self.gains,
            priorities: None,
            seam_params: None,
            localwarp: None,
            deghost: None,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            constraints: None,
        }
    }

    fn pieces(&self) -> EdgeWeightPieces {
        let rgba: Vec<Option<image::RgbaImage>> =
            self.images.iter().map(|i| Some(i.to_rgba8())).collect();
        let grads: Vec<Vec<f32>> = rgba
            .iter()
            .map(|img| {
                compute_sobel_grad_mag_with_decode(
                    img.as_ref().unwrap(),
                    crate::color::InputDecodePolicy::AssumeSRGB,
                )
            })
            .collect();
        let dims: Vec<(u32, u32)> = rgba
            .iter()
            .map(|img| img.as_ref().unwrap().dimensions())
            .collect();
        let rots: Vec<nalgebra::Matrix3<f64>> =
            self.cameras.iter().map(camera_rotation_matrix).collect();
        EdgeWeightPieces {
            rgba,
            grads,
            dims,
            rots,
            rot_inv: nalgebra::Matrix3::identity(),
        }
    }
}

struct EdgeWeightPieces {
    rgba: Vec<Option<image::RgbaImage>>,
    grads: Vec<Vec<f32>>,
    dims: Vec<(u32, u32)>,
    rots: Vec<nalgebra::Matrix3<f64>>,
    rot_inv: nalgebra::Matrix3<f64>,
}

/// Borrow all fixture state into a `MincutCostModel` (smoothness weight
/// 0.1, no parallax/priorities/stress — the plain luma pipeline).
fn edge_model<'a>(
    fixture: &'a EdgeWeightFixture,
    ctx: &'a SeamContext<'_>,
    pieces: &'a EdgeWeightPieces,
) -> MincutCostModel<'a> {
    MincutCostModel {
        ctx,
        editor: &fixture.editor,
        rgba: &pieces.rgba,
        grads: &pieces.grads,
        dims: &pieces.dims,
        rots: &pieces.rots,
        rot_inv: &pieces.rot_inv,
        default_axis: PlaneAxis::Z,
        depth_hints: None,
        priorities: None,
        priority_weight: 1.0,
        interior_weight: MINCUT_INTERIOR_SUPPORT_WEIGHT,
        stress_field: None,
        has_localwarp: false,
        out_w: 64,
        out_h: 32,
        pixel_ctx_memo: std::cell::RefCell::new(None),
    }
}

/// Left half label 0, right half label 1 — the geometric seam these
/// tests expect the min-cut to be able to keep.
fn split_labels(w: u32, h: u32) -> Vec<u16> {
    let mut labels = vec![0u16; (w * h) as usize];
    for y in 0..h {
        for x in w / 2..w {
            labels[(y * w + x) as usize] = 1;
        }
    }
    labels
}

/// Disagreement at every band pixel of [`split_labels`].
fn band_disagreement(fixture: &EdgeWeightFixture, band: u32) -> BTreeMap<(u32, u32), f32> {
    let (w, h) = (64u32, 32u32);
    let labels = split_labels(w, h);
    let boxes = crate::seam::refine_mincut::label_boxes(&labels, w, 2);
    let pair = crate::seam::refine_mincut::pair_band(&labels, w, h, 0, 1, band, boxes[0], boxes[1]);
    let ctx = fixture.ctx();
    let pieces = fixture.pieces();
    let model = edge_model(fixture, &ctx, &pieces);
    let field = PairDisagreement::new(&model, CellGrid::new(w, h, 1), &pair, 0, 1);
    pair.pixels(w)
        .map(|(x, y, _)| ((x, y), field.at(x, y)))
        .collect()
}

#[test]
fn disagreement_ignores_the_exposure_offset_of_a_pair() {
    let level = |v: f32| gray_image_from_linear(64, 32, move |_, _| v);
    let field = band_disagreement(&EdgeWeightFixture::new(level(0.2), level(0.35)), 8);
    // Every band pixel both frames cover.
    let covered = field.values().filter(|&&d| d < 0.5).count();
    assert!(covered > 200, "{covered}");
    assert!(field.values().all(|&d| d < 1e-4 || d == 1.0), "{field:?}");
}

#[test]
fn disagreement_sees_the_inside_and_the_outline_of_an_object_in_one_frame() {
    // Source columns 41 and up are output columns 38 and up here; output
    // columns above 44 see neither frame.
    let wall = gray_image_from_linear(64, 32, |_, _| 0.2);
    let object = gray_image_from_linear(
        64,
        32,
        |x, _| if (41..=60).contains(&x) { 0.35 } else { 0.2 },
    );
    let field = band_disagreement(&EdgeWeightFixture::new(wall, object), 16);
    let step = 0.35f32.sqrt() - 0.2f32.sqrt();
    assert!(field[&(30, 12)] < 0.01, "{}", field[&(30, 12)]);
    assert!(field[&(36, 12)] > 0.3 * step, "{}", field[&(36, 12)]);
    for x in 39..=41 {
        let d = field[&(x, 12)];
        assert!((d - step).abs() < 0.01, "column {x}: {d}, expected {step}");
    }
}

#[test]
fn disagreement_sees_an_object_as_bright_as_its_background() {
    // A red jacket in front of leaves of the same luma.
    let picture = |jacket: bool| {
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(64, 32, |x, _| {
            let [r, g, b] = if jacket && (41..=60).contains(&x) {
                [0.55, 0.05, 0.05]
            } else {
                [0.05, 0.20, 0.05]
            }
            .map(srgb_encode);
            image::Rgba([r, g, b, 255])
        }))
    };
    let field = band_disagreement(&EdgeWeightFixture::new(picture(false), picture(true)), 16);
    assert!(field[&(30, 12)] < 0.01, "{}", field[&(30, 12)]);
    assert!(field[&(40, 12)] > 0.25, "{}", field[&(40, 12)]);
}

#[test]
fn disagreement_is_deterministic_and_matches_the_golden_sums() {
    // Determinism golden for the disagreement of a textured pair:
    // identical runs produce identical fields, and the number of values
    // with three position-weighted sums pins them against accidental
    // drift. A digest of the bytes would not do: the maths libraries of
    // the platforms differ in the last bits. Regenerate only on purpose.
    let mut img0_raw = image::RgbaImage::new(64, 32);
    let mut img1_raw = image::RgbaImage::new(64, 32);
    for y in 0..32 {
        for x in 0..64 {
            let v0 = (((x * 7 + y * 13) % 64) * 4) as u8;
            let v1 = (((x * 11 + y * 5) % 64) * 4) as u8;
            img0_raw.put_pixel(x, y, image::Rgba([v0, v0, v0, 255]));
            img1_raw.put_pixel(x, y, image::Rgba([v1, v1, v1, 255]));
        }
    }
    let fixture = EdgeWeightFixture::new(
        image::DynamicImage::ImageRgba8(img0_raw),
        image::DynamicImage::ImageRgba8(img1_raw),
    );
    let first = band_disagreement(&fixture, 8);
    let second = band_disagreement(&fixture, 8);
    assert_eq!(first, second);
    let mut sums = [0.0f64; 3];
    for (&(x, y), &v) in &first {
        let (k, v) = ((y * 64 + x) as usize, f64::from(v));
        sums[0] += v;
        sums[1] += v * (k % 64) as f64;
        sums[2] += v * ((k * 7919) % 101) as f64;
    }
    const GOLDEN_COUNT: usize = 512;
    const GOLDEN_SUMS: [f64; 3] = [342.096_559_331, 10_774.801_392_734, 17_166.873_926_967];
    assert_eq!(first.len(), GOLDEN_COUNT, "sums {sums:?}");
    for (got, want) in sums.iter().zip(GOLDEN_SUMS) {
        assert!(
            (got - want).abs() <= want.abs() * 1e-5,
            "disagreement drifted ({sums:?}, expected {GOLDEN_SUMS:?})"
        );
    }
}

// ---- Seam init ----

#[test]
fn explicit_greedy_init_is_byte_identical_to_default() {
    // `SeamInit::Greedy` is the serde default: an explicit Greedy and a
    // default/missing field must produce the same label field, and both
    // stay byte-identical to the pre-knob solve (the precision golden
    // above pins the exact field on this fixture).
    let f = TexturedPairFixture::new();
    let default_run = f.run(0, None);
    let greedy_run = f.run_init(0, SeamInit::Greedy, None);
    assert_eq!(default_run, greedy_run);
}

#[test]
fn watershed_init_differs_from_greedy_at_the_init_stage() {
    // Wiring gate: on this fixture the two inits genuinely differ after
    // the init stage (they converge to the same final field after
    // ICM/cleanup/min-cut, which the shared golden documents).
    let f = TexturedPairFixture::new();
    let rgba: Vec<Option<image::RgbaImage>> = f.images.iter().map(|i| Some(i.to_rgba8())).collect();
    let grads: Vec<Vec<f32>> = rgba
        .iter()
        .map(|img| {
            compute_sobel_grad_mag_with_decode(
                img.as_ref().unwrap(),
                crate::color::InputDecodePolicy::AssumeSRGB,
            )
        })
        .collect();
    let dims: Vec<(u32, u32)> = rgba
        .iter()
        .map(|i| i.as_ref().unwrap().dimensions())
        .collect();
    let rots: Vec<nalgebra::Matrix3<f64>> = f.cameras.iter().map(camera_rotation_matrix).collect();
    let rot_inv = nalgebra::Matrix3::identity();
    let ctx = SeamContext {
        images: &f.images,
        cameras: &f.cameras,
        editor: &f.editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &f.masks,
        gains: &f.gains,
        priorities: None,
        seam_params: None,
        localwarp: None,
        deghost: None,
        input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };
    let target_editor = scaled_target_editor(&ctx, 64, 32);
    let init = InitCostModel {
        ctx: &ctx,
        editor: &target_editor,
        rgba: &rgba,
        grads: &grads,
        dims: &dims,
        rots: &rots,
        rot_inv: &rot_inv,
        default_axis: PlaneAxis::Z,
        depth_hints: None,
        priorities: None,
        priority_weight: 1.0,
        has_localwarp: false,
        out_w: 64,
        out_h: 32,
    };
    let mut greedy = vec![u16::MAX; 64 * 32];
    crate::seam::watershed::watershed_init(2, 64, 32, None, &mut greedy, |x, y, label| {
        init.cost(x, y, label as usize)
    })
    .unwrap();
    let mut per_pixel = vec![u16::MAX; 64 * 32];
    for y in 0..32u32 {
        for x in 0..64u32 {
            let idx = (y * 64 + x) as usize;
            let mut best = f32::INFINITY;
            let mut arg = u16::MAX;
            for i in 0..2u16 {
                if let Some(c) = init.cost(x, y, i as usize).unwrap() {
                    if c < best {
                        best = c;
                        arg = i;
                    }
                }
            }
            per_pixel[idx] = arg;
        }
    }
    assert_ne!(
        greedy, per_pixel,
        "watershed init must differ from the per-pixel argmin on this fixture"
    );
}

#[test]
fn watershed_init_solve_is_deterministic() {
    // Integration gate for `SeamInit::Watershed`: the whole existing
    // pipeline (upscale, ICM, cleanup, min-cut) runs on top of the
    // watershed init and the result is deterministic. Uncovered canvas
    // margins stay u16::MAX exactly as under greedy (the fixture's
    // identity cameras do not cover the full canvas).
    let f = TexturedPairFixture::new();
    let (w, h, a) = f.run_init(0, SeamInit::Watershed, None);
    let (_, _, b) = f.run_init(0, SeamInit::Watershed, None);
    assert_eq!((w, h), (64, 32));
    assert_eq!(a, b, "watershed solve must be deterministic");
    let mut hash: u64 = 0xcbf29ce484222325;
    for l in &a {
        for b in l.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    // On this fixture the watershed init differs from greedy at the init
    // stage (see the wiring gate below) but the pipeline converges to
    // the same final field — the digest pins that convergence.
    const GOLDEN_WATERSHED_LABELS_FNV1A: u64 = 0xdee2_de0b_5209_7cc5;
    assert_eq!(
        hash, GOLDEN_WATERSHED_LABELS_FNV1A,
        "watershed label field drifted; regenerate only intentionally"
    );
}

#[test]
fn watershed_init_keeps_the_pin_contract() {
    // Pins are watershed seeds: they hold through the watershed init and
    // the whole downstream pipeline.
    let f = TexturedPairFixture::new();
    let mut pins = vec![0u16; 64 * 32];
    for y in 4..28 {
        for x in 4..60 {
            if (x + y) % 7 == 0 {
                pins[y * 64 + x] = 1 + ((x / 32) % 2) as u16;
            }
        }
    }
    let field = crate::seam::SeamConstraintsField {
        width: 64,
        height: 32,
        pins,
    };
    let (_, _, labels) = f.run_init(0, SeamInit::Watershed, Some(field.clone()));
    for (i, &p) in field.pins.iter().enumerate() {
        if p != 0 {
            assert_eq!(labels[i], p - 1, "pin must hold through watershed at {i}");
        }
    }
}
