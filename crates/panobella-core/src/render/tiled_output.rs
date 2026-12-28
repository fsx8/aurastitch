use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum TiledOutputError {
    #[error("invalid input: {message}")]
    InvalidInput { message: String },
    #[error("invalid mask: {message}")]
    InvalidMask { message: String },
    #[error("tile write out of bounds: x={x} y={y} w={w} h={h} out={out_w}x{out_h}")]
    OutOfBounds {
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        out_w: u32,
        out_h: u32,
    },
    #[error("tile buffer size mismatch: expected {expected} bytes got {got}")]
    TileSizeMismatch { expected: usize, got: usize },
    #[error("render cancelled by caller")]
    Cancelled,
    #[error("render stopped early by caller")]
    StoppedEarly,
    #[error("io error: {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// A tiled render sink. `Send` so a quality render may share one output
/// behind a mutex across tile workers (every in-repo implementor holds only
/// file/map/vec state; tile writes are disjoint rectangles, so the write
/// ORDER never matters — see the parallel tile loop in
/// `final_render_quality/tile_loop.rs`).
pub trait TiledOutput: Send {
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError>;
    fn dimensions(&self) -> Option<(u32, u32)>;
    fn write_tile_rgba8(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), TiledOutputError>;
}

/// Discard sink for the hole-area analysis pass (`fill::area`): the pass
/// renders each work tile to observe its coverage and commits nothing. Any
/// tile geometry is accepted.
#[derive(Debug, Default)]
pub struct NullTiledOutput;

impl TiledOutput for NullTiledOutput {
    fn init(&mut self, _width: u32, _height: u32) -> Result<(), TiledOutputError> {
        Ok(())
    }
    fn dimensions(&self) -> Option<(u32, u32)> {
        None
    }
    fn write_tile_rgba8(
        &mut self,
        _x: u32,
        _y: u32,
        _w: u32,
        _h: u32,
        _rgba: &[u8],
    ) -> Result<(), TiledOutputError> {
        Ok(())
    }
}

pub trait TiledOutputRgb16: Send {
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError>;
    fn dimensions(&self) -> Option<(u32, u32)>;
    fn write_tile_rgb16(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb16: &[u16],
    ) -> Result<(), TiledOutputError>;
}

pub trait TiledOutputRgbF32: Send {
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError>;
    fn dimensions(&self) -> Option<(u32, u32)>;
    fn write_tile_rgb_f32(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb_f32: &[f32],
    ) -> Result<(), TiledOutputError>;
}

/// Optional capability for tiled outputs that can flush their underlying storage.
///
/// This is used for crash-safe checkpointing (flush data before persisting progress markers).
pub trait TiledOutputFlush {
    fn flush(&self) -> Result<(), TiledOutputError>;
}

fn checked_len_u64(
    width: u32,
    height: u32,
    channels: u64,
    bytes_per_channel: u64,
) -> Result<u64, TiledOutputError> {
    if width == 0 || height == 0 {
        return Err(TiledOutputError::InvalidInput {
            message: "output dimensions must be non-zero".to_string(),
        });
    }
    (width as u64)
        .checked_mul(height as u64)
        .and_then(|v| v.checked_mul(channels))
        .and_then(|v| v.checked_mul(bytes_per_channel))
        .ok_or_else(|| TiledOutputError::InvalidInput {
            message: "output size overflow".to_string(),
        })
}

fn checked_len_usize(width: u32, height: u32, channels: usize) -> Result<usize, TiledOutputError> {
    let bytes = checked_len_u64(width, height, channels as u64, 1)?;
    usize::try_from(bytes).map_err(|_| TiledOutputError::InvalidInput {
        message: "output size exceeds addressable memory".to_string(),
    })
}

fn checked_tile_len_usize(w: u32, h: u32, channels: usize) -> Result<usize, TiledOutputError> {
    checked_len_usize(w, h, channels)
}

fn validate_bounds(
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    out_w: u32,
    out_h: u32,
) -> Result<(), TiledOutputError> {
    let x1 = x.checked_add(w).ok_or(TiledOutputError::OutOfBounds {
        x,
        y,
        w,
        h,
        out_w,
        out_h,
    })?;
    let y1 = y.checked_add(h).ok_or(TiledOutputError::OutOfBounds {
        x,
        y,
        w,
        h,
        out_w,
        out_h,
    })?;
    if w == 0 || h == 0 || x >= out_w || y >= out_h || x1 > out_w || y1 > out_h {
        return Err(TiledOutputError::OutOfBounds {
            x,
            y,
            w,
            h,
            out_w,
            out_h,
        });
    }
    Ok(())
}

#[derive(Debug)]
pub struct MemmapTiledOutput {
    path: PathBuf,
    file: Option<std::fs::File>,
    map: Option<memmap2::MmapMut>,
    width: u32,
    height: u32,
    truncate_on_init: bool,
}

impl MemmapTiledOutput {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            file: None,
            map: None,
            width: 0,
            height: 0,
            truncate_on_init: true,
        }
    }

    pub fn new_resumable(path: PathBuf) -> Self {
        let mut s = Self::new(path);
        s.truncate_on_init = false;
        s
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn flush(&self) -> Result<(), TiledOutputError> {
        if let Some(map) = &self.map {
            map.flush().map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;
        }
        Ok(())
    }

    pub fn read_to_vec_rgba8(&self) -> Result<Vec<u8>, TiledOutputError> {
        let Some((w, h)) = self.dimensions() else {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        };
        let Some(map) = &self.map else {
            return Err(TiledOutputError::InvalidInput {
                message: "missing memmap".to_string(),
            });
        };
        let mut out = vec![0u8; checked_len_usize(w, h, 4)?];
        out.copy_from_slice(map);
        Ok(out)
    }

    pub fn as_rgba8_slice(&self) -> Result<&[u8], TiledOutputError> {
        self.dimensions()
            .ok_or_else(|| TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            })?;
        let Some(map) = &self.map else {
            return Err(TiledOutputError::InvalidInput {
                message: "missing memmap".to_string(),
            });
        };
        Ok(map.as_ref())
    }
}

