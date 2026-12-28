//! Alignment pipeline orchestration.
//!
//! Provides the main "Align images" workflow that coordinates
//! all alignment stages: feature detection, pair matching, and optimization.

use crate::alignment::debug::AlignmentDebugArtifacts;
use crate::alignment::dual_fisheye::{DualFisheyeParams, DualFisheyeProcessor};
use crate::alignment::features::{
    ControlPointExclusionInput, DetectionResult, ExclusionRect, FeatureConfig, FeatureExtractor,
    KeypointSelection, ScaledImage,
};
use crate::alignment::initial_placement::{
    InitialPlacement, InitialPlacementConfig, InitialPlacementResult,
};
use crate::alignment::matching::{ControlPointMatch, MatchResult, RansacConfig, RobustMatcher};
use crate::alignment::metadata_placement::{MetadataPlacementConfig, MetadataPlacementPrior};
use crate::alignment::pairs::{ImagePair, MatchGraph, PairSelectionConfig};
use crate::alignment::patch_recovery::{patch_ties, PatchImage};
use crate::alignment::recovery::{
    guided_rematch, mutual_topk_pool, search_relative_rotation, RecoveryConfig,
};
use crate::alignment::report::{
    AlignmentDiagnostic, AlignmentReport, AlignmentStatus, AlignmentSummary, DiagnosticCategory,
    DiagnosticGenerator, DiagnosticLevel, ImageStats, PairStats, ReportMetadata, TimingStats,
};
use crate::alignment::stored_points::StoredPoints;
use crate::alignment::watch::Watch;
use crate::alignment::{
    build_missing_pair_report, ControlPointAssistantConfig, MatchingSensitivityPreset,
};
use crate::types::CameraPose;
use image::{DynamicImage, GenericImageView};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ControlPointExclusionConfig {
    /// If true, treat the Red channel of `project.masks` as a "do not place CPs" region.
    #[serde(default)]
    pub exclude_from_mask_red: bool,
    /// Red threshold (0..255) for exclusion.
    #[serde(default = "default_mask_red_threshold")]
    pub mask_red_threshold: u8,
}

fn default_mask_red_threshold() -> u8 {
    128
}

impl Default for ControlPointExclusionConfig {
    fn default() -> Self {
        Self {
            exclude_from_mask_red: false,
            mask_red_threshold: default_mask_red_threshold(),
        }
    }
}

/// Alignment pipeline configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignmentPipelineConfig {
    pub feature_config: FeatureConfig,
    pub pair_config: PairSelectionConfig,
    pub ransac_config: RansacConfig,
    pub placement_config: InitialPlacementConfig,
    #[serde(default)]
    pub metadata_placement: Option<MetadataPlacementConfig>,
    /// Enable the experimental image-line fallback when metadata cannot level.
    #[serde(default)]
    pub line_level_fallback: bool,
    /// Last-resort leveling from the solved poses' mean camera-up when
    /// neither gravity metadata nor image lines level the set
    /// (`metadata_placement::camera_up_fallback_plan`). Callers enable it for
    /// Default on, matching the project pipeline's fresh-solve leveling
    /// (`metadata_placement.auto_level`), so framing computed from these
    /// cameras and a later re-solve agree; callers turn it off for rigs,
    /// explicit straighten constraints and the level second pass.
    #[serde(default = "default_true")]
    pub camera_up_level_fallback: bool,
    pub dual_fisheye_params: Option<DualFisheyeParams>,
    #[serde(default)]
    pub sensitivity_preset: MatchingSensitivityPreset,
    #[serde(default)]
    pub assistant: ControlPointAssistantConfig,
    #[serde(default)]
    pub cp_exclusion: ControlPointExclusionConfig,
    /// Geometry-guided bridge recovery for disconnected verified graphs
    /// (multi-row captures). Runs only when stage-1 matching leaves the
    /// verified graph disconnected; see `alignment::recovery`.
    #[serde(default)]
    pub recovery: RecoveryConfig,
    /// Overlap-guided pair expansion after the first solve
    /// (`alignment::expand`): every unverified pair the solution predicts to
    /// overlap is matched again with a position-restricted descriptor
    /// search, verified through the standard gates, and the poses re-solved.
    #[serde(default = "default_true")]
    pub pair_expansion: bool,
    pub generate_debug_artifacts: bool,
    pub save_intermediate_results: bool,
}

/// Mean reprojection error below which an alignment reports success.
pub(crate) const ALIGNMENT_SUCCESS_MAX_ERROR_PX: f64 = 10.0;

/// The expansion predicts positions from the first solution; beyond this
/// mean error the predictions are too far off for a restricted search.
const EXPANSION_MAX_SEED_ERROR_PX: f64 = 30.0;

/// Largest set whose retry passes may check every image pair rather than only
/// the candidates pair selection proposed.
const MAX_ALL_PAIRS_IMAGES: usize = 16;

fn all_image_pairs(num_images: u32) -> Vec<ImagePair> {
    (0..num_images)
        .flat_map(|i| (i + 1..num_images).map(move |j| ImagePair::new(i, j)))
        .collect()
}

/// A connected set after the solve.
pub(crate) struct PlacedSet {
    pub(crate) placement: InitialPlacementResult,
    pub(crate) match_results: Vec<MatchResult>,
    pub(crate) graph: MatchGraph,
    pub(crate) control_points: Vec<ControlPointMatch>,
    matching_ms: f64,
    optimization_ms: f64,
}

/// The points of all accepted pairs, and the stored ones.
fn collect_control_points(
    results: &[MatchResult],
    detections: &[DetectionResult],
    stored: &StoredPoints,
) -> Vec<ControlPointMatch> {
    results
        .iter()
        .filter(|r| r.is_valid())
        .flat_map(|r| {
            r.to_control_points(
                &detections[r.pair.i as usize],
                &detections[r.pair.j as usize],
            )
        })
        .chain(stored.points.iter().copied())
        .collect()
}

/// The pairs that count as connected: matched and accepted, or joined by
/// points the project already had.
pub(super) fn linked_pairs(results: &[MatchResult], stored: &StoredPoints) -> Vec<ImagePair> {
    let mut pairs: Vec<ImagePair> = results
        .iter()
        .filter(|r| r.is_valid())
        .map(|r| r.pair)
        .collect();
    for pair in stored.links() {
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    pairs
}

pub(super) fn is_linear_float(image: &DynamicImage) -> bool {
    matches!(
        image,
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)
    )
}

fn default_true() -> bool {
    true
}

impl Default for AlignmentPipelineConfig {
    fn default() -> Self {
        Self {
            feature_config: FeatureConfig::default(),
            pair_config: PairSelectionConfig::default(),
            ransac_config: RansacConfig::default(),
            placement_config: InitialPlacementConfig::default(),
            metadata_placement: None,
            line_level_fallback: false,
            camera_up_level_fallback: true,
            dual_fisheye_params: None,
            sensitivity_preset: MatchingSensitivityPreset::Default,
            assistant: ControlPointAssistantConfig::default(),
            cp_exclusion: ControlPointExclusionConfig::default(),
            recovery: RecoveryConfig::default(),
            pair_expansion: true,
            generate_debug_artifacts: true,
            save_intermediate_results: false,
        }
    }
}

impl AlignmentPipelineConfig {
    /// Fast preset for quick alignment.
    pub fn fast() -> Self {
        Self {
            feature_config: FeatureConfig::fast(),
            pair_config: PairSelectionConfig::default(),
            ransac_config: RansacConfig::fast(),
            placement_config: InitialPlacementConfig::fast(),
            metadata_placement: None,
            line_level_fallback: false,
            camera_up_level_fallback: true,
            dual_fisheye_params: None,
            sensitivity_preset: MatchingSensitivityPreset::Default,
            assistant: ControlPointAssistantConfig::default(),
            cp_exclusion: ControlPointExclusionConfig::default(),
            recovery: RecoveryConfig::default(),
            pair_expansion: true,
            generate_debug_artifacts: false,
            save_intermediate_results: false,
        }
    }

    /// Accurate preset for high-quality alignment.
    pub fn accurate() -> Self {
        Self {
            feature_config: FeatureConfig::accurate(),
            pair_config: PairSelectionConfig::default(),
            ransac_config: RansacConfig::accurate(),
            placement_config: InitialPlacementConfig::accurate(),
            metadata_placement: None,
            line_level_fallback: false,
            camera_up_level_fallback: true,
            dual_fisheye_params: None,
            sensitivity_preset: MatchingSensitivityPreset::Default,
            assistant: ControlPointAssistantConfig::default(),
            cp_exclusion: ControlPointExclusionConfig::default(),
            recovery: RecoveryConfig::default(),
            pair_expansion: true,
            generate_debug_artifacts: true,
            save_intermediate_results: true,
        }
    }

    /// Sensitivity preset for dark / low-texture scenes.
    pub fn dark_low_texture() -> Self {
        let mut c = Self::accurate();
        c.sensitivity_preset = MatchingSensitivityPreset::DarkLowTexture;
        c
    }
}

