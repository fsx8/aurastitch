//! Control Points Table
//!
//! Provides functionality for:
//! - Filtering CPs by image pair, enabled/disabled, residual threshold
//! - Sorting by residual (worst-first)
//! - Jumping to selected pair in Detail Viewer
//! - Disabling/deleting selected points

use crate::observations::{ObservationsGraph, TrackResidual};
use serde::{Deserialize, Serialize};

/// Filter criteria for control points table
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpTableFilter {
    /// Filter by specific image pair (image_i, image_j)
    pub image_pair: Option<(u32, u32)>,
    /// Filter by enabled status
    pub enabled: Option<bool>,
    /// Filter by residual threshold (max residual in pixels)
    pub residual_threshold_px: Option<f64>,
    /// Filter by minimum number of points in track
    pub min_points: Option<u32>,
}

/// Sort order for control points table
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum CpTableSort {
    /// Sort by track ID (default)
    #[default]
    TrackId,
    /// Sort by residual (worst first)
    ResidualWorstFirst,
    /// Sort by residual (best first)
    ResidualBestFirst,
    /// Sort by number of observations
    NumObservations,
    /// Sort by image index
    ImageIndex,
}

/// A row in the control points table
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpTableRow {
    pub track_id: u32,
    pub image_indices: Vec<u32>,
    pub num_observations: u32,
    pub num_enabled: u32,
    pub mean_residual_px: f64,
    pub max_residual_px: f64,
    pub all_enabled: bool,
    pub any_enabled: bool,
}

/// Control points table operations result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpTableResult {
    pub rows: Vec<CpTableRow>,
    pub total_tracks: u32,
    pub filtered_tracks: u32,
    pub total_observations: u32,
    pub enabled_observations: u32,
}

/// Selection for jump-to functionality
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CpTableSelection {
    pub track_id: u32,
    pub image_idx: u32,
}

/// Batch operation on control points
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CpBatchOperation {
    /// Disable all CPs matching filter
    DisableMatching(CpTableFilter),
    /// Enable all CPs matching filter
    EnableMatching(CpTableFilter),
    /// Delete all CPs matching filter
    DeleteMatching(CpTableFilter),
    /// Disable specific track
    DisableTrack(u32),
    /// Enable specific track
    EnableTrack(u32),
    /// Delete specific track
    DeleteTrack(u32),
}

/// Control points table manager
pub struct ControlPointsTable;

impl ControlPointsTable {
    /// Build the control points table from observations graph and residuals
    pub fn build_table(
        graph: &ObservationsGraph,
        residuals: Option<&[TrackResidual]>,
    ) -> CpTableResult {
        let total_tracks = graph.tracks.len() as u32;
        let total_observations: u32 = graph
            .tracks
            .iter()
            .map(|t| t.observations.len() as u32)
            .sum();
        let enabled_observations: u32 = graph
            .tracks
            .iter()
            .map(|t| t.observations.iter().filter(|o| o.enabled).count() as u32)
            .sum();

        // Create residual lookup map
        let residual_map: std::collections::HashMap<u32, &TrackResidual> = residuals
            .map(|r| r.iter().map(|tr| (tr.track_id, tr)).collect())
            .unwrap_or_default();

        let rows: Vec<CpTableRow> = graph
            .tracks
            .iter()
            .map(|track| {
                let image_indices: Vec<u32> = track
                    .observations
                    .iter()
                    .map(|o| o.image_idx)
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect();

                let num_observations = track.observations.len() as u32;
                let num_enabled = track.observations.iter().filter(|o| o.enabled).count() as u32;
                let all_enabled = track.observations.iter().all(|o| o.enabled);
                let any_enabled = track.observations.iter().any(|o| o.enabled);

                let (mean_residual_px, max_residual_px) = residual_map
                    .get(&track.id)
                    .map(|r| (r.mean_px, r.max_px))
                    .unwrap_or((0.0, 0.0));

                CpTableRow {
                    track_id: track.id,
                    image_indices,
                    num_observations,
                    num_enabled,
                    mean_residual_px,
                    max_residual_px,
                    all_enabled,
                    any_enabled,
                }
            })
            .collect();

        CpTableResult {
            rows,
            total_tracks,
            filtered_tracks: total_tracks,
            total_observations,
            enabled_observations,
        }
    }

