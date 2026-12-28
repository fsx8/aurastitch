//! Alignment report and diagnostics.
//!
//! Provides structured reporting for alignment results with
//! actionable diagnostics when alignment fails.

use crate::alignment::matching::ResidualStats;
use crate::alignment::pairs::GraphStats;
use crate::alignment::quality::ImageQualityMetrics;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Overall alignment status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AlignmentStatus {
    #[default]
    /// Alignment completed successfully.
    Success,
    /// Alignment completed with warnings.
    Warning,
    /// Alignment failed.
    Failed,
    /// Alignment was cancelled.
    Cancelled,
}

/// Comprehensive alignment report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignmentReport {
    pub version: u32,
    pub status: AlignmentStatus,
    pub summary: AlignmentSummary,
    pub diagnostics: Vec<AlignmentDiagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_summary: Option<crate::alignment::metadata_placement::MetadataPlacementSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_point_assistant: Option<crate::alignment::assistant::ControlPointAssistantReportV1>,
    pub image_stats: Vec<ImageStats>,
    pub pair_stats: Vec<PairStats>,
    pub timing: TimingStats,
    pub metadata: ReportMetadata,
}

/// Summary statistics.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlignmentSummary {
    pub num_images: u32,
    pub num_pairs_matched: u32,
    pub num_control_points: u32,
    pub num_inliers: u32,
    pub mean_reprojection_error_px: f32,
    pub inlier_ratio: f32,
    pub graph_connected: bool,
    pub optimization_converged: bool,
}

/// Per-image statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageStats {
    pub image_idx: u32,
    pub dimensions: (u32, u32),
    pub num_keypoints: u32,
    pub num_matches: u32,
    pub num_inliers: u32,
    pub mean_residual_px: f32,
    pub max_residual_px: f32,
    pub connections: Vec<u32>, // Connected image indices
    #[serde(default)]
    pub quality: Option<ImageQualityMetrics>,
}

/// Per-pair statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairStats {
    pub image_i: u32,
    pub image_j: u32,
    pub num_raw_matches: u32,
    pub num_inliers: u32,
    pub inlier_ratio: f32,
    pub residuals: ResidualStats,
    pub transform_type: String,
    pub accepted: bool,
    pub rejection_reason: Option<String>,
}

/// Timing statistics.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TimingStats {
    pub total_ms: f64,
    pub feature_detection_ms: f64,
    pub pair_matching_ms: f64,
    pub optimization_ms: f64,
    pub per_image_detection_ms: BTreeMap<u32, f64>,
    pub per_pair_matching_ms: BTreeMap<String, f64>,
}

/// Report metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportMetadata {
    pub created_at: String,
    pub software_version: String,
    pub feature_detector: String,
    pub optimizer_preset: String,
    pub config_hash: String,
}

/// Alignment diagnostic message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignmentDiagnostic {
    pub level: DiagnosticLevel,
    pub category: DiagnosticCategory,
    pub message: String,
    pub suggestion: Option<String>,
    pub affected_images: Vec<u32>,
    pub affected_pairs: Vec<(u32, u32)>,
}

/// Diagnostic severity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticLevel {
    Info,
    Warning,
    Error,
}

/// Diagnostic category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCategory {
    /// Feature detection issues.
    Features,
    /// Image matching issues.
    Matching,
    /// Graph connectivity issues.
    Connectivity,
    /// Optimization issues.
    Optimization,
    /// User input issues.
    Input,
    /// General issues.
    General,
}

/// Reasons for pair rejection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RejectionReason {
    TooFewFeatures {
        image_idx: u32,
        count: u32,
    },
    TooFewMatches {
        pair: (u32, u32),
        count: u32,
    },
    LowInlierRatio {
        pair: (u32, u32),
        ratio: f32,
        threshold: f32,
    },
    GeometricInconsistency {
        pair: (u32, u32),
        error: String,
    },
    HighResidual {
        pair: (u32, u32),
        mean_residual: f32,
    },
    DisconnectedGraph,
    OptimizationDiverged {
        iterations: u32,
    },
}