/// Result of alignment pipeline execution.
#[derive(Debug, Clone)]
pub struct AlignmentResult {
    pub success: bool,
    pub cameras: Vec<CameraPose>,
    pub control_points: Vec<ControlPointMatch>,
    pub report: AlignmentReport,
    pub debug_artifacts: Option<AlignmentDebugArtifacts>,
    pub detections: Vec<DetectionResult>,
    pub match_results: Vec<MatchResult>,
    pub graph: MatchGraph,
}

/// Main alignment pipeline.
pub struct AlignmentPipeline {
    config: AlignmentPipelineConfig,
    watch: Watch,
}

impl AlignmentPipeline {
    /// Create a new alignment pipeline.
    pub fn new(config: AlignmentPipelineConfig) -> Self {
        Self {
            config,
            watch: Watch::default(),
        }
    }

    /// Let `watch` cancel this alignment and follow it.
    pub fn watched(mut self, watch: Watch) -> Self {
        self.watch = watch;
        self
    }

    pub(super) fn watch(&self) -> &Watch {
        &self.watch
    }

    pub(super) fn config(&self) -> &AlignmentPipelineConfig {
        &self.config
    }

    /// Run alignment on a set of images.
    pub fn align_images(
        &self,
        images: &[DynamicImage],
        _image_paths: Option<&[PathBuf]>,
    ) -> crate::alignment::Result<AlignmentResult> {
        self.align_images_with_aux(
            images,
            _image_paths,
            None,
            None,
            None,
            &StoredPoints::default(),
        )
    }

    pub fn align_images_with_metadata(
        &self,
        images: &[DynamicImage],
        image_paths: Option<&[PathBuf]>,
        metadata_priors: Option<Vec<MetadataPlacementPrior>>,
    ) -> crate::alignment::Result<AlignmentResult> {
        self.align_images_with_aux(
            images,
            image_paths,
            None,
            None,
            metadata_priors,
            &StoredPoints::default(),
        )
    }

    pub fn align_images_with_masks(
        &self,
        images: &[DynamicImage],
        image_paths: Option<&[PathBuf]>,
        masks: Option<&BTreeMap<u32, crate::render::MaskImage>>,
        exclusion_rects: Option<&BTreeMap<u32, Vec<ExclusionRect>>>,
    ) -> crate::alignment::Result<AlignmentResult> {
        self.align_images_with_aux(
            images,
            image_paths,
            masks,
            exclusion_rects,
            None,
            &StoredPoints::default(),
        )
    }

    /// Align a set that already carries matched points: pairs of two known
    /// images keep theirs, the others are matched. `control_points` of the
    /// result holds only the points that are new.
    pub fn align_images_with_stored_points(
        &self,
        images: &[DynamicImage],
        stored: &StoredPoints,
    ) -> crate::alignment::Result<AlignmentResult> {
        let mut result = self.align_images_with_aux(images, None, None, None, None, stored)?;
        result.control_points = stored.only_new(result.control_points);
        Ok(result)
    }

    fn align_images_with_aux(
        &self,
        images: &[DynamicImage],
        _image_paths: Option<&[PathBuf]>,
        masks: Option<&BTreeMap<u32, crate::render::MaskImage>>,
        exclusion_rects: Option<&BTreeMap<u32, Vec<ExclusionRect>>>,
        metadata_priors: Option<Vec<MetadataPlacementPrior>>,
        stored: &StoredPoints,
    ) -> crate::alignment::Result<AlignmentResult> {
        let start_time = std::time::Instant::now();

        if images.len() < 2 {
            return Err(crate::alignment::AlignmentError::InsufficientImages(
                images.len(),
            ));
        }

        // Collect image sizes for later use
        let image_sizes: Vec<(u32, u32)> = images.iter().map(|img| img.dimensions()).collect();

        // Small sets may detect again below; they keep the detection-size
        // images until the graph is connected.
        let mut scaled: Vec<ScaledImage> = Vec::new();
        if images.len() <= MAX_ALL_PAIRS_IMAGES {
            scaled.resize_with(images.len(), ScaledImage::new);
        }

        // Stage 1: Feature detection
        let (mut detections, mut detection_time, mut debug_artifacts) = self.detect_features(
            images,
            masks,
            exclusion_rects,
            false,
            KeypointSelection::Strongest,
            &scaled,
        )?;

        // Stage 2: Pair selection
        let metadata_cfg = self.effective_metadata_placement_config(metadata_priors.as_deref());
        let graph = MatchGraph::build_with_metadata(
            images.len() as u32,
            &self.config.pair_config,
            metadata_cfg.as_ref(),
        )?;
        let graph = stored.restrict(&graph);
        let keep_known = |mut pairs: Vec<ImagePair>| {
            pairs.retain(|&p| stored.wants(p));
            pairs
        };

        // Stage 3: Robust matching
        let (mut match_results, mut matching_time) = self.match_pairs(&detections, &graph)?;

        let mut candidate_pairs: Vec<ImagePair> = graph.pairs.clone();
        let mut graph = graph.verified_subgraph(linked_pairs(&match_results, stored));

        let mut recovered_bridge_pairs = 0u32;

        // Geometry-guided bridge recovery (multi-row captures): only runs
        // when the stage-1 verified graph is disconnected, so every capture
        // that already aligns keeps its stage-1 behavior bit-for-bit.
        if !graph.stats.is_connected {
            if let Some((recovered_results, recovered)) = self.try_bridge_recovery(
                &detections,
                &candidate_pairs,
                &match_results,
                &graph,
                &image_sizes,
                stored,
            ) {
                recovered_bridge_pairs = recovered;
                match_results = recovered_results;
                graph = graph.verified_subgraph(linked_pairs(&match_results, stored));
            }
        }

        // A second look at the actual pixels can recover RAW pairs lost to
        // shadow quantization or exposure differences. Small disconnected
        // sweeps can afford to check pairs outside the sequence window. Keep
        // the original verified edges and the configured geometric gates.
        if !graph.stats.is_connected
            && images.len() <= MAX_ALL_PAIRS_IMAGES
            && images.iter().any(is_linear_float)
            && self.config.feature_config.detector == crate::alignment::FeatureDetector::OrbRust
        {
            let pairs: Vec<ImagePair> = if metadata_cfg.is_some() {
                candidate_pairs.clone()
            } else {
                keep_known(all_image_pairs(graph.num_images))
            };
            let (retry, elapsed, _) = self.detect_features(
                images,
                masks,
                exclusion_rects,
                true,
                KeypointSelection::Strongest,
                &scaled,
            )?;
            detection_time += elapsed;
            let (recovered, elapsed) = self.match_unverified_pairs(
                retry,
                &pairs,
                &mut detections,
                &mut match_results,
                &mut graph,
                stored,
            )?;
            matching_time += elapsed;
            if recovered > 0 {
                tracing::info!("contrast recovery verified {recovered} additional pair(s)");
            }
            candidate_pairs = pairs;
        }
        if !graph.stats.is_connected
            && (5..=12).contains(&images.len())
            && masks.is_none_or(BTreeMap::is_empty)
            && exclusion_rects.is_none_or(BTreeMap::is_empty)
            && metadata_cfg
                .as_ref()
                .is_none_or(|cfg| !cfg.already_positioned)
            && self.config.feature_config.detector == crate::alignment::FeatureDetector::OrbRust
            && images
                .iter()
                .all(|im| matches!(im, DynamicImage::ImageRgb32F(_)))
        {
            let start = std::time::Instant::now();
            let recovered = self.try_patch_recovery(
                images,
                &mut detections,
                &mut match_results,
                &mut graph,
                stored,
            );
            matching_time += start.elapsed().as_secs_f64() * 1000.0;
            if recovered > 0 {
                tracing::info!("patch recovery verified {recovered} cross-component pair(s)");
                recovered_bridge_pairs += recovered;
            }
        }
        // Keeping the strongest corners of the whole frame lets one busy,
        // changing region (sun glitter on water) take nearly every keypoint
        // and leave the static scenery without any. Spread them over the
        // frame and match again. Last, so a set that any earlier step
        // connects keeps its exact result.
        if !graph.stats.is_connected
            && self.config.feature_config.detector == crate::alignment::FeatureDetector::OrbRust
        {
            let pairs: Vec<ImagePair> =
                if metadata_cfg.is_some() || images.len() > MAX_ALL_PAIRS_IMAGES {
                    candidate_pairs.clone()
                } else {
                    keep_known(all_image_pairs(graph.num_images))
                };
            let linear = images.iter().any(is_linear_float);
            let (retry, elapsed, _) = self.detect_features(
                images,
                masks,
                exclusion_rects,
                linear,
                KeypointSelection::SpatiallyEven,
                &scaled,
            )?;
            detection_time += elapsed;
            let (recovered, elapsed) = self.match_unverified_pairs(
                retry,
                &pairs,
                &mut detections,
                &mut match_results,
                &mut graph,
                stored,
            )?;
            matching_time += elapsed;
            if recovered > 0 {
                tracing::info!("spread-keypoint recovery verified {recovered} additional pair(s)");
            }
            candidate_pairs = pairs;
        }
        drop(scaled);
        self.watch.check()?;
        let assistant_report = build_missing_pair_report(
            &detections,
            &match_results,
            &candidate_pairs,
            self.config.assistant.missing_pairs_cap,
        );
        let control_points = collect_control_points(&match_results, &detections, stored);

        // Check if we have enough control points
        if control_points.is_empty() || !graph.stats.is_connected {
            if self.config.generate_debug_artifacts {
                self.populate_debug_artifacts(&mut debug_artifacts, &detections, &match_results);
            }
            let report = self.create_failure_report(
                &image_sizes,
                &detections,
                &match_results,
                &graph,
                detection_time,
                matching_time,
                start_time.elapsed().as_secs_f64() * 1000.0,
                if control_points.is_empty() {
                    "No valid control points found between any image pair"
                } else {
                    "Accepted control points do not connect all images; add control points or use images with more overlap"
                },
                assistant_report,
            );

            return Ok(AlignmentResult {
                success: false,
                cameras: Vec::new(),
                control_points: Vec::new(),
                report,
                debug_artifacts: if self.config.generate_debug_artifacts {
                    Some(debug_artifacts)
                } else {
                    None
                },
                detections,
                match_results,
                graph,
            });
        }

        // Stage 4: Initial placement + optimization
        let PlacedSet {
            placement: mut placement_result,
            match_results,
            graph,
            control_points,
            matching_ms,
            optimization_ms: optimization_time,
        } = self.place_connected(
            &detections,
            match_results,
            graph,
            metadata_cfg.as_ref(),
            stored,
        )?;
        matching_time += matching_ms;
        // A partial prior can seed placement but cannot define gravity. Complete
        // or contradictory gravity metadata always takes precedence.
        let metadata_allows_fallback = matches!(
            placement_result.auto_level.skipped_reason,
            Some(
                "no_metadata_placement_config"
                    | "incomplete_prior_coverage"
                    | "incomplete_pitch_roll_coverage"
            )
        );
        let mut line_level_tilt = None;
        if self.config.line_level_fallback
            && metadata_allows_fallback
            && placement_result.mean_reprojection_error < 10.0
        {
            if let Some(up) =
                crate::alignment::line_level::estimate_world_up(images, &placement_result.cameras)
            {
                if let Some(rotation) =
                    crate::alignment::metadata_placement::rotation_leveling_up_to_world_up(up)
                {
                    crate::alignment::metadata_placement::apply_world_rotation(
                        &mut placement_result.cameras,
                        &rotation,
                    );
                    let tilt = up.y.clamp(-1.0, 1.0).acos().to_degrees();
                    line_level_tilt = Some(tilt);
                    tracing::info!("image-line auto-level: {:.3} degrees", tilt);
                }
            }
        }

        let mut camera_up_tilt = None;
        if line_level_tilt.is_none()
            && self.config.camera_up_level_fallback
            && self.config.dual_fisheye_params.is_none()
            && metadata_allows_fallback
            && metadata_cfg
                .as_ref()
                .is_none_or(|c| c.enabled && c.auto_level)
            && placement_result.mean_reprojection_error < 10.0
        {
            let plan = crate::alignment::metadata_placement::camera_up_fallback_plan(
                &placement_result.cameras,
            );
            if plan.applied {
                crate::alignment::metadata_placement::apply_auto_level(
                    &mut placement_result.cameras,
                    &plan,
                );
                camera_up_tilt = Some(plan.mean_up_tilt_before_deg);
                tracing::info!(
                    "camera-up auto-level: {:.3} degrees",
                    plan.mean_up_tilt_before_deg
                );
            }
        }

        // Generate report
        let total_time = start_time.elapsed().as_secs_f64() * 1000.0;
        let mut report = self.create_success_report(
            &image_sizes,
            &detections,
            &match_results,
            &graph,
            &placement_result,
            metadata_cfg.as_ref(),
            detection_time,
            matching_time,
            optimization_time,
            total_time,
            assistant_report,
            recovered_bridge_pairs,
        );

        if let Some(tilt) = line_level_tilt {
            let summary = report
                .placement_summary
                .get_or_insert_with(Default::default);
            summary.enabled = true;
            summary.auto_level_applied = true;
            summary.auto_level_source = Some("image_lines".to_string());
            summary.auto_level_mean_tilt_before_deg = tilt;
        }
        if let Some(tilt) = camera_up_tilt {
            let summary = report
                .placement_summary
                .get_or_insert_with(Default::default);
            summary.enabled = true;
            summary.auto_level_applied = true;
            summary.auto_level_source = Some("camera_up".to_string());
            summary.auto_level_mean_tilt_before_deg = tilt;
        }

        // Generate debug artifacts if requested
        if self.config.generate_debug_artifacts {
            self.populate_debug_artifacts(&mut debug_artifacts, &detections, &match_results);
        }

        Ok(AlignmentResult {
            // Connectivity is already guaranteed above; `converged` alone is
            // not a success signal (the V1 solver hard-codes it true), so the
            // gate is the bounded reprojection error itself — a garbage
            // alignment at 500 px must not report success.
            success: placement_result.mean_reprojection_error < ALIGNMENT_SUCCESS_MAX_ERROR_PX,
            cameras: placement_result.cameras,
            control_points,
            report,
            debug_artifacts: if self.config.generate_debug_artifacts {
                Some(debug_artifacts)
            } else {
                None
            },
            detections,
            match_results,
            graph,
        })
    }

