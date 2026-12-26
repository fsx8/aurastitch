use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use aurastitch_core::render::{TiledOutput, TiledOutputError, TiledOutputFlush, TiledOutputRgbF32};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderCheckpointV1 {
    pub version: u32,
    pub job_key: String,
    pub out_w: u32,
    pub out_h: u32,
    pub tile_size: u32,
    #[serde(default)]
    pub completed_tiles: Vec<u32>,
}

impl RenderCheckpointV1 {
    pub fn new(job_key: String, out_w: u32, out_h: u32, tile_size: u32) -> Self {
        Self {
            version: 1,
            job_key,
            out_w,
            out_h,
            tile_size,
            completed_tiles: Vec::new(),
        }
    }

    pub fn tiles_x(&self) -> u32 {
        let t = self.tile_size.max(1);
        self.out_w.div_ceil(t).max(1)
    }

    pub fn tiles_y(&self) -> u32 {
        let t = self.tile_size.max(1);
        self.out_h.div_ceil(t).max(1)
    }

    pub fn tile_index_for_xy(&self, x: u32, y: u32) -> u32 {
        let t = self.tile_size.max(1);
        let tx = x / t;
        let ty = y / t;
        ty.saturating_mul(self.tiles_x()).saturating_add(tx)
    }

    pub fn normalize(&mut self) {
        let set: BTreeSet<u32> = self.completed_tiles.iter().copied().collect();
        self.completed_tiles = set.iter().copied().collect();
    }

    /// Completed tiles are usable only alongside the complete raw backing store.
    /// A missing/truncated spill must restart all tiles, including those recorded
    /// as done before the backing file was lost.
    pub fn prepare_resume(&mut self, raw_path: &Path, bytes_per_pixel: u64) -> bool {
        let expected = u64::from(self.out_w)
            .checked_mul(u64::from(self.out_h))
            .and_then(|pixels| pixels.checked_mul(bytes_per_pixel));
        let usable = !self.completed_tiles.is_empty()
            && expected.is_some_and(|size| {
                size > 0
                    && std::fs::metadata(raw_path)
                        .is_ok_and(|meta| meta.is_file() && meta.len() == size)
            });
        if !usable {
            self.completed_tiles.clear();
        }
        usable
    }

    pub fn validate_basic(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.version == 1,
            "unsupported checkpoint version {}",
            self.version
        );
        anyhow::ensure!(
            !self.job_key.trim().is_empty(),
            "checkpoint job_key is empty"
        );
        anyhow::ensure!(
            self.out_w > 0 && self.out_h > 0,
            "checkpoint output dimensions are invalid"
        );
        anyhow::ensure!(self.tile_size > 0, "checkpoint tile_size is invalid");
        let total = self
            .tiles_x()
            .checked_mul(self.tiles_y())
            .ok_or_else(|| anyhow::anyhow!("checkpoint tile grid overflows"))?;
        for &idx in &self.completed_tiles {
            anyhow::ensure!(
                idx < total,
                "checkpoint completed tile index {idx} is out of range"
            );
        }
        Ok(())
    }
}

pub fn checkpoint_path_for_raw(raw_path: &Path) -> PathBuf {
    let mut s = raw_path.as_os_str().to_os_string();
    s.push(".ckpt.json");
    PathBuf::from(s)
}

pub fn load_checkpoint(path: &Path) -> anyhow::Result<Option<RenderCheckpointV1>> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes =
        std::fs::read(path).with_context(|| format!("read checkpoint {}", path.display()))?;
    let mut ckpt: RenderCheckpointV1 = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse checkpoint {}", path.display()))?;
    ckpt.normalize();
    ckpt.validate_basic()
        .with_context(|| format!("validate checkpoint {}", path.display()))?;
    Ok(Some(ckpt))
}

pub fn save_checkpoint_atomic(path: &Path, ckpt: &RenderCheckpointV1) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(ckpt)
        .with_context(|| format!("serialize checkpoint {}", path.display()))?;
    aurastitch_project::project_fs::write_file_atomic(path, &bytes, true)
        .with_context(|| format!("write checkpoint {}", path.display()))?;
    Ok(())
}

pub struct CheckpointingTiledOutput<'a, I>
where
    I: TiledOutput + TiledOutputFlush,
{
    inner: &'a mut I,
    checkpoint_path: PathBuf,
    ckpt: RenderCheckpointV1,
    completed: BTreeSet<u32>,
    flush_every_tiles: u32,
    pending: u32,
    #[cfg(test)]
    fail_after_tiles: Option<u32>,
    #[cfg(test)]
    wrote_tiles: u32,
}

