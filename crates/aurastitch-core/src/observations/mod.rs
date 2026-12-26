pub mod schema;

use crate::types::CameraPose;

pub type TrackId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObsSource {
    AutoMatch,
    ManualControlPoint,
}

impl ObsSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ObsSource::AutoMatch => "auto",
            ObsSource::ManualControlPoint => "manual",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Observation2D {
    pub image_idx: u32,
    pub x_px: f64,
    pub y_px: f64,
    pub weight: f64,
    pub enabled: bool,
    pub source: ObsSource,
    pub user_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Track {
    pub id: TrackId,
    pub observations: Vec<Observation2D>,
}

#[derive(Debug, Clone)]
pub struct ObservationsGraph {
    pub image_sizes: Vec<(u32, u32)>,
    pub initial_cameras: Vec<CameraPose>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackRejectReason {
    TooFewUniqueImages,
    DuplicateImageInTrack { image_idx: u32 },
    NonFiniteCoordinate,
    NonFiniteWeight,
    MissingLinkedId { id: String, linked_to: String },
    UnresolvedImageRef { id: String },
}

#[derive(Debug, Clone)]
pub struct BuildTracksResult {
    pub tracks: Vec<Vec<Observation2D>>,
    pub rejected: Vec<(Vec<Observation2D>, TrackRejectReason)>,
}

pub fn validate_track_candidate(observations: &[Observation2D]) -> Result<(), TrackRejectReason> {
    let mut seen = std::collections::BTreeSet::<u32>::new();
    let mut enabled_seen = std::collections::BTreeSet::<u32>::new();
    for o in observations {
        if !(o.x_px.is_finite() && o.y_px.is_finite()) {
            return Err(TrackRejectReason::NonFiniteCoordinate);
        }
        if !(o.weight.is_finite() && o.weight > 0.0) {
            return Err(TrackRejectReason::NonFiniteWeight);
        }
        seen.insert(o.image_idx);
        if o.enabled && !enabled_seen.insert(o.image_idx) {
            return Err(TrackRejectReason::DuplicateImageInTrack {
                image_idx: o.image_idx,
            });
        }
    }
    if enabled_seen.len() < 2 {
        return Err(TrackRejectReason::TooFewUniqueImages);
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct BuildTracksOptions {
    pub manual_weight_default: f64,
    pub image_id_map: Option<std::collections::BTreeMap<String, u32>>,
}

impl Default for BuildTracksOptions {
    fn default() -> Self {
        Self {
            manual_weight_default: 3.0,
            image_id_map: None,
        }
    }
}

pub fn build_manual_tracks_from_control_points(
    cps: &crate::control_points::ControlPoints,
    opts: BuildTracksOptions,
) -> BuildTracksResult {
    match cps {
        crate::control_points::ControlPoints::V1(v1) => {
            let mut tracks = Vec::new();
            let mut rejected = Vec::new();
            for cp in &v1.points {
                let w = cp.weight.unwrap_or(opts.manual_weight_default);
                let enabled = cp.enabled.unwrap_or(true);
                let track = vec![
                    Observation2D {
                        image_idx: cp.image_i,
                        x_px: cp.point_i[0],
                        y_px: cp.point_i[1],
                        weight: w,
                        enabled,
                        source: ObsSource::ManualControlPoint,
                        user_id: cp.id.clone(),
                    },
                    Observation2D {
                        image_idx: cp.image_j,
                        x_px: cp.point_j[0],
                        y_px: cp.point_j[1],
                        weight: w,
                        enabled,
                        source: ObsSource::ManualControlPoint,
                        user_id: cp.id.clone(),
                    },
                ];
                match validate_track_candidate(&track) {
                    Ok(()) => tracks.push(track),
                    Err(r) => rejected.push((track, r)),
                }
            }
            BuildTracksResult { tracks, rejected }
        }
        crate::control_points::ControlPoints::V2(v2) => {
            #[derive(Clone, Copy)]
            struct Dsu {
                parent: usize,
                rank: u8,
            }
            let mut ids: std::collections::BTreeMap<&str, usize> =
                std::collections::BTreeMap::new();
            for (idx, p) in v2.points.iter().enumerate() {
                ids.insert(p.id.as_str(), idx);
            }

            let mut dsu: Vec<Dsu> = (0..v2.points.len())
                .map(|i| Dsu { parent: i, rank: 0 })
                .collect();

            fn find(dsu: &mut [Dsu], x: usize) -> usize {
                let p = dsu[x].parent;
                if p == x {
                    return x;
                }
                let root = find(dsu, p);
                dsu[x].parent = root;
                root
            }
            fn union(dsu: &mut [Dsu], a: usize, b: usize) {
                let mut ra = find(dsu, a);
                let mut rb = find(dsu, b);
                if ra == rb {
                    return;
                }
                if dsu[ra].rank < dsu[rb].rank {
                    std::mem::swap(&mut ra, &mut rb);
                }
                dsu[rb].parent = ra;
                if dsu[ra].rank == dsu[rb].rank {
                    dsu[ra].rank = dsu[ra].rank.saturating_add(1);
                }
            }

            // Union by linkedTo edges (undirected).
            let mut rejected = Vec::new();
            for p in &v2.points {
                let Some(linked) = p.linked_to.as_deref() else {
                    continue;
                };
                let Some(&a) = ids.get(p.id.as_str()) else {
                    continue;
                };
                let Some(&b) = ids.get(linked) else {
                    rejected.push((
                        vec![Observation2D {
                            image_idx: 0,
                            x_px: p.x,
                            y_px: p.y,
                            weight: p.weight.unwrap_or(opts.manual_weight_default),
                            enabled: p.enabled.unwrap_or(true),
                            source: ObsSource::ManualControlPoint,
                            user_id: Some(p.id.clone()),
                        }],
                        TrackRejectReason::MissingLinkedId {
                            id: p.id.clone(),
                            linked_to: linked.to_string(),
                        },
                    ));
                    continue;
                };
                union(&mut dsu, a, b);
            }

            // Collect by root.
            let mut groups: std::collections::BTreeMap<usize, Vec<usize>> =
                std::collections::BTreeMap::new();
            for idx in 0..v2.points.len() {
                let root = find(&mut dsu, idx);
                groups.entry(root).or_default().push(idx);
            }

            let mut tracks = Vec::new();
            for (_root, idxs) in groups {
                let mut obs = Vec::new();
                for idx in idxs {
                    let p = &v2.points[idx];
                    let Some(image_idx) = p.image.resolve_index(opts.image_id_map.as_ref()) else {
                        rejected.push((
                            vec![Observation2D {
                                image_idx: 0,
                                x_px: p.x,
                                y_px: p.y,
                                weight: p.weight.unwrap_or(opts.manual_weight_default),
                                enabled: p.enabled.unwrap_or(true),
                                source: ObsSource::ManualControlPoint,
                                user_id: Some(p.id.clone()),
                            }],
                            TrackRejectReason::UnresolvedImageRef { id: p.id.clone() },
                        ));
                        continue;
                    };

                    obs.push(Observation2D {
                        image_idx,
                        x_px: p.x,
                        y_px: p.y,
                        weight: p.weight.unwrap_or(opts.manual_weight_default),
                        enabled: p.enabled.unwrap_or(true),
                        source: ObsSource::ManualControlPoint,
                        user_id: Some(p.id.clone()),
                    });
                }
                match validate_track_candidate(&obs) {
                    Ok(()) => tracks.push(obs),
                    Err(r) => rejected.push((obs, r)),
                }
            }

            BuildTracksResult { tracks, rejected }
        }
    }
}

fn sort_observations_in_track(observations: &mut [Observation2D]) {
    observations.sort_by(|a, b| {
        (a.image_idx)
            .cmp(&b.image_idx)
            .then_with(|| a.x_px.total_cmp(&b.x_px))
            .then_with(|| a.y_px.total_cmp(&b.y_px))
    });
}

fn round_key(v: f64) -> i64 {
    // Determinism key: 1e-3 px rounding, as suggested by Phase D.
    (v * 1000.0).round() as i64
}

fn track_sort_key(observations: &[Observation2D]) -> (u32, i64, i64, usize) {
    let mut min_image = u32::MAX;
    let mut best: Option<(i64, i64)> = None;
    for o in observations {
        min_image = min_image.min(o.image_idx);
        let cand = (round_key(o.x_px), round_key(o.y_px));
        if best.is_none() || cand < best.unwrap() {
            best = Some(cand);
        }
    }
    let (x, y) = best.unwrap_or((0, 0));
    (min_image, x, y, observations.len())
}

pub fn build_observations_graph(
    image_sizes: Vec<(u32, u32)>,
    initial_cameras: Vec<CameraPose>,
    candidates: BuildTracksResult,
) -> ObservationsGraph {
    let mut tracks = Vec::new();

    // Validate + normalize each candidate track.
    let mut valid: Vec<Vec<Observation2D>> = Vec::new();
    for mut t in candidates.tracks {
        sort_observations_in_track(&mut t);
        if validate_track_candidate(&t).is_ok() {
            valid.push(t);
        }
    }

    // Deterministic ID assignment.
    valid.sort_by_key(|a| track_sort_key(a));
    for (idx, mut obs) in valid.into_iter().enumerate() {
        sort_observations_in_track(&mut obs);
        tracks.push(Track {
            id: idx as TrackId,
            observations: obs,
        });
    }

    ObservationsGraph {
        image_sizes,
        initial_cameras,
        tracks,
    }
}

#[derive(Debug, Clone)]
pub struct TrackResidual {
    pub track_id: TrackId,
    pub mean_px: f64,
    pub max_px: f64,
    pub points: u32,
}

use crate::metrics::{ObservationError, TrackDiagnostics};

impl ObservationsGraph {
    pub fn stats_counts(&self) -> (u32, u32, u32, u32) {
        // (auto_total, manual_total, enabled_total, disabled_total)
        let mut auto_total = 0u32;
        let mut manual_total = 0u32;
        let mut enabled_total = 0u32;
        let mut disabled_total = 0u32;
        for t in &self.tracks {
            for o in &t.observations {
                match o.source {
                    ObsSource::AutoMatch => auto_total += 1,
                    ObsSource::ManualControlPoint => manual_total += 1,
                }
                if o.enabled {
                    enabled_total += 1;
                } else {
                    disabled_total += 1;
                }
            }
        }
        (auto_total, manual_total, enabled_total, disabled_total)
    }

    pub fn residuals_per_track(
        &self,
        cameras: &[CameraPose],
    ) -> Result<Vec<TrackResidual>, crate::Error> {
        let obs = self.to_schema_v1();
        let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
        if cameras.len() < n_images {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "need {} cameras to compute residuals (got {})",
                    n_images,
                    cameras.len()
                ),
            });
        }

        let rotations: Vec<nalgebra::Matrix3<f64>> = cameras
            .iter()
            .take(n_images)
            .map(|c| {
                nalgebra::Matrix3::new(
                    c.rotation[0][0],
                    c.rotation[0][1],
                    c.rotation[0][2],
                    c.rotation[1][0],
                    c.rotation[1][1],
                    c.rotation[1][2],
                    c.rotation[2][0],
                    c.rotation[2][1],
                    c.rotation[2][2],
                )
            })
            .collect();

        let by_track = obs.group_by_track();
        let mut out = Vec::new();
        for (track_id, track_obs) in by_track {
            let mut sum = 0.0f64;
            let mut max = 0.0f64;
            let mut n = 0u32;

            // Compare each observation to the first observation's implied world direction.
            let Some(first) = track_obs.first() else {
                continue;
            };
            if !first.enabled {
                continue;
            }
            let b0 = crate::ba::camera_bearing_for_schema_v1(
                &obs,
                first.image_idx as usize,
                [first.x_px, first.y_px],
            )?;
            let wdir = rotations[first.image_idx as usize] * b0;

            for o in &track_obs {
                if !o.enabled {
                    continue;
                }
                let err = crate::ba::reprojection_error_px_for_schema_v1(
                    &obs,
                    &rotations,
                    first.image_idx as usize,
                    wdir,
                    o,
                )?;
                if err.is_finite() {
                    sum += err;
                    max = max.max(err);
                    n += 1;
                }
            }
            let mean = if n > 0 { sum / (n as f64) } else { 0.0 };
            out.push(TrackResidual {
                track_id,
                mean_px: mean,
                max_px: max,
                points: n,
            });
        }

        out.sort_by(|a, b| b.mean_px.total_cmp(&a.mean_px));
        Ok(out)
    }

    pub fn diagnostics_per_track(
        &self,
        cameras: &[CameraPose],
    ) -> Result<Vec<TrackDiagnostics>, crate::Error> {
        let obs = self.to_schema_v1();
        let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
        if cameras.len() < n_images {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "need {} cameras to compute residuals (got {})",
                    n_images,
                    cameras.len()
                ),
            });
        }

        let rotations: Vec<nalgebra::Matrix3<f64>> = cameras
            .iter()
            .take(n_images)
            .map(|c| {
                nalgebra::Matrix3::new(
                    c.rotation[0][0],
                    c.rotation[0][1],
                    c.rotation[0][2],
                    c.rotation[1][0],
                    c.rotation[1][1],
                    c.rotation[1][2],
                    c.rotation[2][0],
                    c.rotation[2][1],
                    c.rotation[2][2],
                )
            })
            .collect();

        let by_track = obs.group_by_track();
        let mut out = Vec::new();
        for (track_id, track_obs) in by_track {
            let Some(first) = track_obs.iter().find(|o| o.enabled) else {
                continue;
            };
            let ref_image_idx = first.image_idx as usize;
            let b0 = crate::ba::camera_bearing_for_schema_v1(
                &obs,
                ref_image_idx,
                [first.x_px, first.y_px],
            )?;
            let wdir = rotations[ref_image_idx] * b0;

            let mut sum = 0.0f64;
            let mut max = 0.0f64;
            let mut n = 0u32;
            let mut errs = Vec::new();

            for o in &track_obs {
                if !o.enabled {
                    continue;
                }

                let image_idx = o.image_idx as usize;
                let observed = [o.x_px, o.y_px];
                let (reproj, err) = if image_idx == ref_image_idx {
                    (observed, 0.0f64)
                } else {
                    let Some(p) =
                        crate::ba::reprojected_px_for_schema_v1(&obs, &rotations, wdir, image_idx)?
                    else {
                        continue;
                    };
                    let dx = p[0] - o.x_px;
                    let dy = p[1] - o.y_px;
                    (p, (dx * dx + dy * dy).sqrt())
                };

                if err.is_finite() {
                    sum += err;
                    max = max.max(err);
                    n += 1;
                }
                errs.push(ObservationError {
                    image_id: o.image_idx,
                    observed_px: observed,
                    reprojected_px: reproj,
                    error_px: err,
                });
            }

            let mean = if n > 0 { sum / (n as f64) } else { 0.0 };
            out.push(TrackDiagnostics {
                track_id,
                mean_error_px: mean,
                max_error_px: max,
                points: n,
                observation_errors: errs,
            });
        }

        out.sort_by(|a, b| b.mean_error_px.total_cmp(&a.mean_error_px));
        Ok(out)
    }

    pub fn generate_optimizer_report(
        &self,
        cameras: &[CameraPose],
    ) -> Result<crate::metrics::OptimizerReport, crate::Error> {
        let n_images = self.image_sizes.len();
        let diagnostics = self.diagnostics_per_track(cameras)?;

        // Summary
        let num_tracks = self.tracks.len();
        let mut adj = vec![std::collections::BTreeSet::new(); n_images];
        for t in &self.tracks {
            let images: Vec<u32> = t.observations.iter().map(|o| o.image_idx).collect();
            for a in 0..images.len() {
                for b in (a + 1)..images.len() {
                    let i = images[a] as usize;
                    let j = images[b] as usize;
                    if i < n_images && j < n_images {
                        adj[i].insert(j);
                        adj[j].insert(i);
                    }
                }
            }
        }

        let mut actual_edges: usize = adj.iter().map(|edges| edges.len()).sum();
        actual_edges /= 2;
        let possible_edges = (n_images * (n_images.saturating_sub(1))) / 2;
        let connectivity = if possible_edges > 0 {
            actual_edges as f64 / possible_edges as f64
        } else {
            1.0
        };

        let mut components = 0;
        let mut visited = vec![false; n_images];
        for i in 0..n_images {
            if !visited[i] {
                components += 1;
                let mut q = std::collections::VecDeque::new();
                q.push_back(i);
                visited[i] = true;
                while let Some(u) = q.pop_front() {
                    for &v in &adj[u] {
                        if !visited[v] {
                            visited[v] = true;
                            q.push_back(v);
                        }
                    }
                }
            }
        }

        let summary = crate::metrics::MatchGraphSummary {
            num_images: n_images,
            num_tracks,
            connectivity,
            components,
        };

        // Histogram
        let mut histogram = vec![0u32; 20]; // 0.5px buckets up to 10px
        for d in &diagnostics {
            let bucket = (d.mean_error_px / 0.5).floor() as usize;
            if bucket < histogram.len() {
                histogram[bucket] += 1;
            } else {
                *histogram.last_mut().unwrap() += 1;
            }
        }

        // Worst tracks (already sorted by diagnostics_per_track)
        let worst_tracks = diagnostics.iter().take(10).cloned().collect();

        // Likely causes
        let mut likely_causes = Vec::new();
        if components > 1 {
            likely_causes.push(
                "Project is disconnected; some images have no shared control points.".to_string(),
            );
        }
        if !diagnostics.is_empty() && diagnostics[0].mean_error_px > 5.0 {
            likely_causes
                .push("High residuals detected; check for parallax or moving objects.".to_string());
        }
        if connectivity < 0.1 && n_images > 4 {
            likely_causes.push(
                "Weak connectivity; add more control points between non-adjacent images."
                    .to_string(),
            );
        }

        Ok(crate::metrics::OptimizerReport {
            summary,
            residual_histogram: histogram,
            worst_tracks,
            likely_causes,
        })
    }

    pub fn to_schema_v1(&self) -> schema::ObservationsV1 {
        schema::ObservationsV1::from_graph(self)
    }

    /// Cleanup control points between images that are too far apart.
    ///
    /// If `max_index_distance` is set, removes observations that connect images i, j where |i - j| > max_index_distance.
    /// If `match_graph` is provided and `max_graph_distance` is set, removes observations that connect images i, j
    /// where the shortest path in the match graph is > max_graph_distance.
    pub fn cleanup_non_adjacent(
        &self,
        max_index_distance: Option<u32>,
        max_graph_distance: Option<u32>,
    ) -> ObservationsGraph {
        let mut new_tracks = Vec::new();

        // Build adjacency for match graph if needed.
        let mut adj = Vec::new();
        if max_graph_distance.is_some() {
            let n = self.image_sizes.len();
            adj = vec![std::collections::BTreeSet::new(); n];
            for t in &self.tracks {
                let images: Vec<u32> = t.observations.iter().map(|o| o.image_idx).collect();
                for a in 0..images.len() {
                    for b in (a + 1)..images.len() {
                        let i = images[a] as usize;
                        let j = images[b] as usize;
                        if i < n && j < n {
                            adj[i].insert(j);
                            adj[j].insert(i);
                        }
                    }
                }
            }
        }

        let get_graph_dist = |i: u32, j: u32| -> u32 {
            if i == j {
                return 0;
            }
            let mut q = std::collections::VecDeque::new();
            q.push_back((i, 0));
            let mut visited = std::collections::BTreeSet::new();
            visited.insert(i);
            while let Some((u, d)) = q.pop_front() {
                if u == j {
                    return d;
                }
                for &v in &adj[u as usize] {
                    if !visited.contains(&(v as u32)) {
                        visited.insert(v as u32);
                        q.push_back((v as u32, d + 1));
                    }
                }
            }
            u32::MAX
        };

        for t in &self.tracks {
            let mut filtered_obs = t.observations.clone();
            let mut to_remove = std::collections::BTreeSet::new();

            // A track is a set of observations of the SAME point in multiple images.
            // If any pair of images in the track exceeds the distance, we might want to split or trim it.
            // "cleanup" usually means removing the WHOLE track if it connects
            // far-away images, or just disabling the far-away observations.
            // M2-ALN-07 says "removes CPs that connect images that are 'too far
            // apart'". In a track with images [0, 1, 10], and max_dist=2,
            // images 0 and 10 are too far. We should probably remove the
            // observation in image 10.

            // Find an image that is "well-connected" to the others and remove outliers.
            // Or more simply: if we have a track, ensure all images are within distance of the "first" image of the track?
            // Let's go with: if any pair in the track exceeds the distance, we remove observations until it doesn't.

            let mut current_images: Vec<u32> = filtered_obs.iter().map(|o| o.image_idx).collect();

            let mut changed = true;
            while changed && current_images.len() >= 2 {
                changed = false;
                let mut worst_pair = None;
                let mut max_d = 0;

                for a in 0..current_images.len() {
                    for b in (a + 1)..current_images.len() {
                        let i = current_images[a];
                        let j = current_images[b];

                        let dist = if let Some(_max_idx_d) = max_index_distance {
                            i.abs_diff(j)
                        } else {
                            0
                        };

                        let g_dist = if max_graph_distance.is_some() {
                            get_graph_dist(i, j)
                        } else {
                            0
                        };

                        let is_bad = (max_index_distance.is_some()
                            && dist > max_index_distance.unwrap())
                            || (max_graph_distance.is_some()
                                && g_dist > max_graph_distance.unwrap());

                        if is_bad {
                            let d = dist.max(g_dist);
                            if d > max_d {
                                max_d = d;
                                worst_pair = Some((a, b));
                            }
                        }
                    }
                }

                if let Some((a, b)) = worst_pair {
                    // Remove one of them. Heuristic: remove the one that has higher average distance to others.
                    let score = |idx: usize| {
                        let mut s = 0;
                        for k in 0..current_images.len() {
                            if k == idx {
                                continue;
                            }
                            s += current_images[idx].abs_diff(current_images[k]);
                        }
                        s
                    };
                    let to_del = if score(a) > score(b) { a } else { b };
                    to_remove.insert(current_images[to_del]);
                    current_images.remove(to_del);
                    changed = true;
                }
            }

            filtered_obs.retain(|o| !to_remove.contains(&o.image_idx));

            if filtered_obs.len() >= 2 {
                new_tracks.push(Track {
                    id: t.id,
                    observations: filtered_obs,
                });
            }
        }

        ObservationsGraph {
            image_sizes: self.image_sizes.clone(),
            initial_cameras: self.initial_cameras.clone(),
            tracks: new_tracks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam() -> CameraPose {
        CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 200.0,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    #[test]
    fn deterministic_id_assignment_is_stable_across_input_order() {
        let track_a = vec![
            Observation2D {
                image_idx: 0,
                x_px: 10.0,
                y_px: 10.0,
                weight: 1.0,
                enabled: true,
                source: ObsSource::ManualControlPoint,
                user_id: None,
            },
            Observation2D {
                image_idx: 1,
                x_px: 11.0,
                y_px: 10.0,
                weight: 1.0,
                enabled: true,
                source: ObsSource::ManualControlPoint,
                user_id: None,
            },
        ];
        let track_b = vec![
            Observation2D {
                image_idx: 0,
                x_px: 2.0,
                y_px: 3.0,
                weight: 1.0,
                enabled: true,
                source: ObsSource::AutoMatch,
                user_id: None,
            },
            Observation2D {
                image_idx: 2,
                x_px: 2.0,
                y_px: 3.0,
                weight: 1.0,
                enabled: true,
                source: ObsSource::AutoMatch,
                user_id: None,
            },
        ];

        let g1 = build_observations_graph(
            vec![(100, 100), (100, 100), (100, 100)],
            vec![cam(), cam(), cam()],
            BuildTracksResult {
                tracks: vec![track_a.clone(), track_b.clone()],
                rejected: vec![],
            },
        );
        let g2 = build_observations_graph(
            vec![(100, 100), (100, 100), (100, 100)],
            vec![cam(), cam(), cam()],
            BuildTracksResult {
                tracks: vec![track_b, track_a],
                rejected: vec![],
            },
        );

        let j1 = serde_json::to_vec(&g1.to_schema_v1()).unwrap();
        let j2 = serde_json::to_vec(&g2.to_schema_v1()).unwrap();
        assert_eq!(j1, j2);
    }

    #[test]
    fn diagnostics_include_per_observation_reprojection_errors() {
        let g = build_observations_graph(
            vec![(100, 100), (100, 100)],
            vec![cam(), cam()],
            BuildTracksResult {
                tracks: vec![vec![
                    Observation2D {
                        image_idx: 0,
                        x_px: 50.0,
                        y_px: 50.0,
                        weight: 1.0,
                        enabled: true,
                        source: ObsSource::ManualControlPoint,
                        user_id: None,
                    },
                    Observation2D {
                        image_idx: 1,
                        x_px: 50.0,
                        y_px: 50.0,
                        weight: 1.0,
                        enabled: true,
                        source: ObsSource::ManualControlPoint,
                        user_id: None,
                    },
                ]],
                rejected: vec![],
            },
        );

        let d = g.diagnostics_per_track(&[cam(), cam()]).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].observation_errors.len(), 2);

        let e1 = d[0]
            .observation_errors
            .iter()
            .find(|e| e.image_id == 1)
            .unwrap();
        assert!(e1.error_px.abs() < 1e-9, "err={}", e1.error_px);
        assert!((e1.reprojected_px[0] - 50.0).abs() < 1e-9);
        assert!((e1.reprojected_px[1] - 50.0).abs() < 1e-9);
    }

    #[test]
    fn cleanup_non_adjacent_removes_far_away_observations() {
        let track_long = vec![
            Observation2D {
                image_idx: 0,
                x_px: 50.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: ObsSource::ManualControlPoint,
                user_id: None,
            },
            Observation2D {
                image_idx: 1,
                x_px: 50.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: ObsSource::ManualControlPoint,
                user_id: None,
            },
            Observation2D {
                image_idx: 10,
                x_px: 50.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: ObsSource::ManualControlPoint,
                user_id: None,
            },
        ];

        let g = build_observations_graph(
            vec![(100, 100); 11],
            vec![cam(); 11],
            BuildTracksResult {
                tracks: vec![track_long],
                rejected: vec![],
            },
        );

        // max_index_distance = 5. Image 10 is too far from 0 and 1.
        let g_clean = g.cleanup_non_adjacent(Some(5), None);
        assert_eq!(g_clean.tracks.len(), 1);
        assert_eq!(g_clean.tracks[0].observations.len(), 2);
        assert!(g_clean.tracks[0]
            .observations
            .iter()
            .all(|o| o.image_idx < 10));
    }

    #[test]
    fn generate_alignment_report_produces_valid_summary_and_histogram() {
        let g = build_observations_graph(
            vec![(100, 100), (100, 100)],
            vec![cam(), cam()],
            BuildTracksResult {
                tracks: vec![vec![
                    Observation2D {
                        image_idx: 0,
                        x_px: 50.0,
                        y_px: 50.0,
                        weight: 1.0,
                        enabled: true,
                        source: ObsSource::ManualControlPoint,
                        user_id: None,
                    },
                    Observation2D {
                        image_idx: 1,
                        x_px: 50.0,
                        y_px: 50.0,
                        weight: 1.0,
                        enabled: true,
                        source: ObsSource::ManualControlPoint,
                        user_id: None,
                    },
                ]],
                rejected: vec![],
            },
        );

        let report = g.generate_optimizer_report(&[cam(), cam()]).unwrap();
        assert_eq!(report.summary.num_images, 2);
        assert_eq!(report.summary.num_tracks, 1);
        assert_eq!(report.summary.connectivity, 1.0);
        assert_eq!(report.summary.components, 1);
        assert_eq!(report.residual_histogram[0], 1); // 0px error is in first bucket
    }
}
