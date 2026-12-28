//! A second, slower look for one image that did not connect.
//!
//! The image and the placed ones are searched with twice the keypoints,
//! spread over the frame, and every pair with the image is tried. What it
//! finds goes through the gates of a normal alignment, so it finds more but
//! accepts nothing weaker.
//!
//! More keypoints also mean more look-alikes, so a pair can pass the normal
//! search and fail this one. When this one does not connect the image, the
//! normal steps run once more with every pair of the image: in a long
//! sequence it had only been tried against its neighbours.

use super::features::{KeypointSelection, EVEN_MIN_KEYPOINTS};
use super::matching::{ControlPointMatch, MatchResult};
use super::pairs::{ImagePair, MatchGraph};
use super::pipeline::{
    is_linear_float, linked_pairs, AlignmentPipeline, ALIGNMENT_SUCCESS_MAX_ERROR_PX,
};
use super::stored_points::StoredPoints;
use image::DynamicImage;

/// What the search found for the image.
#[derive(Debug, Clone, Default)]
pub struct CloserSearch {
    /// The new points when the image connects, otherwise empty.
    pub control_points: Vec<ControlPointMatch>,
    /// The image it shares the most points with, and how many.
    pub best_pair: Option<u32>,
    pub points: u32,
}

impl CloserSearch {
    fn best_of(results: &[MatchResult], image: u32) -> Self {
        results
            .iter()
            .filter(|r| r.num_inliers > 0)
            .filter_map(|r| Some((r, r.pair.other(image)?)))
            .max_by_key(|(r, _)| (r.is_valid(), r.num_inliers, std::cmp::Reverse(r.pair)))
            .map_or_else(Self::default, |(r, other)| Self {
                control_points: Vec::new(),
                best_pair: Some(other),
                points: r.num_inliers,
            })
    }

    pub fn connected(&self) -> bool {
        !self.control_points.is_empty()
    }
}

impl AlignmentPipeline {
    /// Look for `image` in all other `images`, which `stored` connects.
    pub fn closer_search(
        &self,
        images: &[DynamicImage],
        image: u32,
        stored: &StoredPoints,
    ) -> crate::alignment::Result<CloserSearch> {
        let count = images.len() as u32;
        let stored = StoredPoints {
            points: stored.points.clone(),
            known: (0..count).filter(|&i| i != image).collect(),
        };
        let found = self.search_with_more_keypoints(images, image, &stored)?;
        if found.connected() {
            return Ok(found);
        }
        let result = self.align_images_with_stored_points(images, &stored)?;
        let mut again = CloserSearch::best_of(&result.match_results, image);
        if result.success {
            again.control_points = result.control_points;
        }
        Ok(if again.connected() || again.points > found.points {
            again
        } else {
            found
        })
    }

    fn search_with_more_keypoints(
        &self,
        images: &[DynamicImage],
        image: u32,
        stored: &StoredPoints,
    ) -> crate::alignment::Result<CloserSearch> {
        let count = images.len() as u32;
        let mut config = self.config().clone();
        config
            .sensitivity_preset
            .apply_to_feature_config(&mut config.feature_config);
        config.feature_config.target_keypoints = 2 * config
            .feature_config
            .target_keypoints
            .max(EVEN_MIN_KEYPOINTS);
        let closer = AlignmentPipeline::new(config).watched(self.watch().clone());

        let (detections, _, _) = closer.detect_features(
            images,
            None,
            None,
            images.iter().any(is_linear_float),
            KeypointSelection::SpatiallyEven,
            &[],
        )?;
        let pairs = (0..count)
            .filter(|&i| i != image)
            .map(|i| ImagePair::new(i, image))
            .collect();
        let graph =
            MatchGraph::build(count, &closer.config().pair_config)?.verified_subgraph(pairs);
        let (match_results, _) = closer.match_pairs(&detections, &graph)?;

        let mut found = CloserSearch::best_of(&match_results, image);
        let graph = graph.verified_subgraph(linked_pairs(&match_results, stored));
        if !graph.stats.is_connected || !match_results.iter().any(|r| r.is_valid()) {
            return Ok(found);
        }
        let placed = closer.place_connected(&detections, match_results, graph, None, stored)?;
        let error = placed.placement.mean_reprojection_error;
        tracing::info!(image, error_px = error, "closer search");
        if error < ALIGNMENT_SUCCESS_MAX_ERROR_PX {
            found.control_points = stored.only_new(placed.control_points);
        }
        Ok(found)
    }
}
