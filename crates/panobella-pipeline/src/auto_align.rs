//! Matching for the desktop's align job, which keeps the points it finds.
//!
//! Stored points switch the automatic alignment of a render off
//! (`compute_observations_graph_inner`), so the job matches by itself here
//! and the solve then runs on the points of the project (ADR-0064). Points a
//! person removed stay away: only pairs with a photo that was not matched
//! before are looked at.

use super::*;
use panobella_core::alignment::matching::ControlPointMatch;
use panobella_core::alignment::{
    AlignmentPipeline, AlignmentPipelineConfig, LooseImage, LooseReason, StoredPoints, Watch,
};
use panobella_core::control_points::{ControlPoint, ControlPoints, ControlPointsV1};
use panobella_project::{PanobellaProjectV1, UnplacedReasonV1};
use std::collections::BTreeSet;

/// Decoded photos handed from the matching to the solve, so that one align
/// job reads each file once.
pub struct LoadedInputs(LoadedImagesAndMasks);

/// Whether a point was placed by the automatic matching: `auto_<n>`.
pub fn is_auto_point(point: &ControlPoint) -> bool {
    auto_number(point).is_some()
}

fn auto_number(point: &ControlPoint) -> Option<u32> {
    let digits = point.id.as_deref()?.strip_prefix("auto_")?;
    digits.parse().ok()
}

fn v1_points(project: &PanobellaProjectV1) -> &[ControlPoint] {
    match &project.control_points {
        Some(ControlPoints::V1(cps)) => &cps.points,
        _ => &[],
    }
}

/// Whether the align job matches this project itself and keeps the points.
/// The others take their geometry from elsewhere, or are matched on images
/// that are not the project's (merged brackets).
pub fn keeps_matched_points(project: &PanobellaProjectV1) -> bool {
    project.stitch_mode == panobella_core::types::StitchMode::Panorama
        && project.rig.is_none()
        && project.stereo.as_ref().is_none_or(|s| !s.enabled)
        && project.sequence.as_ref().is_none_or(|s| !s.enabled)
        && project.photometric.hdr_workflow == panobella_core::hdr::HdrWorkflow::None
        && project.images.iter().all(|i| !i.viewpoint_correction)
        && !matches!(project.control_points, Some(ControlPoints::V2(_)))
        && project
            .camera_solution
            .as_ref()
            .is_none_or(|s| s.solver != "align:oneshot_rig_prior")
}

/// Drop the points of the automatic matching, as "start again" does. Points
/// somebody set or imported stay.
pub fn forget_auto_points(project: &mut PanobellaProjectV1) {
    if let Some(ControlPoints::V1(cps)) = project.control_points.as_mut() {
        cps.points.retain(|p| !is_auto_point(p));
        if cps.points.is_empty() {
            project.control_points = None;
        }
    }
}

/// The photos that were matched before: those with automatic points, and
/// those with a position in a project that has points. The latter covers a
/// photo whose points were all removed.
fn matched_before(project: &PanobellaProjectV1) -> BTreeSet<u32> {
    let points = v1_points(project);
    let mut known: BTreeSet<u32> = points
        .iter()
        .filter(|p| is_auto_point(p))
        .flat_map(|p| [p.image_i, p.image_j])
        .collect();
    let any_auto = !known.is_empty();
    if let Some(solution) = &project.camera_solution {
        let has_point = |id: u32| points.iter().any(|p| p.image_i == id || p.image_j == id);
        known.extend(
            solution
                .poses
                .keys()
                .copied()
                .filter(|&id| any_auto || has_point(id)),
        );
    }
    known
}

/// A photo the alignment left out, by its id in the project.
#[derive(Debug, Clone, Serialize)]
pub struct UnplacedPhoto {
    pub image_id: u32,
    pub reason: UnplacedReasonV1,
    /// The photo it shares the most points with.
    pub best_pair: Option<u32>,
    /// How many points that are.
    pub points: u32,
}

/// What [`Pipeline::match_new_photos`] found besides the points.
#[derive(Default)]
pub struct MatchedPhotos {
    /// The decoded photos for the solve; `None` when nothing was matched.
    pub loaded: Option<LoadedInputs>,
    /// The photos it left out because they do not connect.
    pub unplaced: Vec<UnplacedPhoto>,
}

