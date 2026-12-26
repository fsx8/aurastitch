#![forbid(unsafe_code)]
pub mod scratch;
pub mod vchunk;

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("invalid store: {message}")]
    InvalidStore { message: String },
    #[error("tile out of range: tx={tx} ty={ty} grid={grid_w}x{grid_h}")]
    TileOutOfRange {
        tx: u32,
        ty: u32,
        grid_w: u32,
        grid_h: u32,
    },
    #[error("tile size mismatch: expected {expected} bytes got {got}")]
    TileSizeMismatch { expected: usize, got: usize },
    #[error("io error: {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("json error: {path}: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb16,
    Rgba8,
    Gray16,
}

impl PixelFormat {
    pub fn channels(self) -> u32 {
        match self {
            PixelFormat::Rgb16 => 3,
            PixelFormat::Rgba8 => 4,
            PixelFormat::Gray16 => 1,
        }
    }

    pub fn bytes_per_channel(self) -> u32 {
        match self {
            PixelFormat::Rgb16 => 2,
            PixelFormat::Rgba8 => 1,
            PixelFormat::Gray16 => 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TileStoreMetaV1 {
    pub version: u32, // = 1
    pub width: u32,
    pub height: u32,
    pub tile_size: u32,
    pub format: PixelFormat,
}

impl TileStoreMetaV1 {
    pub fn validate(&self) -> Result<(), StorageError> {
        if self.version != 1 {
            return Err(StorageError::InvalidStore {
                message: format!("unsupported tile store version {}", self.version),
            });
        }
        if self.width == 0 || self.height == 0 || self.tile_size == 0 {
            return Err(StorageError::InvalidStore {
                message: "width/height/tile_size must be non-zero".to_string(),
            });
        }
        Ok(())
    }

    pub fn grid(&self) -> (u32, u32) {
        (
            self.width.div_ceil(self.tile_size),
            self.height.div_ceil(self.tile_size),
        )
    }

    pub fn tile_dimensions(&self, tx: u32, ty: u32) -> Result<(u32, u32), StorageError> {
        let (gw, gh) = self.grid();
        if tx >= gw || ty >= gh {
            return Err(StorageError::TileOutOfRange {
                tx,
                ty,
                grid_w: gw,
                grid_h: gh,
            });
        }
        let x0 = tx * self.tile_size;
        let y0 = ty * self.tile_size;
        let tw = (self.width - x0).min(self.tile_size);
        let th = (self.height - y0).min(self.tile_size);
        Ok((tw, th))
    }

    pub fn expected_tile_bytes(&self, tx: u32, ty: u32) -> Result<usize, StorageError> {
        let (tw, th) = self.tile_dimensions(tx, ty)?;
        let bytes = (tw as u64)
            .checked_mul(th as u64)
            .and_then(|v| v.checked_mul(self.format.channels() as u64))
            .and_then(|v| v.checked_mul(self.format.bytes_per_channel() as u64))
            .ok_or_else(|| StorageError::InvalidStore {
                message: "tile byte size overflow".to_string(),
            })?;
        usize::try_from(bytes).map_err(|_| StorageError::InvalidStore {
            message: "tile byte size exceeds addressable memory".to_string(),
        })
    }
}

fn unique_tmp_path(dst: &Path) -> PathBuf {
    let pid = std::process::id();
    let tid = format!("{:?}", std::thread::current().id());
    for n in 0u32.. {
        let ext = format!("tmp.{pid}.{tid}.{n}").replace(['(', ')', ' '], "_");
        let p = dst.with_extension(ext);
        if !p.exists() {
            return p;
        }
    }
    unreachable!()
}

/// Write `bytes` to `dst` atomically: unique temp file in the destination's
/// directory, write + fsync, then rename over the destination. This mirrors
/// the project crate's `project_fs::write_file_atomic_with` semantics (temp
/// file in the same directory + atomic rename) implemented natively because
/// the storage crate is a leaf primitive and must not depend on
/// aurastitch-project. A crash mid-write can therefore never leave a torn
/// `meta.json`/tile; readers see either the old file or the new one.
///
/// Platform note: the plain `std::fs::rename` here is atomic-replace on every
/// supported platform — on Windows it is `MoveFileExW` with
/// `MOVEFILE_REPLACE_EXISTING` — so no remove-then-rename fallback is needed
/// (and none must be reintroduced: it would open a window where the
/// destination is deleted with no atomic replacement). Windows CI exercises
/// this path; the historic cache-crate fallback built on the same wrong
/// premise was removed (2026-10).
fn write_bytes_atomic(dst: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    // Loop on AlreadyExists instead of failing: unique_tmp_path's exists()
    // check can lose a race with a concurrent writer, and a spurious error
    // here would fail an entire render.
    let (tmp, mut f) = loop {
        let tmp = unique_tmp_path(dst);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(StorageError::Io { path: tmp, source }),
        }
    };
    f.write_all(bytes).map_err(|source| StorageError::Io {
        path: tmp.clone(),
        source,
    })?;
    f.sync_all().map_err(|source| StorageError::Io {
        path: tmp.clone(),
        source,
    })?;
    drop(f);
    std::fs::rename(&tmp, dst).map_err(|source| StorageError::Io {
        path: dst.to_path_buf(),
        source,
    })?;
    Ok(())
}

pub trait TiledStore {
    fn meta(&self) -> &TileStoreMetaV1;
    fn tile_path(&self, tx: u32, ty: u32) -> Result<PathBuf, StorageError>;
    fn read_tile(&self, tx: u32, ty: u32) -> Result<Vec<u8>, StorageError>;
    fn write_tile(&self, tx: u32, ty: u32, bytes: &[u8]) -> Result<(), StorageError>;
}

#[derive(Debug, Clone)]
pub struct DirTileStore {
    root: PathBuf,
    meta: TileStoreMetaV1,
}

impl DirTileStore {
    pub fn create(root: PathBuf, meta: TileStoreMetaV1) -> Result<Self, StorageError> {
        meta.validate()?;
        std::fs::create_dir_all(root.join("tiles")).map_err(|source| StorageError::Io {
            path: root.clone(),
            source,
        })?;
        let meta_path = root.join("meta.json");
        let bytes = serde_json::to_vec_pretty(&meta).map_err(|source| StorageError::Json {
            path: meta_path.clone(),
            source,
        })?;
        // Atomic so a crash mid-create can never leave a torn meta.json.
        write_bytes_atomic(&meta_path, &bytes)?;
        Ok(Self { root, meta })
    }

    pub fn open(root: PathBuf) -> Result<Self, StorageError> {
        let meta_path = root.join("meta.json");
        let bytes = std::fs::read(&meta_path).map_err(|source| StorageError::Io {
            path: meta_path.clone(),
            source,
        })?;
        let meta: TileStoreMetaV1 =
            serde_json::from_slice(&bytes).map_err(|source| StorageError::Json {
                path: meta_path.clone(),
                source,
            })?;
        meta.validate()?;
        Ok(Self { root, meta })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl TiledStore for DirTileStore {
    fn meta(&self) -> &TileStoreMetaV1 {
        &self.meta
    }

    fn tile_path(&self, tx: u32, ty: u32) -> Result<PathBuf, StorageError> {
        self.meta.tile_dimensions(tx, ty)?;
        Ok(self
            .root
            .join("tiles")
            .join(format!("tile_{tx:06}_{ty:06}.bin")))
    }

    fn read_tile(&self, tx: u32, ty: u32) -> Result<Vec<u8>, StorageError> {
        let path = self.tile_path(tx, ty)?;
        let bytes = std::fs::read(&path).map_err(|source| StorageError::Io {
            path: path.clone(),
            source,
        })?;
        let expected = self.meta.expected_tile_bytes(tx, ty)?;
        if bytes.len() != expected {
            return Err(StorageError::TileSizeMismatch {
                expected,
                got: bytes.len(),
            });
        }
        Ok(bytes)
    }

    fn write_tile(&self, tx: u32, ty: u32, bytes: &[u8]) -> Result<(), StorageError> {
        let expected = self.meta.expected_tile_bytes(tx, ty)?;
        if bytes.len() != expected {
            return Err(StorageError::TileSizeMismatch {
                expected,
                got: bytes.len(),
            });
        }
        let dst = self.tile_path(tx, ty)?;
        write_bytes_atomic(&dst, bytes)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub tx: u32,
    pub ty: u32,
}

#[derive(Debug)]
pub struct CachedTileReader {
    store: DirTileStore,
    cache: lru::LruCache<TileKey, Vec<u8>>,
}

impl CachedTileReader {
    pub fn new(store: DirTileStore, max_bytes: usize) -> Result<Self, StorageError> {
        let (gw, gh) = store.meta.grid();
        if gw == 0 || gh == 0 {
            return Err(StorageError::InvalidStore {
                message: "invalid tile grid".to_string(),
            });
        }
        // Upper bound on tile bytes (interior tiles).
        let max_tile = store.meta.expected_tile_bytes(0, 0).unwrap_or(1).max(1);
        let cap = (max_bytes / max_tile).max(1);
        let cap = std::num::NonZeroUsize::new(cap).unwrap();
        Ok(Self {
            store,
            cache: lru::LruCache::new(cap),
        })
    }

    pub fn store(&self) -> &DirTileStore {
        &self.store
    }

    pub fn read_tile(&mut self, tx: u32, ty: u32) -> Result<&[u8], StorageError> {
        let key = TileKey { tx, ty };
        if !self.cache.contains(&key) {
            let bytes = self.store.read_tile(tx, ty)?;
            self.cache.put(key, bytes);
        }
        Ok(self.cache.get(&key).unwrap().as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_tile_store_roundtrips_tile_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let meta = TileStoreMetaV1 {
            version: 1,
            width: 100,
            height: 60,
            tile_size: 32,
            format: PixelFormat::Rgb16,
        };
        let store = DirTileStore::create(root.clone(), meta.clone()).unwrap();
        assert_eq!(store.meta().grid(), (4, 2));
        let path = store.tile_path(0, 0).unwrap();
        assert!(path.to_string_lossy().contains("tile_000000_000000.bin"));

        let expected = store.meta().expected_tile_bytes(0, 0).unwrap();
        let mut bytes = vec![0u8; expected];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(31);
        }
        store.write_tile(0, 0, &bytes).unwrap();
        let back = store.read_tile(0, 0).unwrap();
        assert_eq!(back, bytes);

        let reopened = DirTileStore::open(root).unwrap();
        assert_eq!(reopened.meta().width, 100);
        let back2 = reopened.read_tile(0, 0).unwrap();
        assert_eq!(back2, bytes);
    }

    #[test]
    fn tile_size_mismatch_is_error() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let store = DirTileStore::create(
            root,
            TileStoreMetaV1 {
                version: 1,
                width: 32,
                height: 32,
                tile_size: 32,
                format: PixelFormat::Rgba8,
            },
        )
        .unwrap();
        let err = store.write_tile(0, 0, &[0u8; 3]).unwrap_err();
        match err {
            StorageError::TileSizeMismatch { .. } => {}
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn tile_cache_eviction_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let meta = TileStoreMetaV1 {
            version: 1,
            width: 64,
            height: 64,
            tile_size: 32,
            format: PixelFormat::Rgba8,
        };
        let store = DirTileStore::create(root, meta).unwrap();
        // Each tile is 32*32*4 bytes = 4096; budget 5000 -> cap 1 tile.
        let mut cache = CachedTileReader::new(store, 5000).unwrap();
        let bytes0 = vec![1u8; cache.store().meta.expected_tile_bytes(0, 0).unwrap()];
        let bytes1 = vec![2u8; cache.store().meta.expected_tile_bytes(1, 0).unwrap()];
        cache.store().write_tile(0, 0, &bytes0).unwrap();
        cache.store().write_tile(1, 0, &bytes1).unwrap();

        let a = cache.read_tile(0, 0).unwrap()[0];
        assert_eq!(a, 1);
        let b = cache.read_tile(1, 0).unwrap()[0];
        assert_eq!(b, 2);

        // Cache capacity is 1 entry; reading tile 1 should evict tile 0, so reading 0 again still works.
        let a2 = cache.read_tile(0, 0).unwrap()[0];
        assert_eq!(a2, 1);
    }

    #[test]
    fn dir_tile_store_uses_unique_temp_files_and_leaves_existing_tmp_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let store = DirTileStore::create(
            root.clone(),
            TileStoreMetaV1 {
                version: 1,
                width: 8,
                height: 8,
                tile_size: 8,
                format: PixelFormat::Rgba8,
            },
        )
        .unwrap();
        let dst = store.tile_path(0, 0).unwrap();
        let stale_tmp = dst.with_extension("bin.tmp");
        std::fs::write(&stale_tmp, b"stale").unwrap();

        let bytes = vec![9u8; store.meta().expected_tile_bytes(0, 0).unwrap()];
        store.write_tile(0, 0, &bytes).unwrap();

        assert_eq!(std::fs::read(&stale_tmp).unwrap(), b"stale");
        assert_eq!(store.read_tile(0, 0).unwrap(), bytes);
    }

    /// meta.json goes through the atomic temp+rename path
    /// ([`write_bytes_atomic`]): byte-identical to the canonical
    /// serialization and no temp-file litter survives a successful create.
    #[test]
    fn meta_json_write_is_atomic_and_byte_identical() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let meta = TileStoreMetaV1 {
            version: 1,
            width: 8,
            height: 8,
            tile_size: 8,
            format: PixelFormat::Rgba8,
        };
        let store = DirTileStore::create(root.clone(), meta.clone()).unwrap();

        // Byte-identity: meta.json is exactly the canonical serialization.
        let bytes = std::fs::read(root.join("meta.json")).unwrap();
        assert_eq!(bytes, serde_json::to_vec_pretty(&meta).unwrap());
        assert_eq!(
            serde_json::to_vec_pretty(store.meta()).unwrap(),
            serde_json::to_vec_pretty(&meta).unwrap()
        );

        let tile_bytes = vec![7u8; store.meta().expected_tile_bytes(0, 0).unwrap()];
        store.write_tile(0, 0, &tile_bytes).unwrap();

        // No temp-file litter survives create() or a tile write.
        let mut litter = Vec::new();
        for base in [root.clone(), root.join("tiles")] {
            for entry in std::fs::read_dir(&base).unwrap() {
                let p = entry.unwrap().path();
                if p.file_name()
                    .map(|n| n.to_string_lossy().contains(".tmp."))
                    .unwrap_or(false)
                {
                    litter.push(p);
                }
            }
        }
        assert!(litter.is_empty(), "temp files left behind: {litter:?}");
    }
}
