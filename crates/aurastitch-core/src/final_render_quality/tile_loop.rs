//! Runs the tiles of a render, one after the other or on a pool of workers.

use std::sync::Mutex;

use crate::fill::area::HoleAreaStaging;
use crate::Error;

use super::context::TileLoopCtx;
use super::detail_pass::{assemble_detail_rect, assemble_detail_window, detail_pass_b_units};
use super::gpu_stages::{gpu_stage_failed, GpuShared};
use super::gradient_pass::GradientTileShared;
use super::output::{finish_tile_rgba8, QualityOutput, TileWindow};
use super::tile::render_tile_rgba8;
use super::tiling::{RenderTileId, TileGrid, TileSelection};
use super::warp_cache::WarpBlockCache;

/// A one-thread rayon pool on the calling thread: parallel iterators run
/// inside its `install` execute inline, without the shared pool.
fn inline_rayon_pool() -> Option<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .use_current_thread()
        .build()
        .ok()
}

/// Where the tiles go; every lock is held only for short copies.
pub(super) struct TileSinks<'o, 'h> {
    pub(super) out: Mutex<QualityOutput<'o>>,
    pub(super) gradient: Option<Mutex<GradientTileShared>>,
    pub(super) holes: Option<Mutex<&'h mut HoleAreaStaging>>,
}

/// A caller's `(tiles completed, tiles scheduled)` callback; it stays on the
/// calling thread.
pub(super) type TileProgress<'p> = Option<&'p mut dyn FnMut(usize, usize)>;

/// What the tile loop did, for the diagnostics.
pub(super) struct TileLoopOutcome {
    /// The output holds tiles that a GPU stage worked on.
    pub(super) used_gpu: bool,
    /// A GPU stage failed and the pool rendered every tile again on the CPU.
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(super) cpu_rerun: bool,
    /// Tiles rendered without any GPU stage; `None` when one was active.
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(super) cpu_tiles: Option<usize>,
}

/// The tile loop. Both drivers call the same per-tile function, so a tile's
/// bytes are identical either way.
pub(super) struct TileLoop<'a, 'o, 'h> {
    pub(super) ctx: &'a TileLoopCtx<'a>,
    pub(super) grid: &'a TileGrid,
    pub(super) order: &'a [RenderTileId],
    pub(super) sinks: &'a TileSinks<'o, 'h>,
    pub(super) workers: usize,
    /// Pixels of all source images together.
    pub(super) source_pixels: u64,
    pub(super) cancel: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    pub(super) progress_total: usize,
}