    /// Solve a connected set, and once more with the pairs the first solution
    /// predicts to overlap.
    pub(crate) fn place_connected(
        &self,
        detections: &[DetectionResult],
        mut match_results: Vec<MatchResult>,
        mut graph: MatchGraph,
        metadata: Option<&MetadataPlacementConfig>,
        stored: &StoredPoints,
    ) -> crate::alignment::Result<PlacedSet> {
        let image_sizes: Vec<(u32, u32)> = detections.iter().map(|d| d.dimensions).collect();
        let mut control_points = collect_control_points(&match_results, detections, stored);
        let mut matching_time = 0.0;
        let (mut placement_result, mut optimization_time) =
            self.optimize_poses(&image_sizes, &control_points, metadata)?;
        if self.config.pair_expansion
            && self.config.dual_fisheye_params.is_none()
            && detections.len() >= 3
            && placement_result.mean_reprojection_error < EXPANSION_MAX_SEED_ERROR_PX
        {
            let start = std::time::Instant::now();
            let verified: std::collections::BTreeSet<ImagePair> = match_results
                .iter()
                .filter(|r| r.is_valid())
                .map(|r| r.pair)
                .chain(
                    all_image_pairs(graph.num_images)
                        .into_iter()
                        .filter(|&p| !stored.wants(p)),
                )
                .collect();
            let added = super::expand::expand_pairs(
                &self.matcher(),
                detections,
                &placement_result.cameras,
                &verified,
                super::expand::ExpansionConfig::default(),
                &self.watch,
            );
            self.watch.check()?;
            matching_time += start.elapsed().as_secs_f64() * 1000.0;
            if !added.is_empty() {
                let added_pairs: std::collections::BTreeSet<ImagePair> =
                    added.iter().map(|r| r.pair).collect();
                let mut expanded_results = match_results.clone();
                expanded_results.retain(|r| !added_pairs.contains(&r.pair));
                expanded_results.extend(added);
                expanded_results.sort_by_key(|r| (r.pair.i, r.pair.j));
                let expanded_points = collect_control_points(&expanded_results, detections, stored);
                let (resolved, elapsed) =
                    self.optimize_poses(&image_sizes, &expanded_points, metadata)?;
                optimization_time += elapsed;
                // Handheld parallax makes the added pairs disagree more than
                // the sequence neighbours, so the mean error rises (VV-012
                // 5.1 -> 8.0 px).
                // Never let that push a passing solve across the success gate.
                if resolved.mean_reprojection_error < ALIGNMENT_SUCCESS_MAX_ERROR_PX
                    || placement_result.mean_reprojection_error >= ALIGNMENT_SUCCESS_MAX_ERROR_PX
                {
                    tracing::info!(
                        "pair expansion verified {} additional pair(s): {:.3}px -> {:.3}px",
                        added_pairs.len(),
                        placement_result.mean_reprojection_error,
                        resolved.mean_reprojection_error
                    );
                    match_results = expanded_results;
                    graph = graph.verified_subgraph(linked_pairs(&match_results, stored));
                    control_points = expanded_points;
                    placement_result = resolved;
                } else {
                    tracing::info!(
                        "pair expansion discarded: {} added pair(s) would raise the error {:.3}px -> {:.3}px past the success gate",
                        added_pairs.len(),
                        placement_result.mean_reprojection_error,
                        resolved.mean_reprojection_error
                    );
                }
            }
        }
        Ok(PlacedSet {
            placement: placement_result,
            match_results,
            graph,
            control_points,
            matching_ms: matching_time,
            optimization_ms: optimization_time,
        })
    }

