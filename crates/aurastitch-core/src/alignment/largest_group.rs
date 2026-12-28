//! Placing what connects when not every image does.
//!
//! A set with a photo that fits nowhere used to fail as a whole. For the
//! desktop the largest connected group is aligned like a set of its own, and
//! the others are reported with the reason they are loose.

use super::matching::ControlPointMatch;
use super::pairs::ImagePair;
use super::pipeline::{AlignmentPipeline, AlignmentResult, ALIGNMENT_SUCCESS_MAX_ERROR_PX};
use super::stored_points::StoredPoints;
use std::collections::BTreeMap;

/// Matches between unrelated photos that agree with some homography by chance.
const CHANCE_INLIERS: u32 = 7;

/// Why an image could not be connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LooseReason {
    /// Nothing in it was found in another image.
    NoOverlap,
    /// It shares some points with another image, but too few to trust.
    FewPoints,
    /// It is too blurred to find points in.
    Blurred,
}

/// An image that is not connected to the placed group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LooseImage {
    pub image_idx: u32,
    pub reason: LooseReason,
    /// The image it shares the most points with, a placed one if there is any.
    pub best_pair: Option<u32>,
    /// How many points it shares with that image.
    pub points: u32,
}

/// The group that was placed and everything outside it.
#[derive(Debug, Clone)]
pub struct LargestGroup {
    /// The new points of the group, by the indices of the whole set.
    pub control_points: Vec<ControlPointMatch>,
    pub loose: Vec<LooseImage>,
}

/// The groups worth placing, best first: the largest, and among equals the one
/// with the first image.
pub(super) fn groups_to_place(mut groups: Vec<Vec<u32>>) -> Vec<Vec<u32>> {
    groups.retain(|g| g.len() >= 2);
    groups.sort_by_key(|g| (std::cmp::Reverse(g.len()), g[0]));
    groups
}

impl AlignmentPipeline {
    /// The largest connected group of a result that did not connect every
    /// image and that passes the normal error gate by itself.
    pub fn largest_group(
        &self,
        result: &AlignmentResult,
        stored: &StoredPoints,
    ) -> Option<LargestGroup> {
        if result.success || result.graph.stats.is_connected {
            return None;
        }
        groups_to_place(result.graph.components())
            .into_iter()
            .find_map(|group| {
                let control_points = self.place_group(result, stored, &group)?;
                let loose = (0..result.graph.num_images)
                    .filter(|i| !group.contains(i))
                    .map(|i| Self::why_loose(result, stored, &group, i))
                    .collect();
                Some(LargestGroup {
                    control_points: stored.only_new(control_points),
                    loose,
                })
            })
    }

    /// Solve one group as a set of its own. Its points with the indices of the
    /// whole set, or `None` when the group does not pass the error gate.
    fn place_group(
        &self,
        result: &AlignmentResult,
        stored: &StoredPoints,
        group: &[u32],
    ) -> Option<Vec<ControlPointMatch>> {
        let position: BTreeMap<u32, u32> = group.iter().copied().zip(0..).collect();
        let inside = |pair: ImagePair| {
            Some(ImagePair::new(
                *position.get(&pair.i)?,
                *position.get(&pair.j)?,
            ))
        };
        let detections: Vec<_> = group
            .iter()
            .zip(0..)
            .map(|(&i, now)| {
                let mut detection = result.detections[i as usize].clone();
                detection.image_idx = now;
                detection
            })
            .collect();
        let match_results = result
            .match_results
            .iter()
            .filter_map(|r| {
                let mut r = r.clone();
                r.pair = inside(r.pair)?;
                Some(r)
            })
            .collect();
        let stored = StoredPoints {
            points: stored
                .points
                .iter()
                .filter_map(|p| {
                    Some(ControlPointMatch {
                        image_i: *position.get(&p.image_i)?,
                        image_j: *position.get(&p.image_j)?,
                        ..*p
                    })
                })
                .collect(),
            known: stored
                .known
                .iter()
                .filter_map(|i| position.get(i).copied())
                .collect(),
        };
        let mut graph = result.graph.clone();
        graph.num_images = group.len() as u32;
        let pairs = result.graph.pairs.iter().copied().filter_map(inside);
        let graph = graph.verified_subgraph(pairs.collect());
        let placed = self
            .place_connected(&detections, match_results, graph, None, &stored)
            .ok()?;
        let error = placed.placement.mean_reprojection_error;
        tracing::info!(
            images = group.len(),
            of = result.graph.num_images,
            error_px = error,
            "largest connected group"
        );
        (error < ALIGNMENT_SUCCESS_MAX_ERROR_PX).then(|| {
            placed
                .control_points
                .into_iter()
                .map(|p| ControlPointMatch {
                    image_i: group[p.image_i as usize],
                    image_j: group[p.image_j as usize],
                    ..p
                })
                .collect()
        })
    }

    fn why_loose(
        result: &AlignmentResult,
        stored: &StoredPoints,
        placed: &[u32],
        image: u32,
    ) -> LooseImage {
        // Points shared with each other image, and whether they are certain.
        let mut shared: BTreeMap<u32, (bool, u32)> = BTreeMap::new();
        for r in &result.match_results {
            if let Some(other) = r.pair.other(image) {
                let entry = shared.entry(other).or_default();
                entry.0 |= r.num_inliers > CHANCE_INLIERS;
                entry.1 += r.num_inliers;
            }
        }
        for p in &stored.points {
            if let Some(other) = ImagePair::new(p.image_i, p.image_j).other(image) {
                let entry = shared.entry(other).or_default();
                *entry = (true, entry.1 + 1);
            }
        }
        let best = shared
            .into_iter()
            .filter(|&(_, (certain, _))| certain)
            .map(|(other, (_, points))| (other, points))
            .max_by_key(|&(other, points)| {
                (placed.contains(&other), points, std::cmp::Reverse(other))
            });
        let blurred = is_blurred(result, placed, image);
        LooseImage {
            image_idx: image,
            reason: match best {
                _ if blurred => LooseReason::Blurred,
                Some(_) => LooseReason::FewPoints,
                None => LooseReason::NoOverlap,
            },
            best_pair: best.map(|(other, _)| other),
            points: best.map_or(0, |(_, points)| points),
        }
    }
}

/// Whether the image lacks fine detail for its amount of texture, compared
/// with the placed ones: water and sky are not blur.
fn is_blurred(result: &AlignmentResult, placed: &[u32], image: u32) -> bool {
    let sharpness = |i: u32| {
        let q = &result.detections[i as usize].quality;
        f32::from(q.lap_mean) / f32::from(q.grad_mean.max(1))
    };
    let mut others: Vec<f32> = placed.iter().map(|&i| sharpness(i)).collect();
    others.sort_by(f32::total_cmp);
    result.detections[image as usize].quality.likely_blur
        && sharpness(image) < 0.6 * others[others.len() / 2]
}

#[cfg(test)]
mod tests {
    use super::groups_to_place;

    #[test]
    fn the_largest_group_comes_first_and_equals_go_by_the_first_image() {
        let groups = vec![vec![0], vec![1, 4], vec![2, 3], vec![5, 6, 7]];
        assert_eq!(
            groups_to_place(groups),
            [vec![5, 6, 7], vec![1, 4], vec![2, 3]]
        );
        assert!(groups_to_place(vec![vec![0], vec![1]]).is_empty());
    }
}