impl AlignmentReport {
    /// Create a new alignment report builder.
    pub fn builder() -> AlignmentReportBuilder {
        AlignmentReportBuilder::default()
    }

    /// Save report to JSON file.
    pub fn save_to_file(&self, path: &std::path::Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)
    }

    /// Check if alignment succeeded.
    pub fn is_success(&self) -> bool {
        matches!(self.status, AlignmentStatus::Success)
    }

    /// Get the worst errors.
    pub fn errors(&self) -> Vec<&AlignmentDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| matches!(d.level, DiagnosticLevel::Error))
            .collect()
    }

    /// Get warnings.
    pub fn warnings(&self) -> Vec<&AlignmentDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| matches!(d.level, DiagnosticLevel::Warning))
            .collect()
    }

    /// Generate human-readable summary.
    pub fn human_summary(&self) -> String {
        let mut summary = String::new();

        match self.status {
            AlignmentStatus::Success => summary.push_str("✓ Alignment successful\n"),
            AlignmentStatus::Warning => summary.push_str("⚠ Alignment completed with warnings\n"),
            AlignmentStatus::Failed => summary.push_str("✗ Alignment failed\n"),
            AlignmentStatus::Cancelled => summary.push_str("⏹ Alignment cancelled\n"),
        }

        summary.push_str(&format!("  Images: {}\n", self.summary.num_images));
        summary.push_str(&format!(
            "  Pairs matched: {}\n",
            self.summary.num_pairs_matched
        ));
        summary.push_str(&format!(
            "  Control points: {}\n",
            self.summary.num_control_points
        ));
        summary.push_str(&format!(
            "  Inliers: {} (ratio: {:.1}%)\n",
            self.summary.num_inliers,
            self.summary.inlier_ratio * 100.0
        ));
        summary.push_str(&format!(
            "  Mean reprojection error: {:.2}px\n",
            self.summary.mean_reprojection_error_px
        ));
        summary.push_str(&format!(
            "  Graph connected: {}\n",
            self.summary.graph_connected
        ));
        summary.push_str(&format!(
            "  Optimization converged: {}\n",
            self.summary.optimization_converged
        ));
        if let Some(placement) = &self.placement_summary {
            summary.push_str(&format!(
                "  Metadata placement: {} ({} priors / {} init seeds)\n",
                if placement.enabled {
                    "enabled"
                } else {
                    "disabled"
                },
                placement.images_with_priors,
                placement.images_used_for_initialization
            ));
            if placement.pair_search_restricted {
                summary.push_str(&format!(
                    "  Guided overlap pairs: {}\n",
                    placement.candidate_pairs
                ));
            }
        }
        summary.push_str(&format!("  Total time: {:.1}ms\n", self.timing.total_ms));

        if !self.diagnostics.is_empty() {
            summary.push_str("\nDiagnostics:\n");
            for diag in &self.diagnostics {
                let icon = match diag.level {
                    DiagnosticLevel::Info => "ℹ",
                    DiagnosticLevel::Warning => "⚠",
                    DiagnosticLevel::Error => "✗",
                };
                summary.push_str(&format!("  {} {}\n", icon, diag.message));
                if let Some(ref suggestion) = diag.suggestion {
                    summary.push_str(&format!("    → {}\n", suggestion));
                }
            }
        }

        summary
    }
}

/// Builder for alignment reports.
#[derive(Debug, Default)]
pub struct AlignmentReportBuilder {
    status: AlignmentStatus,
    summary: AlignmentSummary,
    diagnostics: Vec<AlignmentDiagnostic>,
    placement_summary: Option<crate::alignment::metadata_placement::MetadataPlacementSummary>,
    control_point_assistant: Option<crate::alignment::assistant::ControlPointAssistantReportV1>,
    image_stats: Vec<ImageStats>,
    pair_stats: Vec<PairStats>,
    timing: TimingStats,
    metadata: Option<ReportMetadata>,
}

impl AlignmentReportBuilder {
    pub fn status(mut self, status: AlignmentStatus) -> Self {
        self.status = status;
        self
    }

