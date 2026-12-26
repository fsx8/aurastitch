//! The second pass of RAW-detail renders: stores the composite of every tile,
//! then filters it with its neighbours.

use std::collections::BTreeMap;

use crate::Error;

use super::output::TileWindow;
use super::tiling::RenderTileId;

/// Two-pass RAW-detail render (the local-contrast view transform). Pass A
/// renders every needed tile with the blend halos only and stores the
/// committed crop of its linear composite here; pass B assembles each output
/// tile plus the filter's support from the stored neighbours, then runs the
/// filter, encode and write. The single-pass form re-rendered (warp, sample,
/// blend) the whole support around every tile: ~6x the committed area on
/// RAW sets.
pub(super) struct DetailComposite {
    pub(super) tiles: Vec<std::sync::Mutex<Option<ComposedTile>>>,
}

impl DetailComposite {
    /// An empty store with a slot for every tile of `needed`.
    pub(super) fn new(needed: &[bool]) -> Self {
        Self {
            tiles: needed.iter().map(|_| std::sync::Mutex::new(None)).collect(),
        }
    }
}

/// One tile's committed composite (tile-sized, row-major).
pub(super) struct ComposedTile {
    pub(super) rgba: Vec<f32>,
    pub(super) coverage: Vec<u8>,
}

/// Peak bytes the two-pass store may hold; larger renders keep the
/// single-pass form (its memory does not grow with the canvas).
const DETAIL_COMPOSITE_BUDGET_BYTES: u64 = 2 << 30;

#[cfg(test)]
thread_local! {
    /// Tests: force the single-pass form to compare it with the two-pass one.
    pub(super) static DETAIL_FORCE_SINGLE_PASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn detail_composite_budget() -> u64 {
    #[cfg(test)]
    if DETAIL_FORCE_SINGLE_PASS.with(std::cell::Cell::get) {
        return 0;
    }
    DETAIL_COMPOSITE_BUDGET_BYTES
}

/// Bytes per stored composite pixel: RGBA f32, coverage, sky-edge field.
pub(super) const DETAIL_COMPOSITE_PIXEL_BYTES: u64 = 16 + 1 + 4;

/// Tiles pass A must render: every tile within the filter's reach of a
/// tile pass B writes. Tile rectangles are the fixed `tile`-grid cells, so
/// this needs no schedule (the schedule depends on the halo).
pub(super) fn detail_pass_a_tiles(
    out_w: u32,
    out_h: u32,
    tile: u32,
    support: u32,
    writes: impl Fn(u32, u32) -> bool,
) -> Vec<bool> {
    let tiles_x = out_w.div_ceil(tile).max(1);
    let tiles_y = out_h.div_ceil(tile).max(1);
    let reach = support.div_ceil(tile);
    let mut needed = vec![false; (tiles_x * tiles_y) as usize];
    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            if !writes(tx, ty) {
                continue;
            }
            for ny in ty.saturating_sub(reach)..(ty + reach + 1).min(tiles_y) {
                for nx in tx.saturating_sub(reach)..(tx + reach + 1).min(tiles_x) {
                    needed[(ny * tiles_x + nx) as usize] = true;
                }
            }
        }
    }
    needed
}

/// The tiles pass A must render, or `None` when their composite does not fit the
/// budget.
pub(super) fn detail_pass_a_selection(
    out_w: u32,
    out_h: u32,
    tile: u32,
    support: u32,
    tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
) -> Option<Vec<bool>> {
    let needed = detail_pass_a_tiles(out_w, out_h, tile, support, |tx, ty| {
        let (x0, y0) = (tx * tile, ty * tile);
        let (tw, th) = (tile.min(out_w - x0), tile.min(out_h - y0));
        tile_filter.is_none_or(|f| f(x0, y0, tw, th))
    });
    let tiles_x = out_w.div_ceil(tile).max(1);
    let pixels: u64 = needed
        .iter()
        .enumerate()
        .filter(|(_, &n)| n)
        .map(|(i, _)| {
            let (tx, ty) = (i as u32 % tiles_x, i as u32 / tiles_x);
            let tw = tile.min(out_w - tx * tile);
            let th = tile.min(out_h - ty * tile);
            u64::from(tw) * u64::from(th)
        })
        .sum();
    (pixels.saturating_mul(DETAIL_COMPOSITE_PIXEL_BYTES) <= detail_composite_budget())
        .then_some(needed)
}