/// What [`Pipeline::search_closer`] found.
pub struct CloserSearchResult {
    /// The decoded photos for the solve, when the photo connects.
    pub loaded: Option<LoadedInputs>,
    pub connected: bool,
    /// The photo it shares the most points with, and how many.
    pub best_pair: Option<u32>,
    pub points: u32,
}

/// Give the photos an earlier alignment left out another chance.
pub fn include_unplaced(project: &mut PanobellaProjectV1) {
    for image in &mut project.images {
        if image.unplaced.take().is_some() {
            image.enabled = true;
        }
    }
}

const NOTHING_CONNECTS: &str = "These photos could not be aligned: no two of them share enough \
     details. Use photos that overlap by about a third.";
const NO_COMMON_VIEWPOINT: &str = "These photos share details, but they do not fit together. \
     Take all photos from the same spot, or set points by hand.";

fn does_not_align(message: &str) -> anyhow::Error {
    use panobella_diagnostics::{DiagnosticError, DiagnosticInfo, ErrorCode};
    let info = DiagnosticInfo::new(ErrorCode::AlignDisconnectedGraph, message.to_string());
    anyhow::Error::new(DiagnosticError::new(info))
}

impl Pipeline {
    /// Match the included photos that were not matched before and add the
    /// points to `project`. When not all photos connect, the largest group
    /// stays and the others are left out with the reason.
    pub fn match_new_photos(
        &mut self,
        project_path: &Path,
        project: &mut PanobellaProjectV1,
        watch: &Watch,
    ) -> anyhow::Result<MatchedPhotos> {
        let known = matched_before(project);
        let (included, old_to_new) = included_only(project);
        let count = included.images.len() as u32;
        if count < 2 {
            return Ok(MatchedPhotos::default());
        }
        let stored = StoredPoints {
            points: points_in_use(&included),
            known: old_to_new
                .iter()
                .filter(|(old, _)| known.contains(old))
                .map(|(_, &new)| new)
                .collect(),
        };
        // Geometry that stands without a connected set of points.
        let placed_otherwise = stored.connect(count)
            || metadata_priors_cover_all_enabled_images(&included)
            || (panobella_project::camera_solution_is_current(&included)
                && stored.known.len() == included.images.len());
        if stored.known.len() == included.images.len() {
            if placed_otherwise {
                return Ok(MatchedPhotos::default());
            }
            let loose = stored
                .loose(count)
                .ok_or_else(|| does_not_align(NOTHING_CONNECTS))?;
            return Ok(MatchedPhotos {
                loaded: None,
                unplaced: leave_out(project, &old_to_new, &loose),
            });
        }

        let mut loaded = self.load_included(project_path, &included, watch)?;
        loaded.record_hashes(project, &old_to_new);
        let pipeline = matching_pipeline(watch);
        let result = pipeline
            .align_images_with_stored_points(&loaded.0 .0, &stored)
            .map_err(|e| wrap_stage_error("observations", e.into()))?;

        let (points, loose) = if result.success {
            (result.control_points, Vec::new())
        } else if placed_otherwise {
            (Vec::new(), Vec::new())
        } else if let Some(group) = pipeline.largest_group(&result, &stored) {
            (group.control_points, group.loose)
        } else if result.graph.stats.is_connected
            || result.match_results.iter().any(|r| r.is_valid())
        {
            return Err(does_not_align(NO_COMMON_VIEWPOINT));
        } else {
            return Err(does_not_align(NOTHING_CONNECTS));
        };
        add_auto_points(project, &old_to_new, &points);
        let unplaced = leave_out(project, &old_to_new, &loose);
        if !unplaced.is_empty() {
            loaded.keep_only(|i| loose.iter().all(|l| l.image_idx != i));
        }
        Ok(MatchedPhotos {
            loaded: Some(loaded),
            unplaced,
        })
    }