impl<'a, I> CheckpointingTiledOutput<'a, I>
where
    I: TiledOutput + TiledOutputFlush,
{
    pub fn new(
        inner: &'a mut I,
        checkpoint_path: PathBuf,
        ckpt: RenderCheckpointV1,
        flush_every_tiles: u32,
    ) -> Self {
        let completed: BTreeSet<u32> = ckpt.completed_tiles.iter().copied().collect();
        Self {
            inner,
            checkpoint_path,
            ckpt,
            completed,
            flush_every_tiles: flush_every_tiles.max(1),
            pending: 0,
            #[cfg(test)]
            fail_after_tiles: None,
            #[cfg(test)]
            wrote_tiles: 0,
        }
    }

    pub fn completed_set(&self) -> &BTreeSet<u32> {
        &self.completed
    }

    pub fn checkpoint(&self) -> &RenderCheckpointV1 {
        &self.ckpt
    }

    pub fn flush(&mut self) -> anyhow::Result<()> {
        // Ensure output bytes are on disk before we persist progress.
        self.inner
            .flush()
            .map_err(|e| anyhow::anyhow!(e.to_string()))
            .context("flush tiled output")?;
        self.ckpt.completed_tiles = self.completed.iter().copied().collect();
        let mut out = self.ckpt.clone();
        out.normalize();
        save_checkpoint_atomic(&self.checkpoint_path, &out)?;
        self.pending = 0;
        Ok(())
    }

    #[cfg(test)]
    pub fn set_fail_after_tiles(&mut self, n: u32) {
        self.fail_after_tiles = Some(n);
    }
}

impl<'a, I> TiledOutput for CheckpointingTiledOutput<'a, I>
where
    I: TiledOutput + TiledOutputFlush,
{
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError> {
        self.inner.init(width, height)
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.inner.dimensions()
    }

    fn write_tile_rgba8(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), TiledOutputError> {
        self.inner.write_tile_rgba8(x, y, w, h, rgba)?;

        let idx = self.ckpt.tile_index_for_xy(x, y);
        self.completed.insert(idx);
        self.pending = self.pending.saturating_add(1);

        #[cfg(test)]
        {
            self.wrote_tiles = self.wrote_tiles.saturating_add(1);
            if self.fail_after_tiles.is_some_and(|n| self.wrote_tiles >= n) {
                // Flush what we have before failing to simulate crash-safe progress.
                let _ = self.flush();
                return Err(TiledOutputError::InvalidInput {
                    message: "simulated interrupt".to_string(),
                });
            }
        }

        if self.pending >= self.flush_every_tiles {
            self.flush().map_err(|e| TiledOutputError::InvalidInput {
                message: format!("checkpoint flush failed: {e:#}"),
            })?;
        }
        Ok(())
    }
}

pub struct CheckpointingTiledOutputRgbF32<'a, I>
where
    I: TiledOutputRgbF32 + TiledOutputFlush,
{
    inner: &'a mut I,
    checkpoint_path: PathBuf,
    ckpt: RenderCheckpointV1,
    completed: BTreeSet<u32>,
    flush_every_tiles: u32,
    pending: u32,
}

impl<'a, I> CheckpointingTiledOutputRgbF32<'a, I>
where
    I: TiledOutputRgbF32 + TiledOutputFlush,
{
    pub fn new(
        inner: &'a mut I,
        checkpoint_path: PathBuf,
        ckpt: RenderCheckpointV1,
        flush_every_tiles: u32,
    ) -> Self {
        let completed: BTreeSet<u32> = ckpt.completed_tiles.iter().copied().collect();
        Self {
            inner,
            checkpoint_path,
            ckpt,
            completed,
            flush_every_tiles: flush_every_tiles.max(1),
            pending: 0,
        }
    }

    pub fn completed_set(&self) -> &BTreeSet<u32> {
        &self.completed
    }

    pub fn checkpoint(&self) -> &RenderCheckpointV1 {
        &self.ckpt
    }

    pub fn flush(&mut self) -> anyhow::Result<()> {
        self.inner
            .flush()
            .map_err(|e| anyhow::anyhow!(e.to_string()))
            .context("flush tiled output")?;
        self.ckpt.completed_tiles = self.completed.iter().copied().collect();
        let mut out = self.ckpt.clone();
        out.normalize();
        save_checkpoint_atomic(&self.checkpoint_path, &out)?;
        self.pending = 0;
        Ok(())
    }
}