impl TileLoop<'_, '_, '_> {
    pub(super) fn run(
        &self,
        selection: &TileSelection<'_>,
        gpu: Option<&GpuShared<'_, '_>>,
        progress: &mut TileProgress<'_>,
    ) -> Result<TileLoopOutcome, Error> {
        // 0 means the legacy sequential loop; the pool size is also capped at
        // the deliberate constant so a struct built directly by an SDK/cabi
        // consumer can never spawn an unbounded pool (each worker multiplies
        // the per-tile working set). Values 1..=CAP are unchanged.
        if self.workers > 1 {
            self.run_pool(selection, gpu, progress)
        } else {
            self.run_sequential(selection, gpu, progress)
        }
    }

    fn run_pool(
        &self,
        selection: &TileSelection<'_>,
        gpu: Option<&GpuShared<'_, '_>>,
        progress: &mut TileProgress<'_>,
    ) -> Result<TileLoopOutcome, Error> {
        // One pre-dispatched tile list with the bounds and tile-filter
        // checks applied once here (the filter is a caller `&dyn Fn` and
        // must not run on workers). Workers pull indices from an atomic;
        // per-tile results are pure, so tile ORDER never influences output
        // bytes, diagnostics counters or progress VALUES (the counter is
        // monotonic and truthful: it reports completed tiles).
        //
        // GPU stages run inside the pool (ADR-0038 addendum 2026-12-07):
        // the first dispatched tile renders alone on the calling thread
        // (it is the tile the GPU warp parity gate checks, as in the
        // sequential loop), then the workers share the GPU state. If any
        // GPU stage fails, the pool stops and every tile is rendered
        // again on the CPU, so the output is all-GPU or all-CPU per stage
        // and never depends on which tiles ran before the failure.
        let dispatch: Vec<usize> = self
            .order
            .iter()
            .enumerate()
            .filter(|(_, tid)| selection.renders(tid))
            .map(|(index, _)| index)
            .collect();
        let (tiles, used_gpu) = self.pool_pass(&dispatch, gpu, progress)?;
        let cpu_rerun = gpu_stage_failed(gpu);
        let cpu_tiles = if gpu.is_none() {
            Some(tiles)
        } else if cpu_rerun {
            tracing::warn!(
                    "a gpu stage failed during the parallel render; rendering every tile again on the CPU"
                );
            Some(self.pool_pass(&dispatch, None, progress)?.0)
        } else {
            None
        };
        Ok(TileLoopOutcome {
            used_gpu: used_gpu && !cpu_rerun,
            cpu_rerun,
            cpu_tiles,
        })
    }

    /// One pass over the dispatch; returns (tiles rendered, any tile used a
    /// GPU stage).
    ///
    /// The caller-owned `progress` (`&mut dyn FnMut`) stays on
    /// the calling thread. `cancel` is `&(dyn Fn + Send + Sync)` and
    /// is polled on every pull attempt by whichever worker pulls it:
    /// once per dispatched tile, plus one final attempt per worker
    /// when the dispatch is exhausted. Callers that need a strict
    /// call-count contract should pass `render_threads = 1`.
    fn pool_pass(
        &self,
        dispatch: &[usize],
        gpu: Option<&GpuShared<'_, '_>>,
        progress: &mut TileProgress<'_>,
    ) -> Result<(usize, bool), Error> {
        let Self {
            ctx,
            grid,
            order,
            sinks,
            workers,
            source_pixels,
            cancel,
            progress_total,
        } = *self;
        let next_index = std::sync::atomic::AtomicUsize::new(0);
        let tiles_done = std::sync::atomic::AtomicUsize::new(0);
        let any_gpu = std::sync::atomic::AtomicBool::new(false);
        let cancel_hit = std::sync::atomic::AtomicBool::new(false);
        let stop_flag = std::sync::atomic::AtomicBool::new(false);
        let first_error: std::sync::Mutex<Option<Error>> = std::sync::Mutex::new(None);
        let warp_cache = WarpBlockCache::for_pass(
            ctx.out_w,
            ctx.out_h,
            ctx.seam_reach.map(|reach| reach.mean_images()),
            source_pixels,
            dispatch.iter().map(|&slot| {
                let tid = order[slot];
                let chunk = grid.chunk(&tid);
                (chunk.work_x0, chunk.work_y0, chunk.work_w, chunk.work_h)
            }),
        );
        let render_one = |slot: usize| -> Result<bool, Error> {
            let tid = order[slot];
            let chunk = grid.chunk(&tid);
            render_tile_rgba8(
                ctx,
                &sinks.out,
                sinks.gradient.as_ref(),
                sinks.holes.as_ref(),
                gpu,
                tid,
                chunk,
                warp_cache.as_ref(),
            )
        };
        let record = |res: Result<bool, Error>| match res {
            Ok(used) => {
                tiles_done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if used {
                    any_gpu.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if gpu_stage_failed(gpu) {
                    stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Err(e) => {
                stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                let mut q = first_error.lock().expect("tile error mutex poisoned");
                if q.is_none() {
                    *q = Some(e);
                }
            }
        };
        let pull_slot = || -> Option<usize> {
            if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            if cancel.is_some_and(|c| c()) {
                cancel_hit.store(true, std::sync::atomic::Ordering::Relaxed);
                return None;
            }
            let index = next_index.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            dispatch.get(index).copied()
        };
        // A pool that already fills the cores runs each tile's
        // nested parallel loops inline on its own worker thread
        // (2026-12-09: the shared rayon pool cost 5-7% there); fewer,
        // wider tiles (`wide_halo_tile_size`) share the rayon pool.
        let inline_nested = workers >= std::thread::available_parallelism().map_or(1, |n| n.get());
        let render_tile = |pool: &Option<rayon::ThreadPool>, slot| match pool {
            Some(pool) => pool.install(|| render_one(slot)),
            None => render_one(slot),
        };
        let tile_pool = || inline_nested.then(inline_rayon_pool).flatten();
        let worker = || {
            let pool = tile_pool();
            while let Some(slot) = pull_slot() {
                record(render_tile(&pool, slot));
            }
        };
        // Drained counts stay strictly below the scheduled total:
        // the caller's stage move owns that final transition.
        let drained = || {
            tiles_done
                .load(std::sync::atomic::Ordering::Relaxed)
                .min(progress_total.saturating_sub(1))
        };
        // GPU passes: the first tile renders alone (warp parity gate).
        if gpu.is_some() {
            if let Some(cb) = progress.as_mut() {
                cb(drained(), progress_total);
            }
            if let Some(slot) = pull_slot() {
                record(render_one(slot));
            }
        }
        std::thread::scope(|scope| {
            for _ in 1..workers {
                scope.spawn(worker);
            }
            // The calling thread joins the pool as one worker and
            // carries the caller-owned progress plumbing.
            let pool = tile_pool();
            loop {
                if let Some(cb) = progress.as_mut() {
                    cb(drained(), progress_total);
                }
                let Some(slot) = pull_slot() else {
                    break;
                };
                record(render_tile(&pool, slot));
            }
        });
        if cancel_hit.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        if let Some(e) = first_error.into_inner().expect("tile error mutex poisoned") {
            return Err(e);
        }
        Ok((
            tiles_done.load(std::sync::atomic::Ordering::Relaxed),
            any_gpu.load(std::sync::atomic::Ordering::Relaxed),
        ))
    }

    /// The loop for one worker.
    fn run_sequential(
        &self,
        selection: &TileSelection<'_>,
        gpu: Option<&GpuShared<'_, '_>>,
        progress: &mut TileProgress<'_>,
    ) -> Result<TileLoopOutcome, Error> {
        let Self {
            ctx,
            grid,
            order,
            sinks,
            source_pixels,
            cancel,
            progress_total,
            ..
        } = *self;
        let mut progress_done: usize = 0;
        let mut used_gpu = false;
        let sequential_chunk = |tid: &RenderTileId| selection.renders(tid).then(|| grid.chunk(tid));
        let warp_cache = WarpBlockCache::for_pass(
            ctx.out_w,
            ctx.out_h,
            ctx.seam_reach.map(|reach| reach.mean_images()),
            source_pixels,
            order.iter().filter_map(|tid| {
                sequential_chunk(tid)
                    .map(|chunk| (chunk.work_x0, chunk.work_y0, chunk.work_w, chunk.work_h))
            }),
        );
        for tid in order {
            if cancel.is_some_and(|c| c()) {
                return Err(Error::Cancelled);
            }
            let Some(chunk) = sequential_chunk(tid) else {
                continue;
            };
            // Report before starting the tile so the count reflects completed work
            // (the last tile's completion is reported by the caller moving on).
            if let Some(cb) = progress.as_mut() {
                cb(progress_done, progress_total);
            }
            progress_done += 1;
            used_gpu |= render_tile_rgba8(
                ctx,
                &sinks.out,
                sinks.gradient.as_ref(),
                sinks.holes.as_ref(),
                gpu,
                *tid,
                chunk,
                warp_cache.as_ref(),
            )?;
        }
        Ok(TileLoopOutcome {
            used_gpu,
            cpu_rerun: false,
            cpu_tiles: gpu.is_none().then_some(progress_done),
        })
    }

    /// Two-pass RAW detail, pass B: filter + output stages per written
    /// tile over the stored composite (CPU; per-tile results are pure, so
    /// worker order never changes bytes).
    pub(super) fn run_detail_pass(
        &self,
        selection: &TileSelection<'_>,
        tile: u32,
        support: u32,
        progress: &mut TileProgress<'_>,
    ) -> Result<(), Error> {
        let Self {
            ctx,
            grid,
            order,
            sinks,
            workers,
            cancel,
            progress_total,
            ..
        } = *self;
        let Some(store) = ctx.detail_store else {
            return Ok(());
        };
        let writes: Vec<RenderTileId> = order
            .iter()
            .filter(|tid| selection.writes(tid))
            .copied()
            .collect();
        let rendered = progress_total - writes.len();
        let units = detail_pass_b_units(&writes, grid.tiles_x, grid.tiles_y);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::atomic::AtomicUsize::new(0);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let cancel_hit = std::sync::atomic::AtomicBool::new(false);
        let first_error: std::sync::Mutex<Option<Error>> = std::sync::Mutex::new(None);
        let chunk_of = |tid: &RenderTileId| grid.chunk(tid);
        let finish_one = |unit: &[RenderTileId]| -> Result<(), Error> {
            if let [tid] = unit {
                let (mut window, win) = assemble_detail_window(
                    store,
                    ctx.out_w,
                    ctx.out_h,
                    tile,
                    chunk_of(tid),
                    support,
                )?;
                return finish_tile_rgba8(
                    ctx.params,
                    &sinks.out,
                    None,
                    &mut window.rgba,
                    &window.coverage,
                    win,
                    ctx.raw_detail_radius,
                    None,
                );
            }
            // A block of tiles shares one filter window: the filter's
            // output does not depend on the window (the same property
            // that makes it independent of the tile size), and the
            // support is paid once per block instead of once per tile.
            let x0 = unit.iter().map(|t| chunk_of(t).tile_x0).min().unwrap_or(0);
            let y0 = unit.iter().map(|t| chunk_of(t).tile_y0).min().unwrap_or(0);
            let x1 = unit
                .iter()
                .map(|t| chunk_of(t).tile_x0 + chunk_of(t).tile_w)
                .max()
                .unwrap_or(0);
            let y1 = unit
                .iter()
                .map(|t| chunk_of(t).tile_y0 + chunk_of(t).tile_h)
                .max()
                .unwrap_or(0);
            let (mut window, block) = assemble_detail_rect(
                store,
                ctx.out_w,
                ctx.out_h,
                tile,
                [x0, y0, x1 - x0, y1 - y0],
                support,
            )?;
            let view = crate::color::local_contrast::apply(
                &mut window.rgba,
                &window.coverage,
                block.work_w,
                block.work_h,
                ctx.raw_detail_radius,
                ctx.params.view_transform,
            );
            for tid in unit {
                let chunk = chunk_of(tid);
                let win = TileWindow {
                    crop_x: block.crop_x + (chunk.tile_x0 - x0),
                    crop_y: block.crop_y + (chunk.tile_y0 - y0),
                    x0: chunk.tile_x0,
                    y0: chunk.tile_y0,
                    tw: chunk.tile_w,
                    th: chunk.tile_h,
                    ..block
                };
                finish_tile_rgba8(
                    ctx.params,
                    &sinks.out,
                    None,
                    &mut window.rgba,
                    &window.coverage,
                    win,
                    ctx.raw_detail_radius,
                    Some(view),
                )?;
            }
            Ok(())
        };
        let pull = || -> Option<&[RenderTileId]> {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            if cancel.is_some_and(|c| c()) {
                cancel_hit.store(true, std::sync::atomic::Ordering::Relaxed);
                return None;
            }
            units
                .get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                .map(Vec::as_slice)
        };
        let run = |unit: &[RenderTileId]| match finish_one(unit) {
            Ok(()) => {
                done.fetch_add(unit.len(), std::sync::atomic::Ordering::Relaxed);
            }
            Err(e) => {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                let mut q = first_error.lock().expect("tile error mutex poisoned");
                if q.is_none() {
                    *q = Some(e);
                }
            }
        };
        std::thread::scope(|scope| {
            for _ in 1..workers {
                scope.spawn(|| {
                    while let Some(tid) = pull() {
                        run(tid);
                    }
                });
            }
            loop {
                if let Some(cb) = progress.as_mut() {
                    let finished = rendered + done.load(std::sync::atomic::Ordering::Relaxed);
                    cb(
                        finished.min(progress_total.saturating_sub(1)),
                        progress_total,
                    );
                }
                let Some(tid) = pull() else {
                    break;
                };
                run(tid);
            }
        });
        if cancel_hit.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        if let Some(e) = first_error.into_inner().expect("tile error mutex poisoned") {
            return Err(e);
        }
        Ok(())
    }
}