    pub fn summary(mut self, summary: AlignmentSummary) -> Self {
        self.summary = summary;
        self
    }

    pub fn add_diagnostic(mut self, diagnostic: AlignmentDiagnostic) -> Self {
        self.diagnostics.push(diagnostic);
        self
    }

    pub fn diagnostics(mut self, diagnostics: Vec<AlignmentDiagnostic>) -> Self {
        self.diagnostics = diagnostics;
        self
    }

    pub fn control_point_assistant(
        mut self,
        report: crate::alignment::assistant::ControlPointAssistantReportV1,
    ) -> Self {
        self.control_point_assistant = Some(report);
        self
    }

    pub fn placement_summary(
        mut self,
        summary: crate::alignment::metadata_placement::MetadataPlacementSummary,
    ) -> Self {
        self.placement_summary = Some(summary);
        self
    }

    pub fn image_stats(mut self, stats: Vec<ImageStats>) -> Self {
        self.image_stats = stats;
        self
    }

    pub fn pair_stats(mut self, stats: Vec<PairStats>) -> Self {
        self.pair_stats = stats;
        self
    }

    pub fn timing(mut self, timing: TimingStats) -> Self {
        self.timing = timing;
        self
    }

    pub fn metadata(mut self, metadata: ReportMetadata) -> Self {
        self.metadata = Some(metadata);
        self
    }

    pub fn build(self) -> AlignmentReport {
        AlignmentReport {
            version: 1,
            status: self.status,
            summary: self.summary,
            diagnostics: self.diagnostics,
            placement_summary: self.placement_summary,
            control_point_assistant: self.control_point_assistant,
            image_stats: self.image_stats,
            pair_stats: self.pair_stats,
            timing: self.timing,
            metadata: self.metadata.unwrap_or_else(|| ReportMetadata {
                created_at: chrono::Utc::now().to_rfc3339(),
                software_version: env!("CARGO_PKG_VERSION").to_string(),
                feature_detector: "unknown".to_string(),
                optimizer_preset: "unknown".to_string(),
                config_hash: "0".to_string(),
            }),
        }
    }
}

/// Generate diagnostics from alignment data.
pub struct DiagnosticGenerator;

impl DiagnosticGenerator {
    /// Analyze image statistics and generate diagnostics.
    pub fn analyze_images(image_stats: &[ImageStats]) -> Vec<AlignmentDiagnostic> {
        let mut diagnostics = Vec::new();

        for stats in image_stats {
            if let Some(q) = stats.quality {
                if q.likely_low_texture || q.likely_blur {
                    let mut msg = format!(
                        "Image {} quality warning: grad_mean={} lap_mean={} anis={}‰",
                        stats.image_idx, q.grad_mean, q.lap_mean, q.anisotropy_permille
                    );
                    if q.likely_motion_blur {
                        if let Some(axis) = q.motion_blur_axis {
                            msg.push_str(&format!(" (likely motion blur: {:?})", axis));
                        } else {
                            msg.push_str(" (likely motion blur)");
                        }
                    } else if q.likely_blur {
                        msg.push_str(" (likely blur)");
                    } else {
                        msg.push_str(" (likely low texture)");
                    }
                    diagnostics.push(AlignmentDiagnostic {
                        level: DiagnosticLevel::Warning,
                        category: DiagnosticCategory::Features,
                        message: msg,
                        suggestion: Some(
                            "Use sharper inputs (faster shutter / less motion), increase overlap, or add manual control points."
                                .to_string(),
                        ),
                        affected_images: vec![stats.image_idx],
                        affected_pairs: Vec::new(),
                    });
                }
            }

            // Check for low keypoint count
            if stats.num_keypoints < 100 {
                diagnostics.push(AlignmentDiagnostic {
                    level: DiagnosticLevel::Warning,
                    category: DiagnosticCategory::Features,
                    message: format!(
                        "Image {} has very few features ({} keypoints)",
                        stats.image_idx, stats.num_keypoints
                    ),
                    suggestion: Some(
                        "Image may be blurry or have low texture. Consider manual control points."
                            .to_string(),
                    ),
                    affected_images: vec![stats.image_idx],
                    affected_pairs: Vec::new(),
                });
            }

            // Check for isolated images
            if stats.connections.is_empty() {
                diagnostics.push(AlignmentDiagnostic {
                    level: DiagnosticLevel::Error,
                    category: DiagnosticCategory::Connectivity,
                    message: format!("Image {} is not connected to any other images", stats.image_idx),
                    suggestion: Some("Add manual control points connecting this image, or check for matching overlap.".to_string()),
                    affected_images: vec![stats.image_idx],
                    affected_pairs: Vec::new(),
                });
            }

            // Check for high residuals
            if stats.mean_residual_px > 5.0 {
                diagnostics.push(AlignmentDiagnostic {
                    level: DiagnosticLevel::Warning,
                    category: DiagnosticCategory::Optimization,
                    message: format!(
                        "Image {} has high residual error ({:.1}px mean)",
                        stats.image_idx, stats.mean_residual_px
                    ),
                    suggestion: Some(
                        "Check for lens model mismatch or moving objects.".to_string(),
                    ),
                    affected_images: vec![stats.image_idx],
                    affected_pairs: Vec::new(),
                });
            }
        }

        diagnostics
    }

