//! Aligning a set that already carries matched points.
//!
//! Pairs of two photos that were matched before keep the points they have, so
//! a point somebody removed does not come back. Only pairs with a new photo
//! are matched, through the same steps and gates as in a fresh alignment.

use super::largest_group::{groups_to_place, LooseImage, LooseReason};
use super::matching::ControlPointMatch;
use super::pairs::{ImagePair, MatchGraph};
use std::collections::{BTreeMap, BTreeSet};

/// Up to this many new photos are tried against every other photo instead of
/// only the ones next to them in the list: where a photo was added says little
/// about where it belongs.
const MAX_NEW_AGAINST_ALL: usize = 16;

/// Two directions fix a rotation; fewer points do not connect a pair.
const MIN_LINKING_POINTS: usize = 2;

/// The points a project already has, by image index.
#[derive(Debug, Clone, Default)]
pub struct StoredPoints {
    /// The points in use.
    pub points: Vec<ControlPointMatch>,
    /// Images that were matched before.
    pub known: BTreeSet<u32>,
}

impl StoredPoints {
    /// Whether matching this pair could find anything the project may take.
    pub(crate) fn wants(&self, pair: ImagePair) -> bool {
        !(self.known.contains(&pair.i) && self.known.contains(&pair.j))
    }

    /// The pairs to match first: those the selection proposed with a new
    /// image, and all pairs of the new images when they are few.
    pub(crate) fn restrict(&self, graph: &MatchGraph) -> MatchGraph {
        if self.known.is_empty() {
            return graph.clone();
        }
        let new: Vec<u32> = (0..graph.num_images)
            .filter(|i| !self.known.contains(i))
            .collect();
        let mut pairs: BTreeSet<ImagePair> = graph
            .pairs
            .iter()
            .copied()
            .filter(|&p| self.wants(p))
            .collect();
        if new.len() <= MAX_NEW_AGAINST_ALL {
            for &i in &new {
                pairs.extend(
                    (0..graph.num_images)
                        .filter(|&j| j != i)
                        .map(|j| ImagePair::new(i, j)),
                );
            }
        }
        graph.verified_subgraph(pairs.into_iter().collect())
    }

    /// The pairs these points connect.
    pub(crate) fn links(&self) -> Vec<ImagePair> {
        let mut counts: BTreeMap<ImagePair, usize> = BTreeMap::new();
        for p in &self.points {
            *counts
                .entry(ImagePair::new(p.image_i, p.image_j))
                .or_default() += 1;
        }
        counts
            .into_iter()
            .filter(|&(_, n)| n >= MIN_LINKING_POINTS)
            .map(|(pair, _)| pair)
            .collect()
    }

    /// Whether the stored points join all of `n` images.
    pub fn connect(&self, n: u32) -> bool {
        self.groups(n).len() <= 1
    }

    /// The images joined by stored points, singles included.
    fn groups(&self, n: u32) -> Vec<Vec<u32>> {
        let mut group: Vec<u32> = (0..n).collect();
        for pair in self.links() {
            let (a, b) = (group[pair.i as usize], group[pair.j as usize]);
            let (keep, drop) = (a.min(b), a.max(b));
            for label in group.iter_mut().filter(|label| **label == drop) {
                *label = keep;
            }
        }
        let mut groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (image, label) in (0..).zip(group) {
            groups.entry(label).or_default().push(image);
        }
        groups.into_values().collect()
    }

    /// The images the stored points alone leave out of the largest group, for
    /// a set without new images. `None` when no two images are joined.
    pub fn loose(&self, n: u32) -> Option<Vec<LooseImage>> {
        let group = groups_to_place(self.groups(n)).into_iter().next()?;
        let loose = (0..n).filter(|i| !group.contains(i)).map(|image| {
            let mut shared: BTreeMap<u32, u32> = BTreeMap::new();
            for p in &self.points {
                if let Some(other) = ImagePair::new(p.image_i, p.image_j).other(image) {
                    *shared.entry(other).or_default() += 1;
                }
            }
            let best = shared.into_iter().max_by_key(|&(other, points)| {
                (group.contains(&other), points, std::cmp::Reverse(other))
            });
            LooseImage {
                image_idx: image,
                reason: LooseReason::FewPoints,
                best_pair: best.map(|(other, _)| other),
                points: best.map_or(0, |(_, points)| points),
            }
        });
        Some(loose.collect())
    }

    /// The points of `found` the project does not have yet.
    pub(crate) fn only_new(&self, found: Vec<ControlPointMatch>) -> Vec<ControlPointMatch> {
        let key = |p: &ControlPointMatch| {
            let p = in_pair_order(*p);
            (
                p.image_i,
                p.image_j,
                [p.x_i, p.y_i, p.x_j, p.y_j].map(f32::to_bits),
            )
        };
        let stored: BTreeSet<_> = self.points.iter().map(key).collect();
        found
            .into_iter()
            .filter(|p| !stored.contains(&key(p)))
            .collect()
    }
}

fn in_pair_order(p: ControlPointMatch) -> ControlPointMatch {
    if p.image_i <= p.image_j {
        return p;
    }
    ControlPointMatch {
        image_i: p.image_j,
        image_j: p.image_i,
        x_i: p.x_j,
        y_i: p.y_j,
        x_j: p.x_i,
        y_j: p.y_i,
        residual_px: p.residual_px,
    }
}
