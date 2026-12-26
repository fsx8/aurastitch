//! Pair selection + matching graph.
//!
//! Provides sub-quadratic pair selection strategies that produce
//! connected match graphs for common panorama sequences.

use serde::{Deserialize, Serialize};

/// Pair selection configuration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PairSelectionConfig {
    /// Selection heuristic to use.
    pub heuristic: PairSelectionHeuristic,
    /// Maximum forward fan-out per image (limits how many *later* images
    /// each image pairs with). The per-image DEGREE can reach twice this
    /// value: an image also receives pairs from its predecessors. The name
    /// is historical; this documents the actual semantics.
    pub max_pairs_per_image: u32,
    /// Minimum expected overlap ratio (0.0-1.0).
    pub min_overlap_ratio: f32,
    /// For sequential heuristic: window size.
    pub sequential_window: u32,
    /// Enable exhaustive matching for small sets (N < threshold).
    pub exhaustive_threshold: u32,
    /// For sequential heuristic: also connect the first and last images
    /// (circular / 360-degree panoramas). Defaults to true, preserving the
    /// historical behavior.
    #[serde(default = "default_circular_true")]
    pub circular: bool,
}

fn default_circular_true() -> bool {
    true
}

impl Default for PairSelectionConfig {
    fn default() -> Self {
        Self {
            heuristic: PairSelectionHeuristic::Adaptive,
            max_pairs_per_image: 6,
            min_overlap_ratio: 0.2,
            sequential_window: 3,
            exhaustive_threshold: 8,
            circular: true,
        }
    }
}

/// Pair selection heuristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairSelectionHeuristic {
    /// Assume images are in order and only match nearby images.
    Sequential,
    /// Combine heuristics based on dataset size and properties.
    Adaptive,
}

/// A pair of images to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImagePair {
    pub i: u32,
    pub j: u32,
}

impl ImagePair {
    pub fn new(i: u32, j: u32) -> Self {
        if i <= j {
            Self { i, j }
        } else {
            Self { i: j, j: i }
        }
    }

    pub fn contains(&self, idx: u32) -> bool {
        self.i == idx || self.j == idx
    }

    pub fn other(&self, idx: u32) -> Option<u32> {
        if self.i == idx {
            Some(self.j)
        } else if self.j == idx {
            Some(self.i)
        } else {
            None
        }
    }
}

/// Match graph structure.
#[derive(Debug, Clone)]
pub struct MatchGraph {
    /// Number of images.
    pub num_images: u32,
    /// Selected pairs to match.
    pub pairs: Vec<ImagePair>,
    /// Adjacency list representation.
    pub adjacency: Vec<Vec<u32>>,
    /// The heuristic that actually ran. Note this can differ from
    /// `config.heuristic`: small sets (N <= `exhaustive_threshold`) are
    /// always matched exhaustively, reported as [`PairSelectionHeuristic::Adaptive`].
    pub heuristic_used: PairSelectionHeuristic,
    /// Statistics about the graph.
    pub stats: GraphStats,
}

/// Graph statistics.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct GraphStats {
    pub num_images: u32,
    pub num_pairs: u32,
    pub num_connected_components: u32,
    pub is_connected: bool,
    pub max_degree: u32,
    pub avg_degree: f32,
    pub diameter: u32,
}

impl MatchGraph {
    /// Source indices grouped by verified connectivity. Isolated sources are
    /// singletons. Groups and their members are ordered by source index.
    pub(crate) fn components(&self) -> Vec<Vec<u32>> {
        let mut visited = vec![false; self.num_images as usize];
        let mut groups = Vec::new();
        for source in 0..self.num_images {
            if visited[source as usize] {
                continue;
            }
            visited[source as usize] = true;
            let mut pending = vec![source];
            let mut group = Vec::new();
            while let Some(image) = pending.pop() {
                group.push(image);
                for &next in &self.adjacency[image as usize] {
                    if !visited[next as usize] {
                        visited[next as usize] = true;
                        pending.push(next);
                    }
                }
            }
            group.sort_unstable();
            groups.push(group);
        }
        groups
    }

