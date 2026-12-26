//! Grid/layout shooting assistant commands: inspect the detected
//! capture grid over the solved poses and snap poses onto it.

use serde::Serialize;

use crate::services::session::with_session_edit_response;
use crate::AppState;

#[derive(Debug, Serialize)]
pub(crate) struct GridRowReport {
    pitch_deg: f64,
    yaw_offset_deg: f64,
    yaw_step_deg: f64,
    columns: u32,
    filled: Vec<u32>,
    missing_yaw_deg: Vec<f64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct GridInspectionResponse {
    /// False when the project has no camera solution — the grid needs
    /// alignment first (the UI surfaces the workflow hint).
    has_solution: bool,
    rows: Vec<GridRowReport>,
}

fn row_reports(detection: &aurastitch_core::alignment::grid::GridDetection) -> Vec<GridRowReport> {
    detection
        .rows
        .iter()
        .map(|row| GridRowReport {
            pitch_deg: row.pitch_deg,
            yaw_offset_deg: row.yaw_offset_deg,
            yaw_step_deg: row.yaw_step_deg,
            columns: row.columns,
            filled: row.filled.clone(),
            missing_yaw_deg: row.missing_yaw_deg.clone(),
        })
        .collect()
}

/// Read-only grid report over the current camera solution: detected rows,
/// their column spans and the missing grid positions (fillyaw hints + the PE
/// coverage-gap overlay feed off this).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn grid_inspect(
    state: tauri::State<'_, AppState>,
) -> Result<GridInspectionResponse, String> {
    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    match session.project.camera_solution.as_ref() {
        Some(solution) => {
            let detection = aurastitch_core::alignment::grid::detect_grid(&solution.poses);
            Ok(GridInspectionResponse {
                has_solution: true,
                rows: row_reports(&detection),
            })
        }
        None => Ok(GridInspectionResponse {
            has_solution: false,
            rows: Vec::new(),
        }),
    }
}

/// Snap the solved poses onto the detected regular grid (tolerance-gated on
/// both axes; poses beyond the tolerance never move). Writes
/// `camera_solution.poses` directly — the ADR-0006 pose-edit mechanism — so
/// the stored solution stays valid and renders honor the edit with no
/// re-solve. Reports how many poses moved via the response `snapped` count.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn project_snap_poses_to_grid(
    state: tauri::State<'_, AppState>,
    tolerance_deg: f64,
) -> Result<serde_json::Value, String> {
    if !(tolerance_deg.is_finite()) || tolerance_deg <= 0.0 || tolerance_deg > 45.0 {
        return Err(format!(
            "tolerance_deg must be in (0, 45] (got {tolerance_deg})"
        ));
    }
    let mut snapped_count = 0usize;
    let response = with_session_edit_response(&state, |session| {
        let solution =
            session.project.camera_solution.as_mut().ok_or_else(|| {
                "No camera solution: run Align before snapping to a grid".to_string()
            })?;
        let detection = aurastitch_core::alignment::grid::detect_grid(&solution.poses);
        let changed = aurastitch_core::alignment::grid::snap_poses_to_grid(
            &detection,
            &solution.poses,
            tolerance_deg,
        );
        snapped_count = changed.len();
        for (id, rotation) in changed {
            if let Some(pose) = solution.poses.get_mut(&id) {
                pose.rotation = rotation;
            }
        }
        if snapped_count > 0 {
            session.dirty = true;
        }
        Ok(())
    })?;
    Ok(serde_json::json!({
        "state": response,
        "snapped": snapped_count,
    }))
}
