//! Control-point read/edit commands.
//!
//! `cp_list` recomputes per-CP residuals on demand from
//! `project.control_points` + `camera_solution.poses` via
//! `aurastitch_core::ba::compute_track_diagnostics` — the same machinery the
//! final-render path uses. Residuals are never persisted. `cp_add` /
//! `cp_delete` / `cp_delete_all` / `cp_delete_worst` edit the existing
//! `ControlPoint` schema (dirty + undo); because control points are hashed
//! into `camera_solution_inputs_hash`, the next render/optimize re-solves
//! automatically. `cp_cleanup_non_adjacent` reuses the CLI `cleanup` entry
//! path (pipeline observations graph → graph adjacency → manual-points
//! filter). `optimizer_run` (the Optimizer panel's backing command)
//! lives in `commands::jobs` as a thin wrapper over the align solve+persist
//! stage.

use std::path::{Path, PathBuf};

use crate::paths;
use crate::services::session::{with_session_edit_response, ProjectStateResponse};
use crate::AppState;
use serde::Serialize;

/// Solver default for control points without an explicit weight — mirrors
/// `observations::BuildTracksOptions::default().manual_weight_default`, which
/// the pipeline uses when building tracks from stored CPs.
const MANUAL_WEIGHT_DEFAULT: f64 = 3.0;