    /// Analyze pair statistics and generate diagnostics.
    pub fn analyze_pairs(pair_stats: &[PairStats]) -> Vec<AlignmentDiagnostic> {
        let mut diagnostics = Vec::new();

        for stats in pair_stats {
            if !stats.accepted {
                if let Some(ref reason) = stats.rejection_reason {
                    diagnostics.push(AlignmentDiagnostic {
                        level: DiagnosticLevel::Warning,
                        category: DiagnosticCategory::Matching,
                        message: format!(
                            "Pair ({}, {}) rejected: {}",
                            stats.image_i, stats.image_j, reason
                        ),
                        suggestion: Some(
                            "Check for sufficient overlap or similar exposure.".to_string(),
                        ),
                        affected_images: vec![stats.image_i, stats.image_j],
                        affected_pairs: vec![(stats.image_i, stats.image_j)],
                    });
                }
            }

            // Low inlier ratio warning
            if stats.accepted && stats.inlier_ratio < 0.3 {
                diagnostics.push(AlignmentDiagnostic {
                    level: DiagnosticLevel::Warning,
                    category: DiagnosticCategory::Matching,
                    message: format!(
                        "Pair ({}, {}) has low inlier ratio ({:.1}%)",
                        stats.image_i,
                        stats.image_j,
                        stats.inlier_ratio * 100.0
                    ),
                    suggestion: Some(
                        "May indicate parallax, moving objects, or repetitive patterns."
                            .to_string(),
                    ),
                    affected_images: vec![stats.image_i, stats.image_j],
                    affected_pairs: vec![(stats.image_i, stats.image_j)],
                });
            }
        }

        diagnostics
    }

