//! Grid/layout shooting assistant math.
//!
//! A grid is rows of columns: each row has a pitch, a yaw offset, a yaw step
//! and a column count; staggered (half-step offset) rows are representable as
//! any row's offset differing by half a step. Detection and snapping are pure
//! functions over the solved `camera_solution` poses; snapping writes through
//! the ADR-0006 pose-edit semantics (tolerance-gated, never silent).
//!
//! Row geometry is computed in yaw-slot space (slots = `round(360°/step)`
//! positions around the circle, each image labeled by its nearest slot),
//! never by the numeric yaw span: a row straddling the ±180° seam would
//! otherwise collapse (`wrap180(last − first)` goes negative — the full-wrap
//! grids that are the standard spherical pattern). Rows whose largest
//! circular gap dominates (`≥ m/2` slots) are arcs and count only the slots
//! inside that arc; near-closed rows are rings where every slot exists and
//! unoccupied slots are reported missing.

use std::collections::BTreeMap;

use crate::euler::yaw_pitch_roll_deg_from_rotation_matrix;
use crate::types::CameraPose;

/// One detected grid row (pitch band) with its expected column positions.
#[derive(Debug, Clone, PartialEq)]
pub struct GridRow {
    /// Row pitch in degrees (mean of the member poses' pitch).
    pub pitch_deg: f64,
    /// Yaw in degrees of the first expected column center.
    pub yaw_offset_deg: f64,
    /// Yaw spacing in degrees between columns.
    pub yaw_step_deg: f64,
    /// Number of expected columns across the detected span.
    pub columns: u32,
    /// Images assigned to this row (original image ids), ascending.
    pub filled: Vec<u32>,
    /// Expected column-center yaws with no image within half a step.
    pub missing_yaw_deg: Vec<f64>,
}

/// Detection result over a pose set.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GridDetection {
    /// `None` when fewer than two images (or no usable spacing) — there is
    /// no grid to speak of.
    pub rows: Vec<GridRow>,
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    }
}

fn wrap180(deg: f64) -> f64 {
    let mut d = deg % 360.0;
    if d > 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    d
}

/// Detect the grid from solved poses. Only (yaw, pitch) participate; roll is
/// ignored (grid alignment does not constrain roll).
pub fn detect_grid(poses: &BTreeMap<u32, CameraPose>) -> GridDetection {
    if poses.len() < 2 {
        return GridDetection::default();
    }
    let mut entries: Vec<(u32, f64, f64)> = poses
        .iter()
        .map(|(id, pose)| {
            let (yaw, pitch, _roll) = yaw_pitch_roll_deg_from_rotation_matrix(&pose.rotation);
            (*id, yaw, pitch)
        })
        .collect();
    entries.sort_by(|a, b| a.2.total_cmp(&b.2));

    // Group into rows: solved pitch jitter is sub-degree, so a fixed 2°
    // split threshold separates real row bands while keeping a single row's
    // jitter together. (Row steps below 2° would be degenerate multi-row
    // setups; the snap stays available via manual pose editing.)
    const ROW_SPLIT_DEG: f64 = 2.0;
    let mut groups: Vec<Vec<(u32, f64, f64)>> = vec![Vec::new()];
    let mut current_pitch = entries[0].2;
    for entry in entries {
        if entry.2 - current_pitch > ROW_SPLIT_DEG && !groups.last().unwrap().is_empty() {
            groups.push(Vec::new());
            current_pitch = entry.2;
        }
        groups.last_mut().unwrap().push(entry);
    }

    // Yaw step: median of per-row median wrapped yaw deltas.
    let mut yaw_deltas: Vec<f64> = Vec::new();
    for group in &groups {
        let mut yaws: Vec<f64> = group.iter().map(|e| e.1).collect();
        yaws.sort_by(|a, b| a.total_cmp(b));
        for window in yaws.windows(2) {
            let d = wrap180(window[1] - window[0]);
            if d > 0.5 {
                yaw_deltas.push(d);
            }
        }
    }
    let yaw_step = if yaw_deltas.is_empty() {
        return GridDetection::default();
    } else {
        median(&mut yaw_deltas)
    };

    let rows = groups
        .into_iter()
        .filter(|g| !g.is_empty())
        .map(|group| {
            let pitch = group.iter().map(|e| e.2).sum::<f64>() / group.len() as f64;
            let mut yaws: Vec<f64> = group.iter().map(|e| e.1).collect();
            yaws.sort_by(|a, b| a.total_cmp(b));
            // Slot-space geometry: label each image with its nearest slot
            // (mod m, anchored at the numerically-first yaw). A numeric-span
            // computation would collapse any row straddling the ±180° seam
            // (wrap180(last − first) goes negative), so extent/missing are
            // derived from the circular slot pattern instead.
            let anchor = yaws[0];
            let m = (360.0 / yaw_step).round().max(2.0) as i64;
            let slot_of = |yaw: f64| -> i64 {
                let r = (wrap180(yaw - anchor) / yaw_step).round() as i64;
                r.rem_euclid(m)
            };
            let mut present: Vec<i64> = group.iter().map(|e| slot_of(e.1)).collect();
            present.sort_unstable();
            present.dedup();
            // Circular gaps between consecutive occupied slots (in slots,
            // including the wrap-around gap).
            let mut largest_gap: i64 = 1;
            let mut gap_end_idx = 0usize; // present index of the slot AFTER the gap
            for i in 0..present.len() {
                let cur = present[i];
                let next = present[(i + 1) % present.len()];
                let gap = if i + 1 == present.len() {
                    next + m - cur
                } else {
                    next - cur
                };
                if gap > largest_gap {
                    largest_gap = gap;
                    gap_end_idx = i + 1;
                }
            }
            // A row whose largest empty arc still dominates less than half
            // the circle is a ring: every slot exists and unoccupied slots
            // are missing cells. Otherwise the row is an arc bounded by its
            // largest gap.
            let (columns, first_slot, missing_slots): (u32, i64, Vec<i64>) = if largest_gap * 2 < m
            {
                let missing: Vec<i64> = (0..m).filter(|s| !present.contains(s)).collect();
                (m as u32, present[0], missing)
            } else {
                let columns = (m - largest_gap + 1).max(1) as u32;
                let start = present[gap_end_idx % present.len()];
                let missing: Vec<i64> = (0..columns as i64)
                    .map(|j| (start + j).rem_euclid(m))
                    .filter(|s| !present.contains(s))
                    .collect();
                (columns, start, missing)
            };
            let yaw_offset = wrap180(anchor + first_slot as f64 * yaw_step);
            let mut filled: Vec<u32> = group.iter().map(|e| e.0).collect();
            filled.sort();
            let missing_yaw_deg: Vec<f64> = missing_slots
                .iter()
                .map(|s| wrap180(anchor + *s as f64 * yaw_step))
                .collect();
            GridRow {
                pitch_deg: pitch,
                yaw_offset_deg: yaw_offset,
                yaw_step_deg: yaw_step,
                columns,
                filled,
                missing_yaw_deg,
            }
        })
        .collect();

    GridDetection { rows }
}