/// The only engine-backed CP kind today (line CPs ship disabled;
/// no solver semantics). Reported as a constant so the UI/table can display
/// a real value without a schema change.
pub(crate) const CP_KIND_NORMAL: &str = "normal";

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CpListEntryResponse {
    /// Position in `project.control_points.points` — the delete key.
    pub(crate) index: usize,
    pub(crate) image_i: u32,
    pub(crate) image_j: u32,
    pub(crate) point_i: [f64; 2],
    pub(crate) point_j: [f64; 2],
    pub(crate) enabled: bool,
    /// Resolved weight (explicit or the solver default).
    pub(crate) weight: f64,
    /// Always `normal` today (disabled posture for line CPs).
    pub(crate) kind: &'static str,
    /// Per-CP residual in px (mean of the track's observation errors),
    /// recomputed on demand. `None` = no usable solution (or the CP is
    /// rejected/degenerate) — the UI renders an em-dash.
    pub(crate) error_px: Option<f64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct CpListResponse {
    pub(crate) points: Vec<CpListEntryResponse>,
    /// False when no camera solution is stored (or it does not cover every
    /// image): distances render as em-dash.
    pub(crate) solution_available: bool,
}

/// Resolved control-point view of the session project (independent of the
/// V1/V2 container: V2 points are listed as-is without residuals — the
/// editor's add/delete commands are V1-only today).
fn cp_entries(project: &aurastitch_project::AuraProjectV1) -> Option<Vec<CpListEntryResponse>> {
    match project.control_points.as_ref() {
        None => Some(Vec::new()),
        Some(aurastitch_core::control_points::ControlPoints::V1(v1)) => Some(
            v1.points
                .iter()
                .enumerate()
                .map(|(index, cp)| CpListEntryResponse {
                    index,
                    image_i: cp.image_i,
                    image_j: cp.image_j,
                    point_i: cp.point_i,
                    point_j: cp.point_j,
                    enabled: cp.enabled.unwrap_or(true),
                    weight: cp.weight.unwrap_or(MANUAL_WEIGHT_DEFAULT),
                    kind: CP_KIND_NORMAL,
                    error_px: None,
                })
                .collect(),
        ),
        Some(aurastitch_core::control_points::ControlPoints::V2(_)) => None,
    }
}

type PosedImage = ((u32, u32), aurastitch_core::types::CameraPose);

/// Size and pose of every image, in project order. `None` for a photo that is
/// left out and has no position or no readable file: its points get no
/// distance. The whole result is `None` when an included photo cannot be read,
/// because the distances would be wrong for the no-lens branch.
fn posed_images(
    project: &aurastitch_project::AuraProjectV1,
    project_dir: &Path,
    solution: &aurastitch_core::observations::schema::ProjectCameraSolutionV1,
) -> Option<Vec<Option<PosedImage>>> {
    project
        .images
        .iter()
        .map(|img| {
            let posed =
                aurastitch_core::input::load_image_dimensions(&project_dir.join(&img.image.path))
                    .ok()
                    .zip(solution.poses.get(&img.id).cloned());
            (posed.is_some() || !img.enabled).then_some(posed)
        })
        .collect()
}

/// Whether the stored camera solution is usable for per-CP distances: it
/// exists and carries one pose per included image (the same coverage rule the
/// residual solve applies). Independent of whether any control points exist —
/// an aligned project with zero CPs must not read "align first".
fn solution_covers_images(
    project: &aurastitch_project::AuraProjectV1,
    solution: &aurastitch_core::observations::schema::ProjectCameraSolutionV1,
) -> bool {
    let mut included = project.images.iter().filter(|img| img.enabled);
    included.clone().count() >= 2 && included.all(|img| solution.poses.contains_key(&img.id))
}

/// Compute one residual per control point (in `project.control_points` order)
/// by rebuilding the manual observation graph exactly as the solver does and
/// running `compute_track_diagnostics` over the stored solution poses.
///
/// Returns `Ok(None)` per point when no usable solution exists; a wholesale
/// `Err` only for V2 containers (unsupported by the editor commands).
fn compute_cp_residuals(
    project: &aurastitch_project::AuraProjectV1,
    project_dir: &Path,
    mut entries: Vec<CpListEntryResponse>,
) -> Result<Vec<CpListEntryResponse>, String> {
    let Some(solution) = project.camera_solution.as_ref() else {
        return Ok(entries);
    };
    if !solution_covers_images(project, solution) {
        return Ok(entries);
    }
    let Some(posed) = posed_images(project, project_dir, solution) else {
        return Ok(entries);
    };
    let Some(aurastitch_core::control_points::ControlPoints::V1(cps)) =
        project.control_points.as_ref()
    else {
        return Ok(entries);
    };
    let mut cps = cps.clone();
    let has_pose = |i: u32| posed.get(i as usize).is_some_and(Option::is_some);
    cps.points
        .retain(|p| has_pose(p.image_i) && has_pose(p.image_j));

    // The solver wants a camera for every image; one without a pose has no
    // points left and only keeps the place.
    let (image_sizes, initial_cameras): (Vec<_>, Vec<_>) = posed
        .into_iter()
        .map(|posed| {
            posed.unwrap_or_else(|| {
                let unused = aurastitch_core::types::CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 1.0,
                    lens: None,
                    ca: None,
                    translation: None,
                };
                ((1, 1), unused)
            })
        })
        .unzip();
    let cameras = initial_cameras.clone();

    let candidates = aurastitch_core::observations::build_manual_tracks_from_control_points(
        &aurastitch_core::control_points::ControlPoints::V1(cps),
        aurastitch_core::observations::BuildTracksOptions::default(),
    );
    let graph = aurastitch_core::observations::build_observations_graph(
        image_sizes,
        initial_cameras,
        candidates,
    );
    let schema_v1 = graph.to_schema_v1();
    let obs = aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations: schema_v1.observations,
        image_sizes: schema_v1.image_sizes,
        initial_cameras: schema_v1.initial_cameras,
        lens_groups: Vec::new(),
        image_lens_group_ids: Vec::new(),
        optimize: Default::default(),
        viewpoint_images: Vec::new(),
        rig: None,
    };
    let Ok(diagnostics) = aurastitch_core::ba::compute_track_diagnostics_v2(&obs, &cameras) else {
        return Ok(entries);
    };
    let by_track: std::collections::BTreeMap<u32, &aurastitch_core::metrics::TrackDiagnostics> =
        diagnostics.iter().map(|d| (d.track_id, d)).collect();

    // Track lookup keyed by the exact observation payload built from each CP
    // (values are copied verbatim into the graph, so equality matches).
    let mut lookup: std::collections::HashMap<(u32, u64, u64), u32> =
        std::collections::HashMap::new();
    for o in &obs.observations {
        // Encode f64 coordinates bitwise for the map key (NaN cannot occur:
        // non-finite CPs are rejected before the graph).
        let key = (o.image_idx, o.x_px.to_bits(), o.y_px.to_bits());
        lookup.insert(key, o.point_idx);
    }

    for entry in &mut entries {
        let ti = lookup.get(&(
            entry.image_i,
            entry.point_i[0].to_bits(),
            entry.point_i[1].to_bits(),
        ));
        let tj = lookup.get(&(
            entry.image_j,
            entry.point_j[0].to_bits(),
            entry.point_j[1].to_bits(),
        ));
        let Some(track_id) = ti else {
            continue;
        };
        // The two ends must land in the same track (a well-formed CP does).
        if tj != Some(track_id) {
            continue;
        }
        if let Some(d) = by_track.get(track_id) {
            entry.error_px = Some(d.mean_error_px);
        }
    }
    Ok(entries)
}

/// Project dir for resolving relative image paths (same convention as the
/// align job's persist stage).
fn session_project_dir(
    state: &AppState,
) -> Result<(PathBuf, aurastitch_project::AuraProjectV1), String> {
    let session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    let proj_path = session.project_path.clone().unwrap_or_else(|| {
        paths::config_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("unsaved.project.json")
    });
    Ok((proj_path, session.project.clone()))
}