impl TiledOutputFlush for MemmapTiledOutput {
    fn flush(&self) -> Result<(), TiledOutputError> {
        MemmapTiledOutput::flush(self)
    }
}

impl TiledOutput for MemmapTiledOutput {
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError> {
        let len = checked_len_u64(width, height, 4, 1)?;

        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).write(true).create(true);
        opts.truncate(self.truncate_on_init);
        let f = opts
            .open(&self.path)
            .map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;
        if self.truncate_on_init {
            f.set_len(len).map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;
        } else {
            let md = f.metadata().map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;
            if md.len() == 0 {
                f.set_len(len).map_err(|source| TiledOutputError::Io {
                    path: self.path.clone(),
                    source,
                })?;
            } else if md.len() != len {
                return Err(TiledOutputError::InvalidInput {
                    message: format!(
                        "resumable output length mismatch: got {} expected {len}",
                        md.len()
                    ),
                });
            }
        }

        let map =
            unsafe { memmap2::MmapMut::map_mut(&f) }.map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;

        self.file = Some(f);
        self.map = Some(map);
        self.width = width;
        self.height = height;
        Ok(())
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.map.as_ref().map(|_| (self.width, self.height))
    }

    fn write_tile_rgba8(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), TiledOutputError> {
        let Some(map) = self.map.as_mut() else {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        };
        let (out_w, out_h) = (self.width, self.height);
        validate_bounds(x, y, w, h, out_w, out_h)?;
        let expected = checked_tile_len_usize(w, h, 4)?;
        if rgba.len() != expected {
            return Err(TiledOutputError::TileSizeMismatch {
                expected,
                got: rgba.len(),
            });
        }

        let out_stride = (out_w as usize) * 4;
        for row in 0..h as usize {
            let src = row * (w as usize) * 4;
            let dst = ((y as usize + row) * out_stride) + (x as usize) * 4;
            map[dst..dst + (w as usize) * 4].copy_from_slice(&rgba[src..src + (w as usize) * 4]);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct MemmapTiledOutputRgbF32 {
    path: PathBuf,
    file: Option<std::fs::File>,
    map: Option<memmap2::MmapMut>,
    width: u32,
    height: u32,
    truncate_on_init: bool,
}

impl MemmapTiledOutputRgbF32 {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            file: None,
            map: None,
            width: 0,
            height: 0,
            truncate_on_init: true,
        }
    }

    pub fn new_resumable(path: PathBuf) -> Self {
        let mut s = Self::new(path);
        s.truncate_on_init = false;
        s
    }

    pub fn flush(&self) -> Result<(), TiledOutputError> {
        if let Some(map) = &self.map {
            map.flush().map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;
        }
        Ok(())
    }

    pub fn as_f32_slice(&self) -> Result<&[f32], TiledOutputError> {
        self.dimensions()
            .ok_or_else(|| TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            })?;
        let Some(map) = &self.map else {
            return Err(TiledOutputError::InvalidInput {
                message: "missing memmap".to_string(),
            });
        };
        Ok(bytemuck::cast_slice(map.as_ref()))
    }
}

