//! Automatic alignment pipeline for panorama stitching.
//!
//! From images to solved cameras:
//! - Feature detection + descriptor strategy (ORB, deterministic)
//! - Pair selection + matching graph (sub-quadratic, connected)
//! - Robust CP generation with RANSAC/outlier rejection
//! - Initial placement + optimizer preset (fast vs accurate)
//! - Special-case imports (dual-fisheye / one-shot 360)

pub mod assistant;
mod closer_search;
pub mod debug;
pub mod dual_fisheye;
mod expand;
mod fast_resize;
pub mod features;
pub mod features_orb;
pub mod grid;
pub mod initial_placement;
mod largest_group;
pub mod line_level;
pub mod matching;
pub mod metadata_placement;
pub mod oneshot_quirks;
pub mod oneshot_solve;
pub mod pairs;
mod patch_recovery;
pub mod pipeline;
pub mod quality;
pub mod recovery;
pub mod refine;
pub mod report;
mod sea_horizon;
mod stored_points;
mod watch;

pub use assistant::{
    build_missing_pair_report, AssistantHintV1, ControlPointAssistantConfig,
    ControlPointAssistantReportV1, MatchingSensitivityPreset, MissingPairV1,
};
pub use closer_search::CloserSearch;
pub use debug::{AlignmentDebugArtifacts, KeypointDensityOverlay, PairMatchVisualization};
pub use dual_fisheye::{DualFisheyeImport, DualFisheyeParams};
pub use features::{FeatureConfig, FeatureDetector, Keypoint, KeypointDescriptor};
pub use initial_placement::{
    heuristic_focal_px, InitialPlacementConfig, InitialPlacementResult, OptimizerPreset,
};
pub use largest_group::{LargestGroup, LooseImage, LooseReason};
pub use matching::{MatchResult, RansacConfig, RobustMatcher};
pub use metadata_placement::{
    apply_priors_to_cameras, guided_pairs, MetadataPlacementConfig, MetadataPlacementPrior,
    MetadataPlacementSummary,
};
pub use oneshot_quirks::{apply_quirks_to_dual_fisheye_params, quirks_for_rig, OneShotRigQuirks};
pub use oneshot_solve::{
    solve_oneshot_rig, OneshotPairGateStats, OneshotPairStats, OneshotSolveConfig,
    OneshotSolveResult, OneshotSolveStats, OneshotSolvedFrom,
};
pub use pairs::{GraphStats, MatchGraph, PairSelectionConfig, PairSelectionHeuristic};
pub use pipeline::{AlignmentPipeline, AlignmentPipelineConfig, AlignmentResult};
pub use quality::{ImageQualityMetrics, MotionBlurAxis};
pub use recovery::RecoveryConfig;
pub use report::{AlignmentDiagnostic, AlignmentReport, AlignmentStatus, RejectionReason};
pub use stored_points::StoredPoints;
pub use watch::{StepProgress, Watch};

/// Alignment error types.
#[derive(Debug, thiserror::Error)]
pub enum AlignmentError {
    #[error("Insufficient images: need at least 2, got {0}")]
    InsufficientImages(usize),

    #[error("Feature detection failed: {0}")]
    FeatureDetection(String),

    #[error("Pair matching failed: {0}")]
    PairMatching(String),

    #[error("Match graph is disconnected: {0}")]
    DisconnectedGraph(String),

    #[error("Optimization failed: {0}")]
    Optimization(String),

    #[error("Cancelled")]
    Cancelled,

    #[error("Dual fisheye processing failed: {0}")]
    DualFisheye(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Result type for alignment operations.
pub type Result<T> = std::result::Result<T, AlignmentError>;