/// `cp_list` — control points (all, or one pair) with on-demand residuals.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn cp_list(
    state: tauri::State<'_, AppState>,
    image_i: Option<u32>,
    image_j: Option<u32>,
) -> Result<CpListResponse, String> {
    let (project_path, project) = session_project_dir(&state)?;
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let entries = cp_entries(&project).ok_or_else(|| {
        "control points use the linked (V2) representation; the CP editor supports the pair (V1) representation".to_string()
    })?;
    let entries = compute_cp_residuals(&project, project_dir, entries)?;
    // A usable camera solution — not "some CP has a residual". An aligned
    // project with zero control points previously reported false here, which
    // made the CP editor show the stale "Distances: align first" status
    // (UX review).
    let solution_available = project
        .camera_solution
        .as_ref()
        .map(|solution| solution_covers_images(&project, solution))
        .unwrap_or(false);
    let points = entries
        .into_iter()
        .filter(|e| match (image_i, image_j) {
            (Some(i), Some(j)) => e.image_i == i && e.image_j == j,
            (Some(i), None) => e.image_i == i || e.image_j == i,
            (None, Some(j)) => e.image_i == j || e.image_j == j,
            (None, None) => true,
        })
        .collect();
    Ok(CpListResponse {
        points,
        solution_available,
    })
}

/// Append a control point to the project's V1 control points (creating the
/// container when absent). Points are pixel coordinates in each source image.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn cp_add(
    state: tauri::State<'_, AppState>,
    image_i: u32,
    image_j: u32,
    point_i: [f64; 2],
    point_j: [f64; 2],
) -> Result<ProjectStateResponse, String> {
    if image_i == image_j {
        return Err("a control point must link two different images".to_string());
    }
    if !point_i.iter().all(|v| v.is_finite()) || !point_j.iter().all(|v| v.is_finite()) {
        return Err("control point coordinates must be finite".to_string());
    }
    with_session_edit_response(&state, |session| {
        let count = session.project.images.len();
        if image_i as usize >= count || image_j as usize >= count {
            return Err("control point image index out of range".to_string());
        }
        let points = &mut session.project.control_points;
        match points {
            None => {
                *points = Some(aurastitch_core::control_points::ControlPoints::V1(
                    aurastitch_core::control_points::ControlPointsV1 {
                        version: 1,
                        points: vec![aurastitch_core::control_points::ControlPoint {
                            id: None,
                            image_i,
                            image_j,
                            point_i,
                            point_j,
                            enabled: Some(true),
                            weight: None,
                        }],
                    },
                ));
            }
            Some(aurastitch_core::control_points::ControlPoints::V1(v1)) => {
                v1.points
                    .push(aurastitch_core::control_points::ControlPoint {
                        id: None,
                        image_i,
                        image_j,
                        point_i,
                        point_j,
                        enabled: Some(true),
                        weight: None,
                    });
            }
            Some(aurastitch_core::control_points::ControlPoints::V2(_)) => {
                return Err(
                    "cp_add supports the pair (V1) control-point representation".to_string()
                );
            }
        }
        session.dirty = true;
        Ok(())
    })
}

/// Drop the container when the last point goes away: an empty points list and
/// "no control points" behave identically downstream, and `None` keeps saved
/// project files clean.
fn normalize_empty_points(points: &mut Option<aurastitch_core::control_points::ControlPoints>) {
    let empty = match points.as_ref() {
        Some(aurastitch_core::control_points::ControlPoints::V1(v1)) => v1.points.is_empty(),
        _ => false,
    };
    if empty {
        *points = None;
    }
}

/// Delete one control point by list index (`cp_list` entries carry it).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn cp_delete(
    state: tauri::State<'_, AppState>,
    cp_index: usize,
) -> Result<ProjectStateResponse, String> {
    delete_cp_by_index(&state, cp_index)
}

fn delete_cp_by_index(state: &AppState, cp_index: usize) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(state, |session| {
        match session.project.control_points.as_mut() {
            Some(aurastitch_core::control_points::ControlPoints::V1(v1)) => {
                if cp_index >= v1.points.len() {
                    return Err("control point index out of range".to_string());
                }
                v1.points.remove(cp_index);
            }
            Some(aurastitch_core::control_points::ControlPoints::V2(_)) => {
                return Err(
                    "cp_delete supports the pair (V1) control-point representation".to_string(),
                );
            }
            None => return Err("project has no control points".to_string()),
        }
        normalize_empty_points(&mut session.project.control_points);
        session.dirty = true;
        Ok(())
    })
}

/// Delete several control points by list index, as one undo step.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn cp_delete_many(
    state: tauri::State<'_, AppState>,
    indices: Vec<usize>,
) -> Result<ProjectStateResponse, String> {
    let indices: std::collections::BTreeSet<usize> = indices.into_iter().collect();
    if indices.is_empty() {
        return crate::services::session::session_response(&state);
    }
    with_session_edit_response(&state, |session| {
        delete_points(&mut session.project.control_points, &indices)?;
        session.dirty = true;
        Ok(())
    })
}

