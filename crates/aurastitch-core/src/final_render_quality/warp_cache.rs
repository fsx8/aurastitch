//! Warped canvas blocks that neighbouring tiles share.

use crate::Error;

use super::context::TileLoopCtx;
use super::warp::warp_rect_cpu;

/// Warped canvas blocks shared by the tiles of one render pass
/// (2026-12-09 render-speed work). A work tile overlaps its neighbours'
/// cores by its halo, so warping every tile directly warps most canvas
/// pixels two to three times. The cache warps each aligned block once
/// with [`warp_rect_cpu`] and copies the tiles out of the blocks; it
/// frees a block after the last tile that reads it.
pub(super) struct WarpBlockCache {
    size: u32,
    cols: u32,
    out_w: u32,
    out_h: u32,
    slots: Vec<std::sync::Mutex<Option<std::sync::Arc<WarpBlockSlot>>>>,
    users: Vec<std::sync::atomic::AtomicU32>,
    /// Whole-block image buffers of freed blocks, reused by later
    /// blocks: fresh allocations were faulted in page by page.
    free: std::sync::Mutex<Vec<WarpBlockImage>>,
    /// Bytes held by live blocks; past `LIVE_BUDGET` tiles warp their
    /// rect directly instead of creating blocks.
    live: std::sync::atomic::AtomicUsize,
}

#[derive(Default)]
struct WarpBlockSlot {
    /// Set by the first tile that starts warping the block.
    claimed: std::sync::atomic::AtomicBool,
    /// `None` when the warp failed; the error waits in `error` for the
    /// first tile that reads the block.
    block: std::sync::OnceLock<Option<WarpBlock>>,
    error: std::sync::Mutex<Option<Error>>,
}

#[derive(Default)]
struct WarpScratch {
    rgb: Vec<Vec<f32>>,
    weight: Vec<Vec<f32>>,
    valid: Vec<Vec<u8>>,
    donor: Vec<Vec<u8>>,
}

struct WarpBlock {
    coverage: Vec<u8>,
    images: Vec<Option<WarpBlockImage>>,
}

/// One image's warp outputs over the bounding box `(x0, y0, w, h)`
/// (canvas pixels) of its stored values in a block; every value outside
/// the box is zero, and images without a stored value are left out
/// (their tile buffers stay zero). Images that only clip a block keep a
/// small box, which matters on sets with many overlapping images.
struct WarpBlockImage {
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    rgb: Vec<f32>,
    weight: Vec<f32>,
    valid: Vec<u8>,
    donor: Vec<u8>,
}

impl WarpBlockImage {
    fn bytes(&self) -> usize {
        self.rgb.len() * 4 + self.weight.len() * 4 + self.valid.len() + self.donor.len()
    }
}

impl WarpBlockCache {
    const SIZE: u32 = 256;

    /// Estimated live-block bytes past which a pass warps its tiles
    /// directly. The scorecard sets peak at 0.03-1.14 GB; a 25-image set
    /// (12 images per pixel) peaked at 2.9 GB, and the memory pressure
    /// cost more than the shared warp saved (+25% wall).
    const ESTIMATE_LIMIT: f64 = 1_200.0 * 1_048_576.0;
    /// Backstop for a misestimate: past this many bytes of live blocks,
    /// tiles warp their rect directly instead of creating blocks.
    const LIVE_BUDGET: usize = 1_536 << 20;