/// Copy a tile's committed crop of the composite into the two-pass store.
#[allow(clippy::too_many_arguments)]
pub(super) fn store_composed_tile(
    store: &DetailComposite,
    index: usize,
    rgba: &[f32],
    coverage: &[u8],
    work_w: u32,
    crop_x: u32,
    crop_y: u32,
    tw: u32,
    th: u32,
) {
    let (ww, cx, cy, tw, th) = (
        work_w as usize,
        crop_x as usize,
        crop_y as usize,
        tw as usize,
        th as usize,
    );
    let rows = || (0..th).map(|r| (cy + r) * ww + cx);
    let tile = ComposedTile {
        rgba: rows()
            .flat_map(|p| rgba[p * 4..(p + tw) * 4].iter().copied())
            .collect(),
        coverage: rows()
            .flat_map(|p| coverage[p..p + tw].iter().copied())
            .collect(),
    };
    *store.tiles[index]
        .lock()
        .expect("detail composite mutex poisoned") = Some(tile);
}

/// Pass B work units: each complete 2x2 block of written tiles shares one
/// filter window (the support around a 2048 px block costs ~1.7x less per
/// pixel than around four 1024 px tiles); tiles of partial blocks (edge
/// remainders keep their blocks, but tile subsets and resumes may not) run
/// alone, so pass B never reads composite pass A did not render.
pub(super) fn detail_pass_b_units(
    writes: &[RenderTileId],
    tiles_x: u32,
    tiles_y: u32,
) -> Vec<Vec<RenderTileId>> {
    let block = |t: &RenderTileId| (t.tx / 2, t.ty / 2);
    let mut members: BTreeMap<(u32, u32), Vec<RenderTileId>> = BTreeMap::new();
    for tid in writes {
        members.entry(block(tid)).or_default().push(*tid);
    }
    let mut units = Vec::with_capacity(writes.len());
    let mut seen = std::collections::BTreeSet::new();
    for tid in writes {
        let key = block(tid);
        let cells =
            tiles_x.saturating_sub(2 * key.0).min(2) * tiles_y.saturating_sub(2 * key.1).min(2);
        let group = &members[&key];
        if group.len() as u32 == cells {
            if seen.insert(key) {
                units.push(group.clone());
            }
        } else {
            units.push(vec![*tid]);
        }
    }
    units
}

/// Pass B input for one output tile: the stored composite over the tile
/// plus `support` on each side (clamped to the canvas).
pub(super) fn assemble_detail_window(
    store: &DetailComposite,
    out_w: u32,
    out_h: u32,
    tile: u32,
    chunk: &crate::render::RenderChunk,
    support: u32,
) -> Result<(ComposedTile, TileWindow), Error> {
    let rect = [chunk.tile_x0, chunk.tile_y0, chunk.tile_w, chunk.tile_h];
    assemble_detail_rect(store, out_w, out_h, tile, rect, support)
}

/// [`assemble_detail_window`] over a rectangle `[x0, y0, w, h]` of whole
/// tiles; the returned window's crop is that rectangle.
pub(super) fn assemble_detail_rect(
    store: &DetailComposite,
    out_w: u32,
    out_h: u32,
    tile: u32,
    [x0, y0, rw, rh]: [u32; 4],
    support: u32,
) -> Result<(ComposedTile, TileWindow), Error> {
    let wx0 = x0.saturating_sub(support);
    let wy0 = y0.saturating_sub(support);
    let wx1 = (x0 + rw + support).min(out_w);
    let wy1 = (y0 + rh + support).min(out_h);
    let (ww, wh) = ((wx1 - wx0) as usize, (wy1 - wy0) as usize);
    let mut rgba = vec![0.0f32; ww * wh * 4];
    let mut coverage = vec![0u8; ww * wh];
    let tiles_x = out_w.div_ceil(tile).max(1);
    for ty in wy0 / tile..wy1.div_ceil(tile) {
        for tx in wx0 / tile..wx1.div_ceil(tile) {
            let guard = store.tiles[(ty * tiles_x + tx) as usize]
                .lock()
                .expect("detail composite mutex poisoned");
            let Some(t) = guard.as_ref() else {
                return Err(Error::InvalidControlPoints {
                    message: format!("raw detail pass: composite tile ({tx},{ty}) missing"),
                });
            };
            let (tx0, ty0) = (tx * tile, ty * tile);
            let tw = tile.min(out_w - tx0) as usize;
            let th = tile.min(out_h - ty0);
            for y in ty0.max(wy0)..(ty0 + th).min(wy1) {
                let xa = tx0.max(wx0);
                let xb = (tx0 + tw as u32).min(wx1);
                let src = (y - ty0) as usize * tw + (xa - tx0) as usize;
                let dst = (y - wy0) as usize * ww + (xa - wx0) as usize;
                let len = (xb - xa) as usize;
                rgba[dst * 4..(dst + len) * 4].copy_from_slice(&t.rgba[src * 4..(src + len) * 4]);
                coverage[dst..dst + len].copy_from_slice(&t.coverage[src..src + len]);
            }
        }
    }
    let win = TileWindow {
        work_w: ww as u32,
        work_h: wh as u32,
        crop_x: x0 - wx0,
        crop_y: y0 - wy0,
        x0,
        y0,
        tw: rw,
        th: rh,
    };
    Ok((ComposedTile { rgba, coverage }, win))
}