impl<'a, I> TiledOutputRgbF32 for CheckpointingTiledOutputRgbF32<'a, I>
where
    I: TiledOutputRgbF32 + TiledOutputFlush,
{
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError> {
        self.inner.init(width, height)
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.inner.dimensions()
    }

    fn write_tile_rgb_f32(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb_f32: &[f32],
    ) -> Result<(), TiledOutputError> {
        self.inner.write_tile_rgb_f32(x, y, w, h, rgb_f32)?;

        let idx = self.ckpt.tile_index_for_xy(x, y);
        self.completed.insert(idx);
        self.pending = self.pending.saturating_add(1);

        if self.pending >= self.flush_every_tiles {
            self.flush().map_err(|e| TiledOutputError::InvalidInput {
                message: format!("checkpoint flush failed: {e:#}"),
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurastitch_core::render::{MemmapTiledOutput, MemmapTiledOutputRgbF32};

    fn render_tiled(
        out: &mut dyn TiledOutput,
        out_w: u32,
        out_h: u32,
        tile: u32,
        tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
    ) -> Result<(), TiledOutputError> {
        out.init(out_w, out_h)?;
        let tile = tile.max(1);
        let mut y0 = 0u32;
        while y0 < out_h {
            let th = (out_h - y0).min(tile);
            let mut x0 = 0u32;
            while x0 < out_w {
                let tw = (out_w - x0).min(tile);
                if !tile_filter(x0, y0, tw, th) {
                    x0 += tw;
                    continue;
                }
                let mut buf = vec![0u8; (tw as usize) * (th as usize) * 4];
                for ry in 0..th {
                    for rx in 0..tw {
                        let gx = x0 + rx;
                        let gy = y0 + ry;
                        let i = ((ry as usize) * (tw as usize) + (rx as usize)) * 4;
                        buf[i] = (gx % 256) as u8;
                        buf[i + 1] = (gy % 256) as u8;
                        buf[i + 2] = ((gx.wrapping_add(gy)) % 256) as u8;
                        buf[i + 3] = 255;
                    }
                }
                out.write_tile_rgba8(x0, y0, tw, th, &buf)?;
                x0 += tw;
            }
            y0 += th;
        }
        Ok(())
    }

    #[test]
    fn resume_discards_progress_when_backing_store_is_missing_or_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("spill.raw");
        for bpp in [4, 12] {
            let mut ckpt = RenderCheckpointV1::new("test".into(), 8, 8, 4);
            ckpt.completed_tiles = vec![0, 1];
            assert!(!ckpt.prepare_resume(&raw, bpp));
            assert!(ckpt.completed_tiles.is_empty());
            std::fs::write(&raw, vec![0; (64 * bpp - 1) as usize]).unwrap();
            ckpt.completed_tiles = vec![0, 1];
            assert!(!ckpt.prepare_resume(&raw, bpp));
            assert!(ckpt.completed_tiles.is_empty());
            std::fs::write(&raw, vec![0; (64 * bpp) as usize]).unwrap();
            ckpt.completed_tiles = vec![0, 1];
            assert!(ckpt.prepare_resume(&raw, bpp));
            assert_eq!(ckpt.completed_tiles, vec![0, 1]);
            std::fs::remove_file(&raw).unwrap();
        }
    }

    #[test]
    fn checkpointed_render_resumes_and_matches_uninterrupted_output() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("out.rgba8.raw");
        let ckpt_path = checkpoint_path_for_raw(&raw);

        let out_w = 32u32;
        let out_h = 24u32;
        let tile = 8u32;

        // Baseline: uninterrupted.
        let baseline = {
            let mut mem = MemmapTiledOutput::new(raw.clone());
            render_tiled(&mut mem, out_w, out_h, tile, &|_, _, _, _| true).unwrap();
            mem.flush().unwrap();
            mem.read_to_vec_rgba8().unwrap()
        };

        // Clean slate for checkpointed run.
        let _ = std::fs::remove_file(&raw);
        let _ = std::fs::remove_file(&ckpt_path);

        // First run: interrupt after a few tiles.
        {
            let mut mem = MemmapTiledOutput::new(raw.clone());
            let ckpt = RenderCheckpointV1::new("job".to_string(), out_w, out_h, tile);
            let mut out = CheckpointingTiledOutput::new(&mut mem, ckpt_path.clone(), ckpt, 1);
            out.set_fail_after_tiles(3);
            let err = render_tiled(&mut out, out_w, out_h, tile, &|_, _, _, _| true).unwrap_err();
            assert!(matches!(err, TiledOutputError::InvalidInput { .. }));
        }

        // Second run: resume.
        {
            let existing = load_checkpoint(&ckpt_path).unwrap().unwrap();
            assert!(!existing.completed_tiles.is_empty());
            let done: BTreeSet<u32> = existing.completed_tiles.iter().copied().collect();
            let tiles_x = existing.tiles_x();
            let tile_filter = move |x: u32, y: u32, _tw: u32, _th: u32| {
                let tx = x / tile.max(1);
                let ty = y / tile.max(1);
                let idx = ty.saturating_mul(tiles_x).saturating_add(tx);
                !done.contains(&idx)
            };

            let mut mem = MemmapTiledOutput::new_resumable(raw.clone());
            let mut out = CheckpointingTiledOutput::new(&mut mem, ckpt_path.clone(), existing, 1);
            render_tiled(&mut out, out_w, out_h, tile, &tile_filter).unwrap();
            out.flush().unwrap();
            mem.flush().unwrap();
            let got = mem.read_to_vec_rgba8().unwrap();
            assert_eq!(got, baseline);
        }
    }

    #[test]
    fn load_checkpoint_rejects_invalid_completed_tile_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.ckpt.json");
        let mut ckpt = RenderCheckpointV1::new("job".to_string(), 16, 16, 8);
        ckpt.completed_tiles = vec![4];
        std::fs::write(&path, serde_json::to_vec_pretty(&ckpt).unwrap()).unwrap();

        let err = load_checkpoint(&path).unwrap_err();
        assert!(format!("{err:#}").contains("out of range"));
    }

    #[test]
    fn checkpointed_render_resumes_for_rgb_f32_and_matches_uninterrupted_output() {
        fn render_tiled_f32(
            out: &mut dyn TiledOutputRgbF32,
            out_w: u32,
            out_h: u32,
            tile: u32,
            tile_filter: &dyn Fn(u32, u32, u32, u32) -> bool,
        ) -> Result<(), TiledOutputError> {
            out.init(out_w, out_h)?;
            let tile = tile.max(1);
            let mut y0 = 0u32;
            while y0 < out_h {
                let th = (out_h - y0).min(tile);
                let mut x0 = 0u32;
                while x0 < out_w {
                    let tw = (out_w - x0).min(tile);
                    if !tile_filter(x0, y0, tw, th) {
                        x0 += tw;
                        continue;
                    }
                    let mut buf = vec![0.0f32; (tw as usize) * (th as usize) * 3];
                    for ry in 0..th {
                        for rx in 0..tw {
                            let gx = x0 + rx;
                            let gy = y0 + ry;
                            let i = ((ry as usize) * (tw as usize) + (rx as usize)) * 3;
                            buf[i] = (gx as f32) / 255.0;
                            buf[i + 1] = (gy as f32) / 255.0;
                            buf[i + 2] = ((gx.wrapping_add(gy)) as f32) / 255.0;
                        }
                    }
                    out.write_tile_rgb_f32(x0, y0, tw, th, &buf)?;
                    x0 += tw;
                }
                y0 += th;
            }
            Ok(())
        }

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("out.rgbf32.raw");
        let ckpt_path = checkpoint_path_for_raw(&raw);

        let out_w = 32u32;
        let out_h = 24u32;
        let tile = 8u32;

        // Baseline: uninterrupted.
        let baseline = {
            let mut mem = MemmapTiledOutputRgbF32::new(raw.clone());
            render_tiled_f32(&mut mem, out_w, out_h, tile, &|_, _, _, _| true).unwrap();
            mem.flush().unwrap();
            mem.as_f32_slice().unwrap().to_vec()
        };

        let _ = std::fs::remove_file(&raw);
        let _ = std::fs::remove_file(&ckpt_path);

        // First run: write some tiles then flush a checkpoint.
        {
            let mut mem = MemmapTiledOutputRgbF32::new(raw.clone());
            let ckpt = RenderCheckpointV1::new("job".to_string(), out_w, out_h, tile);
            let mut out = CheckpointingTiledOutputRgbF32::new(&mut mem, ckpt_path.clone(), ckpt, 1);
            // Write only a subset (simulate early stop).
            render_tiled_f32(&mut out, out_w, out_h, tile, &|x, y, _, _| x == 0 && y == 0).unwrap();
            out.flush().unwrap();
        }

        // Second run: resume remaining.
        {
            let existing = load_checkpoint(&ckpt_path).unwrap().unwrap();
            let done: BTreeSet<u32> = existing.completed_tiles.iter().copied().collect();
            let tiles_x = existing.tiles_x();
            let tile_filter = move |x: u32, y: u32, _tw: u32, _th: u32| {
                let tx = x / tile.max(1);
                let ty = y / tile.max(1);
                let idx = ty.saturating_mul(tiles_x).saturating_add(tx);
                !done.contains(&idx)
            };
            let mut mem = MemmapTiledOutputRgbF32::new_resumable(raw.clone());
            let mut out =
                CheckpointingTiledOutputRgbF32::new(&mut mem, ckpt_path.clone(), existing, 1);
            render_tiled_f32(&mut out, out_w, out_h, tile, &tile_filter).unwrap();
            out.flush().unwrap();
            mem.flush().unwrap();
            let got = mem.as_f32_slice().unwrap().to_vec();
            assert_eq!(got, baseline);
        }
    }
}