    /// Run alignment on image paths (loads images automatically).
    pub fn align_paths(&self, paths: &[PathBuf]) -> crate::alignment::Result<AlignmentResult> {
        self.align_paths_with_raw_preprocess(paths, None)
    }

    /// Like [`Self::align_paths`], but RAW inputs decode through the explicit
    /// preprocess params (noise reduction / CA removal / highlight recovery)
    /// instead of the defaults. Raster inputs are unaffected.
    pub fn align_paths_with_raw_preprocess(
        &self,
        paths: &[PathBuf],
        raw_preprocess: Option<&crate::raw::RawPreprocessParams>,
    ) -> crate::alignment::Result<AlignmentResult> {
        // Sources decode independently: load them in parallel, in input order.
        use rayon::prelude::*;
        let loaded = paths
            .par_iter()
            .map(|path| load_alignment_image_and_metadata(path, raw_preprocess))
            .collect::<crate::alignment::Result<Vec<_>>>()?;
        let mut images = Vec::with_capacity(loaded.len());
        let mut metadata_priors = Vec::new();
        for (img, prior) in loaded {
            images.push(img);
            if let Some(mut prior) = prior {
                prior.image_idx = (images.len() - 1) as u32;
                metadata_priors.push(prior);
            }
        }

        self.align_images_with_aux(
            &images,
            Some(paths),
            None,
            None,
            Some(metadata_priors),
            &StoredPoints::default(),
        )
    }

    /// Handle dual-fisheye images.
    pub fn align_dual_fisheye(
        &self,
        dual_fisheye_paths: &[PathBuf],
        params: &DualFisheyeParams,
    ) -> crate::alignment::Result<AlignmentResult> {
        // Process each dual-fisheye image into two images
        let mut all_images = Vec::new();
        let mut original_indices = Vec::new();

        for (idx, path) in dual_fisheye_paths.iter().enumerate() {
            let import = DualFisheyeProcessor::process(path, params)?;

            // Store front and back as separate images
            all_images.push(import.front_image);
            original_indices.push((idx, 0)); // (original_idx, lens_idx)

            all_images.push(import.back_image);
            original_indices.push((idx, 1));
        }

        // Run alignment on all images
        let mut result = self.align_images(&all_images, None)?;

        // Update report to mention dual-fisheye processing
        result.report.diagnostics.push(AlignmentDiagnostic {
            level: DiagnosticLevel::Info,
            category: DiagnosticCategory::General,
            message: format!(
                "Processed {} dual-fisheye images into {} logical sources",
                dual_fisheye_paths.len(),
                all_images.len()
            ),
            suggestion: None,
            affected_images: Vec::new(),
            affected_pairs: Vec::new(),
        });

        Ok(result)
    }

    // Stage 1: Feature detection
    pub(super) fn detect_features(
        &self,
        images: &[DynamicImage],
        masks: Option<&BTreeMap<u32, crate::render::MaskImage>>,
        exclusion_rects: Option<&BTreeMap<u32, Vec<ExclusionRect>>>,
        normalize_contrast: bool,
        selection: KeypointSelection,
        scaled: &[ScaledImage],
    ) -> crate::alignment::Result<(Vec<DetectionResult>, f64, AlignmentDebugArtifacts)> {
        let start = std::time::Instant::now();

        let mut feature_cfg = self.config.feature_config;
        self.config
            .sensitivity_preset
            .apply_to_feature_config(&mut feature_cfg);
        let extractor = if normalize_contrast {
            FeatureExtractor::for_linear_recovery(feature_cfg)
        } else {
            FeatureExtractor::new(feature_cfg)
        }
        .with_selection(selection);

        // Build exclusion inputs per image index.
        let mut excl_map: BTreeMap<u32, ControlPointExclusionInput<'_>> = BTreeMap::new();
        if self.config.cp_exclusion.exclude_from_mask_red || exclusion_rects.is_some() {
            for (idx, img) in images.iter().enumerate() {
                let image_idx = idx as u32;
                let rects: &[ExclusionRect] = exclusion_rects
                    .and_then(|m| m.get(&image_idx).map(|v| v.as_slice()))
                    .unwrap_or(&[]);
                let mask_red = if self.config.cp_exclusion.exclude_from_mask_red {
                    masks.and_then(|m| m.get(&image_idx))
                } else {
                    None
                };

                if mask_red.is_none() && rects.is_empty() {
                    continue;
                }

                // Best-effort shape check.
                if let Some(mr) = mask_red {
                    if mr.width != img.width() || mr.height != img.height() {
                        return Err(crate::alignment::AlignmentError::FeatureDetection(format!(
                            "CP exclusion mask dims mismatch for image {image_idx}: got {}x{} expected {}x{}",
                            mr.width,
                            mr.height,
                            img.width(),
                            img.height()
                        )));
                    }
                }

                excl_map.insert(
                    image_idx,
                    ControlPointExclusionInput {
                        mask_red,
                        mask_red_threshold: self.config.cp_exclusion.mask_red_threshold,
                        rects,
                    },
                );
            }
        }

        let detections = extractor.detect_batch_scaled(
            images,
            Some(&excl_map),
            (!scaled.is_empty()).then_some(scaled),
            &self.watch,
        )?;

        let elapsed = start.elapsed().as_secs_f64() * 1000.0;

        let mut debug_artifacts = AlignmentDebugArtifacts::default();

        // Create density overlays
        for det in &detections {
            let density_grid = det.density_overlay(32);
            debug_artifacts.create_density_overlay(
                det.image_idx,
                32,
                density_grid,
                det.count() as u32,
            );
        }

        Ok((detections, elapsed, debug_artifacts))
    }

    // Stage 3: Pair matching
    /// The stage-1 matcher (configured RANSAC + sensitivity preset).
    fn matcher(&self) -> RobustMatcher {
        let mut ransac_cfg = self.config.ransac_config;
        self.config
            .sensitivity_preset
            .apply_to_ransac_config(&mut ransac_cfg);
        RobustMatcher::new(ransac_cfg)
    }

    pub(super) fn match_pairs(
        &self,
        detections: &[DetectionResult],
        graph: &MatchGraph,
    ) -> crate::alignment::Result<(Vec<MatchResult>, f64)> {
        let start = std::time::Instant::now();

        let results = self
            .matcher()
            .match_batch_watched(detections, &graph.pairs, &self.watch)?;

        let elapsed = start.elapsed().as_secs_f64() * 1000.0;

        Ok((results, elapsed))
    }

    /// Match a second detection pass on the `pairs` no earlier step verified,
    /// through the standard gates, and add what verifies to `detections`,
    /// `match_results` and `graph`. Returns the number of recovered pairs and
    /// the matching time in milliseconds.
    fn match_unverified_pairs(
        &self,
        retry: Vec<DetectionResult>,
        pairs: &[ImagePair],
        detections: &mut [DetectionResult],
        match_results: &mut Vec<MatchResult>,
        graph: &mut MatchGraph,
        stored: &StoredPoints,
    ) -> crate::alignment::Result<(usize, f64)> {
        // `merge_recovery_matches` never replaces a verified pair, so
        // matching those again would only be discarded.
        let verified: std::collections::BTreeSet<ImagePair> = match_results
            .iter()
            .filter(|r| r.is_valid())
            .map(|r| r.pair)
            .collect();
        let pairs_graph = graph.verified_subgraph(
            pairs
                .iter()
                .copied()
                .filter(|p| !verified.contains(p))
                .collect(),
        );
        let (results, elapsed) = self.match_pairs(&retry, &pairs_graph)?;
        let recovered = merge_recovery_matches(detections, match_results, retry, results);
        if recovered > 0 {
            *graph = graph.verified_subgraph(linked_pairs(match_results, stored));
        }
        Ok((recovered, elapsed))
    }