impl TiledOutputFlush for MemmapTiledOutputRgbF32 {
    fn flush(&self) -> Result<(), TiledOutputError> {
        MemmapTiledOutputRgbF32::flush(self)
    }
}

impl TiledOutputRgbF32 for MemmapTiledOutputRgbF32 {
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError> {
        let len = checked_len_u64(width, height, 3, 4)?;

        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).write(true).create(true);
        opts.truncate(self.truncate_on_init);
        let f = opts
            .open(&self.path)
            .map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;
        if self.truncate_on_init {
            f.set_len(len).map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;
        } else {
            let md = f.metadata().map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;
            if md.len() == 0 {
                f.set_len(len).map_err(|source| TiledOutputError::Io {
                    path: self.path.clone(),
                    source,
                })?;
            } else if md.len() != len {
                return Err(TiledOutputError::InvalidInput {
                    message: format!(
                        "resumable output length mismatch: got {} expected {len}",
                        md.len()
                    ),
                });
            }
        }

        let map =
            unsafe { memmap2::MmapMut::map_mut(&f) }.map_err(|source| TiledOutputError::Io {
                path: self.path.clone(),
                source,
            })?;

        self.file = Some(f);
        self.map = Some(map);
        self.width = width;
        self.height = height;
        Ok(())
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.map.as_ref().map(|_| (self.width, self.height))
    }

    fn write_tile_rgb_f32(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb_f32: &[f32],
    ) -> Result<(), TiledOutputError> {
        let Some(map) = self.map.as_mut() else {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        };
        let (out_w, out_h) = (self.width, self.height);
        validate_bounds(x, y, w, h, out_w, out_h)?;
        let expected = checked_tile_len_usize(w, h, 3)?;
        if rgb_f32.len() != expected {
            return Err(TiledOutputError::TileSizeMismatch {
                expected: expected * 4,
                got: rgb_f32.len() * 4,
            });
        }

        let map_f32: &mut [f32] = bytemuck::cast_slice_mut(map);
        let out_stride = (out_w as usize) * 3;
        for row in 0..h as usize {
            let src = row * (w as usize) * 3;
            let dst = ((y as usize + row) * out_stride) + (x as usize) * 3;
            map_f32[dst..dst + (w as usize) * 3]
                .copy_from_slice(&rgb_f32[src..src + (w as usize) * 3]);
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct InMemoryTiledOutput {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    init: bool,
}

impl InMemoryTiledOutput {
    pub fn as_rgba8_slice(&self) -> Result<&[u8], TiledOutputError> {
        if !self.init {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        }
        Ok(self.rgba.as_slice())
    }

    pub fn read_to_vec_rgba8(&self) -> Result<Vec<u8>, TiledOutputError> {
        Ok(self.as_rgba8_slice()?.to_vec())
    }

    pub fn into_image_rgba8(self) -> Result<image::RgbaImage, TiledOutputError> {
        if !self.init {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        }
        image::RgbaImage::from_raw(self.width, self.height, self.rgba).ok_or_else(|| {
            TiledOutputError::InvalidInput {
                message: "failed to build rgba image".to_string(),
            }
        })
    }
}

impl TiledOutput for InMemoryTiledOutput {
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError> {
        self.width = width;
        self.height = height;
        self.rgba = vec![0u8; checked_len_usize(width, height, 4)?];
        self.init = true;
        Ok(())
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.init.then_some((self.width, self.height))
    }

    fn write_tile_rgba8(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), TiledOutputError> {
        if !self.init {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        }
        let (out_w, out_h) = (self.width, self.height);
        validate_bounds(x, y, w, h, out_w, out_h)?;
        let expected = checked_tile_len_usize(w, h, 4)?;
        if rgba.len() != expected {
            return Err(TiledOutputError::TileSizeMismatch {
                expected,
                got: rgba.len(),
            });
        }

        for row in 0..h as usize {
            let src = row * (w as usize) * 4;
            let dst = ((y as usize + row) * (out_w as usize) + (x as usize)) * 4;
            self.rgba[dst..dst + (w as usize) * 4]
                .copy_from_slice(&rgba[src..src + (w as usize) * 4]);
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct InMemoryTiledOutputRgb16 {
    width: u32,
    height: u32,
    rgb16: Vec<u16>,
    init: bool,
}

impl InMemoryTiledOutputRgb16 {
    pub fn into_rgb16(self) -> Result<(u32, u32, Vec<u16>), TiledOutputError> {
        if !self.init {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        }
        Ok((self.width, self.height, self.rgb16))
    }
}

impl TiledOutputRgb16 for InMemoryTiledOutputRgb16 {
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError> {
        self.width = width;
        self.height = height;
        self.rgb16 = vec![0u16; checked_len_usize(width, height, 3)?];
        self.init = true;
        Ok(())
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.init.then_some((self.width, self.height))
    }

    fn write_tile_rgb16(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb16: &[u16],
    ) -> Result<(), TiledOutputError> {
        if !self.init {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        }
        let (out_w, out_h) = (self.width, self.height);
        validate_bounds(x, y, w, h, out_w, out_h)?;
        let expected = checked_tile_len_usize(w, h, 3)?;
        if rgb16.len() != expected {
            return Err(TiledOutputError::TileSizeMismatch {
                expected: expected * 2,
                got: rgb16.len() * 2,
            });
        }

        for row in 0..h as usize {
            let src = row * (w as usize) * 3;
            let dst = ((y as usize + row) * (out_w as usize) + (x as usize)) * 3;
            self.rgb16[dst..dst + (w as usize) * 3]
                .copy_from_slice(&rgb16[src..src + (w as usize) * 3]);
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct InMemoryTiledOutputRgbF32 {
    width: u32,
    height: u32,
    rgb_f32: Vec<f32>,
    init: bool,
}

impl InMemoryTiledOutputRgbF32 {
    pub fn into_rgb_f32(self) -> Result<(u32, u32, Vec<f32>), TiledOutputError> {
        if !self.init {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        }
        Ok((self.width, self.height, self.rgb_f32))
    }
}

impl TiledOutputRgbF32 for InMemoryTiledOutputRgbF32 {
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError> {
        self.width = width;
        self.height = height;
        self.rgb_f32 = vec![0.0f32; checked_len_usize(width, height, 3)?];
        self.init = true;
        Ok(())
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.init.then_some((self.width, self.height))
    }

    fn write_tile_rgb_f32(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb_f32: &[f32],
    ) -> Result<(), TiledOutputError> {
        if !self.init {
            return Err(TiledOutputError::InvalidInput {
                message: "output not initialized".to_string(),
            });
        }
        let (out_w, out_h) = (self.width, self.height);
        validate_bounds(x, y, w, h, out_w, out_h)?;
        let expected = checked_tile_len_usize(w, h, 3)?;
        if rgb_f32.len() != expected {
            return Err(TiledOutputError::TileSizeMismatch {
                expected: expected * 4,
                got: rgb_f32.len() * 4,
            });
        }

        for row in 0..h as usize {
            let src = row * (w as usize) * 3;
            let dst = ((y as usize + row) * (out_w as usize) + (x as usize)) * 3;
            self.rgb_f32[dst..dst + (w as usize) * 3]
                .copy_from_slice(&rgb_f32[src..src + (w as usize) * 3]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_tiled_output_writes_tiles_correctly() {
        let mut out = InMemoryTiledOutput::default();
        out.init(4, 3).unwrap();

        // Write a 2x2 tile at (1,1) filled with red.
        let tile = [255, 0, 0, 255].repeat(4);
        out.write_tile_rgba8(1, 1, 2, 2, &tile).unwrap();

        let img = out.into_image_rgba8().unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(img.get_pixel(1, 1).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(2, 2).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(3, 2).0, [0, 0, 0, 0]);
    }

    #[test]
    fn memmap_tiled_output_roundtrips_bytes() {
        // Some CI environments restrict tmpfs behavior; use the workspace `target/` instead.
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("out.rgba");
        let mut out = MemmapTiledOutput::new(path.clone());
        out.init(2, 2).unwrap();

        // Fill all pixels with opaque white.
        let tile = [255, 255, 255, 255].repeat(4);
        out.write_tile_rgba8(0, 0, 2, 2, &tile).unwrap();
        out.flush().unwrap();

        let bytes = out.read_to_vec_rgba8().unwrap();
        assert_eq!(bytes, tile);
        assert!(path.is_file());
    }

    #[test]
    fn tiled_outputs_reject_zero_dimensions_and_overflowing_bounds() {
        let mut out = InMemoryTiledOutput::default();
        assert!(matches!(
            out.init(0, 1),
            Err(TiledOutputError::InvalidInput { .. })
        ));
        out.init(4, 4).unwrap();
        let tile = [1, 2, 3, 4];
        assert!(matches!(
            out.write_tile_rgba8(u32::MAX, 0, 2, 1, &tile.repeat(2)),
            Err(TiledOutputError::OutOfBounds { .. })
        ));
        assert!(matches!(
            out.write_tile_rgba8(0, 0, 0, 1, &[]),
            Err(TiledOutputError::OutOfBounds { .. })
        ));
    }
}