    /// Connectivity for the geometrically accepted edges, rather than the
    /// candidate pairs we merely attempted to match.
    pub(crate) fn verified_subgraph(&self, pairs: Vec<ImagePair>) -> Self {
        let adjacency = Self::build_adjacency(self.num_images, &pairs);
        let stats = Self::compute_stats(self.num_images, &pairs, &adjacency);
        Self {
            pairs,
            adjacency,
            stats,
            ..self.clone()
        }
    }

    /// Build a match graph for the given number of images.
    pub fn build(num_images: u32, config: &PairSelectionConfig) -> crate::alignment::Result<Self> {
        Self::build_with_metadata(num_images, config, None)
    }

    /// Build a match graph with optional metadata-guided overlap restriction.
    pub fn build_with_metadata(
        num_images: u32,
        config: &PairSelectionConfig,
        metadata: Option<&crate::alignment::metadata_placement::MetadataPlacementConfig>,
    ) -> crate::alignment::Result<Self> {
        if num_images < 2 {
            return Err(crate::alignment::AlignmentError::InsufficientImages(
                num_images as usize,
            ));
        }

        let heuristic = if num_images <= config.exhaustive_threshold {
            // Small enough for exhaustive
            PairSelectionHeuristic::Adaptive
        } else {
            config.heuristic
        };

        let pairs = if let Some(guided) = crate::alignment::metadata_placement::guided_pairs(
            num_images,
            config.max_pairs_per_image,
            config.sequential_window,
            metadata,
        ) {
            guided
        } else {
            match heuristic {
                PairSelectionHeuristic::Sequential => Self::select_sequential(
                    num_images,
                    config.sequential_window,
                    config.max_pairs_per_image,
                    config.circular,
                ),
                PairSelectionHeuristic::Adaptive => Self::select_adaptive(num_images, config),
            }
        };

        let adjacency = Self::build_adjacency(num_images, &pairs);
        let stats = Self::compute_stats(num_images, &pairs, &adjacency);

        let graph = Self {
            num_images,
            pairs,
            adjacency,
            heuristic_used: heuristic,
            stats,
        };

        // Check connectivity
        if !graph.stats.is_connected {
            return Err(crate::alignment::AlignmentError::DisconnectedGraph(
                format!(
                    "Graph has {} connected components",
                    graph.stats.num_connected_components
                ),
            ));
        }

        Ok(graph)
    }

    /// Sequential pair selection: match nearby images.
    ///
    /// Each image pairs with up to `min(window, max_per_image)` LATER
    /// images; the total per-image degree can reach twice that because
    /// predecessors also pair with this image (see
    /// `PairSelectionConfig::max_pairs_per_image`).
    fn select_sequential(
        num_images: u32,
        window: u32,
        max_per_image: u32,
        circular: bool,
    ) -> Vec<ImagePair> {
        let mut pairs = Vec::new();
        let window = window.max(1);
        let max_per_image = max_per_image.max(1);

        for i in 0..num_images {
            // Match with next 'window' images, up to max_per_image
            let matches_to_add = window.min(max_per_image);
            for offset in 1..=matches_to_add {
                let j = i + offset;
                if j < num_images {
                    pairs.push(ImagePair::new(i, j));
                }
            }
        }

        // For circular panoramas, connect first and last
        if circular && num_images > 2 {
            pairs.push(ImagePair::new(0, num_images - 1));
        }

        // Sort for determinism
        pairs.sort();
        pairs.dedup();
        pairs
    }

    /// Adaptive selection based on dataset properties.
    fn select_adaptive(num_images: u32, config: &PairSelectionConfig) -> Vec<ImagePair> {
        // Small datasets: exhaustive O(N^2)
        if num_images <= config.exhaustive_threshold {
            let mut pairs = Vec::new();
            for i in 0..num_images {
                for j in (i + 1)..num_images {
                    pairs.push(ImagePair::new(i, j));
                }
            }
            return pairs;
        }

        // Medium datasets: sequential with wider window
        if num_images <= 20 {
            return Self::select_sequential(
                num_images,
                5,
                config.max_pairs_per_image,
                config.circular,
            );
        }

        // Large datasets: sequential with limited window
        Self::select_sequential(
            num_images,
            config.sequential_window,
            config.max_pairs_per_image,
            config.circular,
        )
    }

