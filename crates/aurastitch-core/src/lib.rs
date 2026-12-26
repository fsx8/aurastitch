//! AuraStitch Core - Professional panorama stitching library.
//!
//! This crate provides the core functionality for panorama stitching, including:
//!
//! - **Feature detection**: real photographs via the pure-Rust ORB
//!   (`alignment/features_orb.rs`), plus the deterministic synthetic grid
//!   detectors (`detect_orb`/`detect_akaze`/`detect_sift` fixtures)
//! - **Bundle adjustment** for camera pose refinement
//! - **Control points** for manual alignment guidance
//! - **HDR merging** for exposure-bracketed images
//! - **Fisheye/ultra-wide lens** handling
//! - **EXIF analysis** for camera metadata
//! - **Quality final render** (warp, photometric alignment, seam finding,
//!   blending) driven through `aurastitch-pipeline` / the `aurastitch` CLI
//!
//! # Backends
//!
//! The historical side-by-side mock compositor
//! ([`stitch_images_mock_only`]) exists only for deterministic testing and
//! as a placeholder preview surface; it performs no feature matching, no
//! bundle adjustment, no warping and no seam finding. Real stitching is the
//! alignment pipeline (`alignment::`) + quality final render
//! (`final_render_quality::`), which the CLI drives via
//! `aurastitch align` / `aurastitch stitch` and the desktop app via the
//! pipeline crate.
//!
//! # Example (mock backend — deterministic tests only)
//!
//! ```ignore
//! use aurastitch_core::{stitch_images_mock_only, StitchParams, FeatureDetector, Projection};
//! use std::path::PathBuf;
//!
//! let inputs = vec![PathBuf::from("img1.jpg"), PathBuf::from("img2.jpg")];
//! let params = StitchParams {
//!     feature_detector: FeatureDetector::Akaze, // ignored by the mock
//!     confidence_threshold: 0.8,
//!     projection: Projection::Spherical,
//!     blend_strength: 5.0,
//!     force: false,
//!     allow_fisheye: false,
//!     fisheye_output_fov_deg: None,
//!     preview_max_dimension: Some(2048),
//!     control_points: None,
//!     exposure_comp: Default::default(),
//!     white_balance: Default::default(),
//!     per_image_white_balance: Default::default(),
//!     vignetting: Default::default(),
//!     exposure_group_ids: Default::default(),
//!     white_balance_group_ids: Default::default(),
//!     vignette_group_ids: Default::default(),
//!     hdr_workflow: Default::default(),
//!     tonemap: Default::default(),
//!     raw_preprocess: Default::default(),
//!     viewpoint_plane_axis: "z".to_string(),
//! };
//!
//! // Places the images side by side with a 20% cross-fade overlap. This is
//! // NOT a panorama; use the real pipeline for actual stitching.
//! let result = stitch_images_mock_only(&inputs, params)?;
//! result.preview_image.save("mock_preview.png")?;
//! ```

// Compile-time check: the deterministic mock backend feature must be enabled.
#[cfg(not(feature = "mock"))]
compile_error!("The 'mock' stitcher backend feature must be enabled. Enable with: --features mock");

pub mod alignment;
pub mod ba;
pub mod ba_backend;
pub(crate) mod ba_lm;
pub mod blend_planes;
pub mod bundle_adjuster;
pub mod calibration;
pub mod color;
pub mod control_point_table;
pub mod control_points;
pub mod deghost;
pub mod dither;
pub mod dng_opcodes;
mod error;
pub mod euler;
pub mod exif;
pub mod export;
pub mod fill;
pub mod final_render_baseline;
pub mod final_render_quality;
pub mod flow;
pub mod hdr;
pub mod input;
pub mod input_guard;
pub mod insp;
pub mod interop;
pub mod lens;
pub mod localwarp;
pub mod metrics;
pub mod mosaic;
pub mod observations;
pub mod optimizer_settings;
pub mod overlap;
pub mod panorama;
pub mod parallax;
pub mod patch;
pub mod project;
pub mod raw;
pub mod render;
pub mod sample;
pub mod stack;
pub mod three60;
pub mod types;

pub mod blend;
pub mod photometric;
pub mod seam;

#[cfg(feature = "mock")]
mod stitcher_mock;

pub use error::Error;

pub use panorama::{CropRect, EditorState};
pub use types::{FeatureDetector, PlanarTransformModel, Projection, StitchMode, StitchParams};

/// Output from a panorama stitching operation.
///
/// Contains the resulting panorama image, performance metrics, and camera poses.
#[derive(Debug)]
pub struct StitchOutput {
    /// The stitched panorama image.
    pub preview_image: image::DynamicImage,
    /// Performance and diagnostic metrics from the stitching process.
    pub metrics: metrics::StitchMetrics,
    /// Estimated camera poses for each input image (rotation matrix + focal length).
    pub cameras: Vec<types::CameraPose>,
}

