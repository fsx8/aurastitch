use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum FeatureDetector {
    Akaze,
    Orb,
    Sift,
    /// Pure-Rust ORB (FAST-9 + steered BRIEF-256); identical in all builds.
    OrbRust,
}

impl FeatureDetector {
    pub fn as_str(self) -> &'static str {
        match self {
            FeatureDetector::Akaze => "akaze",
            FeatureDetector::Orb => "orb",
            FeatureDetector::Sift => "sift",
            FeatureDetector::OrbRust => "orb_rust",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Projection {
    /// Equirectangular (legacy name kept for compatibility).
    Spherical,
    Cylindrical,
    Mercator,
    /// Equirectangular rotated 90 degrees ("transverse" variant).
    TransverseEquirectangular,
    /// Cylindrical rotated 90 degrees ("transverse" variant).
    TransverseCylindrical,
    /// Mercator rotated 90 degrees ("transverse" variant).
    TransverseMercator,
    Rectilinear,
    /// Circular fisheye (output projection).
    CircularFisheye,
    /// Full-frame fisheye (output projection).
    FullframeFisheye,
    /// Vedutismo (Panini-like) projection.
    Vedutismo,
    /// Transverse Vedutismo.
    TransverseVedutismo,
    /// Stereographic (azimuthal) projection.
    Stereographic,
    /// Stereographic with a down-facing center.
    StereographicDown,
}

/// Project-wide stitching geometry mode.
///
/// - `Panorama`: classic panorama stitching (camera rotations + projection).
/// - `PlanarMosaic`: planar/collage stitching on a 2D canvas (homography/affine), no panorama warping.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum StitchMode {
    #[default]
    Panorama,
    PlanarMosaic,
}

impl StitchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            StitchMode::Panorama => "panorama",
            StitchMode::PlanarMosaic => "planar_mosaic",
        }
    }
}

/// Transform model used for planar/mosaic stitching.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum PlanarTransformModel {
    Affine,
    #[default]
    Homography,
}

impl PlanarTransformModel {
    pub fn as_str(self) -> &'static str {
        match self {
            PlanarTransformModel::Affine => "affine",
            PlanarTransformModel::Homography => "homography",
        }
    }
}

impl Projection {
    pub fn as_str(self) -> &'static str {
        match self {
            Projection::Spherical => "spherical",
            Projection::Cylindrical => "cylindrical",
            Projection::Mercator => "mercator",
            Projection::TransverseEquirectangular => "transverse-equirectangular",
            Projection::TransverseCylindrical => "transverse-cylindrical",
            Projection::TransverseMercator => "transverse-mercator",
            Projection::Rectilinear => "rectilinear",
            Projection::CircularFisheye => "circular-fisheye",
            Projection::FullframeFisheye => "fullframe-fisheye",
            Projection::Vedutismo => "vedutismo",
            Projection::TransverseVedutismo => "transverse-vedutismo",
            Projection::Stereographic => "stereographic",
            Projection::StereographicDown => "stereographic-down",
        }
    }

    pub fn is_transverse(self) -> bool {
        matches!(
            self,
            Projection::TransverseEquirectangular
                | Projection::TransverseCylindrical
                | Projection::TransverseMercator
                | Projection::TransverseVedutismo
        )
    }
}

/// Parameters controlling the panorama stitching process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StitchParams {
    /// The feature detection algorithm to use for finding correspondences.
    pub feature_detector: FeatureDetector,
    /// Minimum confidence threshold for accepting matches (0.0-1.0).
    pub confidence_threshold: f64,
    /// The projection type for the output panorama.
    pub projection: Projection,
    /// Blending strength for multiband blending (1-10).
    pub blend_strength: f32,
    /// If true, skip EXIF validation and force stitching even with incompatible images.
    pub force: bool,
    /// If true, allow (and attempt) heuristic fisheye/ultra-wide inputs instead of requiring `--force`.
    ///
    /// Historical note: introduced during Phase C.
    pub allow_fisheye: bool,
    /// Desired horizontal field-of-view (degrees) for fisheye undistortion output.
    /// Default is 90.0 degrees if not specified.
    #[serde(default)]
    pub fisheye_output_fov_deg: Option<f64>,
    /// If set, inputs are downscaled for a faster CPU preview such that
    /// `max(width, height) <= preview_max_dimension`.
    pub preview_max_dimension: Option<u32>,
    /// Optional manual correspondences to guide alignment.
    #[serde(default)]
    pub control_points: Option<crate::control_points::ControlPoints>,
    /// Parameters controlling exposure compensation.
    #[serde(default)]
    pub exposure_comp: crate::photometric::exposure::ExposureCompParams,
    /// Parameters controlling white balance.
    #[serde(default)]
    pub white_balance: crate::photometric::white_balance::WhiteBalanceParams,
    /// Per-image white balance overrides.
    #[serde(default)]
    pub per_image_white_balance:
        BTreeMap<u32, crate::photometric::white_balance::PerImageWhiteBalance>,
    /// Parameters controlling vignetting correction.
    #[serde(default)]
    pub vignetting: Option<crate::photometric::vignetting::VignettingParams>,
    /// Group IDs for exposure linking.
    #[serde(default)]
    pub exposure_group_ids: BTreeMap<u32, String>,
    /// Group IDs for white balance linking.
    #[serde(default)]
    pub white_balance_group_ids: BTreeMap<u32, String>,
    /// Group IDs for vignetting linking.
    #[serde(default)]
    pub vignette_group_ids: BTreeMap<u32, String>,
    /// HDR workflow to use.
    #[serde(default)]
    pub hdr_workflow: crate::hdr::HdrWorkflow,
    /// Tone mapping parameters.
    #[serde(default)]
    pub tonemap: crate::hdr::ToneMapParams,
    /// RAW preprocessing parameters.
    #[serde(default)]
    pub raw_preprocess: crate::raw::RawPreprocessParams,
    /// Viewpoint plane axis.
    #[serde(default = "default_viewpoint_plane_axis")]
    pub viewpoint_plane_axis: String,
}