    /// Build adjacency list from pairs.
    fn build_adjacency(num_images: u32, pairs: &[ImagePair]) -> Vec<Vec<u32>> {
        let mut adj: Vec<Vec<u32>> = vec![Vec::new(); num_images as usize];

        for pair in pairs {
            adj[pair.i as usize].push(pair.j);
            adj[pair.j as usize].push(pair.i);
        }

        // Sort for determinism
        for neighbors in &mut adj {
            neighbors.sort();
        }

        adj
    }

    /// Compute graph statistics.
    fn compute_stats(num_images: u32, pairs: &[ImagePair], adjacency: &[Vec<u32>]) -> GraphStats {
        let num_pairs = pairs.len() as u32;

        // Compute connected components using BFS
        let mut visited = vec![false; num_images as usize];
        let mut components = 0u32;
        let mut max_component_size = 0usize;

        for start in 0..num_images {
            if visited[start as usize] {
                continue;
            }

            components += 1;
            let mut component_size = 0usize;
            let mut queue = vec![start];
            visited[start as usize] = true;

            while let Some(node) = queue.pop() {
                component_size += 1;
                for &neighbor in &adjacency[node as usize] {
                    if !visited[neighbor as usize] {
                        visited[neighbor as usize] = true;
                        queue.push(neighbor);
                    }
                }
            }

            max_component_size = max_component_size.max(component_size);
        }

        // Compute degrees
        let max_degree = adjacency.iter().map(|v| v.len() as u32).max().unwrap_or(0);
        let avg_degree = if num_images > 0 {
            adjacency.iter().map(|v| v.len() as f32).sum::<f32>() / num_images as f32
        } else {
            0.0
        };

        // Compute diameter (longest shortest path)
        let diameter = Self::compute_diameter(num_images, adjacency);

        GraphStats {
            num_images,
            num_pairs,
            num_connected_components: components,
            is_connected: components == 1 && max_component_size == num_images as usize,
            max_degree,
            avg_degree,
            diameter,
        }
    }

    /// Compute graph diameter using BFS from each node.
    fn compute_diameter(num_images: u32, adjacency: &[Vec<u32>]) -> u32 {
        let mut max_dist = 0u32;

        for start in 0..num_images {
            let mut dist = vec![u32::MAX; num_images as usize];
            let mut queue = std::collections::VecDeque::new();

            dist[start as usize] = 0;
            queue.push_back(start);

            while let Some(node) = queue.pop_front() {
                let d = dist[node as usize];
                for &neighbor in &adjacency[node as usize] {
                    if dist[neighbor as usize] == u32::MAX {
                        dist[neighbor as usize] = d + 1;
                        queue.push_back(neighbor);
                    }
                }
            }

            for d in dist {
                if d != u32::MAX {
                    max_dist = max_dist.max(d);
                }
            }
        }

        max_dist
    }

    /// Get pairs for a specific image.
    pub fn pairs_for_image(&self, idx: u32) -> Vec<ImagePair> {
        self.pairs
            .iter()
            .filter(|p| p.contains(idx))
            .copied()
            .collect()
    }