/// Stitch images with the MOCK backend (deterministic, pure Rust).
///
/// The name says what this does: this is the side-by-side 20%-cross-fade
/// compositor with **no** feature detection, no matching, no bundle
/// adjustment, no warping and no seam finding. It logs a warning on every
/// call. It exists for deterministic tests and placeholder preview surfaces
/// only — do not present its output as a panorama.
///
/// Real stitching is the alignment pipeline + quality final render (see the
/// crate docs).
///
/// # Errors
///
/// Returns an error if fewer than 2 input images are provided or images
/// cannot be read or decoded.
#[cfg(feature = "mock")]
pub fn stitch_images_mock_only(
    inputs: &[std::path::PathBuf],
    params: StitchParams,
) -> Result<StitchOutput, Error> {
    tracing::warn!(
        "stitch_images_mock_only: the MOCK backend is active. This is NOT a real panorama stitch: \
         it places images side-by-side with a 20% linear-blend overlap and performs no feature \
         matching, no bundle adjustment, no projection/warping, and no seam finding. Any control \
         points are honored as translation-only offsets. Use the real alignment pipeline + \
         quality final render (e.g. `aurastitch align` then `--final-render-profile quality`) for \
         an actual panorama. The mock backend exists for deterministic testing only."
    );
    let out = stitcher_mock::stitch_images(inputs, &params)?;
    Ok(StitchOutput {
        preview_image: out.preview_image,
        metrics: out.metrics,
        cameras: out.cameras,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    #[test]
    fn stitch_images_requires_two_inputs() {
        let params = StitchParams {
            feature_detector: FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: None,
            control_points: None,
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        };

        let err = stitch_images_mock_only(&[], params.clone()).unwrap_err();
        assert!(matches!(err, Error::NotEnoughInputs));

        let err =
            stitch_images_mock_only(&[std::path::PathBuf::from("a.ppm")], params).unwrap_err();
        assert!(matches!(err, Error::NotEnoughInputs));
    }

    #[test]
    fn mock_stitch_produces_metrics_and_preview() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.ppm");
        let b = dir.path().join("b.ppm");
        std::fs::write(&a, b"P3\n1 1\n255\n255 0 0\n").unwrap();
        std::fs::write(&b, b"P3\n1 1\n255\n0 255 0\n").unwrap();

        let params = StitchParams {
            feature_detector: FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: None,
            control_points: None,
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        };

        let out = stitcher_mock::stitch_images(&[a, b], &params).unwrap();
        let (w, h) = out.preview_image.dimensions();
        assert_eq!((w, h), (2, 1));
        assert_eq!(out.metrics.input_images, 2);
        assert_eq!(out.metrics.lens.len(), 2);
        assert_eq!(out.metrics.exif.len(), 2);
        assert!(out.metrics.timings.total_ms >= out.metrics.timings.stitch_ms);
    }

    #[test]
    fn preview_max_dimension_downscales_inputs_for_mock_backend() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");

        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            100,
            50,
            image::Rgba([255, 0, 0, 255]),
        ));
        img.save(&a).unwrap();
        img.save(&b).unwrap();

        let params = StitchParams {
            feature_detector: FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: Some(10),
            control_points: None,
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        };

        let out = stitcher_mock::stitch_images(&[a, b], &params).unwrap();
        let (w, h) = out.preview_image.dimensions();
        // Each 100x50 input scales to 10x5. Output width is 10 + (10 - overlap(2)) = 18.
        assert_eq!((w, h), (18, 5));
    }

    #[test]
    fn mock_stitch_does_not_produce_negative_offsets_with_mismatched_widths() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");

        let img_a = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            10,
            1,
            image::Rgba([255, 0, 0, 255]),
        ));
        let img_b = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            100,
            1,
            image::Rgba([0, 255, 0, 255]),
        ));
        img_a.save(&a).unwrap();
        img_b.save(&b).unwrap();

        let params = StitchParams {
            feature_detector: FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: None,
            control_points: None,
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        };

        let out = stitcher_mock::stitch_images(&[a, b], &params).unwrap();
        let (w, h) = out.preview_image.dimensions();
        // Overlap is based on the smaller (prev/current) width: round(10 * 0.2) = 2.
        // Output width = 10 + (100 - 2) = 108.
        assert_eq!((w, h), (108, 1));
    }

    #[test]
    fn mock_stitch_uses_manual_control_points_for_translation_alignment() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");

        let img_a = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([255, 0, 0, 255]),
        ));
        let img_b = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([0, 255, 0, 255]),
        ));
        img_a.save(&a).unwrap();
        img_b.save(&b).unwrap();

        // Align image 1 such that its x=0 corresponds to image 0's x=1 (1px overlap).
        let control_points =
            crate::control_points::ControlPoints::V1(crate::control_points::ControlPointsV1 {
                version: 1,
                points: vec![crate::control_points::ControlPoint {
                    id: Some("cp1".to_string()),
                    image_i: 0,
                    image_j: 1,
                    point_i: [1.0, 0.0],
                    point_j: [0.0, 0.0],
                    enabled: None,
                    weight: None,
                }],
            });

        let params = StitchParams {
            feature_detector: FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: None,
            control_points: Some(control_points),
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        };

        let out = stitcher_mock::stitch_images(&[a, b], &params).unwrap();
        let rgba = out.preview_image.to_rgba8();
        assert_eq!(rgba.dimensions(), (3, 1));
        // Overlap pixel should be the average of red and green.
        assert_eq!(rgba.get_pixel(1, 0).0, [127, 127, 0, 255]);
        assert!(out
            .metrics
            .warnings
            .iter()
            .any(|w| w.contains("manual control points enabled")));
    }
}