    /// Geometry-guided bridge recovery for a disconnected verified graph
    /// (multi-row captures; see `alignment::recovery` for the failure
    /// mechanism this addresses).
    ///
    /// For every candidate pair whose verified endpoints sit in DIFFERENT
    /// components and whose stage-1 match was rejected:
    /// 1. a mutual-top-k descriptor pool is built,
    /// 2. a 2-point-Kabsch RANSAC searches the pair's relative rotation,
    ///    using the focal length the per-component initial placement
    ///    estimates for the connected components,
    /// 3. the descriptor rematch is restricted to the predicted-position
    ///    radius around that rotation, and the surviving matches go through
    ///    the SAME RANSAC verification and inlier gates as stage-1 pairs.
    ///
    /// Returns `Some((updated results, recovered pair count))` when at least
    /// one pair was verified; `None` when nothing changed (unrelated
    /// captures keep failing honestly).
    fn try_bridge_recovery(
        &self,
        detections: &[DetectionResult],
        candidate_pairs: &[ImagePair],
        match_results: &[MatchResult],
        verified: &MatchGraph,
        image_sizes: &[(u32, u32)],
        stored: &StoredPoints,
    ) -> Option<(Vec<MatchResult>, u32)> {
        // 1. Components of the verified graph (accepted edges only).
        let mut component = vec![u32::MAX; verified.num_images as usize];
        let mut num_components = 0u32;
        for start in 0..verified.num_images as usize {
            if component[start] != u32::MAX {
                continue;
            }
            let label = num_components;
            num_components += 1;
            component[start] = label;
            let mut queue = vec![start];
            while let Some(node) = queue.pop() {
                for &neighbor in &verified.adjacency[node] {
                    if component[neighbor as usize] == u32::MAX {
                        component[neighbor as usize] = label;
                        queue.push(neighbor as usize);
                    }
                }
            }
        }
        if num_components < 2 {
            return None;
        }

        // 2. Per-component focal estimates via the existing initial
        //    placement (rotation-only Kabsch + focal sweep). A component
        //    needs at least one accepted edge (>= 2 images) to be placed.
        let mut component_focal: Vec<Option<f64>> = vec![None; num_components as usize];
        for label in 0..num_components {
            let cps: Vec<ControlPointMatch> = match_results
                .iter()
                .filter(|r| {
                    r.is_valid()
                        && component[r.pair.i as usize] == label
                        && component[r.pair.j as usize] == label
                })
                .flat_map(|r| {
                    let img_i = &detections[r.pair.i as usize];
                    let img_j = &detections[r.pair.j as usize];
                    r.to_control_points(img_i, img_j)
                })
                .chain(stored.points.iter().copied().filter(|p| {
                    component[p.image_i as usize] == label && component[p.image_j as usize] == label
                }))
                .collect();
            if cps.is_empty() {
                continue;
            }
            let placement = InitialPlacement::new(self.config.placement_config);
            match placement.compute(image_sizes, &cps, None) {
                Ok(result)
                    if result.focal_length_px.is_finite() && result.focal_length_px > 0.0 =>
                {
                    component_focal[label as usize] = Some(result.focal_length_px);
                }
                _ => continue,
            }
        }
        let available_focals: Vec<f64> = component_focal.iter().filter_map(|f| *f).collect();
        if available_focals.is_empty() {
            return None;
        }
        // Fallback for components whose own placement failed: the mean over
        // the available estimates (the historical shared-focal behavior).
        let mean_focal = available_focals.iter().sum::<f64>() / available_focals.len() as f64;
        let focal_for = |image: usize| -> f64 {
            component_focal[component[image] as usize].unwrap_or(mean_focal)
        };

        // 3. Cross-component candidate pairs whose stage-1 match failed.
        let mut cross_pairs: Vec<ImagePair> = candidate_pairs
            .iter()
            .copied()
            .filter(|p| {
                component[p.i as usize] != component[p.j as usize]
                    && match_results
                        .iter()
                        .find(|r| r.pair == *p)
                        .is_some_and(|r| !r.is_valid())
            })
            .collect();
        cross_pairs.sort();

        if cross_pairs.is_empty() {
            return None;
        }

        let cfg = self.config.recovery;
        let mut ransac_cfg = self.config.ransac_config;
        self.config
            .sensitivity_preset
            .apply_to_ransac_config(&mut ransac_cfg);
        let matcher = RobustMatcher::new(ransac_cfg);

        // Pairs are independent: search them in parallel, apply in order.
        use rayon::prelude::*;
        let recoveries: Vec<Option<MatchResult>> = cross_pairs
            .par_iter()
            .map(|&pair| {
                let (img_i, img_j) = (&detections[pair.i as usize], &detections[pair.j as usize]);
                if self.watch.is_cancelled() {
                    return None;
                }
                if img_i.keypoints.is_empty() || img_j.keypoints.is_empty() {
                    return None;
                }
                let pool =
                    mutual_topk_pool(&img_i.keypoints, &img_j.keypoints, cfg.pool_top_k, 4096);
                let seed = self
                    .config
                    .feature_config
                    .seed
                    .wrapping_add((pair.i as u64) << 32)
                    ^ (pair.j as u64).wrapping_mul(0x9E3779B97F4A7C15);
                // Per-side focals: each side's bearings come from its OWN
                // component's placement estimate, so a bridge joining
                // components with different focals (mixed zoom, mixed capture
                // scale) keeps its predictions true. Equal focals reduce to
                // the historical shared-focal behavior exactly.
                let focal_i = focal_for(pair.i as usize);
                let focal_j = focal_for(pair.j as usize);
                let rec = search_relative_rotation(
                    &img_i.keypoints,
                    &img_j.keypoints,
                    img_i.dimensions,
                    img_j.dimensions,
                    &pool,
                    focal_i,
                    focal_j,
                    &cfg,
                    seed,
                )?;
                tracing::debug!(
                    "recovery pair {}-{}: rotation consensus {} of pool {}",
                    pair.i,
                    pair.j,
                    rec.consensus.len(),
                    pool.len()
                );
                let mut result = guided_rematch(
                    &matcher,
                    img_i,
                    img_j,
                    &rec.rotation,
                    focal_i,
                    focal_j,
                    &cfg,
                    pair,
                )
                .ok()?;
                result.is_valid().then(|| {
                    result.recovered_by_bridge = true;
                    result
                })
            })
            .collect();

        let mut results = match_results.to_vec();
        let mut recovered = 0u32;
        for result in recoveries.into_iter().flatten() {
            if let Some(slot) = results.iter_mut().find(|r| r.pair == result.pair) {
                *slot = result;
            }
            recovered += 1;
        }

        if recovered == 0 {
            return None;
        }
        tracing::info!(
            "bridge recovery verified {recovered} cross-component pair(s) via guided rematch"
        );
        Some((results, recovered))
    }

    fn try_patch_recovery(
        &self,
        images: &[DynamicImage],
        detections: &mut [DetectionResult],
        results: &mut Vec<MatchResult>,
        graph: &mut MatchGraph,
        stored: &StoredPoints,
    ) -> u32 {
        let groups = graph.components();
        let paired: Vec<_> = groups.iter().filter(|g| g.len() > 1).collect();
        if paired.len() < 2 || images.len() - paired.iter().map(|g| g.len()).sum::<usize>() > 1 {
            return 0;
        }
        let mut group_for = vec![None; images.len()];
        let mut focals = Vec::new();
        for (label, group) in paired.iter().enumerate() {
            let mut remap = BTreeMap::new();
            let mut sizes = Vec::new();
            for &idx in *group {
                remap.insert(idx, sizes.len() as u32);
                sizes.push(detections[idx as usize].dimensions);
                group_for[idx as usize] = Some(label);
            }
            let points: Vec<_> = results
                .iter()
                .filter(|r| {
                    r.is_valid() && remap.contains_key(&r.pair.i) && remap.contains_key(&r.pair.j)
                })
                .flat_map(|r| {
                    r.to_control_points(
                        &detections[r.pair.i as usize],
                        &detections[r.pair.j as usize],
                    )
                })
                .chain(
                    stored.points.iter().copied().filter(|p| {
                        remap.contains_key(&p.image_i) && remap.contains_key(&p.image_j)
                    }),
                )
                .map(|mut point| {
                    point.image_i = remap[&point.image_i];
                    point.image_j = remap[&point.image_j];
                    point
                })
                .collect();
            let placement = InitialPlacement::new(self.config.placement_config);
            let Ok(placement) = placement.compute(&sizes, &points, None) else {
                return 0;
            };
            focals.push(placement.focal_length_px);
        }

        // A cross-group pair's ties do not depend on the graph: build the patch
        // images and evaluate the pairs in parallel, then accept them in pair
        // order. Pairs an earlier acceptance makes redundant are not evaluated.
        use rayon::prelude::*;
        let candidates: Vec<(usize, usize, usize, usize)> = group_for
            .iter()
            .enumerate()
            .flat_map(|(i, group_i)| {
                group_for
                    .iter()
                    .enumerate()
                    .skip(i + 1)
                    .filter_map(move |(j, group_j)| Some((i, j, (*group_i)?, (*group_j)?)))
            })
            .filter(|&(i, j, a, b)| a != b && images[i].width() != 0 && images[j].width() != 0)
            .filter(|&(i, j, _, _)| stored.wants(ImagePair::new(i as u32, j as u32)))
            .collect();
        let mut needed = vec![false; images.len()];
        for &(i, j, _, _) in &candidates {
            needed[i] = true;
            needed[j] = true;
        }
        let patch_images: Vec<Option<PatchImage>> = images
            .par_iter()
            .zip(needed.par_iter())
            .map(|(image, &needed)| needed.then(|| PatchImage::new(image)))
            .collect();
        let evaluate = |k: usize, needed: &dyn Fn() -> bool| {
            let (i, j, a, b) = candidates[k];
            let (Some(left), Some(right)) = (&patch_images[i], &patch_images[j]) else {
                return None;
            };
            let start = std::time::Instant::now();
            let ties = patch_ties(left, right, focals[a], focals[b], &|| {
                !self.watch.is_cancelled() && needed()
            });
            tracing::debug!(
                i,
                j,
                seconds = start.elapsed().as_secs_f64(),
                inliers = ties.as_ref().map_or(0, Vec::len),
                "patch recovery candidate"
            );
            Some((ties?, start.elapsed()))
        };
        let links: Vec<(usize, usize)> = candidates.iter().map(|&(_, _, a, b)| (a, b)).collect();
        let evaluated = evaluate_bridges(&links, focals.len(), evaluate);
        let mut recovered = 0;
        for (&(i, j, _, _), outcome) in candidates.iter().zip(evaluated) {
            {
                // Only bridge as-yet separate components. Existing verified
                // feature pairs retain their original observations.
                if graph
                    .components()
                    .iter()
                    .any(|g| g.contains(&(i as u32)) && g.contains(&(j as u32)))
                {
                    continue;
                }
                let Some((ties, elapsed)) = outcome else {
                    continue;
                };
                let pair = ImagePair::new(i as u32, j as u32);
                let mut matches = Vec::with_capacity(ties.len());
                for (mut left, mut right) in ties {
                    let idx_i = detections[i].keypoints.len() as u32;
                    let idx_j = detections[j].keypoints.len() as u32;
                    left.keypoint.id = idx_i;
                    right.keypoint.id = idx_j;
                    detections[i].keypoints.push(left);
                    detections[j].keypoints.push(right);
                    matches.push(crate::alignment::matching::KeypointMatch {
                        idx_i,
                        idx_j,
                        distance: 0.0,
                        is_inlier: true,
                        reprojection_error_px: 0.0,
                    });
                }
                tracing::info!(
                    i,
                    j,
                    inliers = matches.len(),
                    "patch recovery accepted rotation bridge"
                );
                let result = MatchResult {
                    pair,
                    num_raw_matches: matches.len() as u32,
                    num_inliers: matches.len() as u32,
                    inlier_ratio: 1.0,
                    inlier_matches: matches.clone(),
                    all_matches: matches,
                    transform: None,
                    residuals: Default::default(),
                    match_ms: elapsed.as_secs_f64() * 1000.0,
                    rejection_reason: None,
                    recovered_by_bridge: true,
                };
                if let Some(slot) = results.iter_mut().find(|r| r.pair == pair) {
                    *slot = result;
                } else {
                    results.push(result);
                }
                let mut pairs = graph.pairs.clone();
                pairs.push(pair);
                pairs.sort_unstable();
                *graph = graph.verified_subgraph(pairs);
                recovered += 1;
            }
        }
        recovered
    }