    /// Get neighbors of an image.
    ///
    /// Returns an empty slice for an out-of-range index instead of
    /// panicking (public accessor on a public type).
    pub fn neighbors(&self, idx: u32) -> &[u32] {
        self.adjacency
            .get(idx as usize)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn verified_connectivity_excludes_rejected_candidate_links() {
        let candidate = super::MatchGraph::build(4, &Default::default()).unwrap();
        assert!(candidate.stats.is_connected);
        let accepted = candidate.verified_subgraph(vec![
            super::ImagePair::new(0, 1),
            super::ImagePair::new(2, 3),
        ]);
        assert!(!accepted.stats.is_connected);
        assert_eq!(accepted.stats.num_connected_components, 2);
    }
    use super::*;

    #[test]
    fn image_pair_ordering() {
        let p1 = ImagePair::new(1, 2);
        let p2 = ImagePair::new(2, 1);
        assert_eq!(p1, p2);
        assert_eq!(p1.i, 1);
        assert_eq!(p1.j, 2);
    }

    #[test]
    fn sequential_selection_small() {
        let pairs = MatchGraph::select_sequential(3, 2, 4, true);
        // Should produce: (0,1), (0,2), (1,2), (0,2) circular
        assert!(pairs.contains(&ImagePair::new(0, 1)));
        assert!(pairs.contains(&ImagePair::new(1, 2)));
        assert!(pairs.contains(&ImagePair::new(0, 2)));
    }

    #[test]
    fn exhaustive_selection() {
        let config = PairSelectionConfig {
            exhaustive_threshold: 5,
            ..Default::default()
        };
        let pairs = MatchGraph::select_adaptive(4, &config);
        // N=4 <= threshold, should be exhaustive: 6 pairs
        assert_eq!(pairs.len(), 6);
    }

    #[test]
    fn match_graph_builds_connected() {
        let config = PairSelectionConfig::default();
        let graph = MatchGraph::build(5, &config).unwrap();

        assert!(graph.stats.is_connected);
        assert_eq!(graph.stats.num_connected_components, 1);
        assert!(graph.stats.num_pairs >= 4); // At least a tree
    }

    #[test]
    fn match_graph_rejects_too_few_images() {
        let config = PairSelectionConfig::default();
        let result = MatchGraph::build(1, &config);
        assert!(result.is_err());
    }

    #[test]
    fn graph_stats_computed_correctly() {
        let pairs = vec![
            ImagePair::new(0, 1),
            ImagePair::new(1, 2),
            ImagePair::new(2, 3),
        ];
        let adj = MatchGraph::build_adjacency(4, &pairs);
        let stats = MatchGraph::compute_stats(4, &pairs, &adj);

        assert!(stats.is_connected);
        assert_eq!(stats.max_degree, 2); // Middle nodes have degree 2
    }

    #[test]
    fn neighbors_is_total_for_out_of_range_indices() {
        let graph = MatchGraph::build(3, &Default::default()).unwrap();
        assert!(!graph.neighbors(0).is_empty());
        assert!(graph.neighbors(99).is_empty());
    }

    #[test]
    fn metadata_guided_build_restricts_far_pairs() {
        let config = PairSelectionConfig {
            heuristic: PairSelectionHeuristic::Adaptive,
            max_pairs_per_image: 2,
            sequential_window: 1,
            exhaustive_threshold: 10,
            ..Default::default()
        };
        let metadata = crate::alignment::metadata_placement::MetadataPlacementConfig {
            already_positioned: true,
            max_pair_angle_deg: 30.0,
            neighbor_budget: 1,
            priors: vec![
                crate::alignment::metadata_placement::MetadataPlacementPrior {
                    image_idx: 0,
                    yaw_deg: Some(0.0),
                    pitch_deg: Some(0.0),
                    roll_deg: Some(0.0),
                    confidence: 0.9,
                    source_kind: crate::exif::CapturePoseSourceKind::Drone,
                    tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                },
                crate::alignment::metadata_placement::MetadataPlacementPrior {
                    image_idx: 1,
                    yaw_deg: Some(10.0),
                    pitch_deg: Some(0.0),
                    roll_deg: Some(0.0),
                    confidence: 0.9,
                    source_kind: crate::exif::CapturePoseSourceKind::Drone,
                    tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                },
                crate::alignment::metadata_placement::MetadataPlacementPrior {
                    image_idx: 2,
                    yaw_deg: Some(150.0),
                    pitch_deg: Some(0.0),
                    roll_deg: Some(0.0),
                    confidence: 0.9,
                    source_kind: crate::exif::CapturePoseSourceKind::Drone,
                    tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                },
            ],
            ..Default::default()
        };

        let graph = MatchGraph::build_with_metadata(3, &config, Some(&metadata)).unwrap();
        assert!(graph.pairs.contains(&ImagePair::new(0, 1)));
        assert!(!graph.pairs.contains(&ImagePair::new(0, 2)));
    }
}