fn delete_points(
    points: &mut Option<aurastitch_core::control_points::ControlPoints>,
    indices: &std::collections::BTreeSet<usize>,
) -> Result<(), String> {
    match points.as_mut() {
        Some(aurastitch_core::control_points::ControlPoints::V1(v1)) => {
            if indices.last().is_some_and(|&last| last >= v1.points.len()) {
                return Err("control point index out of range".to_string());
            }
            let mut index = 0;
            v1.points.retain(|_| {
                index += 1;
                !indices.contains(&(index - 1))
            });
        }
        Some(aurastitch_core::control_points::ControlPoints::V2(_)) => {
            return Err(
                "cp_delete_many supports the pair (V1) control-point representation".to_string(),
            );
        }
        None => return Err("project has no control points".to_string()),
    }
    normalize_empty_points(points);
    Ok(())
}

/// Delete every control point (Control Points menu ▸ Delete All).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn cp_delete_all(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    with_session_edit_response(&state, |session| {
        match session.project.control_points.as_mut() {
            Some(aurastitch_core::control_points::ControlPoints::V1(v1)) => {
                v1.points.clear();
            }
            Some(aurastitch_core::control_points::ControlPoints::V2(_)) => {
                return Err(
                    "cp_delete_all supports the pair (V1) control-point representation".to_string(),
                );
            }
            None => return Ok(()),
        }
        normalize_empty_points(&mut session.project.control_points);
        session.dirty = true;
        Ok(())
    })
}

/// BFS shortest-path length between two image indices over the track
/// adjacency (the CLI `cleanup`'s `graph_dist` closure, 1:1). Unreachable
/// pairs report `u32::MAX` (always beyond any `max_graph_distance`).
fn graph_distance(adjacency: &[std::collections::BTreeSet<usize>], from: u32, to: u32) -> u32 {
    if from == to {
        return 0;
    }
    let (from, to) = (from as usize, to as usize);
    if from >= adjacency.len() || to >= adjacency.len() {
        return u32::MAX;
    }
    let mut visited = vec![false; adjacency.len()];
    visited[from] = true;
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((from, 0u32));
    while let Some((node, dist)) = queue.pop_front() {
        if node == to {
            return dist;
        }
        for &next in &adjacency[node] {
            if next < visited.len() && !visited[next] {
                visited[next] = true;
                queue.push_back((next, dist + 1));
            }
        }
    }
    u32::MAX
}

/// Image adjacency over the observations graph's tracks (co-observed images
/// are neighbors — the CLI `cleanup` builds the same map from `graph.tracks`).
fn track_adjacency(
    graph: &aurastitch_core::observations::ObservationsGraph,
) -> Vec<std::collections::BTreeSet<usize>> {
    let n = graph.image_sizes.len();
    let mut adjacency = vec![std::collections::BTreeSet::new(); n];
    for track in &graph.tracks {
        let images: Vec<u32> = track.observations.iter().map(|o| o.image_idx).collect();
        for a in 0..images.len() {
            for b in (a + 1)..images.len() {
                let i = images[a] as usize;
                let j = images[b] as usize;
                if i < n && j < n {
                    adjacency[i].insert(j);
                    adjacency[j].insert(i);
                }
            }
        }
    }
    adjacency
}

/// The CLI `cleanup` manual-points filter (main.rs `Command::Cleanup`, V1
/// branch, 1:1): a point survives when it is within both limits. Returns the
/// kept points in original order plus the removed count.
fn filter_non_adjacent_v1(
    points: &[aurastitch_core::control_points::ControlPoint],
    max_index_distance: Option<u32>,
    max_graph_distance: Option<u32>,
    adjacency: &[std::collections::BTreeSet<usize>],
) -> (Vec<aurastitch_core::control_points::ControlPoint>, usize) {
    let mut kept = Vec::with_capacity(points.len());
    let mut removed = 0usize;
    for cp in points {
        let mut bad = false;
        if let Some(max_d) = max_index_distance {
            if cp.image_i.abs_diff(cp.image_j) > max_d {
                bad = true;
            }
        }
        if let Some(max_g) = max_graph_distance {
            if !bad && graph_distance(adjacency, cp.image_i, cp.image_j) > max_g {
                bad = true;
            }
        }
        if bad {
            removed += 1;
        } else {
            kept.push(cp.clone());
        }
    }
    (kept, removed)
}

#[derive(Debug, Serialize)]
pub(crate) struct CpCleanupResponse {
    /// Manual control points removed from `project.control_points`.
    pub(crate) removed: usize,
    pub(crate) before: usize,
    pub(crate) after: usize,
    /// Auto-match observation totals in the observations graph before/after
    /// the graph-level cleanup (report-only context, as the CLI prints them —
    /// auto tracks are match-engine state, never project data).
    pub(crate) auto_before: u32,
    pub(crate) auto_after: u32,
    /// The post-cleanup session response (dirty/undo mirrors cp_delete).
    pub(crate) state: ProjectStateResponse,
}

