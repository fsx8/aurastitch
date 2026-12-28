#![forbid(unsafe_code)]
//! Preview scheduler (headless): tile pyramid + invalidation + cancellation.
//!
//! Historical note: introduced during Phase I.

use std::cmp::Ordering;
use std::collections::{BTreeSet, BinaryHeap};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditKind {
    /// Yaw/pitch/roll/projection/crop changes (no BA).
    ViewTransform,
    /// Crop-only edits.
    Crop,
    /// User mask edits.
    Masks,
    /// Patch edits (non-destructive overlays after blending).
    Patches,
    /// Exposure/WB/photometric controls.
    Photometric,
    /// Control point or match graph edits (invalidates BA).
    ControlPoints,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PipelineNode {
    Observations,
    BundleAdjust,
    Exposure,
    Vignetting,
    ChromaticAberration,
    LocalWarp,
    Deghost,
    Seam,
    RenderPreview,
}

impl PipelineNode {
    pub fn is_alignment_node(self) -> bool {
        matches!(self, Self::Observations | Self::BundleAdjust)
    }

    fn supports_tile_invalidation(self) -> bool {
        matches!(
            self,
            Self::LocalWarp | Self::Deghost | Self::Seam | Self::RenderPreview
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditEvent {
    pub kind: EditKind,
    /// Optional tile IDs touched by the edit.
    ///
    /// Empty means full-frame invalidation.
    #[serde(default)]
    pub dirty_tiles: Vec<TileId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TileInvalidation {
    FullFrame,
    Tiles(Vec<TileId>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeRecomputeReason {
    pub node: PipelineNode,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidationPlan {
    pub nodes: Vec<PipelineNode>,
    pub tile_invalidation: TileInvalidation,
    pub reasons: Vec<NodeRecomputeReason>,
}

impl InvalidationPlan {
    pub fn from_edit(event: EditEvent) -> Self {
        let mut nodes = match event.kind {
            EditKind::ViewTransform | EditKind::Crop => vec![
                PipelineNode::LocalWarp,
                PipelineNode::Deghost,
                PipelineNode::Seam,
                PipelineNode::RenderPreview,
            ],
            EditKind::Masks => vec![
                PipelineNode::Exposure,
                PipelineNode::Vignetting,
                PipelineNode::LocalWarp,
                PipelineNode::Deghost,
                PipelineNode::Seam,
                PipelineNode::RenderPreview,
            ],
            EditKind::Patches => vec![PipelineNode::RenderPreview],
            EditKind::Photometric => vec![
                PipelineNode::Exposure,
                PipelineNode::Vignetting,
                PipelineNode::LocalWarp,
                PipelineNode::Deghost,
                PipelineNode::Seam,
                PipelineNode::RenderPreview,
            ],
            EditKind::ControlPoints => vec![
                PipelineNode::Observations,
                PipelineNode::BundleAdjust,
                PipelineNode::Exposure,
                PipelineNode::Vignetting,
                PipelineNode::ChromaticAberration,
                PipelineNode::LocalWarp,
                PipelineNode::Deghost,
                PipelineNode::Seam,
                PipelineNode::RenderPreview,
            ],
        };
        nodes.sort();
        nodes.dedup();

        let mut dirty = event.dirty_tiles;
        dirty.sort_by_key(|t| (t.level, t.y, t.x));
        dirty.dedup();

        let tile_invalidation = if dirty.is_empty() {
            TileInvalidation::FullFrame
        } else {
            TileInvalidation::Tiles(dirty)
        };

        let mut reasons = Vec::with_capacity(nodes.len());
        for node in &nodes {
            let mut reason = match event.kind {
                EditKind::ViewTransform => {
                    "view transform changed warp-dependent preview stages".to_string()
                }
                EditKind::Crop => "crop changed output-space composition stages".to_string(),
                EditKind::Masks => "mask edit changed seam/exposure-related stages".to_string(),
                EditKind::Patches => {
                    "patch edit only affects final preview compositing".to_string()
                }
                EditKind::Photometric => {
                    "photometric settings changed exposure/blend-dependent stages".to_string()
                }
                EditKind::ControlPoints => {
                    "control points changed observations and all downstream stages".to_string()
                }
            };
            if node.supports_tile_invalidation()
                && matches!(tile_invalidation, TileInvalidation::Tiles(_))
            {
                reason.push_str(" (tile-scoped)");
            }
            reasons.push(NodeRecomputeReason {
                node: *node,
                reason,
            });
        }

        Self {
            nodes,
            tile_invalidation,
            reasons,
        }
    }

    pub fn invalidates(&self, node: PipelineNode) -> bool {
        self.nodes.binary_search(&node).is_ok()
    }

    pub fn explain_node(&self, node: PipelineNode) -> Option<&str> {
        self.reasons
            .iter()
            .find(|r| r.node == node)
            .map(|r| r.reason.as_str())
    }

    pub fn explain(&self) -> Vec<String> {
        self.reasons
            .iter()
            .map(|r| format!("{:?}: {}", r.node, r.reason))
            .collect()
    }

    fn dirty_tiles_set(&self) -> Option<BTreeSet<TileId>> {
        match &self.tile_invalidation {
            TileInvalidation::FullFrame => None,
            TileInvalidation::Tiles(v) => Some(v.iter().copied().collect()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invalidation {
    pub ba: bool,
    pub exposure: bool,
    pub seam: bool,
    pub render: bool,
}

impl Invalidation {
    pub fn from_edit(edit: EditKind) -> Self {
        let plan = InvalidationPlan::from_edit(EditEvent {
            kind: edit,
            dirty_tiles: Vec::new(),
        });
        Self {
            ba: plan.invalidates(PipelineNode::Observations)
                || plan.invalidates(PipelineNode::BundleAdjust),
            exposure: plan.invalidates(PipelineNode::Exposure),
            seam: plan.invalidates(PipelineNode::Seam),
            render: plan.invalidates(PipelineNode::RenderPreview),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Viewport {
    pub fn intersects_tile(&self, tile_x: u32, tile_y: u32, tile_size: u32) -> bool {
        let tx0 = tile_x.saturating_mul(tile_size);
        let ty0 = tile_y.saturating_mul(tile_size);
        let tx1 = tx0.saturating_add(tile_size);
        let ty1 = ty0.saturating_add(tile_size);

        let vx0 = self.x;
        let vy0 = self.y;
        let vx1 = self.x.saturating_add(self.w);
        let vy1 = self.y.saturating_add(self.h);

        tx0 < vx1 && tx1 > vx0 && ty0 < vy1 && ty1 > vy0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TileId {
    pub level: u8,
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, Copy)]
struct TileTask {
    generation: u64,
    priority: TilePriority,
    id: TileId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TilePriority {
    // Higher is better for BinaryHeap.
    in_viewport: bool,
    // Lower level first (coarser first).
    level: u8,
    // Manhattan distance from viewport center (lower is better).
    dist: u32,
}

impl Ord for TileTask {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse comparisons where lower is better.
        self.priority
            .in_viewport
            .cmp(&other.priority.in_viewport)
            .then_with(|| other.priority.level.cmp(&self.priority.level))
            .then_with(|| other.priority.dist.cmp(&self.priority.dist))
            .then_with(|| other.generation.cmp(&self.generation))
            .then_with(|| other.id.level.cmp(&self.id.level))
            .then_with(|| other.id.y.cmp(&self.id.y))
            .then_with(|| other.id.x.cmp(&self.id.x))
    }
}

impl PartialOrd for TileTask {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for TileTask {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation && self.id == other.id
    }
}

impl Eq for TileTask {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyramidLevel {
    pub scale_num: u32,
    pub scale_den: u32,
    pub tile_size: u32,
}

impl PyramidLevel {
    pub fn scale(&self) -> f64 {
        (self.scale_num as f64) / (self.scale_den as f64).max(1.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewPyramid {
    pub levels: Vec<PyramidLevel>,
}

impl Default for PreviewPyramid {
    fn default() -> Self {
        Self {
            levels: vec![
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 16,
                    tile_size: 256,
                },
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 8,
                    tile_size: 256,
                },
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 4,
                    tile_size: 256,
                },
            ],
        }
    }
}

impl PreviewPyramid {
    /// Whether every adjacent level step is exactly 2x (fine to coarse).
    ///
    /// The scheduler's cross-level dirty propagation uses bit shifts, which
    /// are only valid for exact power-of-two ladders.
    pub fn is_power_of_two_ladder(&self) -> bool {
        for pair in self.levels.windows(2) {
            let (coarser, finer) = (&pair[0], &pair[1]);
            // coarse.scale * 2 == fine.scale in exact rational arithmetic.
            let lhs = coarser.scale_num as u64 * finer.scale_den as u64 * 2;
            let rhs = finer.scale_num as u64 * coarser.scale_den as u64;
            if lhs != rhs {
                return false;
            }
        }
        true
    }
}

#[derive(Debug)]
pub struct PreviewScheduler {
    pyramid: PreviewPyramid,
    output_w: u32,
    output_h: u32,
    viewport: Option<Viewport>,
    generation: u64,
    queue: BinaryHeap<TileTask>,
    last_plan: Option<InvalidationPlan>,
    is_power_of_two_ladder: bool,
}

impl PreviewScheduler {
    pub fn new(pyramid: PreviewPyramid, output_w: u32, output_h: u32) -> Self {
        let is_power_of_two_ladder = pyramid.is_power_of_two_ladder();
        debug_assert!(
            is_power_of_two_ladder,
            "PreviewPyramid must be an exact 2x ladder for cross-level dirty propagation"
        );
        Self {
            is_power_of_two_ladder,
            pyramid,
            output_w,
            output_h,
            viewport: None,
            generation: 0,
            queue: BinaryHeap::new(),
            last_plan: None,
        }
    }

    pub fn set_viewport(&mut self, viewport: Viewport) {
        self.viewport = Some(viewport);
        // Reprioritize immediately for ROI-first behavior and cancel obsolete ordering.
        if let Some(plan) = self.last_plan.clone() {
            self.invalidate_with_plan(plan);
        }
    }

    pub fn invalidate(&mut self, inv: Invalidation) {
        let mut nodes = Vec::new();
        if inv.ba {
            nodes.push(PipelineNode::Observations);
            nodes.push(PipelineNode::BundleAdjust);
        }
        if inv.exposure {
            nodes.push(PipelineNode::Exposure);
        }
        if inv.seam {
            nodes.push(PipelineNode::Seam);
        }
        if inv.render {
            nodes.push(PipelineNode::RenderPreview);
        }
        nodes.sort();
        nodes.dedup();
        self.invalidate_with_plan(InvalidationPlan {
            nodes,
            tile_invalidation: TileInvalidation::FullFrame,
            reasons: Vec::new(),
        });
    }

    pub fn invalidate_with_plan(&mut self, plan: InvalidationPlan) {
        self.last_plan = Some(plan.clone());
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        self.queue.clear();

        let vp = self.viewport.unwrap_or(Viewport {
            x: 0,
            y: 0,
            w: self.output_w,
            h: self.output_h,
        });
        let vpcx = vp.x.saturating_add(vp.w / 2);
        let vpcy = vp.y.saturating_add(vp.h / 2);
        let dirty_tiles = plan.dirty_tiles_set();

        for (level_idx, lvl) in self.pyramid.levels.iter().enumerate() {
            let level = level_idx as u8;
            let scale = lvl.scale();
            let w = ((self.output_w as f64) * scale).round().max(1.0) as u32;
            let h = ((self.output_h as f64) * scale).round().max(1.0) as u32;
            let tiles_x = w.div_ceil(lvl.tile_size).max(1);
            let tiles_y = h.div_ceil(lvl.tile_size).max(1);

            // Map viewport into this level.
            let vp_lvl = Viewport {
                x: ((vp.x as f64) * scale).round() as u32,
                y: ((vp.y as f64) * scale).round() as u32,
                w: ((vp.w as f64) * scale).round().max(1.0) as u32,
                h: ((vp.h as f64) * scale).round().max(1.0) as u32,
            };
            let vpcx_lvl = ((vpcx as f64) * scale).round() as u32;
            let vpcy_lvl = ((vpcy as f64) * scale).round() as u32;

            for ty in 0..tiles_y {
                for tx in 0..tiles_x {
                    if !tile_is_dirty(&dirty_tiles, level, tx, ty, self.is_power_of_two_ladder) {
                        continue;
                    }
                    let in_vp = vp_lvl.intersects_tile(tx, ty, lvl.tile_size);
                    let tcx = tx
                        .saturating_mul(lvl.tile_size)
                        .saturating_add(lvl.tile_size / 2);
                    let tcy = ty
                        .saturating_mul(lvl.tile_size)
                        .saturating_add(lvl.tile_size / 2);
                    let dist = tcx
                        .abs_diff(vpcx_lvl)
                        .saturating_add(tcy.abs_diff(vpcy_lvl));
                    self.queue.push(TileTask {
                        generation: gen,
                        priority: TilePriority {
                            in_viewport: in_vp,
                            level,
                            dist,
                        },
                        id: TileId {
                            level,
                            x: tx,
                            y: ty,
                        },
                    });
                }
            }
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn next_tile(&mut self) -> Option<TileId> {
        while let Some(t) = self.queue.pop() {
            if t.generation != self.generation {
                continue;
            }
            return Some(t.id);
        }
        None
    }

    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    pub fn next_batch(&mut self, max_tiles: usize) -> Vec<TileId> {
        let mut out = Vec::new();
        for _ in 0..max_tiles {
            let Some(tile) = self.next_tile() else {
                break;
            };
            out.push(tile);
        }
        out
    }
}

fn tile_is_dirty(
    dirty_tiles: &Option<BTreeSet<TileId>>,
    level: u8,
    tx: u32,
    ty: u32,
    is_power_of_two_ladder: bool,
) -> bool {
    let Some(dirty) = dirty_tiles else {
        return true;
    };
    let cand = TileId {
        level,
        x: tx,
        y: ty,
    };
    if dirty.contains(&cand) {
        return true;
    }

    // Accept ancestral/descendant tiles so a fine-grained dirty selection can still
    // render progressively at coarser levels.
    //
    // The bit-shift ancestry mapping below is only valid for exact 2x level
    // steps. For ladders that are not a 2x power-of-two chain, be
    // conservative and report the tile as dirty (over-invalidation is safe;
    // missing invalidation shows stale pixels).
    if !is_power_of_two_ladder {
        // Non-2x ladders have no valid shift-based ancestry mapping; be
        // conservative (over-invalidate) instead of showing stale pixels.
        return true;
    }
    for d in dirty {
        if d.level == level {
            continue;
        }
        if d.level > level {
            let shift = (d.level - level) as u32;
            if (d.x >> shift) == tx && (d.y >> shift) == ty {
                return true;
            }
        } else {
            let shift = (level - d.level) as u32;
            if (tx >> shift) == d.x && (ty >> shift) == d.y {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn invalidation_rules_are_deterministic_and_alignment_safe_for_mask_patch_crop() {
        let a = Invalidation::from_edit(EditKind::ViewTransform);
        assert!(!a.ba);
        assert!(!a.exposure);
        assert!(a.seam);
        assert!(a.render);

        let crop = InvalidationPlan::from_edit(EditEvent {
            kind: EditKind::Crop,
            dirty_tiles: Vec::new(),
        });
        assert!(!crop.invalidates(PipelineNode::Observations));
        assert!(!crop.invalidates(PipelineNode::BundleAdjust));

        let b = Invalidation::from_edit(EditKind::Masks);
        assert!(b.seam && b.render);
        assert!(!b.ba);

        let patch = InvalidationPlan::from_edit(EditEvent {
            kind: EditKind::Patches,
            dirty_tiles: Vec::new(),
        });
        assert_eq!(patch.nodes, vec![PipelineNode::RenderPreview]);

        let c = Invalidation::from_edit(EditKind::ControlPoints);
        assert!(c.ba && c.exposure && c.seam && c.render);

        let plan_1 = InvalidationPlan::from_edit(EditEvent {
            kind: EditKind::Masks,
            dirty_tiles: vec![
                TileId {
                    level: 2,
                    x: 1,
                    y: 2,
                },
                TileId {
                    level: 2,
                    x: 1,
                    y: 2,
                },
            ],
        });
        let plan_2 = InvalidationPlan::from_edit(EditEvent {
            kind: EditKind::Masks,
            dirty_tiles: vec![TileId {
                level: 2,
                x: 1,
                y: 2,
            }],
        });
        assert_eq!(plan_1, plan_2, "plans should be deterministic");
    }

    #[test]
    fn scheduler_prioritizes_viewport_tiles_and_coarser_levels() {
        let pyr = PreviewPyramid {
            levels: vec![
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 8,
                    tile_size: 32,
                },
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 4,
                    tile_size: 32,
                },
            ],
        };
        let mut s = PreviewScheduler::new(pyr, 256, 128);
        s.set_viewport(Viewport {
            x: 0,
            y: 0,
            w: 64,
            h: 64,
        });
        s.invalidate(Invalidation::from_edit(EditKind::ViewTransform));
        let first = s.next_tile().unwrap();
        assert_eq!(first.level, 0, "first tile should come from coarsest level");
    }

    #[test]
    fn viewport_change_reprioritizes_and_cancels_obsolete_ordering() {
        let mut s = PreviewScheduler::new(PreviewPyramid::default(), 512, 256);
        s.set_viewport(Viewport {
            x: 0,
            y: 0,
            w: 128,
            h: 128,
        });
        s.invalidate(Invalidation::from_edit(EditKind::ViewTransform));
        let g0 = s.generation();
        let _t0 = s.next_tile().unwrap();

        // Pan to opposite side: scheduler should immediately reprioritize and cancel old order.
        s.set_viewport(Viewport {
            x: 384,
            y: 0,
            w: 128,
            h: 128,
        });
        assert!(s.generation() > g0);
        assert!(s.pending() > 0);
    }

    #[test]
    fn tile_granularity_limits_recompute_scope() {
        let mut s = PreviewScheduler::new(PreviewPyramid::default(), 1024, 512);
        s.set_viewport(Viewport {
            x: 0,
            y: 0,
            w: 512,
            h: 256,
        });

        let plan = InvalidationPlan::from_edit(EditEvent {
            kind: EditKind::Masks,
            dirty_tiles: vec![TileId {
                level: 2,
                x: 1,
                y: 0,
            }],
        });
        s.invalidate_with_plan(plan);
        let batch = s.next_batch(64);
        assert!(!batch.is_empty());
        for tile in batch {
            // Should only touch the selected region across progressive levels.
            assert!(tile.x <= 1);
        }
    }

    #[test]
    fn debug_explanations_answer_why_recompute() {
        let plan = InvalidationPlan::from_edit(EditEvent {
            kind: EditKind::Masks,
            dirty_tiles: vec![TileId {
                level: 2,
                x: 3,
                y: 2,
            }],
        });
        let seam_reason = plan.explain_node(PipelineNode::Seam).unwrap();
        assert!(seam_reason.contains("mask edit"));
        assert!(seam_reason.contains("tile-scoped"));
        let lines = plan.explain();
        assert!(lines.iter().any(|l| l.contains("RenderPreview")));
    }

    #[test]
    fn recompute_sequence_counts_follow_expected_dependency_graph() {
        let edits = vec![
            EditKind::Masks,
            EditKind::Patches,
            EditKind::Crop,
            EditKind::ControlPoints,
        ];
        let mut counts: BTreeSet<PipelineNode> = BTreeSet::new();
        for edit in edits {
            let plan = InvalidationPlan::from_edit(EditEvent {
                kind: edit,
                dirty_tiles: Vec::new(),
            });
            for n in plan.nodes {
                counts.insert(n);
            }
        }

        assert!(counts.contains(&PipelineNode::RenderPreview));
        assert!(counts.contains(&PipelineNode::Seam));
        assert!(counts.contains(&PipelineNode::BundleAdjust));
        assert!(counts.contains(&PipelineNode::Observations));
    }
}

#[cfg(test)]
mod ladder_tests {
    use super::*;

    #[test]
    fn default_pyramid_is_a_power_of_two_ladder() {
        assert!(PreviewPyramid::default().is_power_of_two_ladder());
        let custom = PreviewPyramid {
            levels: vec![
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 8,
                    tile_size: 256,
                },
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 4,
                    tile_size: 256,
                },
            ],
        };
        assert!(custom.is_power_of_two_ladder());
    }

    #[test]
    fn non_power_of_two_ladder_is_detected() {
        let odd = PreviewPyramid {
            levels: vec![
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 6,
                    tile_size: 256,
                },
                PyramidLevel {
                    scale_num: 1,
                    scale_den: 4,
                    tile_size: 256,
                },
            ],
        };
        assert!(!odd.is_power_of_two_ladder());
    }
}