/// Snap result: changed poses only (original image id → new rotation). Empty
/// when nothing moved within tolerance.
pub fn snap_poses_to_grid(
    detection: &GridDetection,
    poses: &BTreeMap<u32, CameraPose>,
    tolerance_deg: f64,
) -> BTreeMap<u32, [[f64; 3]; 3]> {
    let mut changed = BTreeMap::new();
    if detection.rows.is_empty() {
        return changed;
    }
    for (id, pose) in poses {
        let (yaw, pitch, roll) = yaw_pitch_roll_deg_from_rotation_matrix(&pose.rotation);
        // Nearest row by pitch.
        let Some(row) = detection.rows.iter().min_by(|a, b| {
            (a.pitch_deg - pitch)
                .abs()
                .partial_cmp(&(b.pitch_deg - pitch).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        }) else {
            continue;
        };
        let d_pitch = row.pitch_deg - pitch;
        // Nearest column center.
        let k = ((wrap180(yaw - row.yaw_offset_deg)) / row.yaw_step_deg).round();
        let target_yaw = wrap180(row.yaw_offset_deg + k * row.yaw_step_deg);
        let d_yaw = wrap180(target_yaw - yaw);
        // Tolerance-gated on BOTH axes: a pose that is far off the grid (a
        // deliberate free placement, or a detection artifact) never moves.
        if d_yaw.abs() <= tolerance_deg && d_pitch.abs() <= tolerance_deg {
            let new_yaw = yaw + d_yaw;
            let new_pitch = pitch + d_pitch;
            if (d_yaw.abs() > 1e-9 || d_pitch.abs() > 1e-9) && row.filled.contains(id) {
                let rotation =
                    crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(new_yaw, new_pitch, roll);
                changed.insert(*id, rotation);
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::euler::rotation_matrix_from_yaw_pitch_roll_deg;

    fn pose(yaw: f64, pitch: f64) -> CameraPose {
        CameraPose {
            rotation: rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, 0.0),
            focal_length_px: 1000.0,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    #[test]
    fn detects_closed_form_grid_and_missing_positions() {
        // 2 rows × 4 columns at known steps; one column missing in row 0.
        let mut poses = BTreeMap::new();
        let yaw_step = 30.0_f64;
        let pitch_step = 20.0_f64;
        for row in 0..2u32 {
            for col in 0..4u32 {
                if row == 0 && col == 2 {
                    continue;
                }
                let yaw = -45.0 + col as f64 * yaw_step;
                let pitch = -10.0 + row as f64 * pitch_step;
                poses.insert(row * 4 + col, pose(yaw, pitch));
            }
        }
        let detection = detect_grid(&poses);
        assert_eq!(detection.rows.len(), 2);
        let row0 = &detection.rows[0];
        assert!((row0.yaw_step_deg - 30.0).abs() < 0.1);
        assert!((row0.pitch_deg - -10.0).abs() < 0.5);
        assert_eq!(row0.columns, 4);
        assert_eq!(row0.missing_yaw_deg.len(), 1);
        assert!((row0.missing_yaw_deg[0] - 15.0).abs() < 0.2);
        let row1 = &detection.rows[1];
        assert_eq!(row1.columns, 4);
        assert!(row1.missing_yaw_deg.is_empty());
    }

    #[test]
    fn snapping_removes_noise_within_tolerance_and_keeps_outliers() {
        // 1 row × 3 columns with ±1.5° noise; one image 25° off-grid.
        let mut poses = BTreeMap::new();
        let base: [(u32, f64, f64); 3] = [(0, -30.0, 0.0), (1, 0.0, 0.0), (2, 30.0, 0.0)];
        for (id, yaw, pitch) in base {
            poses.insert(id, pose(yaw + 1.5, pitch - 1.0));
        }
        poses.insert(9, pose(115.0, 0.0));
        let detection = detect_grid(&poses);
        assert_eq!(detection.rows.len(), 1);
        let snapped = snap_poses_to_grid(&detection, &poses, 3.0);
        // The three noisy images snapped; the far-off-grid outlier did not
        // move (its nearest column center is 6.5° away, past the tolerance).
        assert_eq!(snapped.len(), 3);
        assert!(!snapped.contains_key(&9));
        for (id, rotation) in &snapped {
            let (yaw, pitch, _roll) = yaw_pitch_roll_deg_from_rotation_matrix(rotation);
            let (base_yaw, base_pitch) = (base[*id as usize].1, base[*id as usize].2);
            assert!((yaw - base_yaw).abs() < 3.0, "id {id} yaw {yaw}");
            assert!((pitch - base_pitch).abs() < 3.0, "id {id} pitch {pitch}");
        }
    }

    #[test]
    fn snap_with_zero_tolerance_is_a_noop() {
        let mut poses = BTreeMap::new();
        poses.insert(0, pose(1.5, 1.0));
        poses.insert(1, pose(31.5, 1.0));
        let detection = detect_grid(&poses);
        assert!(snap_poses_to_grid(&detection, &poses, 0.0).is_empty());
    }

    #[test]
    fn full_wrap_row_detects_all_columns_across_the_seam() {
        // Regression: a full-wrap row straddles ±180°, where the old
        // numeric-span computation went negative and collapsed the row to
        // one column. The ring branch must report every slot.
        let mut poses = BTreeMap::new();
        for col in 0..12u32 {
            poses.insert(col, pose(-165.0 + col as f64 * 30.0, 0.0));
        }
        let detection = detect_grid(&poses);
        assert_eq!(detection.rows.len(), 1);
        let row = &detection.rows[0];
        assert_eq!(row.columns, 12);
        assert!(row.missing_yaw_deg.is_empty());
    }

    #[test]
    fn full_wrap_row_reports_missing_column_across_the_seam() {
        // Same ring with the shot at yaw 135° missing: the slot is interior
        // (images exist on both sides), so the missing map must list it —
        // this is the assistant's core question for real captures.
        let mut poses = BTreeMap::new();
        for col in 0..12u32 {
            if col == 10 {
                continue; // -165 + 10*30 = 135
            }
            poses.insert(col, pose(-165.0 + col as f64 * 30.0, 0.0));
        }
        let detection = detect_grid(&poses);
        assert_eq!(detection.rows.len(), 1);
        let row = &detection.rows[0];
        assert_eq!(row.columns, 12);
        assert_eq!(row.missing_yaw_deg.len(), 1);
        assert!((row.missing_yaw_deg[0] - 135.0).abs() < 0.2);
    }

    #[test]
    fn seam_straddling_arc_row_counts_columns_correctly() {
        // Three images at 170°/190°/210° (solved yaws 170, -170, -150): a
        // 3-column arc whose numeric span wraps negative. The arc branch
        // must recover the extent from the circular slot pattern.
        let mut poses = BTreeMap::new();
        for (id, yaw) in [(0u32, 170.0), (1, -170.0), (2, -150.0)] {
            poses.insert(id, pose(yaw, 5.0));
        }
        let detection = detect_grid(&poses);
        assert_eq!(detection.rows.len(), 1);
        let row = &detection.rows[0];
        assert_eq!(row.columns, 3);
        assert!(row.missing_yaw_deg.is_empty());
    }

    #[test]
    fn fewer_than_two_images_have_no_grid() {
        let mut poses = BTreeMap::new();
        poses.insert(0, pose(0.0, 0.0));
        assert!(detect_grid(&poses).rows.is_empty());
        assert!(snap_poses_to_grid(&detect_grid(&poses), &poses, 5.0).is_empty());
    }
}