/// `cp_cleanup_non_adjacent` — the desktop host of core's
/// `ObservationsGraph::cleanup_non_adjacent`. Reuses the CLI `cleanup` entry
/// path: `load_images_and_masks` → `Pipeline::compute_observations_graph` → the
/// graph adjacency, then applies the same manual-points filter to
/// `project.control_points` (one undoable session edit).
///
/// Both limits are optional (CLI defaults: unset = off); at least one must be
/// provided or the run would be a silent no-op. V1 (pair) control points
/// only — the desktop CP editor is V1-only today (same contract as
/// cp_add/cp_delete).
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn cp_cleanup_non_adjacent(
    state: tauri::State<'_, AppState>,
    max_index_distance: Option<u32>,
    max_graph_distance: Option<u32>,
) -> Result<CpCleanupResponse, String> {
    if max_index_distance.is_none() && max_graph_distance.is_none() {
        return Err("provide at least one of max_index_distance / max_graph_distance".to_string());
    }
    cleanup_non_adjacent_inner(&state, max_index_distance, max_graph_distance).await
}

async fn cleanup_non_adjacent_inner(
    state: &AppState,
    max_index_distance: Option<u32>,
    max_graph_distance: Option<u32>,
) -> Result<CpCleanupResponse, String> {
    let (project_path, project, cache_dir, gpu_enabled, gpu_device_id) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        let cache_dir = settings
            .preferences
            .cache_dir
            .clone()
            .or_else(|| paths::default_cache_dir().ok())
            .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            proj_path,
            session.project.clone(),
            cache_dir,
            gpu_enabled,
            gpu_device_id,
        )
    };
    if !matches!(
        project.control_points.as_ref(),
        Some(aurastitch_core::control_points::ControlPoints::V1(_)) | None
    ) {
        return Err(
            "control points use the linked (V2) representation; the CP editor supports the pair (V1) representation".to_string(),
        );
    }

    // The observations graph requires loading every project image and
    // acquiring the shared pipeline mutex — both long. Run on spawn_blocking
    // with the UI-path try_lock policy.
    let pipeline = state.pipeline.clone();
    let (auto_before, auto_after, adjacency) = tauri::async_runtime::spawn_blocking(move || {
        let project_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        // The CLI's entry path (main.rs Command::Cleanup): images +
        // observations graph from the pipeline, then the graph-level
        // cleanup for the report counts and the track adjacency for the
        // manual-points filter.
        let (images, _, _sensor_clip_levels) =
            aurastitch_pipeline::load_images_and_masks(&project_dir, &project)
                .map_err(|e| format!("failed to load project images: {e}"))?;
        let mut guard = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        if guard.cache_dir() != cache_dir {
            *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
        }
        guard.set_gpu_enabled(gpu_enabled);
        guard.set_gpu_device_id(gpu_device_id);
        let graph = guard
            .compute_observations_graph(
                &project,
                &images,
                &mut aurastitch_pipeline::PipelineRunStats::default(),
            )
            .map_err(|e| format!("failed to compute the observations graph: {e}"))?;
        let (auto_before, _manual_before, _enabled, _disabled) = graph.stats_counts();
        let adjacency = track_adjacency(&graph);
        let cleaned = graph.cleanup_non_adjacent(max_index_distance, max_graph_distance);
        let (auto_after, _manual_after, _enabled2, _disabled2) = cleaned.stats_counts();
        Ok::<_, String>((auto_before, auto_after, adjacency))
    })
    .await
    .map_err(|e| format!("cp cleanup task failed: {e}"))??;

    // (before, removed, after) — written by the edit closure, read below.
    let mut counts: (usize, usize, usize) = (0, 0, 0);
    let state_response = with_session_edit_response(state, |session| {
        match session.project.control_points.as_mut() {
            Some(aurastitch_core::control_points::ControlPoints::V1(v1)) => {
                let (kept, removed) = filter_non_adjacent_v1(
                    &v1.points,
                    max_index_distance,
                    max_graph_distance,
                    &adjacency,
                );
                counts = (v1.points.len(), removed, kept.len());
                v1.points = kept;
            }
            Some(aurastitch_core::control_points::ControlPoints::V2(_)) => {
                return Err(
                    "cp_cleanup_non_adjacent supports the pair (V1) control-point representation"
                        .to_string(),
                );
            }
            None => {
                // No control points: nothing to clean (counts stay zero).
            }
        }
        normalize_empty_points(&mut session.project.control_points);
        session.dirty = true;
        Ok(())
    })?;
    Ok(CpCleanupResponse {
        removed: counts.1,
        before: counts.0,
        after: counts.2,
        auto_before,
        auto_after,
        state: state_response,
    })
}