fn default_viewpoint_plane_axis() -> String {
    "z".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CameraPose {
    pub rotation: [[f64; 3]; 3],
    pub focal_length_px: f64,
    #[serde(default)]
    pub lens: Option<crate::lens::LensParams>,
    #[serde(default)]
    pub ca: Option<crate::color::ChromaticAberrationParams>,
    /// Translation [x, y, z] of the camera relative to the nodal point.
    /// Used for viewpoint correction.
    #[serde(default)]
    pub translation: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation {
    pub image_i: u32,
    pub image_j: u32,
    pub point_i: [f64; 2],
    pub point_j: [f64; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StraightenConstraint {
    /// A line that should be vertical in the world.
    /// Defined by two points in an image.
    VerticalLine {
        image_idx: u32,
        point_a: [f64; 2],
        point_b: [f64; 2],
    },
    /// A line that should be horizontal in the world.
    HorizontalLine {
        image_idx: u32,
        point_a: [f64; 2],
        point_b: [f64; 2],
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationsV1 {
    pub version: u32, // = 1
    pub observations: Vec<Observation>,
    pub image_sizes: Vec<(u32, u32)>,
    pub initial_cameras: Vec<CameraPose>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleResultV1 {
    pub version: u32, // = 1
    pub cameras: Vec<CameraPose>,
    pub mean_reprojection_error: f64,
    pub iterations: u32,
    pub converged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleResultV2 {
    pub version: u32, // = 2
    pub cameras: Vec<CameraPose>,
    pub lens_groups: Vec<crate::lens::LensGroup>,
    pub image_lens_group_ids: Vec<String>,
    pub mean_reprojection_error: f64,
    /// Median per-pair reprojection error. Only the in-process V2 solver
    /// computes it; paths that only carry a mean leave it at the serde
    /// default 0.0 and consumers fall back to the mean.
    #[serde(default)]
    pub median_reprojection_error: f64,
    pub iterations: u32,
    pub converged: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_detector_strings_are_stable() {
        assert_eq!(FeatureDetector::Akaze.as_str(), "akaze");
        assert_eq!(FeatureDetector::Orb.as_str(), "orb");
        assert_eq!(FeatureDetector::Sift.as_str(), "sift");
    }

    #[test]
    fn projection_strings_are_stable() {
        assert_eq!(Projection::Spherical.as_str(), "spherical");
        assert_eq!(Projection::Cylindrical.as_str(), "cylindrical");
        assert_eq!(Projection::Mercator.as_str(), "mercator");
        assert_eq!(
            Projection::TransverseEquirectangular.as_str(),
            "transverse-equirectangular"
        );
        assert_eq!(
            Projection::TransverseCylindrical.as_str(),
            "transverse-cylindrical"
        );
        assert_eq!(
            Projection::TransverseMercator.as_str(),
            "transverse-mercator"
        );
        assert_eq!(Projection::Rectilinear.as_str(), "rectilinear");
        assert_eq!(Projection::CircularFisheye.as_str(), "circular-fisheye");
        assert_eq!(Projection::FullframeFisheye.as_str(), "fullframe-fisheye");
        assert_eq!(Projection::Vedutismo.as_str(), "vedutismo");
        assert_eq!(
            Projection::TransverseVedutismo.as_str(),
            "transverse-vedutismo"
        );
        assert_eq!(Projection::Stereographic.as_str(), "stereographic");
        assert_eq!(Projection::StereographicDown.as_str(), "stereographic-down");
    }

    #[test]
    fn schema_versions_are_one() {
        let obs = ObservationsV1 {
            version: 1,
            observations: Vec::new(),
            image_sizes: Vec::new(),
            initial_cameras: Vec::new(),
        };
        let res = BundleResultV1 {
            version: 1,
            cameras: Vec::new(),
            mean_reprojection_error: 0.0,
            iterations: 0,
            converged: true,
        };
        assert_eq!(obs.version, 1);
        assert_eq!(res.version, 1);
    }

    #[test]
    fn stitch_mode_strings_are_stable() {
        assert_eq!(StitchMode::Panorama.as_str(), "panorama");
        assert_eq!(StitchMode::PlanarMosaic.as_str(), "planar_mosaic");
    }

    #[test]
    fn planar_transform_model_strings_are_stable() {
        assert_eq!(PlanarTransformModel::Affine.as_str(), "affine");
        assert_eq!(PlanarTransformModel::Homography.as_str(), "homography");
    }
}