    fn effective_metadata_placement_config(
        &self,
        metadata_priors: Option<&[MetadataPlacementPrior]>,
    ) -> Option<MetadataPlacementConfig> {
        match (self.config.metadata_placement.as_ref(), metadata_priors) {
            (Some(config), Some(priors)) => {
                let mut merged = config.clone();
                merged.priors = priors.to_vec();
                Some(merged)
            }
            (Some(config), None) => Some(config.clone()),
            (None, Some(priors)) if !priors.is_empty() => Some(MetadataPlacementConfig {
                priors: priors.to_vec(),
                ..Default::default()
            }),
            _ => None,
        }
    }

    // Stage 4: Optimization
    fn optimize_poses(
        &self,
        image_sizes: &[(u32, u32)],
        control_points: &[ControlPointMatch],
        metadata: Option<&MetadataPlacementConfig>,
    ) -> crate::alignment::Result<(InitialPlacementResult, f64)> {
        self.watch.check()?;
        let start = std::time::Instant::now();

        let placement = InitialPlacement::new(self.config.placement_config);
        let result = placement.compute(image_sizes, control_points, metadata)?;

        let elapsed = start.elapsed().as_secs_f64() * 1000.0;

        Ok((result, elapsed))
    }

    // Create success report
    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    fn create_success_report(
        &self,
        image_sizes: &[(u32, u32)],
        detections: &[DetectionResult],
        match_results: &[MatchResult],
        graph: &MatchGraph,
        placement: &InitialPlacementResult,
        metadata_cfg: Option<&MetadataPlacementConfig>,
        detection_ms: f64,
        matching_ms: f64,
        optimization_ms: f64,
        total_ms: f64,
        assistant_report: crate::alignment::assistant::ControlPointAssistantReportV1,
        recovered_bridge_pairs: u32,
    ) -> AlignmentReport {
        // Build image stats
        let mut image_stats = Vec::new();
        for (idx, size) in image_sizes.iter().enumerate() {
            let det = &detections[idx];
            let pairs_for_img = graph.pairs_for_image(idx as u32);
            let matches_for_img: Vec<_> = match_results
                .iter()
                .filter(|r| r.pair.contains(idx as u32))
                .collect();

            let num_matches = matches_for_img.len() as u32;
            let num_inliers = matches_for_img.iter().map(|r| r.num_inliers).sum::<u32>();

            let connections: Vec<u32> = pairs_for_img
                .iter()
                .filter_map(|p| p.other(idx as u32))
                .collect();

            image_stats.push(ImageStats {
                image_idx: idx as u32,
                dimensions: *size,
                num_keypoints: det.count() as u32,
                num_matches,
                num_inliers,
                mean_residual_px: 0.0, // Would compute from per-image residuals
                max_residual_px: 0.0,
                connections,
                quality: Some(det.quality),
            });
        }

        // Build pair stats
        let mut pair_stats = Vec::new();
        for result in match_results {
            pair_stats.push(PairStats {
                image_i: result.pair.i,
                image_j: result.pair.j,
                num_raw_matches: result.num_raw_matches,
                num_inliers: result.num_inliers,
                inlier_ratio: result.inlier_ratio,
                residuals: result.residuals,
                transform_type: format!("{:?}", self.config.ransac_config.model_type),
                accepted: result.is_valid(),
                rejection_reason: result.rejection_reason.clone(),
            });
        }

        // Calculate summary
        let valid_pairs: Vec<_> = match_results.iter().filter(|r| r.is_valid()).collect();
        let total_inliers: u32 = valid_pairs.iter().map(|r| r.num_inliers).sum();
        let total_raw: u32 = match_results.iter().map(|r| r.num_raw_matches).sum();
        let inlier_ratio = if total_raw > 0 {
            total_inliers as f32 / total_raw as f32
        } else {
            0.0
        };

        let summary = AlignmentSummary {
            num_images: image_sizes.len() as u32,
            num_pairs_matched: valid_pairs.len() as u32,
            num_control_points: total_inliers,
            num_inliers: total_inliers,
            mean_reprojection_error_px: placement.mean_reprojection_error as f32,
            inlier_ratio,
            graph_connected: graph.stats.is_connected,
            optimization_converged: placement.converged,
        };

        // Generate diagnostics
        let mut diagnostics = Vec::new();
        if recovered_bridge_pairs > 0 {
            diagnostics.push(AlignmentDiagnostic {
                level: DiagnosticLevel::Info,
                category: DiagnosticCategory::Connectivity,
                message: format!(
                    "Geometry-guided bridge recovery verified {recovered_bridge_pairs} cross-component pair(s) through the standard inlier gates"
                ),
                suggestion: Some(
                    "Recovered pairs use a rotation-guided rematch; review the panorama render for correctness."
                        .to_string(),
                ),
                affected_images: Vec::new(),
                affected_pairs: Vec::new(),
            });
        }
        diagnostics.extend(DiagnosticGenerator::analyze_images(&image_stats));
        diagnostics.extend(DiagnosticGenerator::analyze_pairs(&pair_stats));
        diagnostics.extend(DiagnosticGenerator::analyze_connectivity(&graph.stats));

        // Determine status
        let status = if placement.converged && graph.stats.is_connected {
            if diagnostics
                .iter()
                .any(|d| matches!(d.level, DiagnosticLevel::Warning))
            {
                AlignmentStatus::Warning
            } else {
                AlignmentStatus::Success
            }
        } else if graph.stats.is_connected {
            AlignmentStatus::Warning
        } else {
            AlignmentStatus::Failed
        };

        // Build timing stats
        let mut per_image_timing = BTreeMap::new();
        for det in detections {
            per_image_timing.insert(det.image_idx, det.detection_ms);
        }

        let mut per_pair_timing = BTreeMap::new();
        for result in match_results {
            let key = format!("{}-{}", result.pair.i, result.pair.j);
            per_pair_timing.insert(key, result.match_ms);
        }

        let timing = TimingStats {
            total_ms,
            feature_detection_ms: detection_ms,
            pair_matching_ms: matching_ms,
            optimization_ms,
            per_image_detection_ms: per_image_timing,
            per_pair_matching_ms: per_pair_timing,
        };

        let metadata = ReportMetadata {
            created_at: chrono::Utc::now().to_rfc3339(),
            software_version: env!("CARGO_PKG_VERSION").to_string(),
            feature_detector: self.config.feature_config.detector.name().to_string(),
            optimizer_preset: format!("{:?}", self.config.placement_config.preset),
            config_hash: format!("{:?}", self.config), // Simplified hash
        };

        let mut builder = AlignmentReport::builder()
            .status(status)
            .summary(summary)
            .diagnostics(diagnostics)
            .control_point_assistant(assistant_report)
            .image_stats(image_stats)
            .pair_stats(pair_stats)
            .timing(timing)
            .metadata(metadata);
        if let Some(placement_summary) = crate::alignment::metadata_placement::summarize(
            metadata_cfg,
            placement.metadata_priors_applied,
            graph.pairs.len() as u32,
            Some(&placement.auto_level),
        ) {
            builder = builder.placement_summary(placement_summary);
        }
        builder.build()
    }