    /// Analyze graph connectivity and generate diagnostics.
    pub fn analyze_connectivity(graph_stats: &GraphStats) -> Vec<AlignmentDiagnostic> {
        let mut diagnostics = Vec::new();

        if !graph_stats.is_connected {
            diagnostics.push(AlignmentDiagnostic {
                level: DiagnosticLevel::Error,
                category: DiagnosticCategory::Connectivity,
                message: format!(
                    "Match graph is not connected ({} components)",
                    graph_stats.num_connected_components
                ),
                suggestion: Some(
                    "Add manual control points to connect disconnected components.".to_string(),
                ),
                affected_images: Vec::new(),
                affected_pairs: Vec::new(),
            });
        }

        if graph_stats.diameter > graph_stats.num_images / 2 {
            diagnostics.push(AlignmentDiagnostic {
                level: DiagnosticLevel::Info,
                category: DiagnosticCategory::Connectivity,
                message: format!("Match graph has high diameter ({})", graph_stats.diameter),
                suggestion: Some(
                    "Consider adding more connections for better geometric stability.".to_string(),
                ),
                affected_images: Vec::new(),
                affected_pairs: Vec::new(),
            });
        }

        diagnostics
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_builder() {
        let report = AlignmentReport::builder()
            .status(AlignmentStatus::Success)
            .summary(AlignmentSummary {
                num_images: 5,
                num_pairs_matched: 8,
                num_control_points: 120,
                num_inliers: 100,
                mean_reprojection_error_px: 2.5,
                inlier_ratio: 0.83,
                graph_connected: true,
                optimization_converged: true,
            })
            .timing(TimingStats {
                total_ms: 1500.0,
                ..Default::default()
            })
            .build();

        assert!(report.is_success());
        assert_eq!(report.summary.num_images, 5);
    }

    #[test]
    fn diagnostic_levels() {
        let diag = AlignmentDiagnostic {
            level: DiagnosticLevel::Error,
            category: DiagnosticCategory::Matching,
            message: "Test error".to_string(),
            suggestion: None,
            affected_images: vec![0, 1],
            affected_pairs: vec![(0, 1)],
        };

        assert!(matches!(diag.level, DiagnosticLevel::Error));
    }

    #[test]
    fn human_summary_generation() {
        let report = AlignmentReport::builder()
            .status(AlignmentStatus::Warning)
            .summary(AlignmentSummary {
                num_images: 3,
                num_pairs_matched: 2,
                num_control_points: 50,
                num_inliers: 40,
                mean_reprojection_error_px: 3.0,
                inlier_ratio: 0.8,
                graph_connected: true,
                optimization_converged: true,
            })
            .add_diagnostic(AlignmentDiagnostic {
                level: DiagnosticLevel::Warning,
                category: DiagnosticCategory::Features,
                message: "Low texture".to_string(),
                suggestion: Some("Add manual points".to_string()),
                affected_images: vec![0],
                affected_pairs: Vec::new(),
            })
            .placement_summary(
                crate::alignment::metadata_placement::MetadataPlacementSummary {
                    enabled: true,
                    already_positioned: true,
                    pair_search_restricted: true,
                    images_with_priors: 2,
                    images_used_for_initialization: 2,
                    candidate_pairs: 3,
                    ..Default::default()
                },
            )
            .timing(TimingStats {
                total_ms: 1000.0,
                ..Default::default()
            })
            .build();

        let summary = report.human_summary();
        assert!(summary.contains("Alignment completed with warnings"));
        assert!(summary.contains("Low texture"));
        assert!(summary.contains("Add manual points"));
        assert!(summary.contains("Metadata placement: enabled"));
        assert!(summary.contains("Guided overlap pairs: 3"));
    }

    #[test]
    fn diagnostic_generator_low_keypoints() {
        let stats = vec![
            ImageStats {
                image_idx: 0,
                dimensions: (640, 480),
                num_keypoints: 50, // Very low
                num_matches: 10,
                num_inliers: 8,
                mean_residual_px: 1.0,
                max_residual_px: 2.0,
                connections: vec![1],
                quality: None,
            },
            ImageStats {
                image_idx: 1,
                dimensions: (640, 480),
                num_keypoints: 500,
                num_matches: 100,
                num_inliers: 80,
                mean_residual_px: 1.0,
                max_residual_px: 2.0,
                connections: vec![],
                quality: None,
            },
        ];

        let diagnostics = DiagnosticGenerator::analyze_images(&stats);

        // Should detect low keypoints
        let low_kp_diag = diagnostics
            .iter()
            .find(|d| d.message.contains("very few features"));
        assert!(low_kp_diag.is_some());

        // Should detect isolated image
        let isolated_diag = diagnostics
            .iter()
            .find(|d| d.message.contains("not connected"));
        assert!(isolated_diag.is_some());
    }

    #[test]
    fn report_save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.json");

        let report = AlignmentReport::builder()
            .status(AlignmentStatus::Success)
            .summary(AlignmentSummary {
                num_images: 2,
                ..Default::default()
            })
            .build();

        report.save_to_file(&path).unwrap();

        let loaded: AlignmentReport =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();

        assert_eq!(loaded.summary.num_images, 2);
    }
}