/// Index of the control point with the highest recomputed residual
/// (`cp_delete_worst`'s max pick); `None` when no residual is available
/// (no usable solution — the command reports "align the project first").
fn worst_cp_index(entries: &[CpListEntryResponse]) -> Option<usize> {
    entries
        .iter()
        .filter_map(|e| e.error_px.map(|err| (e.index, err)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Delete the control point with the highest recomputed residual
/// (Control Points menu ▸ Delete Worst). Requires a usable solution.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn cp_delete_worst(
    state: tauri::State<'_, AppState>,
) -> Result<ProjectStateResponse, String> {
    let (project_path, project) = session_project_dir(&state)?;
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let entries = cp_entries(&project).ok_or_else(|| {
        "control points use the linked (V2) representation; the CP editor supports the pair (V1) representation".to_string()
    })?;
    let entries = compute_cp_residuals(&project, project_dir, entries)?;
    let worst = worst_cp_index(&entries).ok_or_else(|| {
        "no control-point residuals available: align the project first".to_string()
    })?;
    delete_cp_by_index(&state, worst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blank_project;

    fn project_with_cps() -> aurastitch_project::AuraProjectV1 {
        let mut project = blank_project();
        project.images.push(aurastitch_project::ProjectImageV1 {
            id: 0,
            image: aurastitch_project::ImageRef {
                path: "a.jpg".into(),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".into(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: None,
            exposure_group_id: None,
            wb_group_id: None,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0.0,
            enabled: true,
            viewpoint_correction: false,
            priority: 0,
            blend_priority: 100,
            exposure_gain_rgb: None,
            bracket_id: None,
            exposure_value: None,
            embedded_lens_profile: None,
            unplaced: None,
        });
        project.images.push(aurastitch_project::ProjectImageV1 {
            id: 1,
            ..project.images[0].clone()
        });
        project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![
                    aurastitch_core::control_points::ControlPoint {
                        id: None,
                        image_i: 0,
                        image_j: 1,
                        point_i: [100.0, 100.0],
                        point_j: [110.0, 100.0],
                        enabled: Some(true),
                        weight: None,
                    },
                    aurastitch_core::control_points::ControlPoint {
                        id: None,
                        image_i: 0,
                        image_j: 1,
                        // Identical coordinates on both sides: the track
                        // reprojects onto itself (≈0 residual) — the mapping
                        // sentinel for the residual test.
                        point_i: [300.0, 220.0],
                        point_j: [300.0, 220.0],
                        enabled: Some(true),
                        weight: None,
                    },
                ],
            },
        ));
        project
    }

    #[test]
    fn several_points_go_at_once_or_none() {
        use aurastitch_core::control_points::ControlPoints;
        let points = |ids: &[&str]| -> Option<ControlPoints> {
            let points: Vec<_> = ids
                .iter()
                .map(|id| {
                    serde_json::json!({
                        "id": id, "image_i": 0, "image_j": 1,
                        "point_i": [1.0, 2.0], "point_j": [3.0, 4.0], "weight": 1.0,
                    })
                })
                .collect();
            let json = serde_json::json!({ "version": 1, "points": points });
            Some(serde_json::from_value(json).unwrap())
        };
        let left = |points: &Option<ControlPoints>| match points {
            Some(ControlPoints::V1(v1)) => v1.points.iter().filter_map(|p| p.id.clone()).collect(),
            _ => Vec::new(),
        };
        let mut cps = points(&["a", "b", "c", "d"]);
        assert!(delete_points(&mut cps, &[1, 4].into()).is_err());
        assert_eq!(left(&cps), ["a", "b", "c", "d"]);
        delete_points(&mut cps, &[0, 2].into()).unwrap();
        assert_eq!(left(&cps), ["b", "d"]);
        delete_points(&mut cps, &[0, 1].into()).unwrap();
        assert!(cps.is_none());
        assert!(delete_points(&mut cps, &[0].into()).is_err());
    }

    #[test]
    fn cp_entries_lists_all_points_with_defaults() {
        let project = project_with_cps();
        let entries = cp_entries(&project).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].index, 0);
        assert!(entries[0].enabled);
        assert!((entries[0].weight - MANUAL_WEIGHT_DEFAULT).abs() < 1e-9);
        assert_eq!(entries[0].kind, CP_KIND_NORMAL);
        assert!(entries[0].error_px.is_none());
    }

    /// `solution_available` semantics (UX review): an aligned project with
    /// zero control points must report a usable solution — the CP editor's
    /// "Distances: align first" status keys off this, not off residuals.
    #[test]
    fn solution_covers_images_requires_full_pose_coverage() {
        let mut project = project_with_cps();
        project.control_points = None;
        assert!(!solution_covers_images(
            &project,
            &aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
                version: 2,
                poses: std::collections::BTreeMap::new(),
                inputs_hash: "test".to_string(),
                mean_reprojection_error_px: 0.0,
                solver: "test".to_string(),
                placement: None,
            }
        ));

        let pose = || aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 900.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let full: std::collections::BTreeMap<u32, aurastitch_core::types::CameraPose> =
            [(0u32, pose()), (1u32, pose())].into_iter().collect();
        assert!(solution_covers_images(
            &project,
            &aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
                version: 2,
                poses: full.clone(),
                inputs_hash: "test".to_string(),
                mean_reprojection_error_px: 0.0,
                solver: "test".to_string(),
                placement: None,
            }
        ));

        // One pose missing (e.g. an image added after the solve): not usable.
        let partial: std::collections::BTreeMap<u32, aurastitch_core::types::CameraPose> =
            [(0u32, pose())].into_iter().collect();
        assert!(!solution_covers_images(
            &project,
            &aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
                version: 2,
                poses: partial,
                inputs_hash: "test".to_string(),
                mean_reprojection_error_px: 0.0,
                solver: "test".to_string(),
                placement: None,
            }
        ));
    }

    #[test]
    fn normalize_empty_points_clears_container() {
        let mut points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: Vec::new(),
            },
        ));
        normalize_empty_points(&mut points);
        assert!(points.is_none());

        let mut kept = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: None,
                    image_i: 0,
                    image_j: 1,
                    point_i: [0.0, 0.0],
                    point_j: [1.0, 1.0],
                    enabled: None,
                    weight: None,
                }],
            },
        ));
        normalize_empty_points(&mut kept);
        assert!(kept.is_some());
    }

    /// Residual mapping: with an identity-rotation solution, CP residuals are
    /// computed from the solution focal/poses and land on the right entries —
    /// the keystone property the Optimizer panel's Distance column relies on.
    #[test]
    fn compute_cp_residuals_maps_tracks_to_entries() {
        let mut project = project_with_cps();
        let w: u32 = 1000;
        let h: u32 = 750;
        let focal = (w.max(h) as f64) * 0.8;
        let poses: std::collections::BTreeMap<u32, aurastitch_core::types::CameraPose> = [
            (
                0u32,
                aurastitch_core::types::CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: focal,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ),
            (
                1u32,
                aurastitch_core::types::CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: focal,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ),
        ]
        .into_iter()
        .collect();
        project.camera_solution = Some(
            aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
                version: 2, // solver world y-up (ADR-0011)
                poses,
                inputs_hash: "test".to_string(),
                mean_reprojection_error_px: 0.0,
                solver: "test".to_string(),
                placement: None,
            },
        );

        let dir = std::env::temp_dir();
        // The size read needs real files; write two tiny PNGs.
        let a = dir.join("aurastitch-cp-test-a.png");
        let b = dir.join("aurastitch-cp-test-b.png");
        image::RgbaImage::from_pixel(w, h, image::Rgba([10u8, 20, 30, 255]))
            .save(&a)
            .unwrap();
        image::RgbaImage::from_pixel(w, h, image::Rgba([30u8, 20, 10, 255]))
            .save(&b)
            .unwrap();
        for (idx, path) in [0usize, 1usize].into_iter().zip([a.clone(), b.clone()]) {
            project.images[idx].image.path = path;
        }

        let entries = cp_entries(&project).unwrap();
        let entries = compute_cp_residuals(&project, &dir, entries).unwrap();
        // Mapping check: CP 1 has identical coordinates on both sides, so its
        // track reprojects onto itself with (near-)zero error, while CP 0's
        // 10px displacement yields a positive residual. If the tracks were
        // crossed (lookup bug), the two values would swap.
        let e0 = entries[0].error_px.expect("CP 0 residual");
        let e1 = entries[1].error_px.expect("CP 1 residual");
        assert!(
            e0 > 0.5,
            "expected a positive residual for the shifted pair, got {e0}"
        );
        assert!(
            e1 < 0.5,
            "expected a ~zero residual for the identical pair, got {e1}"
        );
        assert!(e0 > e1, "crossed mapping: {e0} vs {e1}");
        std::fs::remove_file(&a).ok();
        std::fs::remove_file(&b).ok();
    }

    /// No solution (or one that does not cover every image) leaves every
    /// residual `None` — the documented em-dash case.
    #[test]
    fn compute_cp_residuals_without_solution_yields_none() {
        let project = project_with_cps();
        let entries = cp_entries(&project).unwrap();
        let entries = compute_cp_residuals(&project, Path::new("."), entries).unwrap();
        assert!(entries.iter().all(|e| e.error_px.is_none()));
    }

    /// `cp_delete_worst`'s max pick: over CPs with known, ordered residuals
    /// (identity-rotation solution; CP 0 displaced, CP 1 self-reprojecting)
    /// the highest-`error_px` point is selected.
    #[test]
    fn worst_cp_index_picks_the_max_residual() {
        let mut project = project_with_cps();
        let w: u32 = 1000;
        let h: u32 = 750;
        let focal = (w.max(h) as f64) * 0.8;
        let identity = || aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        };
        let poses: std::collections::BTreeMap<u32, aurastitch_core::types::CameraPose> =
            [(0u32, identity()), (1u32, identity())]
                .into_iter()
                .collect();
        project.camera_solution = Some(
            aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
                version: 2, // solver world y-up (ADR-0011)
                poses,
                inputs_hash: "test".to_string(),
                mean_reprojection_error_px: 0.0,
                solver: "test".to_string(),
                placement: None,
            },
        );

        let dir = std::env::temp_dir();
        let a = dir.join("aurastitch-cp-worst-a.png");
        let b = dir.join("aurastitch-cp-worst-b.png");
        image::RgbaImage::from_pixel(w, h, image::Rgba([10u8, 20, 30, 255]))
            .save(&a)
            .unwrap();
        image::RgbaImage::from_pixel(w, h, image::Rgba([30u8, 20, 10, 255]))
            .save(&b)
            .unwrap();
        for (idx, path) in [0usize, 1usize].into_iter().zip([a.clone(), b.clone()]) {
            project.images[idx].image.path = path;
        }

        let entries = cp_entries(&project).unwrap();
        let entries = compute_cp_residuals(&project, &dir, entries).unwrap();
        // CP 0 carries the 10px displacement (positive residual), CP 1
        // reprojects onto itself (~zero): the worst pick must be CP 0.
        assert!(entries[0].error_px.unwrap() > entries[1].error_px.unwrap());
        assert_eq!(worst_cp_index(&entries), Some(0));

        std::fs::remove_file(&a).ok();
        std::fs::remove_file(&b).ok();
    }

    /// Without usable residuals (no solution) there is no worst point — the
    /// command's "align the project first" case.
    #[test]
    fn worst_cp_index_returns_none_without_residuals() {
        let project = project_with_cps();
        let entries = cp_entries(&project).unwrap();
        let entries = compute_cp_residuals(&project, Path::new("."), entries).unwrap();
        assert!(worst_cp_index(&entries).is_none());
        assert!(worst_cp_index(&[]).is_none());
    }

    fn cp(image_i: u32, image_j: u32) -> aurastitch_core::control_points::ControlPoint {
        aurastitch_core::control_points::ControlPoint {
            id: None,
            image_i,
            image_j,
            point_i: [0.0, 0.0],
            point_j: [1.0, 1.0],
            enabled: Some(true),
            weight: None,
        }
    }

    /// The index-distance filter: adjacent pairs (|i-j| <= limit) survive,
    /// long-range pairs are removed, unset limit keeps everything.
    #[test]
    fn filter_non_adjacent_v1_applies_index_distance() {
        let points = vec![cp(0, 1), cp(0, 3), cp(2, 5)];
        let (kept, removed) = filter_non_adjacent_v1(&points, Some(2), None, &[]);
        assert_eq!(removed, 2);
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].image_i, kept[0].image_j), (0, 1));

        let (kept, removed) = filter_non_adjacent_v1(&points, None, None, &[]);
        assert_eq!((kept.len(), removed), (3, 0));
    }

    /// The graph-distance filter: only pairs connected within the limit
    /// survive; disconnected pairs (u32::MAX) are always removed. Mirrors the
    /// CLI's 0-1-2 chain example: 0-1 is distance 1, 0-2 is distance 2.
    #[test]
    fn filter_non_adjacent_v1_applies_graph_distance() {
        let adjacency = vec![
            std::collections::BTreeSet::from([1usize]),
            std::collections::BTreeSet::from([0usize, 2usize]),
            std::collections::BTreeSet::from([1usize]),
        ];
        assert_eq!(graph_distance(&adjacency, 0, 0), 0);
        assert_eq!(graph_distance(&adjacency, 0, 1), 1);
        assert_eq!(graph_distance(&adjacency, 0, 2), 2);
        assert_eq!(graph_distance(&adjacency, 0, 9), u32::MAX);

        let points = vec![cp(0, 1), cp(0, 2), cp(0, 9)];
        let (kept, removed) = filter_non_adjacent_v1(&points, None, Some(1), &adjacency);
        assert_eq!(removed, 2);
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].image_i, kept[0].image_j), (0, 1));

        // Distance 2 admits the two-hop pair but not the disconnected one.
        let (kept, removed) = filter_non_adjacent_v1(&points, None, Some(2), &adjacency);
        assert_eq!(removed, 1);
        assert_eq!(kept.len(), 2);
    }

    /// With both limits set a point must satisfy both (CLI semantics: either
    /// violation removes it).
    #[test]
    fn filter_non_adjacent_v1_combines_limits() {
        // Adjacency: 0-1-2 chain; the 0-1 pair is index-adjacent, the 1-2
        // pair too — but 0-2 exceeds the index distance while being within
        // graph distance 2.
        let adjacency = vec![
            std::collections::BTreeSet::from([1usize]),
            std::collections::BTreeSet::from([0usize, 2usize]),
            std::collections::BTreeSet::from([1usize]),
        ];
        let points = vec![cp(0, 1), cp(0, 2)];
        let (kept, removed) = filter_non_adjacent_v1(&points, Some(1), Some(1), &adjacency);
        assert_eq!(removed, 1);
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].image_i, kept[0].image_j), (0, 1));
    }
}
