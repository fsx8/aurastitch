use aurastitch_storage::vchunk::{ChunkPlan, VChunkError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderChunk {
    pub tile_x0: u32,
    pub tile_y0: u32,
    pub tile_w: u32,
    pub tile_h: u32,
    pub work_x0: u32,
    pub work_y0: u32,
    pub work_w: u32,
    pub work_h: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderChunkSchedule {
    full_w: u32,
    full_h: u32,
    halo: u32,
    upper_halo: Option<(u32, u32)>,
    tile: u32,
    plan: ChunkPlan,
}

impl RenderChunkSchedule {
    pub fn new(full_w: u32, full_h: u32, tile: u32, halo: u32) -> Result<Self, VChunkError> {
        let eff_tile = tile.max(1);
        Ok(Self {
            full_w,
            full_h,
            halo,
            upper_halo: None,
            tile: eff_tile,
            plan: ChunkPlan::new(full_w, full_h, eff_tile)?,
        })
    }

    pub fn with_pixel_budget(
        full_w: u32,
        full_h: u32,
        tile: u32,
        halo: u32,
        max_work_pixels: u64,
    ) -> Result<Self, VChunkError> {
        let eff_tile = tile.max(1);
        let span = (eff_tile as u64).saturating_add((halo as u64).saturating_mul(2));
        let budget_rows = max_work_pixels / span;
        let band_h = budget_rows.min(eff_tile as u64).max(1) as u32;
        Ok(Self {
            full_w,
            full_h,
            halo,
            upper_halo: None,
            tile: eff_tile,
            plan: ChunkPlan::new(full_w, full_h, band_h)?,
        })
    }

    pub fn dims(&self) -> (u32, u32) {
        (self.full_w, self.full_h)
    }

    pub fn halo(&self) -> u32 {
        self.upper_halo.map_or(self.halo, |(halo, _)| halo)
    }

    /// Retain the expanded work rectangle for every tile whose expanded
    /// context intersects rows before `end_y`. The tile layout is unchanged.
    pub(crate) fn with_upper_halo(mut self, halo: u32, end_y: u32) -> Self {
        if halo > self.halo && end_y > 0 {
            self.upper_halo = Some((halo, end_y));
        }
        self
    }

    pub fn tile(&self) -> u32 {
        self.tile
    }

    pub fn len(&self) -> u64 {
        let cols = (self.full_w as u64).div_ceil(self.tile as u64);
        self.plan.len().saturating_mul(cols)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn chunks(&self) -> impl Iterator<Item = RenderChunk> + '_ {
        let full_w = self.full_w;
        let full_h = self.full_h;
        let tile = self.tile;
        self.plan.chunks().flat_map(move |band| {
            let halo = match self.upper_halo {
                Some((halo, end_y)) if band.y0.saturating_sub(halo) < end_y => halo,
                _ => self.halo,
            };
            let cols = (full_w as u64).div_ceil(tile as u64);
            (0..cols).map(move |cx| {
                let x0 = (cx as u32).saturating_mul(tile);
                let tw = (full_w - x0).min(tile);
                let th = band.h;
                let work_x0 = x0.saturating_sub(halo);
                let work_y0 = band.y0.saturating_sub(halo);
                let work_x1 = (x0 + tw).saturating_add(halo).min(full_w);
                let work_y1 = (band.y0 + th).saturating_add(halo).min(full_h);
                RenderChunk {
                    tile_x0: x0,
                    tile_y0: band.y0,
                    tile_w: tw,
                    tile_h: th,
                    work_x0,
                    work_y0,
                    work_w: (work_x1 - work_x0).max(1),
                    work_h: (work_y1 - work_y0).max(1),
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurastitch_storage::vchunk::VChunkError;

    fn reference_old_loop(full_w: u32, full_h: u32, tile: u32, halo: u32) -> Vec<RenderChunk> {
        let tile = tile.max(1);
        let mut out = Vec::new();
        let mut y0 = 0u32;
        while y0 < full_h {
            let mut x0 = 0u32;
            while x0 < full_w {
                let tw = (full_w - x0).min(tile);
                let th = (full_h - y0).min(tile);
                let work_x0 = x0.saturating_sub(halo);
                let work_y0 = y0.saturating_sub(halo);
                let work_x1 = (x0 + tw).saturating_add(halo).min(full_w);
                let work_y1 = (y0 + th).saturating_add(halo).min(full_h);
                out.push(RenderChunk {
                    tile_x0: x0,
                    tile_y0: y0,
                    tile_w: tw,
                    tile_h: th,
                    work_x0,
                    work_y0,
                    work_w: (work_x1 - work_x0).max(1),
                    work_h: (work_y1 - work_y0).max(1),
                });
                x0 += tw;
            }
            y0 += (full_h - y0).min(tile);
        }
        out
    }

    fn parity_cases() -> Vec<(u32, u32, u32, u32)> {
        vec![
            (513, 257, 128, 0),
            (513, 257, 128, 8),
            (513, 257, 128, 64),
            (97, 49, 32, 8),
            (64, 64, 64, 0),
            (100, 7, 30, 3),
        ]
    }

    #[test]
    fn schedule_matches_old_while_loop_reference() {
        for (w, h, tile, halo) in parity_cases() {
            let sched = RenderChunkSchedule::new(w, h, tile, halo).unwrap();
            let got: Vec<RenderChunk> = sched.chunks().collect();
            let want = reference_old_loop(w, h, tile, halo);
            assert_eq!(got, want, "case {w}x{h} tile={tile} halo={halo}");
        }
    }

    #[test]
    fn expanded_halo_applies_only_to_work_that_reaches_upper_rows() {
        let narrow = RenderChunkSchedule::new(91, 151, 32, 4).unwrap();
        let wide = RenderChunkSchedule::new(91, 151, 32, 12).unwrap();
        let mixed = narrow.with_upper_halo(12, 53);
        assert_eq!(mixed.halo(), 12);
        assert_eq!(mixed.len(), narrow.len());
        for ((actual, base), expanded) in mixed.chunks().zip(narrow.chunks()).zip(wide.chunks()) {
            // The band at row 64 still reads row 52 in its extended context.
            assert_eq!(actual, if base.tile_y0 <= 64 { expanded } else { base });
        }
        assert!(narrow.with_upper_halo(12, 0).chunks().eq(narrow.chunks()));
    }

    #[test]
    fn tile_rects_cover_output_exactly_once() {
        for (w, h, tile, halo) in parity_cases() {
            let sched = RenderChunkSchedule::new(w, h, tile, halo).unwrap();
            let mut touched = vec![false; (w as usize) * (h as usize)];
            let mut area = 0u64;
            for c in sched.chunks() {
                assert!(c.tile_w > 0 && c.tile_h > 0);
                for y in c.tile_y0..c.tile_y0 + c.tile_h {
                    for x in c.tile_x0..c.tile_x0 + c.tile_w {
                        let idx = (y as usize) * (w as usize) + (x as usize);
                        assert!(!touched[idx], "double coverage at ({x}, {y})");
                        touched[idx] = true;
                        area += 1;
                    }
                }
            }
            assert_eq!(area, (w as u64) * (h as u64));
            assert!(touched.iter().all(|&t| t), "uncovered pixel in {w}x{h}");
        }
    }

    #[test]
    fn work_rects_contain_tiles_and_clamp_to_output() {
        for (w, h, tile, halo) in parity_cases() {
            let sched = RenderChunkSchedule::new(w, h, tile, halo).unwrap();
            for c in sched.chunks() {
                assert!(c.work_x0 <= c.tile_x0);
                assert!(c.work_y0 <= c.tile_y0);
                assert!(c.work_x0 + c.work_w >= c.tile_x0 + c.tile_w);
                assert!(c.work_y0 + c.work_h >= c.tile_y0 + c.tile_h);
                assert!(c.work_x0 + c.work_w <= w);
                assert!(c.work_y0 + c.work_h <= h);
                let expand = |t0: u32, tw: u32, limit: u32| {
                    let start = t0.saturating_sub(halo);
                    let end = (t0 + tw).saturating_add(halo).min(limit);
                    (start, end - start)
                };
                let (wx, ww) = expand(c.tile_x0, c.tile_w, w);
                let (wy, wh) = expand(c.tile_y0, c.tile_h, h);
                assert_eq!((c.work_x0, c.work_w), (wx, ww));
                assert_eq!((c.work_y0, c.work_h), (wy, wh));
                if c.tile_x0 >= halo && c.tile_x0 + c.tile_w + halo <= w {
                    assert_eq!(c.work_w, c.tile_w + 2 * halo);
                }
                if c.tile_y0 >= halo && c.tile_y0 + c.tile_h + halo <= h {
                    assert_eq!(c.work_h, c.tile_h + 2 * halo);
                }
            }
        }
    }

    #[test]
    fn pixel_budget_reduces_band_height_and_is_advisory() {
        let bands = |sched: &RenderChunkSchedule| {
            sched
                .chunks()
                .filter(|c| c.tile_x0 == 0)
                .map(|c| (c.tile_y0, c.tile_h))
                .collect::<Vec<_>>()
        };

        let sched = RenderChunkSchedule::with_pixel_budget(100, 100, 32, 4, u64::MAX).unwrap();
        assert_eq!(bands(&sched), vec![(0, 32), (32, 32), (64, 32), (96, 4)]);

        let span = 32u64 + 2 * 4;
        let sched = RenderChunkSchedule::with_pixel_budget(100, 100, 32, 4, span * 10).unwrap();
        assert_eq!(
            bands(&sched),
            (0..10).map(|i| (i * 10, 10)).collect::<Vec<_>>()
        );

        let sched = RenderChunkSchedule::with_pixel_budget(100, 100, 32, 4, span * 32).unwrap();
        assert_eq!(bands(&sched), vec![(0, 32), (32, 32), (64, 32), (96, 4)]);

        let sched = RenderChunkSchedule::with_pixel_budget(100, 100, 32, 4, 0).unwrap();
        let all: Vec<RenderChunk> = sched.chunks().collect();
        assert_eq!(bands(&sched), (0..100).map(|i| (i, 1)).collect::<Vec<_>>());
        assert_eq!(all.len(), 100 * 4);
        for c in &all {
            assert_eq!(c.tile_w, (100 - c.tile_x0).min(32));
            assert_eq!(c.tile_h, 1);
        }

        let sched = RenderChunkSchedule::with_pixel_budget(7, 5, 32, 0, 3).unwrap();
        assert_eq!(bands(&sched), vec![(0, 1), (1, 1), (2, 1), (3, 1), (4, 1)]);
    }

    #[test]
    fn schedules_iterate_identically() {
        for (w, h, tile, halo) in parity_cases() {
            let a = RenderChunkSchedule::new(w, h, tile, halo).unwrap();
            let b = RenderChunkSchedule::new(w, h, tile, halo).unwrap();
            let va: Vec<RenderChunk> = a.chunks().collect();
            let vb: Vec<RenderChunk> = b.chunks().collect();
            assert_eq!(va, vb);
            assert_eq!(a.len() as usize, va.len());
            assert_eq!(b.len() as usize, vb.len());
            assert!(!a.is_empty());
            assert_eq!(a.dims(), (w, h));
            assert_eq!(a.halo(), halo);
            assert_eq!(a.tile(), tile.max(1));
            assert_eq!(a, b);
        }
    }

    #[test]
    fn invalid_inputs_surface_vchunk_errors() {
        assert_eq!(
            RenderChunkSchedule::new(0, 10, 8, 0).unwrap_err(),
            VChunkError::InvalidDims { w: 0, h: 10 }
        );
        assert_eq!(
            RenderChunkSchedule::new(10, 0, 8, 0).unwrap_err(),
            VChunkError::InvalidDims { w: 10, h: 0 }
        );
        assert_eq!(
            RenderChunkSchedule::with_pixel_budget(10, 0, 8, 0, 1000).unwrap_err(),
            VChunkError::InvalidDims { w: 10, h: 0 }
        );
    }
}