    /// Look closer for one photo that did not connect. When it connects,
    /// `project` includes it with its points; otherwise it stays as it was.
    pub fn search_closer(
        &mut self,
        project_path: &Path,
        project: &mut PanobellaProjectV1,
        image_id: u32,
        watch: &Watch,
    ) -> anyhow::Result<CloserSearchResult> {
        let mut edited = project.clone();
        set_included(&mut edited, image_id, false);
        // The others need their points first.
        self.match_new_photos(project_path, &mut edited, watch)?;
        set_included(&mut edited, image_id, true);

        let (included, old_to_new) = included_only(&edited);
        let Some(&image) = old_to_new.get(&image_id) else {
            anyhow::bail!("image_id out of range: {image_id}");
        };
        if included.images.len() < 2 {
            return Err(anyhow::Error::new(panobella_core::Error::NotEnoughInputs));
        }
        let stored = StoredPoints {
            points: points_in_use(&included),
            known: Default::default(),
        };
        let loaded = self.load_included(project_path, &included, watch)?;
        loaded.record_hashes(&mut edited, &old_to_new);
        let found = matching_pipeline(watch)
            .closer_search(&loaded.0 .0, image, &stored)
            .map_err(|e| wrap_stage_error("observations", e.into()))?;
        let connected = found.connected();
        if connected {
            add_auto_points(&mut edited, &old_to_new, &found.control_points);
            *project = edited;
        }
        Ok(CloserSearchResult {
            loaded: connected.then_some(loaded),
            connected,
            best_pair: found.best_pair.and_then(|now| id_before(&old_to_new, now)),
            points: found.points,
        })
    }

    fn load_included(
        &self,
        project_path: &Path,
        included: &PanobellaProjectV1,
        watch: &Watch,
    ) -> anyhow::Result<LoadedInputs> {
        let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
        let loaded = self
            .load_images_until_cancelled(
                project_dir,
                included,
                &|| watch.is_cancelled(),
                &mut |done, total| {
                    if let Some(progress) = &watch.progress {
                        progress("load", done, total);
                    }
                },
            )
            .map_err(|e| wrap_stage_error("load_images", e))?;
        Ok(LoadedInputs(loaded))
    }
}

/// The matching of a render without points (`try_auto_align_for_observations`).
fn matching_pipeline(watch: &Watch) -> AlignmentPipeline {
    let mut config = AlignmentPipelineConfig {
        generate_debug_artifacts: false,
        ..Default::default()
    };
    config.feature_config.detector = panobella_core::alignment::FeatureDetector::OrbRust;
    AlignmentPipeline::new(config).watched(watch.clone())
}

/// The points a solve uses, for matching.
fn points_in_use(project: &PanobellaProjectV1) -> Vec<ControlPointMatch> {
    let count = project.images.len() as u32;
    v1_points(project)
        .iter()
        .filter(|p| p.enabled != Some(false) && p.image_i.max(p.image_j) < count)
        .map(stored_match)
        .collect()
}

fn set_included(project: &mut PanobellaProjectV1, image_id: u32, included: bool) {
    for image in project.images.iter_mut().filter(|i| i.id == image_id) {
        image.enabled = included;
        image.unplaced = None;
    }
}

fn id_before(old_to_new: &BTreeMap<u32, u32>, now: u32) -> Option<u32> {
    old_to_new
        .iter()
        .find(|(_, &n)| n == now)
        .map(|(&id, _)| id)
}

/// Mark the loose photos in the project and name them by their ids.
fn leave_out(
    project: &mut PanobellaProjectV1,
    old_to_new: &BTreeMap<u32, u32>,
    loose: &[LooseImage],
) -> Vec<UnplacedPhoto> {
    let id_of = |now: u32| id_before(old_to_new, now);
    loose
        .iter()
        .filter_map(|l| {
            let image_id = id_of(l.image_idx)?;
            let reason = match l.reason {
                LooseReason::NoOverlap => UnplacedReasonV1::NoOverlap,
                LooseReason::FewPoints => UnplacedReasonV1::FewPoints,
                LooseReason::Blurred => UnplacedReasonV1::Blurred,
            };
            let image = project.images.iter_mut().find(|i| i.id == image_id)?;
            image.enabled = false;
            image.unplaced = Some(reason);
            Some(UnplacedPhoto {
                image_id,
                reason,
                best_pair: l.best_pair.and_then(id_of),
                points: l.points,
            })
        })
        .collect()
}

impl LoadedInputs {
    /// Give the photos of `project` the digests taken while loading.
    fn record_hashes(&self, project: &mut PanobellaProjectV1, old_to_new: &BTreeMap<u32, u32>) {
        for image in &mut project.images {
            if let Some(&now) = old_to_new.get(&image.id) {
                image.image = self.0 .3.images[now as usize].image.clone();
            }
        }
    }