    // Create failure report
    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    fn create_failure_report(
        &self,
        image_sizes: &[(u32, u32)],
        detections: &[DetectionResult],
        match_results: &[MatchResult],
        graph: &MatchGraph,
        detection_ms: f64,
        matching_ms: f64,
        total_ms: f64,
        failure_reason: &str,
        assistant_report: crate::alignment::assistant::ControlPointAssistantReportV1,
    ) -> AlignmentReport {
        let accepted: Vec<_> = match_results.iter().filter(|r| r.is_valid()).collect();
        let inliers = accepted.iter().map(|r| r.num_inliers).sum();
        let raw: u32 = match_results.iter().map(|r| r.num_raw_matches).sum();
        let summary = AlignmentSummary {
            num_images: image_sizes.len() as u32,
            num_pairs_matched: accepted.len() as u32,
            num_control_points: inliers,
            num_inliers: inliers,
            mean_reprojection_error_px: 0.0,
            inlier_ratio: if raw > 0 {
                inliers as f32 / raw as f32
            } else {
                0.0
            },
            graph_connected: graph.stats.is_connected,
            optimization_converged: false,
        };

        let mut diagnostics = vec![AlignmentDiagnostic {
            level: DiagnosticLevel::Error,
            category: DiagnosticCategory::General,
            message: failure_reason.to_string(),
            suggestion: Some(
                "Check image quality, ensure sufficient overlap, or add manual control points."
                    .to_string(),
            ),
            affected_images: (0..image_sizes.len() as u32).collect(),
            affected_pairs: Vec::new(),
        }];
        if !graph.stats.is_connected && graph.stats.num_pairs > 0 {
            let groups = graph
                .components()
                .into_iter()
                .map(|group| {
                    group
                        .iter()
                        .map(|idx| (idx + 1).to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .collect::<Vec<_>>();
            diagnostics.push(AlignmentDiagnostic {
                level: DiagnosticLevel::Error,
                category: DiagnosticCategory::Connectivity,
                message: format!("Verified image groups (source positions): [{}]", groups.join("] [")),
                suggestion: Some("Enable one verified group to stitch it separately, or add control points across groups where the photos overlap.".into()),
                affected_images: (0..image_sizes.len() as u32).collect(),
                affected_pairs: Vec::new(),
            });
        }

        // Add specific diagnostics
        let mut image_stats = Vec::new();
        for (idx, size) in image_sizes.iter().enumerate() {
            let det = &detections[idx];
            let matches_for_img: Vec<_> = match_results
                .iter()
                .filter(|r| r.is_valid() && r.pair.contains(idx as u32))
                .collect();

            // Check for isolated images
            if matches_for_img.is_empty() {
                diagnostics.push(AlignmentDiagnostic {
                    level: DiagnosticLevel::Error,
                    category: DiagnosticCategory::Connectivity,
                    message: format!("Image {} has no valid matches to other images", idx),
                    suggestion: Some(
                        "This image may not overlap with others, or features couldn't be matched."
                            .to_string(),
                    ),
                    affected_images: vec![idx as u32],
                    affected_pairs: Vec::new(),
                });
            }

            image_stats.push(ImageStats {
                image_idx: idx as u32,
                dimensions: *size,
                num_keypoints: det.count() as u32,
                num_matches: matches_for_img.len() as u32,
                num_inliers: matches_for_img.iter().map(|r| r.num_inliers).sum(),
                mean_residual_px: 0.0,
                max_residual_px: 0.0,
                connections: graph.adjacency[idx].clone(),
                quality: Some(det.quality),
            });
        }

        let pair_stats: Vec<_> = match_results
            .iter()
            .map(|result| PairStats {
                image_i: result.pair.i,
                image_j: result.pair.j,
                num_raw_matches: result.num_raw_matches,
                num_inliers: result.num_inliers,
                inlier_ratio: result.inlier_ratio,
                residuals: result.residuals,
                transform_type: format!("{:?}", self.config.ransac_config.model_type),
                accepted: result.is_valid(),
                rejection_reason: result.rejection_reason.clone(),
            })
            .collect();
        diagnostics.extend(DiagnosticGenerator::analyze_images(&image_stats));
        diagnostics.extend(DiagnosticGenerator::analyze_pairs(&pair_stats));
        diagnostics.extend(DiagnosticGenerator::analyze_connectivity(&graph.stats));

        let timing = TimingStats {
            total_ms,
            feature_detection_ms: detection_ms,
            pair_matching_ms: matching_ms,
            optimization_ms: 0.0,
            per_image_detection_ms: BTreeMap::new(),
            per_pair_matching_ms: BTreeMap::new(),
        };

        let metadata = ReportMetadata {
            created_at: chrono::Utc::now().to_rfc3339(),
            software_version: env!("CARGO_PKG_VERSION").to_string(),
            feature_detector: self.config.feature_config.detector.name().to_string(),
            optimizer_preset: format!("{:?}", self.config.placement_config.preset),
            config_hash: "failure".to_string(),
        };

        AlignmentReport::builder()
            .status(AlignmentStatus::Failed)
            .summary(summary)
            .diagnostics(diagnostics)
            .control_point_assistant(assistant_report)
            .image_stats(image_stats)
            .pair_stats(pair_stats)
            .timing(timing)
            .metadata(metadata)
            .build()
    }

    // Populate debug artifacts
    fn populate_debug_artifacts(
        &self,
        artifacts: &mut AlignmentDebugArtifacts,
        _detections: &[DetectionResult],
        match_results: &[MatchResult],
    ) {
        // Add rejection reasons
        for result in match_results {
            if let Some(ref reason) = result.rejection_reason {
                artifacts.add_rejection((result.pair.i, result.pair.j), reason.clone());
            }
        }

        // Render overlays
        artifacts.render_overlays();
    }
}

/// Evaluates candidate bridges between `groups` groups in parallel, for a
/// caller that accepts them in order and skips every pair whose groups an
/// earlier success already joined. Candidates known to be skipped are left
/// `None` without running `evaluate`, and one that becomes redundant while it
/// runs may stop when its `needed` callback says so. Which redundant ones still
/// run depends on timing; the accepted ones do not.
fn evaluate_bridges<T: Send>(
    links: &[(usize, usize)],
    groups: usize,
    evaluate: impl Fn(usize, &dyn Fn() -> bool) -> Option<T> + Sync,
) -> Vec<Option<T>> {
    struct State<T> {
        /// Group labels after the successes among `outcomes[..settled]`.
        group: Vec<usize>,
        next: usize,
        settled: usize,
        done: Vec<bool>,
        outcomes: Vec<Option<T>>,
    }
    impl<T> State<T> {
        fn finish(&mut self, k: usize, outcome: Option<T>, links: &[(usize, usize)]) {
            self.done[k] = true;
            self.outcomes[k] = outcome;
            while self.done.get(self.settled) == Some(&true) {
                if self.outcomes[self.settled].is_some() {
                    let (a, b) = links[self.settled];
                    let (keep, drop) = (self.group[a], self.group[b]);
                    for label in self.group.iter_mut().filter(|label| **label == drop) {
                        *label = keep;
                    }
                }
                self.settled += 1;
            }
        }
    }
    let state = std::sync::Mutex::new(State {
        group: (0..groups).collect(),
        next: 0,
        settled: 0,
        done: vec![false; links.len()],
        outcomes: links.iter().map(|_| None).collect(),
    });
    let lock = || state.lock().expect("a bridge evaluation panicked");
    let work = || loop {
        let k = {
            let mut state = lock();
            let k = state.next;
            let Some(&(a, b)) = links.get(k) else {
                return;
            };
            state.next += 1;
            if state.group[a] == state.group[b] {
                state.finish(k, None, links);
                continue;
            }
            k
        };
        let (a, b) = links[k];
        let outcome = evaluate(k, &|| {
            let state = lock();
            state.group[a] != state.group[b]
        });
        lock().finish(k, outcome, links);
    };
    rayon::scope(|scope| {
        for _ in 0..rayon::current_num_threads().min(links.len()) {
            scope.spawn(|_| work());
        }
    });
    state
        .into_inner()
        .expect("a bridge evaluation panicked")
        .outcomes
}

/// Keep existing verified pairs. Retry matches address the retry keypoint
/// arrays, so rebase both the debug matches and the inliers before appending
/// any points to the original arrays.
fn merge_recovery_matches(
    detections: &mut [DetectionResult],
    matches: &mut Vec<MatchResult>,
    retry_detections: Vec<DetectionResult>,
    retry_matches: Vec<MatchResult>,
) -> usize {
    let slots: BTreeMap<_, _> = matches
        .iter()
        .enumerate()
        .map(|(i, m)| (m.pair, i))
        .collect();
    let offsets: Vec<_> = detections.iter().map(|d| d.count() as u32).collect();
    let mut used = vec![false; detections.len()];
    let mut recovered = 0;
    for mut result in retry_matches.into_iter().filter(MatchResult::is_valid) {
        let slot = slots.get(&result.pair).copied();
        if slot.is_some_and(|i| matches[i].is_valid()) {
            continue;
        }
        let (i, j) = (result.pair.i as usize, result.pair.j as usize);
        for m in result
            .all_matches
            .iter_mut()
            .chain(&mut result.inlier_matches)
        {
            m.idx_i += offsets[i];
            m.idx_j += offsets[j];
        }
        used[i] = true;
        used[j] = true;
        if let Some(idx) = slot {
            matches[idx] = result;
        } else {
            matches.push(result);
        }
        recovered += 1;
    }
    for (idx, (original, retry)) in detections.iter_mut().zip(retry_detections).enumerate() {
        if used[idx] {
            original
                .keypoints
                .extend(retry.keypoints.into_iter().map(|mut point| {
                    point.keypoint.id += offsets[idx];
                    point
                }));
        }
    }
    matches.sort_unstable_by_key(|r| r.pair);
    recovered
}

fn load_alignment_image_and_metadata(
    path: &std::path::Path,
    raw_preprocess: Option<&crate::raw::RawPreprocessParams>,
) -> crate::alignment::Result<(DynamicImage, Option<MetadataPlacementPrior>)> {
    let (summary, embedded_lens_profile) =
        crate::input::summarize_input_metadata(path).map_err(|e| {
            crate::alignment::AlignmentError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Failed to read metadata for {}: {}", path.display(), e),
            ))
        })?;
    // RAW sources match on decodes without the DNG lens-shading GainMaps
    // (ADR-0049). Phone maps lift the corners several times over, noise
    // included, which cost VV-015 the weak overlap links between its rows;
    // control points are pixel positions, so they hold for the shaded images
    // that get rendered. Files without a GainMap decode as usual.
    let unshaded = if crate::raw::RawProcessor::is_raw(path) {
        let default_params = crate::raw::RawPreprocessParams::default();
        crate::raw::RawProcessor::process_to_f32_without_lens_shading(
            path,
            raw_preprocess.unwrap_or(&default_params),
            embedded_lens_profile.as_ref(),
        )
        .ok()
        .flatten()
    } else {
        None
    };
    let image = match unshaded {
        Some(image) => Ok(image),
        None => crate::input::load_any_image(path, raw_preprocess, embedded_lens_profile.as_ref()),
    }
    .map_err(|e| {
        crate::alignment::AlignmentError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("Failed to load {}: {}", path.display(), e),
        ))
    })?;
    let prior = summary.and_then(|summary| {
        summary.capture_pose.map(|pose| MetadataPlacementPrior {
            image_idx: 0,
            yaw_deg: pose.yaw_deg,
            pitch_deg: pose.pitch_deg,
            roll_deg: pose.roll_deg,
            confidence: pose.confidence,
            source_kind: pose.source_kind,
            tags_used: pose.tags_used,
        })
    });
    Ok((image, prior))
}