    /// Filter the table rows based on criteria
    pub fn filter_rows(rows: &[CpTableRow], filter: &CpTableFilter) -> Vec<CpTableRow> {
        rows.iter()
            .filter(|row| {
                // Filter by image pair
                if let Some((img_i, img_j)) = filter.image_pair {
                    let has_i = row.image_indices.contains(&img_i);
                    let has_j = row.image_indices.contains(&img_j);
                    if !has_i || !has_j {
                        return false;
                    }
                }

                // Filter by enabled status
                if let Some(enabled) = filter.enabled {
                    if enabled && !row.any_enabled {
                        // Looking for enabled tracks but this row has none enabled
                        return false;
                    }
                    if !enabled && row.any_enabled {
                        // Looking for disabled tracks but this row has some enabled
                        return false;
                    }
                }

                // Filter by residual threshold
                if let Some(threshold) = filter.residual_threshold_px {
                    if row.max_residual_px < threshold {
                        return false;
                    }
                }

                // Filter by minimum points
                if let Some(min) = filter.min_points {
                    if row.num_observations < min {
                        return false;
                    }
                }

                true
            })
            .cloned()
            .collect()
    }

    /// Sort the table rows
    pub fn sort_rows(rows: &mut [CpTableRow], sort: CpTableSort) {
        match sort {
            CpTableSort::TrackId => {
                rows.sort_by_key(|r| r.track_id);
            }
            CpTableSort::ResidualWorstFirst => {
                rows.sort_by(|a, b| {
                    b.mean_residual_px
                        .partial_cmp(&a.mean_residual_px)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| b.track_id.cmp(&a.track_id))
                });
            }
            CpTableSort::ResidualBestFirst => {
                rows.sort_by(|a, b| {
                    a.mean_residual_px
                        .partial_cmp(&b.mean_residual_px)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.track_id.cmp(&b.track_id))
                });
            }
            CpTableSort::NumObservations => {
                rows.sort_by(|a, b| {
                    b.num_observations
                        .cmp(&a.num_observations)
                        .then_with(|| a.track_id.cmp(&b.track_id))
                });
            }
            CpTableSort::ImageIndex => {
                rows.sort_by(|a, b| {
                    let a_min = a.image_indices.iter().min().copied().unwrap_or(u32::MAX);
                    let b_min = b.image_indices.iter().min().copied().unwrap_or(u32::MAX);
                    a_min.cmp(&b_min).then_with(|| a.track_id.cmp(&b.track_id))
                });
            }
        }
    }

    /// Get worst residuals for "worst first" workflow
    pub fn get_worst_residuals(rows: &[CpTableRow], n: usize) -> Vec<&CpTableRow> {
        let mut sorted: Vec<&CpTableRow> = rows.iter().collect();
        sorted.sort_by(|a, b| {
            b.mean_residual_px
                .partial_cmp(&a.mean_residual_px)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        sorted.into_iter().take(n).collect()
    }

    /// Get selection for jumping to a specific pair in Detail Viewer
    pub fn get_jump_selection(
        rows: &[CpTableRow],
        image_i: u32,
        image_j: u32,
    ) -> Option<CpTableSelection> {
        rows.iter()
            .find(|row| {
                row.image_indices.contains(&image_i) && row.image_indices.contains(&image_j)
            })
            .map(|row| CpTableSelection {
                track_id: row.track_id,
                image_idx: image_i,
            })
    }

    /// Apply a batch operation to observations
    pub fn apply_batch_operation(
        graph: &mut ObservationsGraph,
        operation: &CpBatchOperation,
    ) -> Result<u32, crate::Error> {
        let mut affected_count = 0u32;

        match operation {
            CpBatchOperation::DisableMatching(filter) => {
                for track in &mut graph.tracks {
                    let row = Self::track_to_row(track);
                    if Self::row_matches_filter(&row, filter) {
                        for obs in &mut track.observations {
                            if obs.enabled {
                                obs.enabled = false;
                                affected_count += 1;
                            }
                        }
                    }
                }
            }
            CpBatchOperation::EnableMatching(filter) => {
                for track in &mut graph.tracks {
                    let row = Self::track_to_row(track);
                    if Self::row_matches_filter(&row, filter) {
                        for obs in &mut track.observations {
                            if !obs.enabled {
                                obs.enabled = true;
                                affected_count += 1;
                            }
                        }
                    }
                }
            }
            CpBatchOperation::DeleteMatching(filter) => {
                let tracks_to_delete: Vec<u32> = graph
                    .tracks
                    .iter()
                    .filter(|t| {
                        let row = Self::track_to_row(t);
                        Self::row_matches_filter(&row, filter)
                    })
                    .map(|t| t.id)
                    .collect();

                for track_id in tracks_to_delete {
                    if let Some(idx) = graph.tracks.iter().position(|t| t.id == track_id) {
                        affected_count += graph.tracks[idx].observations.len() as u32;
                        graph.tracks.remove(idx);
                    }
                }
            }
            CpBatchOperation::DisableTrack(track_id) => {
                if let Some(track) = graph.tracks.iter_mut().find(|t| t.id == *track_id) {
                    for obs in &mut track.observations {
                        if obs.enabled {
                            obs.enabled = false;
                            affected_count += 1;
                        }
                    }
                }
            }
            CpBatchOperation::EnableTrack(track_id) => {
                if let Some(track) = graph.tracks.iter_mut().find(|t| t.id == *track_id) {
                    for obs in &mut track.observations {
                        if !obs.enabled {
                            obs.enabled = true;
                            affected_count += 1;
                        }
                    }
                }
            }
            CpBatchOperation::DeleteTrack(track_id) => {
                if let Some(idx) = graph.tracks.iter().position(|t| t.id == *track_id) {
                    affected_count += graph.tracks[idx].observations.len() as u32;
                    graph.tracks.remove(idx);
                }
            }
        }

        Ok(affected_count)
    }

    /// Helper: convert track to row for filtering
    fn track_to_row(track: &crate::observations::Track) -> CpTableRow {
        let image_indices: Vec<u32> = track
            .observations
            .iter()
            .map(|o| o.image_idx)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();

        let num_observations = track.observations.len() as u32;
        let num_enabled = track.observations.iter().filter(|o| o.enabled).count() as u32;
        let all_enabled = track.observations.iter().all(|o| o.enabled);
        let any_enabled = track.observations.iter().any(|o| o.enabled);

        CpTableRow {
            track_id: track.id,
            image_indices,
            num_observations,
            num_enabled,
            mean_residual_px: 0.0,
            max_residual_px: 0.0,
            all_enabled,
            any_enabled,
        }
    }

    /// Helper: check if row matches filter
    fn row_matches_filter(row: &CpTableRow, filter: &CpTableFilter) -> bool {
        // Filter by image pair
        if let Some((img_i, img_j)) = filter.image_pair {
            let has_i = row.image_indices.contains(&img_i);
            let has_j = row.image_indices.contains(&img_j);
            if !has_i || !has_j {
                return false;
            }
        }

        // Filter by enabled status
        if let Some(enabled) = filter.enabled {
            if enabled && !row.any_enabled {
                return false;
            }
            if !enabled && row.any_enabled {
                return false;
            }
        }

        // Filter by minimum points
        if let Some(min) = filter.min_points {
            if row.num_observations < min {
                return false;
            }
        }

        true
    }
}

/// Compute before/after alignment report delta
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignmentDelta {
    pub before_mean_residual_px: f64,
    pub after_mean_residual_px: f64,
    pub improvement_px: f64,
    pub improvement_percent: f64,
    pub num_tracks_before: u32,
    pub num_tracks_after: u32,
    pub num_observations_before: u32,
    pub num_observations_after: u32,
}

impl AlignmentDelta {
    pub fn compute(
        before: &ObservationsGraph,
        after: &ObservationsGraph,
        before_residuals: Option<&[TrackResidual]>,
        after_residuals: Option<&[TrackResidual]>,
    ) -> Self {
        let before_mean = before_residuals
            .map(|r| {
                let sum: f64 = r.iter().map(|tr| tr.mean_px).sum();
                if !r.is_empty() {
                    sum / r.len() as f64
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);

        let after_mean = after_residuals
            .map(|r| {
                let sum: f64 = r.iter().map(|tr| tr.mean_px).sum();
                if !r.is_empty() {
                    sum / r.len() as f64
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);

        let improvement_px = before_mean - after_mean;
        let improvement_percent = if before_mean > 0.0 {
            (improvement_px / before_mean) * 100.0
        } else {
            0.0
        };

        let num_observations_before: u32 = before
            .tracks
            .iter()
            .map(|t| t.observations.len() as u32)
            .sum();
        let num_observations_after: u32 = after
            .tracks
            .iter()
            .map(|t| t.observations.len() as u32)
            .sum();

        AlignmentDelta {
            before_mean_residual_px: before_mean,
            after_mean_residual_px: after_mean,
            improvement_px,
            improvement_percent,
            num_tracks_before: before.tracks.len() as u32,
            num_tracks_after: after.tracks.len() as u32,
            num_observations_before,
            num_observations_after,
        }
    }
}