    /// Drop the photos that were left out, and number the others anew.
    fn keep_only(&mut self, keep: impl Fn(u32) -> bool) {
        let (images, masks, groups, project, clipping) = &mut self.0;
        for (i, image) in (0..).zip(&mut project.images) {
            image.enabled = keep(i);
        }
        let (kept, old_to_new) = panobella_project::project_enabled_only(project);
        *project = kept;
        let mut i = 0..;
        images.retain(|_| i.next().is_some_and(&keep));
        let mut i = 0..;
        clipping.retain(|_| i.next().is_some_and(&keep));
        *masks = std::mem::take(masks)
            .into_iter()
            .filter_map(|(id, mask)| Some((*old_to_new.get(&id)?, mask)))
            .collect();
        *groups = (0..images.len()).map(|i| vec![i]).collect();
    }

    /// The decoded photos for a render of `project`, when they are its photos.
    pub(crate) fn for_project(
        self,
        pipeline: &Pipeline,
        project_dir: &Path,
        project: &PanobellaProjectV1,
    ) -> anyhow::Result<LoadedImagesAndMasks> {
        let (images, masks, groups, loaded, clipping) = self.0;
        let paths = |p: &PanobellaProjectV1| -> Vec<PathBuf> {
            p.images.iter().map(|i| i.image.path.clone()).collect()
        };
        if paths(&loaded) != paths(project) {
            return pipeline.load_and_merge_images(project_dir, project);
        }
        let project = Pipeline::refresh_stale_image_hashes(project_dir, project);
        Pipeline::verify_loaded_images_match_recorded_identity(project_dir, &loaded)?;
        Ok((images, masks, groups, project, clipping))
    }
}

/// [`panobella_project::project_enabled_only`] with a full id map, also when
/// every photo is included.
fn included_only(project: &PanobellaProjectV1) -> (PanobellaProjectV1, BTreeMap<u32, u32>) {
    let (included, mut old_to_new) = panobella_project::project_enabled_only(project);
    if project.images.iter().all(|i| i.enabled) {
        old_to_new = project.images.iter().map(|i| (i.id, i.id)).collect();
    }
    (included, old_to_new)
}

fn stored_match(p: &ControlPoint) -> ControlPointMatch {
    ControlPointMatch {
        image_i: p.image_i,
        image_j: p.image_j,
        x_i: p.point_i[0] as f32,
        y_i: p.point_i[1] as f32,
        x_j: p.point_j[0] as f32,
        y_j: p.point_j[1] as f32,
        residual_px: 0.0,
    }
}

/// Append automatic points of the included photos (`old_to_new`), numbered
/// after the ones that are there. One that is there already, also when it is
/// switched off, is not added twice.
fn add_auto_points(
    project: &mut PanobellaProjectV1,
    old_to_new: &BTreeMap<u32, u32>,
    found: &[ControlPointMatch],
) {
    let new_to_old: BTreeMap<u32, u32> = old_to_new.iter().map(|(&o, &n)| (n, o)).collect();
    let place = |p: &ControlPoint| {
        let (a, b) = (
            (p.image_i, p.point_i.map(|v| (v as f32).to_bits())),
            (p.image_j, p.point_j.map(|v| (v as f32).to_bits())),
        );
        (a.min(b), a.max(b))
    };
    let points = v1_points(project);
    let mut there: BTreeSet<_> = points.iter().map(place).collect();
    let mut next = points
        .iter()
        .filter_map(auto_number)
        .max()
        .map_or(0, |n| n.saturating_add(1));
    let mut added = Vec::new();
    for m in found {
        let point = ControlPoint {
            id: Some(format!("auto_{next}")),
            image_i: new_to_old[&m.image_i],
            image_j: new_to_old[&m.image_j],
            point_i: [m.x_i as f64, m.y_i as f64],
            point_j: [m.x_j as f64, m.y_j as f64],
            enabled: Some(true),
            weight: Some(1.0),
        };
        if there.insert(place(&point)) {
            next += 1;
            added.push(point);
        }
    }
    if added.is_empty() {
        return;
    }
    match project.control_points.as_mut() {
        Some(ControlPoints::V1(cps)) => cps.points.extend(added),
        _ => {
            project.control_points = Some(ControlPoints::V1(ControlPointsV1 {
                version: 1,
                points: added,
            }))
        }
    }
}