    /// A cache for the work rects of the tiles this pass renders.
    pub(super) fn for_pass(
        out_w: u32,
        out_h: u32,
        images_per_pixel: Option<f64>,
        source_pixels: u64,
        rects: impl Iterator<Item = (u32, u32, u32, u32)>,
    ) -> Option<Self> {
        let size = Self::SIZE;
        let cols = out_w.div_ceil(size);
        let rows = out_h.div_ceil(size);
        let mut users = vec![0u32; (cols as usize) * (rows as usize)];
        let mut any = false;
        let (mut lx, mut ly, mut hx, mut hy, mut band) = (u32::MAX, u32::MAX, 0, 0, 0);
        for (x0, y0, w, h) in rects {
            if w == 0 || h == 0 {
                continue;
            }
            any = true;
            (lx, ly, hx, hy) = (lx.min(x0), ly.min(y0), hx.max(x0 + w), hy.max(y0 + h));
            band = band.max(h);
            for by in y0 / size..=(y0 + h - 1) / size {
                for bx in x0 / size..=(x0 + w - 1) / size {
                    users[(by * cols + bx) as usize] += 1;
                }
            }
        }
        if !any {
            return None;
        }
        // Live blocks: one band of work-tile rows across the rendered
        // area, times the images stored per pixel (estimated as source
        // pixels over that area; 17 bytes per stored sample). On the
        // scorecard this tracks the measured peak within -35%..+20%.
        let area = u64::from(hx - lx) * u64::from(hy - ly);
        let per_pixel =
            (source_pixels as f64 / area as f64).min(images_per_pixel.unwrap_or(f64::INFINITY));
        let estimate = f64::from(band + size) * f64::from(hx - lx) * per_pixel * 17.0;
        (estimate <= Self::ESTIMATE_LIMIT).then(|| Self {
            size,
            cols,
            out_w,
            out_h,
            slots: users.iter().map(|_| std::sync::Mutex::new(None)).collect(),
            users: users
                .into_iter()
                .map(std::sync::atomic::AtomicU32::new)
                .collect(),
            free: std::sync::Mutex::new(Vec::new()),
            live: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    fn slot(&self, index: usize) -> std::sync::Arc<WarpBlockSlot> {
        self.slots[index]
            .lock()
            .expect("warp block slot mutex poisoned")
            .get_or_insert_with(Default::default)
            .clone()
    }

    fn warp_block(&self, ctx: &TileLoopCtx<'_>, bx: u32, by: u32) -> Result<WarpBlock, Error> {
        let (x0, y0) = (bx * self.size, by * self.size);
        let (w, h) = (
            self.size.min(self.out_w - x0),
            self.size.min(self.out_h - y0),
        );
        let (n, px) = (ctx.n, (w as usize) * (h as usize));
        let full = (self.size as usize) * (self.size as usize);
        // Per-thread zeroed scratch, sized for a whole block: a fresh
        // allocation per block was faulted in page by page. The warp
        // runs serially here, so the borrow never re-enters.
        thread_local! {
            static SCRATCH: std::cell::RefCell<WarpScratch> =
                std::cell::RefCell::new(WarpScratch::default());
        }
        SCRATCH.with(|scratch| {
            let mut guard = scratch.borrow_mut();
            let scratch = &mut *guard;
            let donors = if ctx.gradient_post { n } else { 0 };
            if scratch.rgb.len() != n || scratch.donor.len() != donors {
                scratch.rgb = (0..n).map(|_| vec![0.0; full * 3]).collect();
                scratch.weight = (0..n).map(|_| vec![0.0; full]).collect();
                scratch.valid = (0..n).map(|_| vec![0; full]).collect();
                scratch.donor = (0..donors).map(|_| vec![0; full]).collect();
            }
            // Exact-length views: the band split sizes its last band
            // from the coverage length.
            let mut coverage = vec![0u8; px];
            let status = warp_rect_cpu(
                ctx,
                (x0, y0, w, h),
                &mut scratch.rgb,
                &mut scratch.weight,
                &mut scratch.valid,
                &mut coverage,
                &mut scratch.donor,
                false,
            );
            // Move out the bounding box of every image that stored a
            // value and re-zero it in the scratch; an image that stored
            // nothing is still all zero.
            let bw = w as usize;
            let images: Vec<Option<WarpBlockImage>> = (0..n)
                .map(|i| {
                    let rgb = &mut scratch.rgb[i][..px * 3];
                    let weight = &mut scratch.weight[i][..px];
                    let valid = &mut scratch.valid[i][..px];
                    let donor: &mut [u8] = match scratch.donor.get_mut(i) {
                        Some(donor) => &mut donor[..px],
                        None => &mut [],
                    };
                    let stored = |p: usize| {
                        rgb[3 * p..3 * p + 3].iter().any(|v| v.to_bits() != 0)
                            || weight[p].to_bits() != 0
                            || valid[p] != 0
                            || donor.get(p).is_some_and(|&v| v != 0)
                    };
                    let (mut lx, mut ly, mut hx, mut hy) = (usize::MAX, usize::MAX, 0, 0);
                    for y in 0..h as usize {
                        for x in 0..bw {
                            if stored(y * bw + x) {
                                lx = lx.min(x);
                                hx = hx.max(x);
                                ly = ly.min(y);
                                hy = hy.max(y);
                            }
                        }
                    }
                    if lx == usize::MAX {
                        return None;
                    }
                    let (iw, ih) = (hx - lx + 1, hy - ly + 1);
                    let mut image = self
                        .free
                        .lock()
                        .expect("warp block pool poisoned")
                        .pop()
                        .unwrap_or_else(|| WarpBlockImage {
                            x0: 0,
                            y0: 0,
                            w: 0,
                            h: 0,
                            rgb: Vec::new(),
                            weight: Vec::new(),
                            valid: Vec::new(),
                            donor: Vec::new(),
                        });
                    image.x0 = x0 + lx as u32;
                    image.y0 = y0 + ly as u32;
                    image.w = iw as u32;
                    image.h = ih as u32;
                    image.rgb.clear();
                    image.weight.clear();
                    image.valid.clear();
                    image.donor.clear();
                    for y in ly..=hy {
                        let row = y * bw + lx;
                        image.rgb.extend_from_slice(&rgb[3 * row..3 * (row + iw)]);
                        image.weight.extend_from_slice(&weight[row..row + iw]);
                        image.valid.extend_from_slice(&valid[row..row + iw]);
                        rgb[3 * row..3 * (row + iw)].fill(0.0);
                        weight[row..row + iw].fill(0.0);
                        valid[row..row + iw].fill(0);
                        if !donor.is_empty() {
                            image.donor.extend_from_slice(&donor[row..row + iw]);
                            donor[row..row + iw].fill(0);
                        }
                    }
                    Some(image)
                })
                .collect();
            let bytes = images
                .iter()
                .flatten()
                .map(|image: &WarpBlockImage| image.bytes())
                .sum::<usize>()
                + coverage.len();
            status?;
            self.live
                .fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
            Ok(WarpBlock { coverage, images })
        })
    }

    /// Count one tile off each block; free the blocks it read last.
    fn release(&self, blocks: &[(u32, u32)]) {
        for &(bx, by) in blocks {
            let index = (by * self.cols + bx) as usize;
            if self.users[index].fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
                let slot = self.slots[index]
                    .lock()
                    .expect("warp block slot mutex poisoned")
                    .take();
                // Every reader has dropped its handle by now.
                let block = slot
                    .and_then(|slot| std::sync::Arc::try_unwrap(slot).ok())
                    .and_then(|slot| slot.block.into_inner().flatten());
                if let Some(block) = block {
                    let bytes = block
                        .images
                        .iter()
                        .flatten()
                        .map(WarpBlockImage::bytes)
                        .sum::<usize>()
                        + block.coverage.len();
                    self.live
                        .fetch_sub(bytes, std::sync::atomic::Ordering::Relaxed);
                    self.free
                        .lock()
                        .expect("warp block pool poisoned")
                        .extend(block.images.into_iter().flatten());
                }
            }
        }
    }

    /// Fill the zeroed buffers of the work rect `(x0, y0, w, h)` from
    /// the blocks it overlaps, warping the blocks no tile has warped yet.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn fill(
        &self,
        ctx: &TileLoopCtx<'_>,
        (x0, y0, w, h): (u32, u32, u32, u32),
        image_tiles_rgb: &mut [Vec<f32>],
        weight_tiles: &mut [Vec<f32>],
        validity_tiles: &mut [Vec<u8>],
        coverage: &mut [u8],
        donor_valid: &mut [Vec<u8>],
    ) -> Result<(), Error> {
        use rayon::prelude::*;
        if w == 0 || h == 0 {
            return Ok(());
        }
        let size = self.size;
        let blocks: Vec<(u32, u32)> = (y0 / size..=(y0 + h - 1) / size)
            .flat_map(|by| (x0 / size..=(x0 + w - 1) / size).map(move |bx| (bx, by)))
            .collect();
        if self.live.load(std::sync::atomic::Ordering::Relaxed) > Self::LIVE_BUDGET {
            let result = warp_rect_cpu(
                ctx,
                (x0, y0, w, h),
                image_tiles_rgb,
                weight_tiles,
                validity_tiles,
                coverage,
                donor_valid,
                true,
            );
            self.release(&blocks);
            return result;
        }
        let slots: Vec<std::sync::Arc<WarpBlockSlot>> = blocks
            .iter()
            .map(|&(bx, by)| self.slot((by * self.cols + bx) as usize))
            .collect();
        let init = |slot: &WarpBlockSlot, (bx, by): (u32, u32)| {
            slot.block
                .get_or_init(|| match self.warp_block(ctx, bx, by) {
                    Ok(block) => Some(block),
                    Err(e) => {
                        *slot.error.lock().expect("warp block error mutex poisoned") = Some(e);
                        None
                    }
                });
        };
        // Warp the blocks no other tile has started, then wait for the
        // ones a neighbour is still warping.
        slots.par_iter().zip(&blocks).for_each(|(slot, &block)| {
            if !slot.claimed.swap(true, std::sync::atomic::Ordering::AcqRel) {
                init(slot, block);
            }
        });
        for (slot, &block) in slots.iter().zip(&blocks) {
            init(slot, block);
        }
        let result = (|| {
            let mut ready = Vec::with_capacity(slots.len());
            for (&(bx, by), slot) in blocks.iter().zip(&slots) {
                match slot.block.get().and_then(Option::as_ref) {
                    Some(block) => ready.push((bx, by, block)),
                    None => {
                        return Err(slot
                            .error
                            .lock()
                            .expect("warp block error mutex poisoned")
                            .take()
                            .unwrap_or_else(|| Error::InvalidControlPoints {
                                message: "warp of a shared canvas block failed".to_string(),
                            }))
                    }
                }
            }
            // Copy the overlap of each block with the work rect, row by
            // row: per-image buffers in parallel, then the coverage.
            // All-zero row segments are skipped: the tile buffers start
            // zeroed, and writing them would fault in pages the direct
            // warp never touches.
            // Copy rows of the box `(bx0, by0, bw, bh)` (canvas pixels,
            // `k` values per pixel) that fall inside the work rect.
            // "Zero" is all bits clear: a -0.0 is copied.
            trait Bits: Copy {
                fn is_clear(&self) -> bool;
            }
            impl Bits for f32 {
                fn is_clear(&self) -> bool {
                    self.to_bits() == 0
                }
            }
            impl Bits for u8 {
                fn is_clear(&self) -> bool {
                    *self == 0
                }
            }
            fn copy_box<T: Bits>(
                dst: &mut [T],
                src: &[T],
                (bx0, by0, bw, bh): (u32, u32, u32, u32),
                (x0, y0, w, h): (u32, u32, u32, u32),
                k: usize,
            ) {
                let (cx0, cy0) = (bx0.max(x0), by0.max(y0));
                let (cx1, cy1) = ((bx0 + bw).min(x0 + w), (by0 + bh).min(y0 + h));
                if cx0 >= cx1 {
                    return;
                }
                let len = (cx1 - cx0) as usize * k;
                for y in cy0..cy1 {
                    let s = (((y - by0) * bw + (cx0 - bx0)) as usize) * k;
                    let d = (((y - y0) * w + (cx0 - x0)) as usize) * k;
                    let src = &src[s..s + len];
                    if !src.iter().all(Bits::is_clear) {
                        dst[d..d + len].copy_from_slice(src);
                    }
                }
            }
            let rect = (x0, y0, w, h);
            let mut donor_rest = donor_valid.iter_mut();
            let per_image: Vec<_> = image_tiles_rgb
                .iter_mut()
                .zip(weight_tiles.iter_mut())
                .zip(validity_tiles.iter_mut())
                .map(|((rgb, weight), valid)| (rgb, weight, valid, donor_rest.next()))
                .enumerate()
                .collect();
            per_image
                .into_par_iter()
                .for_each(|(i, (rgb, weight, valid, mut donor))| {
                    for &(_, _, block) in &ready {
                        let Some(image) = &block.images[i] else {
                            continue;
                        };
                        let area = (image.x0, image.y0, image.w, image.h);
                        copy_box(rgb, &image.rgb, area, rect, 3);
                        copy_box(weight, &image.weight, area, rect, 1);
                        copy_box(valid, &image.valid, area, rect, 1);
                        if let Some(donor) = donor.as_mut() {
                            copy_box(donor, &image.donor, area, rect, 1);
                        }
                    }
                });
            for &(bx, by, block) in &ready {
                let (bx0, by0) = (bx * size, by * size);
                let area = (
                    bx0,
                    by0,
                    size.min(self.out_w - bx0),
                    size.min(self.out_h - by0),
                );
                copy_box(coverage, &block.coverage, area, rect, 1);
            }
            Ok(())
        })();
        drop(slots);
        self.release(&blocks);
        result
    }
}