#[cfg(test)]
mod path_loader_tests {
    use super::load_alignment_image_and_metadata;
    use image::{ImageBuffer, ImageEncoder as _, Rgb};
    use std::io::Cursor;

    const JPEG_XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

    fn make_jpeg_with_xmp_orientation(orientation: u8) -> Vec<u8> {
        let mut jpeg = Vec::new();
        let img = ImageBuffer::<Rgb<u8>, _>::from_vec(2, 1, vec![255, 0, 0, 0, 255, 0]).unwrap();
        {
            let mut cursor = Cursor::new(&mut jpeg);
            let encoder = image::codecs::jpeg::JpegEncoder::new(&mut cursor);
            encoder
                .write_image(img.as_raw(), 2, 1, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        let packet = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Orientation="{orientation}" /></rdf:RDF></x:xmpmeta>"#
        );
        let payload_len = JPEG_XMP_ID.len() + packet.len() + 2;
        let mut segment = Vec::with_capacity(payload_len + 2);
        segment.extend_from_slice(&[0xff, 0xe1]);
        segment.extend_from_slice(&(payload_len as u16).to_be_bytes());
        segment.extend_from_slice(JPEG_XMP_ID);
        segment.extend_from_slice(packet.as_bytes());

        let mut with_xmp = Vec::with_capacity(jpeg.len() + segment.len());
        with_xmp.extend_from_slice(&jpeg[..2]);
        with_xmp.extend_from_slice(&segment);
        with_xmp.extend_from_slice(&jpeg[2..]);
        with_xmp
    }

    #[test]
    fn alignment_path_loader_applies_xmp_orientation() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("oriented.jpg");
        std::fs::write(&path, make_jpeg_with_xmp_orientation(6)).unwrap();

        let (image, prior) = load_alignment_image_and_metadata(&path, None).unwrap();
        assert_eq!((image.width(), image.height()), (1, 2));
        assert!(prior.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_evaluation_covers_what_an_ordered_acceptance_needs() {
        let mut rng = crate::alignment::features::DeterministicRng::new(17);
        for _ in 0..200 {
            let groups = 2 + (rng.next_u64() % 4) as usize;
            let candidates: Vec<((usize, usize), bool)> = (0..rng.next_u64() % 30)
                .map(|_| {
                    let a = (rng.next_u64() % groups as u64) as usize;
                    let b = (a + 1 + (rng.next_u64() % (groups as u64 - 1)) as usize) % groups;
                    ((a, b), rng.next_u64().is_multiple_of(4))
                })
                .collect();
            let links: Vec<(usize, usize)> = candidates.iter().map(|c| c.0).collect();
            let outcomes = evaluate_bridges(&links, groups, |k, needed| {
                (needed() && candidates[k].1).then_some(k)
            });
            let mut group: Vec<usize> = (0..groups).collect();
            for (k, &((a, b), success)) in candidates.iter().enumerate() {
                if group[a] == group[b] {
                    continue;
                }
                assert_eq!(outcomes[k], success.then_some(k));
                if success {
                    let (keep, drop) = (group[a], group[b]);
                    group
                        .iter_mut()
                        .filter(|g| **g == drop)
                        .for_each(|g| *g = keep);
                }
            }
        }
    }

    fn create_test_image(w: u32, h: u32) -> DynamicImage {
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(w, h, |x, y| {
            // Create some texture for feature detection
            let v = ((x + y) % 256) as u8;
            image::Rgba([v, v, v, 255])
        }))
    }

    #[test]
    fn pipeline_config_presets() {
        let fast = AlignmentPipelineConfig::fast();
        assert_eq!(
            fast.feature_config.detector,
            crate::alignment::features::FeatureDetector::Orb
        );

        let accurate = AlignmentPipelineConfig::accurate();
        assert_eq!(
            accurate.feature_config.detector,
            crate::alignment::features::FeatureDetector::Akaze
        );
    }

    #[test]
    fn pipeline_requires_at_least_two_images() {
        let config = AlignmentPipelineConfig::fast();
        let pipeline = AlignmentPipeline::new(config);

        let single_image = vec![create_test_image(100, 100)];
        let result = pipeline.align_images(&single_image, None);

        assert!(result.is_err());
    }

    #[test]
    fn pipeline_produces_report_on_success() {
        let config = AlignmentPipelineConfig::fast();
        let pipeline = AlignmentPipeline::new(config);

        // Create images with some texture
        let images = vec![create_test_image(256, 256), create_test_image(256, 256)];

        let result = pipeline.align_images(&images, None).unwrap();

        // Should have a report
        assert!(result.report.summary.num_images > 0);
        assert!(!result.detections.is_empty());
    }

    #[test]
    fn pipeline_handles_failure_gracefully() {
        let config = AlignmentPipelineConfig::fast();
        let pipeline = AlignmentPipeline::new(config);

        // Two identical images might not have good matches
        let identical = create_test_image(256, 256);
        let images = vec![identical.clone(), identical];

        let result = pipeline.align_images(&images, None).unwrap();

        // May succeed or fail, but should have a valid report
        assert!(result.report.summary.num_images == 2);
    }

    #[test]
    fn debug_artifacts_generated_when_enabled() {
        let mut config = AlignmentPipelineConfig::fast();
        config.generate_debug_artifacts = true;

        let pipeline = AlignmentPipeline::new(config);

        let images = vec![create_test_image(128, 128), create_test_image(128, 128)];

        let result = pipeline.align_images(&images, None).unwrap();

        assert!(result.debug_artifacts.is_some());
        assert!(!result.debug_artifacts.unwrap().keypoint_overlays.is_empty());
    }
}
