#![forbid(unsafe_code)]
use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::Context as _;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::Digest as _;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CacheKey(pub String);

impl CacheKey {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut hasher = sha2::Sha256::new();
        hasher.update(bytes);
        let digest = hasher.finalize();
        CacheKey(hex::encode(digest))
    }

    pub fn hash_str(s: &str) -> Self {
        Self::from_bytes(s.as_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheKeyParseError(pub String);

impl fmt::Display for CacheKeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for CacheKeyParseError {}

impl FromStr for CacheKey {
    type Err = CacheKeyParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.len() != 64 {
            return Err(CacheKeyParseError(format!(
                "invalid cache key length: expected 64 hex chars, got {}",
                s.len()
            )));
        }
        if !s.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(CacheKeyParseError(
                "invalid cache key: expected hex (0-9a-f)".to_string(),
            ));
        }
        Ok(CacheKey(s.to_ascii_lowercase()))
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct CacheStats {
    pub hits: BTreeMap<String, u64>,
    pub misses: BTreeMap<String, u64>,
    pub stores: BTreeMap<String, u64>,
    #[serde(default)]
    pub read_bytes: BTreeMap<String, u64>,
    #[serde(default)]
    pub write_bytes: BTreeMap<String, u64>,
}

impl CacheStats {
    fn inc(map: &mut BTreeMap<String, u64>, k: &str) {
        *map.entry(k.to_string()).or_insert(0) += 1;
    }

    pub fn hit(&mut self, ns: &str) {
        Self::inc(&mut self.hits, ns);
    }
    pub fn miss(&mut self, ns: &str) {
        Self::inc(&mut self.misses, ns);
    }
    pub fn store(&mut self, ns: &str) {
        Self::inc(&mut self.stores, ns);
    }

    pub fn read_bytes(&mut self, ns: &str, bytes: u64) {
        *self.read_bytes.entry(ns.to_string()).or_insert(0) += bytes;
    }

    pub fn write_bytes(&mut self, ns: &str, bytes: u64) {
        *self.write_bytes.entry(ns.to_string()).or_insert(0) += bytes;
    }
}

#[derive(Debug, Clone)]
pub struct CacheStore {
    root: PathBuf,
    stats: CacheStats,
    verify_mode: CacheVerifyMode,
    compression: CacheCompression,
    /// If true, cache reads require a valid sidecar metadata file.
    ///
    /// Shared-cache intent:
    /// - Readers will refuse to consume entries without metadata (and will purge such entries).
    /// - Writers will take a per-entry lock file during commits to avoid readers observing
    ///   partially-written entries.
    require_meta: bool,
    /// How long a writer waits for a contended per-entry lock before degrading
    /// to a cache-skip instead of failing the operation.
    lock_acquire_timeout_ms: u64,
}

/// Result of the adapter scratch sweep pass.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ScratchSweepReport {
    pub removed_files: u64,
    pub removed_bytes: u64,
    /// Candidate directories skipped because exclusive ownership could not
    /// be taken: their `.run.lock` was held (a live run — including a run
    /// that acquired its FIRST lock during the sweep's discovery window, the
    /// registration race), or the lock file could not be
    /// opened/locked (conservative preservation — unknown ownership is never
    /// resolved by age-only deletion).
    #[serde(default)]
    pub skipped_live_dirs: u64,
}

/// Inode-safe open-or-create of a persistent lock file (the adapter
/// per-directory `.run.lock`).
///
/// Two processes O_CREAT-opening a not-yet-existing path can theoretically
/// each create a DISTINCT inode (create then open races the file into
/// existence twice); locking different inodes would give both sides
/// "exclusive" ownership of the same directory. This opener removes that
/// race by creation protocol:
///
/// 1. `create_new` first — the winner of a concurrent first registration
///    creates the inode everyone else will reuse (atomic `O_CREAT|O_EXCL`).
/// 2. On `AlreadyExists`, re-open the existing file PLAIN (no create, no
///    truncate — the persistent inode's content is never altered).
/// 3. If the file vanished between steps (never by this protocol, but a
///    hostile/legacy cleanup could), retry the bounded sequence.
///
/// Invariants (A06): the file is NEVER truncated and NEVER unlinked by
/// this function or its callers; the inode identity is persistent, so a
/// path seen later always resolves to the same lock inode once created.
/// Both protocol sides share this exact function: the pipeline's
/// `acquire_adapter_run_lock` (run side) and `CacheStore`'s adapter scratch
/// sweep (maintenance side) — first registration and legacy reclamation are
/// synchronized through this one creation point plus the exclusive
/// `try_lock` that follows it.
///
/// Returns the opened file; the caller takes the exclusive OS lock on it
/// (`std::fs::File::try_lock`) or fails conservatively.
pub fn open_persistent_lock_file(path: &Path) -> std::io::Result<std::fs::File> {
    const MAX_ATTEMPTS: usize = 4;
    let mut last_err: Option<std::io::Error> = None;
    for _ in 0..MAX_ATTEMPTS {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(file) => return Ok(file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                // Parent missing or path unusable: retrying cannot help.
                last_err = Some(e);
                break;
            }
        }
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
        {
            Ok(file) => return Ok(file),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Vanished between create_new and open (not by this
                // protocol — this file is never unlinked); retry bounded.
                last_err = Some(e);
                continue;
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        std::io::Error::other("open_persistent_lock_file: retry budget exhausted")
    }))
}

/// Outcome of the per-entry lock acquisition on the write side.
enum EntryLockOutcome {
    /// A lock was acquired (or none was required).
    Acquired(Option<EntryLock>),
    /// The lock stayed contended past the acquire timeout; the caller should
    /// degrade to a cache-skip instead of failing.
    Contended,
}

// The OS releases this lock on close or process death. Never unlink its
// persistent file: another process could otherwise lock a different inode.
struct EntryLock {
    _file: std::fs::File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheVerifyMode {
    /// Do not verify cache entries on read.
    Off,
    /// Verify metadata version + length on read (fast; does not detect bit flips).
    LenOnly,
    /// Verify metadata version + length + SHA-256 on read (slowest; detects corruption).
    Sha256,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheCompression {
    None,
    Deflate,
}

impl CacheCompression {
    fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Deflate => "deflate",
        }
    }

    fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "deflate" => Self::Deflate,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntryMetaV1 {
    version: u32,
    len: u64,
    sha256_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntryMetaV2 {
    version: u32,
    stored_len: u64,
    raw_len: u64,
    sha256_hex: String,
    compression: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheRootMarkerV1 {
    app: String,
    schema: u32,
    purpose: String,
}

impl CacheStore {
    const ROOT_MARKER_FILE: &'static str = ".panobella-cache.json";

    pub fn root_dir(&self) -> &std::path::Path {
        &self.root
    }

    /// Delete a cache-content file (data blob or sidecar meta) through the
    /// typed `panobella_paths::safe_remove_file` helper. This anchors the
    /// "cache content is auto-deletable" policy at the deletion site: the
    /// path is explicitly tagged `AppCache` and the call goes through a
    /// function whose signature requires `P: AutoDeletableMarker`, so a
    /// future refactor that accidentally introduces a non-cache deletion
    /// here is a compile error.
    ///
    /// Lock files, temp files, and other non-cache-content paths must NOT
    /// route through this helper — they should use `std::fs::remove_file`
    /// directly so they aren't falsely claimed as auto-deletable.
    fn safe_remove_cache_content(p: &Path) {
        let _ =
            panobella_paths::safe_remove_file(&panobella_paths::app_cache_path(p.to_path_buf()));
    }

    // Safety cap to avoid pathological cache payload expansion (e.g. corrupted/hostile deflate
    // streams) from exhausting memory.
    const MAX_RAW_BYTES_DEFAULT: u64 = 1024 * 1024 * 1024; // 1 GiB
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            stats: CacheStats::default(),
            // Default to a cheap check to avoid making every cache read O(n) hashing.
            verify_mode: CacheVerifyMode::LenOnly,
            compression: CacheCompression::None,
            require_meta: false,
            lock_acquire_timeout_ms: 5_000,
        }
    }

    /// Require sidecar metadata for cache reads.
    ///
    /// When enabled, entries missing metadata are treated as corrupt and purged.
    pub fn set_require_meta(&mut self, require: bool) {
        self.require_meta = require;
    }

    /// Configure how long the write side waits for a contended per-entry lock
    /// before degrading to a cache-skip. Defaults to 5 seconds.
    pub fn set_lock_acquire_timeout_ms(&mut self, ms: u64) {
        self.lock_acquire_timeout_ms = ms.max(1);
    }

    pub fn require_meta(&self) -> bool {
        self.require_meta
    }

    /// Convenience for shared-cache deployments.
    ///
    /// Enables integrity-first semantics:
    /// - require metadata sidecar on reads
    /// - verify payloads with SHA-256
    pub fn enable_shared_cache_mode(&mut self) {
        self.require_meta = true;
        self.verify_mode = CacheVerifyMode::Sha256;
    }

    /// Set cache payload compression for newly written entries.
    pub fn set_compression(&mut self, compression: CacheCompression) {
        self.compression = compression;
    }

    pub fn compression(&self) -> CacheCompression {
        self.compression
    }

    /// Set cache entry verification behavior for reads.
    pub fn set_verify_mode(&mut self, mode: CacheVerifyMode) {
        self.verify_mode = mode;
    }

    /// Backcompat helper: enable/disable full checksum verification for cache reads.
    pub fn set_verify_on_read(&mut self, verify: bool) {
        self.verify_mode = if verify {
            CacheVerifyMode::Sha256
        } else {
            CacheVerifyMode::Off
        };
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn stats(&self) -> &CacheStats {
        &self.stats
    }

    pub fn stats_mut(&mut self) -> &mut CacheStats {
        &mut self.stats
    }

    fn shard_dir(&self, key: &CacheKey) -> PathBuf {
        // CacheKey's tuple field is public, so guard against non-UTF-8-safe or
        // hostile keys here: `&s[0..2]` panics on multi-byte first chars and a
        // path-like key would escape the shard directory.
        let mut fixed = key.0.clone();
        if fixed.len() < 2
            || !fixed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || !fixed.is_char_boundary(2)
        {
            // Fall back to a digest of whatever we were handed so callers that
            // construct ad-hoc keys keep working without path-safety risks.
            fixed = CacheKey::hash_str(&fixed).0;
        }
        let s = fixed.as_str();
        self.root.join(&s[0..2])
    }

    pub fn ensure_app_cache_marker(&self) -> anyhow::Result<()> {
        self.validate_safe_cache_root()?;
        std::fs::create_dir_all(&self.root)
            .with_context(|| format!("create cache root {}", self.root.display()))?;
        let marker_path = self.root.join(Self::ROOT_MARKER_FILE);
        if marker_path.is_file() {
            self.validate_app_cache_marker()?;
            return Ok(());
        }
        let marker = CacheRootMarkerV1 {
            app: "panobella".to_string(),
            schema: 1,
            purpose: "cache".to_string(),
        };
        let bytes = serde_json::to_vec_pretty(&marker)?;
        Self::write_atomic_replace(&marker_path, &bytes)
            .with_context(|| format!("write cache marker {}", marker_path.display()))
    }

    fn validate_app_cache_marker(&self) -> anyhow::Result<()> {
        let marker_path = self.root.join(Self::ROOT_MARKER_FILE);
        let bytes = std::fs::read(&marker_path)
            .with_context(|| format!("read cache marker {}", marker_path.display()))?;
        let marker: CacheRootMarkerV1 = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse cache marker {}", marker_path.display()))?;
        // "aurastitch": caches made under the old name stay usable (ADR-0066).
        if !["panobella", "aurastitch"].contains(&marker.app.as_str())
            || marker.schema != 1
            || marker.purpose != "cache"
        {
            anyhow::bail!("invalid Panobella cache marker: {}", marker_path.display());
        }
        Ok(())
    }

    fn validate_safe_cache_root(&self) -> anyhow::Result<()> {
        if self.root.as_os_str().is_empty() {
            anyhow::bail!("refusing to use empty cache root");
        }
        let abs = if self.root.is_absolute() {
            self.root.clone()
        } else {
            std::env::current_dir()?.join(&self.root)
        };
        let normalized = if abs.exists() {
            abs.canonicalize()
                .with_context(|| format!("canonicalize cache root {}", abs.display()))?
        } else {
            let parent = abs.parent().unwrap_or_else(|| Path::new("."));
            let parent = parent
                .canonicalize()
                .with_context(|| format!("canonicalize cache parent {}", parent.display()))?;
            parent.join(abs.file_name().unwrap_or_default())
        };

        if normalized.parent().is_none() {
            anyhow::bail!("refusing to operate on filesystem root as cache root");
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                let home = PathBuf::from(home);
                if let Ok(home) = home.canonicalize() {
                    if normalized == home {
                        anyhow::bail!("refusing to operate on home directory as cache root");
                    }
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            if let Ok(cwd) = cwd.canonicalize() {
                if normalized == cwd {
                    anyhow::bail!("refusing to operate on current working directory as cache root");
                }
            }
        }
        Ok(())
    }

    fn require_safe_marked_cache_root_for_mutation(&self) -> anyhow::Result<()> {
        self.validate_safe_cache_root()?;
        if !self.root.is_dir() {
            return Ok(());
        }
        self.validate_app_cache_marker()
    }

    fn validate_name_component(kind: &str, value: &str) -> anyhow::Result<()> {
        if value.is_empty()
            || value == "."
            || value == ".."
            || value.contains('/')
            || value.contains('\\')
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            anyhow::bail!("invalid cache {kind}: {value:?}");
        }
        Ok(())
    }

    fn validate_ext(ext: &str) -> anyhow::Result<()> {
        if ext.is_empty() {
            return Ok(());
        }
        if ext == "."
            || ext == ".."
            || ext.contains('/')
            || ext.contains('\\')
            || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            anyhow::bail!("invalid cache extension: {ext:?}");
        }
        Ok(())
    }

    fn path_for(&self, namespace: &str, key: &CacheKey, ext: &str) -> anyhow::Result<PathBuf> {
        Self::validate_name_component("namespace", namespace)?;
        Self::validate_ext(ext)?;
        // The key becomes a filename component; reject path separators and
        // traversal instead of silently interpolating them.
        if key.0.contains('/') || key.0.contains('\\') || key.0 == "." || key.0 == ".." {
            anyhow::bail!("invalid cache key: {:?}", key.0);
        }
        let mut name = format!("{namespace}_{}", key.0);
        if !ext.is_empty() {
            name.push('.');
            name.push_str(ext);
        }
        Ok(self.shard_dir(key).join(name))
    }

    fn meta_path_for_data_path(path: &Path) -> PathBuf {
        let mut s = path.as_os_str().to_os_string();
        s.push(".meta.json");
        PathBuf::from(s)
    }

    fn lock_path_for_data_path(path: &Path) -> PathBuf {
        let mut s = path.as_os_str().to_os_string();
        s.push(".lock");
        PathBuf::from(s)
    }

    fn is_internal_file_name(name: &str) -> bool {
        name == Self::ROOT_MARKER_FILE
            || name.ends_with(".tmp")
            || name.ends_with(".meta.json")
            || name.ends_with(".lock")
    }

    fn acquire_entry_lock(&self, data_path: &Path) -> anyhow::Result<EntryLockOutcome> {
        self.acquire_entry_lock_with_timeout(data_path, self.lock_acquire_timeout_ms)
    }

    fn acquire_entry_lock_with_timeout(
        &self,
        data_path: &Path,
        timeout_ms: u64,
    ) -> anyhow::Result<EntryLockOutcome> {
        // Maintenance commands construct a default CacheStore even when a
        // shared writer owns this root. Locking must not depend on the
        // caller's metadata-verification preference.
        let lock_path = Self::lock_path_for_data_path(data_path);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .with_context(|| format!("open cache lock {}", lock_path.display()))?;
        let start = std::time::Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(EntryLockOutcome::Acquired(Some(EntryLock { _file: file }))),
                Err(std::fs::TryLockError::WouldBlock) => {
                    if start.elapsed() >= std::time::Duration::from_millis(timeout_ms) {
                        return Ok(EntryLockOutcome::Contended);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(std::fs::TryLockError::Error(e)) => {
                    return Err(e)
                        .with_context(|| format!("lock cache entry {}", lock_path.display()));
                }
            }
        }
    }

    fn compute_sha256_hex(bytes: &[u8]) -> String {
        let mut hasher = sha2::Sha256::new();
        hasher.update(bytes);
        hex::encode(hasher.finalize())
    }

    fn compress_deflate(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
        use flate2::write::ZlibEncoder;
        use std::io::Write as _;

        let mut enc = ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(bytes)?;
        Ok(enc.finish()?)
    }

    fn decompress_deflate_bounded(
        bytes: &[u8],
        expected_raw_len: u64,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        use flate2::read::ZlibDecoder;
        use std::io::Read as _;

        if expected_raw_len > Self::MAX_RAW_BYTES_DEFAULT {
            return Ok(None);
        }
        let cap = expected_raw_len.try_into().unwrap_or(usize::MAX);

        let dec = ZlibDecoder::new(bytes);
        let mut out = Vec::with_capacity(cap.min(16 * 1024 * 1024));
        // Read at most expected_raw_len + 1 so we can detect expansion past the declared length.
        let mut limited = dec.take(expected_raw_len.saturating_add(1));
        limited.read_to_end(&mut out)?;
        if (out.len() as u64) != expected_raw_len {
            return Ok(None);
        }
        Ok(Some(out))
    }

    fn write_meta_v2_for(
        &self,
        data_path: &Path,
        raw_bytes: &[u8],
        stored_bytes: &[u8],
        compression: CacheCompression,
    ) -> anyhow::Result<()> {
        let meta = CacheEntryMetaV2 {
            version: 2,
            stored_len: stored_bytes.len() as u64,
            raw_len: raw_bytes.len() as u64,
            sha256_hex: Self::compute_sha256_hex(raw_bytes),
            compression: compression.as_str().to_string(),
        };
        let meta_path = Self::meta_path_for_data_path(data_path);
        let bytes = serde_json::to_vec_pretty(&meta)
            .with_context(|| format!("serialize cache meta {}", meta_path.display()))?;
        Self::write_atomic_replace(&meta_path, &bytes)
            .with_context(|| format!("write cache meta {}", meta_path.display()))?;
        Ok(())
    }

    fn write_meta_v2_legacy_raw(&self, data_path: &Path, raw_bytes: &[u8]) -> anyhow::Result<()> {
        self.write_meta_v2_for(data_path, raw_bytes, raw_bytes, CacheCompression::None)
    }

    fn purge_data_and_meta(data_path: &Path) {
        let meta_path = Self::meta_path_for_data_path(data_path);
        // Cache data + meta are app-cache content: route through the typed
        // safe_remove_file so the deletion site carries the compile-time
        // "auto-deletable" marker. The persistent synchronization file must
        // survive purging; readers/writers may already hold its inode.
        let _ = panobella_paths::safe_remove_file(&panobella_paths::app_cache_path(
            data_path.to_path_buf(),
        ));
        let _ = panobella_paths::safe_remove_file(&panobella_paths::app_cache_path(meta_path));
    }

    fn decode_and_verify_v2(
        &self,
        data_path: &Path,
        stored_bytes: &[u8],
        meta: &CacheEntryMetaV2,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        let compression = CacheCompression::from_str_lossy(&meta.compression);
        // Quick sanity checks before we attempt any (possibly-expanding) decode.
        if meta.raw_len > Self::MAX_RAW_BYTES_DEFAULT {
            Self::purge_data_and_meta(data_path);
            return Ok(None);
        }

        let raw = match compression {
            CacheCompression::None => stored_bytes.to_vec(),
            CacheCompression::Deflate => {
                match Self::decompress_deflate_bounded(stored_bytes, meta.raw_len) {
                    Ok(Some(v)) => v,
                    _ => {
                        Self::purge_data_and_meta(data_path);
                        return Ok(None);
                    }
                }
            }
        };

        if self.verify_mode != CacheVerifyMode::Off {
            let ok_len =
                meta.stored_len == stored_bytes.len() as u64 && meta.raw_len == raw.len() as u64;
            if !ok_len {
                Self::purge_data_and_meta(data_path);
                return Ok(None);
            }
            if self.verify_mode == CacheVerifyMode::Sha256 {
                let h = Self::compute_sha256_hex(&raw);
                if h != meta.sha256_hex {
                    Self::purge_data_and_meta(data_path);
                    return Ok(None);
                }
            }
        }
        Ok(Some(raw))
    }

    fn decode_and_verify_v1(
        &self,
        data_path: &Path,
        stored_bytes: &[u8],
        meta: &CacheEntryMetaV1,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        if meta.version != 1 {
            Self::purge_data_and_meta(data_path);
            return Ok(None);
        }
        if self.verify_mode != CacheVerifyMode::Off {
            if meta.len != stored_bytes.len() as u64 {
                Self::purge_data_and_meta(data_path);
                return Ok(None);
            }
            if self.verify_mode == CacheVerifyMode::Sha256 {
                let h = Self::compute_sha256_hex(stored_bytes);
                if h != meta.sha256_hex {
                    Self::purge_data_and_meta(data_path);
                    return Ok(None);
                }
            }
        }
        // Migrate v1 metadata lazily to v2 (raw, uncompressed).
        let _ = self.write_meta_v2_legacy_raw(data_path, stored_bytes);
        Ok(Some(stored_bytes.to_vec()))
    }

    fn decode_verify_or_purge(
        &self,
        data_path: &Path,
        stored_bytes: &[u8],
    ) -> anyhow::Result<Option<Vec<u8>>> {
        let meta_path = Self::meta_path_for_data_path(data_path);
        if !meta_path.is_file() {
            if self.require_meta {
                Self::purge_data_and_meta(data_path);
                return Ok(None);
            }
            let _ = self.write_meta_v2_legacy_raw(data_path, stored_bytes);
            return Ok(Some(stored_bytes.to_vec()));
        }

        let meta_bytes = match std::fs::read(&meta_path) {
            Ok(b) => b,
            Err(_) => {
                Self::purge_data_and_meta(data_path);
                return Ok(None);
            }
        };

        if let Ok(meta2) = serde_json::from_slice::<CacheEntryMetaV2>(&meta_bytes) {
            if meta2.version == 2 {
                return self.decode_and_verify_v2(data_path, stored_bytes, &meta2);
            }
        }
        if let Ok(meta1) = serde_json::from_slice::<CacheEntryMetaV1>(&meta_bytes) {
            return self.decode_and_verify_v1(data_path, stored_bytes, &meta1);
        }

        Self::purge_data_and_meta(data_path);
        Ok(None)
    }

    fn encode_for_store(&self, raw_bytes: &[u8]) -> anyhow::Result<(Vec<u8>, CacheCompression)> {
        match self.compression {
            CacheCompression::None => Ok((raw_bytes.to_vec(), CacheCompression::None)),
            CacheCompression::Deflate => {
                let compressed = Self::compress_deflate(raw_bytes)?;
                // Avoid pointless compression overhead.
                if compressed.len() < raw_bytes.len() {
                    Ok((compressed, CacheCompression::Deflate))
                } else {
                    Ok((raw_bytes.to_vec(), CacheCompression::None))
                }
            }
        }
    }

    pub fn exists(&self, namespace: &str, key: &CacheKey, ext: &str) -> bool {
        let Ok(path) = self.path_for(namespace, key, ext) else {
            return false;
        };
        if !path.is_file() {
            return false;
        }
        let _lock = match self.acquire_entry_lock_with_timeout(&path, 200) {
            Ok(EntryLockOutcome::Acquired(lock)) => lock,
            _ => return false,
        };
        let Ok(stored_bytes) = std::fs::read(&path) else {
            return false;
        };
        self.decode_verify_or_purge(&path, &stored_bytes)
            .map(|v| v.is_some())
            .unwrap_or(false)
    }

    pub fn get_bytes(
        &mut self,
        namespace: &str,
        key: &CacheKey,
        ext: &str,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        let path = self.path_for(namespace, key, ext)?;

        if !path.is_file() {
            self.stats.miss(namespace);
            return Ok(None);
        }
        // Protect the entire data+metadata read/verification transaction,
        // including invalid-entry cleanup, not just a check before reading.
        let _lock = match self.acquire_entry_lock_with_timeout(&path, 200) {
            Ok(EntryLockOutcome::Acquired(lock)) => lock,
            Ok(EntryLockOutcome::Contended) | Err(_) => {
                self.stats.miss(namespace);
                return Ok(None);
            }
        };

        match std::fs::read(&path) {
            Ok(stored_bytes) => {
                let Some(raw_bytes) = self.decode_verify_or_purge(&path, &stored_bytes)? else {
                    self.stats.miss(namespace);
                    return Ok(None);
                };
                self.stats.hit(namespace);
                self.stats.read_bytes(namespace, stored_bytes.len() as u64);
                Ok(Some(raw_bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.stats.miss(namespace);
                Ok(None)
            }
            Err(e) => {
                // Best-effort reads (mirror of the put-side degradation):
                // an unreadable entry (permissions, transient I/O) is a
                // miss, not a render failure — every consumer recomputes
                // the stage identically without it.
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "cache read failed; treating as miss"
                );
                self.stats.miss(namespace);
                Ok(None)
            }
        }
    }

    pub fn put_bytes(
        &mut self,
        namespace: &str,
        key: &CacheKey,
        ext: &str,
        bytes: &[u8],
    ) -> anyhow::Result<PathBuf> {
        self.ensure_app_cache_marker()?;
        let dir = self.shard_dir(key);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("create cache dir {}", dir.display()))?;

        let path = self.path_for(namespace, key, ext)?;
        let (stored, compression) = self.encode_for_store(bytes)?;

        // Every access participates: a default-mode maintenance process
        // must not purge a shared writer's data/metadata mid-commit.
        let _lock = match self.acquire_entry_lock(&path)? {
            EntryLockOutcome::Contended => {
                // Degrade to cache-skip: the render (or other caller) keeps
                // going without populating the cache for this entry.
                tracing::warn!(
                    path = %path.display(),
                    "cache entry locked by another writer; skipping cache store"
                );
                return Ok(path);
            }
            EntryLockOutcome::Acquired(lock) => lock,
        };

        // Commit order depends on compression. In non-shared mode a crash
        // between the two writes must never leave a payload the on-demand
        // legacy recovery would misread: legacy recovery assumes the stored
        // bytes are RAW, which is only true for uncompressed entries. Raw
        // entries keep payload-first (legacy recovery is exactly right
        // there); compressed entries commit metadata FIRST — a crash then
        // leaves an orphan meta the integrity sweep cleans, never a
        // deflate payload presented as raw.
        if compression == CacheCompression::None {
            Self::write_atomic_replace(&path, &stored)
                .with_context(|| format!("commit cache {}", path.display()))?;
            self.write_meta_v2_for(&path, bytes, &stored, compression)?;
        } else {
            self.write_meta_v2_for(&path, bytes, &stored, compression)?;
            Self::write_atomic_replace(&path, &stored)
                .with_context(|| format!("commit cache {}", path.display()))?;
        }
        self.stats.store(namespace);
        self.stats.write_bytes(namespace, stored.len() as u64);
        Ok(path)
    }

    fn tmp_counter() -> &'static AtomicU64 {
        static C: AtomicU64 = AtomicU64::new(0);
        &C
    }

    fn unique_tmp_path_for(dst: &Path) -> PathBuf {
        let pid = std::process::id();
        let n = Self::tmp_counter().fetch_add(1, Ordering::Relaxed);

        // Keep temp file in the same directory so rename is atomic.
        let dir = dst.parent().unwrap_or_else(|| Path::new("."));
        let name = dst.file_name().and_then(|s| s.to_str()).unwrap_or("cache");
        // Suffix with `.tmp` so best-effort scanners skip it.
        dir.join(format!("{name}.{pid}.{n}.tmp"))
    }

    fn atomic_replace_file(src: &Path, dst: &Path) -> anyhow::Result<()> {
        // Single atomic rename, no fallback. `std::fs::rename` already
        // replaces an existing destination on every supported platform: on
        // Windows it is `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING` (see
        // the std docs for `fs::rename`), so the historic "rename does not
        // replace on Windows" premise was wrong and the remove-then-rename
        // fallback only ever opened a window where `dst` was deleted with no
        // atomic replacement (the fallback fired on *any* rename error on any
        // platform, not just Windows). If Windows CI ever shows a rename
        // failure where the destination exists, the right fix is a retry on
        // sharing violations, not a non-atomic remove+rename. Verification
        // level: code review against std semantics; Windows CI is the runtime
        // check (this host is macOS/Linux only).
        std::fs::rename(src, dst).with_context(|| format!("rename {}", dst.display()))
    }

    fn write_atomic_replace(dst: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        let tmp = Self::unique_tmp_path_for(dst);
        std::fs::write(&tmp, bytes).with_context(|| format!("write {}", tmp.display()))?;
        Self::atomic_replace_file(&tmp, dst)
            .with_context(|| format!("commit {}", dst.display()))?;
        Ok(())
    }

    pub fn usage_by_namespace(&self) -> anyhow::Result<BTreeMap<String, u64>> {
        let mut out: BTreeMap<String, u64> = BTreeMap::new();
        if !self.root.is_dir() {
            return Ok(out);
        }
        for entry in walkdir::WalkDir::new(&self.root)
            .into_iter()
            .filter_map(Result::ok)
        {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if Self::is_internal_file_name(name) {
                continue;
            }
            // Data file names are "<namespace>_<key-hash>.<ext>"; the key
            // hash never contains underscores, so splitting at the LAST one
            // keeps multi-word namespaces (semantic_masks) intact instead of
            // attributing them to their first word.
            let ns = name.rsplit_once('_').map(|(ns, _)| ns).unwrap_or("");
            let md = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            *out.entry(ns.to_string()).or_insert(0) += md.len();
        }
        Ok(out)
    }

    pub fn integrity_check(&self, fix: bool) -> anyhow::Result<CacheIntegrityReport> {
        if fix {
            self.require_safe_marked_cache_root_for_mutation()?;
        }
        let mut report = CacheIntegrityReport::default();
        if !self.root.is_dir() {
            return Ok(report);
        }
        for entry in walkdir::WalkDir::new(&self.root)
            .into_iter()
            .filter_map(Result::ok)
        {
            let p = entry.path().to_path_buf();
            if !p.is_file() {
                continue;
            }
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");

            if name == Self::ROOT_MARKER_FILE || name.ends_with(".tmp") || name.ends_with(".lock") {
                continue;
            }
            if p.starts_with(self.adapters_scratch_root()) {
                continue; // External-tool work files are not cache entries.
            }
            let data_path = if name.ends_with(".meta.json") {
                p.with_extension("").with_extension("")
            } else {
                p.clone()
            };
            let _lock = match self.acquire_entry_lock_with_timeout(&data_path, 0)? {
                EntryLockOutcome::Acquired(lock) => lock,
                EntryLockOutcome::Contended => continue,
            };

            // Clean up orphaned sidecar metadata files under the same lock
            // as their writer, including paths containing non-UTF8 bytes.
            if name.ends_with(".meta.json") {
                if !data_path.is_file() {
                    report.orphan_meta += 1;
                    if fix {
                        Self::safe_remove_cache_content(&p);
                    }
                }
                continue;
            }
            // Same last-underscore rule as usage_by_namespace: multi-word
            // namespaces must not be truncated at their first word.
            let ns = name
                .rsplit_once('_')
                .map(|(ns, _)| ns)
                .unwrap_or("")
                .to_string();
            let md = entry.metadata().ok();
            report.total_files += 1;
            report.total_bytes += md.as_ref().map(|m| m.len()).unwrap_or(0);
            *report.bytes_by_namespace.entry(ns).or_insert(0) +=
                md.as_ref().map(|m| m.len()).unwrap_or(0);

            let data = match std::fs::read(&p) {
                Ok(b) => b,
                Err(e) => {
                    report.corrupt.push(CacheCorruptEntry {
                        path: p.clone(),
                        reason: format!("read failed: {e}"),
                    });
                    continue;
                }
            };
            let meta_path = Self::meta_path_for_data_path(&p);
            if !meta_path.is_file() {
                report.missing_meta += 1;
                if fix {
                    let _ = self.write_meta_v2_legacy_raw(&p, &data);
                }
                continue;
            }
            let meta_bytes = std::fs::read(&meta_path).ok();
            let Some(meta_bytes) = meta_bytes else {
                report.corrupt.push(CacheCorruptEntry {
                    path: p.clone(),
                    reason: "meta read failed".to_string(),
                });
                if fix {
                    Self::safe_remove_cache_content(&p);
                    Self::safe_remove_cache_content(&meta_path);
                }
                continue;
            };

            let mut ok = false;
            if let Ok(meta2) = serde_json::from_slice::<CacheEntryMetaV2>(&meta_bytes) {
                if meta2.version == 2 {
                    let compression = CacheCompression::from_str_lossy(&meta2.compression);
                    let raw = match compression {
                        CacheCompression::None => Ok(data.clone()),
                        CacheCompression::Deflate => {
                            Self::decompress_deflate_bounded(&data, meta2.raw_len)
                                .map(|v| v.ok_or_else(|| anyhow::anyhow!("deflate decode failed")))
                                .and_then(|v| v)
                        }
                    };
                    if let Ok(raw) = raw {
                        ok = meta2.stored_len == data.len() as u64
                            && meta2.raw_len == raw.len() as u64
                            && Self::compute_sha256_hex(&raw) == meta2.sha256_hex;
                    }
                }
            } else if let Ok(meta1) = serde_json::from_slice::<CacheEntryMetaV1>(&meta_bytes) {
                ok = meta1.version == 1
                    && meta1.len == data.len() as u64
                    && Self::compute_sha256_hex(&data) == meta1.sha256_hex;
                if ok && fix {
                    let _ = self.write_meta_v2_legacy_raw(&p, &data);
                }
            } else {
                report.corrupt.push(CacheCorruptEntry {
                    path: p.clone(),
                    reason: "invalid meta json".to_string(),
                });
                if fix {
                    Self::safe_remove_cache_content(&p);
                    Self::safe_remove_cache_content(&meta_path);
                }
                continue;
            }

            if !ok {
                report.corrupt.push(CacheCorruptEntry {
                    path: p.clone(),
                    reason: "checksum/length mismatch".to_string(),
                });
                if fix {
                    Self::safe_remove_cache_content(&p);
                    Self::safe_remove_cache_content(&meta_path);
                }
            }
        }
        Ok(report)
    }

    pub fn get_json<T: DeserializeOwned>(
        &mut self,
        namespace: &str,
        key: &CacheKey,
    ) -> anyhow::Result<Option<T>> {
        let Some(bytes) = self.get_bytes(namespace, key, "json")? else {
            return Ok(None);
        };
        match serde_json::from_slice(&bytes) {
            Ok(v) => Ok(Some(v)),
            Err(error) => {
                tracing::warn!(namespace, key = %key.0, %error, "ignoring undecodable cached JSON");
                Ok(None)
            }
        }
    }

    pub fn put_json<T: Serialize>(
        &mut self,
        namespace: &str,
        key: &CacheKey,
        value: &T,
    ) -> anyhow::Result<PathBuf> {
        let bytes = serde_json::to_vec_pretty(value)
            .with_context(|| format!("serialize cache json {namespace} {}", key.0))?;
        self.put_bytes(namespace, key, "json", &bytes)
    }

    pub fn total_bytes(&self) -> anyhow::Result<u64> {
        let mut total = 0u64;
        if !self.root.is_dir() {
            return Ok(0);
        }
        for entry in walkdir::WalkDir::new(&self.root)
            .into_iter()
            .filter_map(Result::ok)
        {
            let md = match entry.metadata() {
                Ok(v) => v,
                Err(_) => continue,
            };
            if md.is_file() {
                let name = entry
                    .path()
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                if Self::is_internal_file_name(name) {
                    continue;
                }
                total = total.saturating_add(md.len());
            }
        }
        Ok(total)
    }

    pub fn prune_to_max_bytes(&self, max_bytes: u64) -> anyhow::Result<u64> {
        self.require_safe_marked_cache_root_for_mutation()?;
        if !self.root.is_dir() {
            return Ok(0);
        }

        #[derive(Clone)]
        struct Item {
            path: PathBuf,
            len: u64,
            mtime: std::time::SystemTime,
        }

        let mut items = Vec::new();
        let mut total = 0u64;
        let adapters_root = self.adapters_scratch_root();
        for entry in walkdir::WalkDir::new(&self.root)
            .into_iter()
            .filter_map(Result::ok)
        {
            let md = match entry.metadata() {
                Ok(v) => v,
                Err(_) => continue,
            };
            if !md.is_file() {
                continue;
            }

            let p = entry.path();
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            // Only prune actual data blobs, not sidecars or temp files.
            if Self::is_internal_file_name(name) {
                continue;
            }
            // Adapter scratch inputs are live working files for a concurrent
            // adapter-using render — exactly the hazard
            // `sweep_adapter_scratch`'s min-age floor exists for. LRU pruning
            // must honor the same floor (an aggressive prune during a render
            // would otherwise delete the adapter's scratch inputs mid-run).
            if p.starts_with(&adapters_root) {
                let age = match std::time::SystemTime::now()
                    .duration_since(md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH))
                {
                    Ok(a) => a,
                    Err(_) => continue,
                };
                if age < Self::ADAPTER_SCRATCH_MIN_AGE {
                    continue;
                }
            }
            total = total.saturating_add(md.len());
            items.push(Item {
                path: p.to_path_buf(),
                len: md.len(),
                mtime: md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH),
            });
        }

        if total <= max_bytes {
            return Ok(0);
        }

        items.sort_by(|a, b| a.mtime.cmp(&b.mtime).then_with(|| a.path.cmp(&b.path)));

        let mut removed = 0u64;
        for it in items {
            if total <= max_bytes {
                break;
            }
            if it.path.starts_with(self.adapters_scratch_root()) {
                continue;
            }
            let _lock = match self.acquire_entry_lock_with_timeout(&it.path, 0)? {
                EntryLockOutcome::Acquired(lock) => lock,
                EntryLockOutcome::Contended => continue,
            };
            // Both the data blob and its sidecar meta are cache content, so
            // route both through the typed helper. The condition preserves
            // the original "only count if data file actually removed" behavior.
            let data_removed = panobella_paths::safe_remove_file(&panobella_paths::app_cache_path(
                it.path.clone(),
            ))
            .is_ok();
            if data_removed {
                Self::safe_remove_cache_content(&Self::meta_path_for_data_path(&it.path));
                total = total.saturating_sub(it.len);
                removed = removed.saturating_add(it.len);
            }
        }

        Ok(removed)
    }

    /// Root of the adapter scratch area (`<cache>/adapters`).
    fn adapters_scratch_root(&self) -> PathBuf {
        self.root.join("adapters")
    }

    /// Sweep adapter scratch directories (`<cache>/adapters/**`).
    ///
    /// Data and temporary files older than `min_age` are removed. A suffix
    /// alone is not proof that a file is orphaned; fresh temporary files and
    /// synchronization files are retained. Empty directories are pruned.
    /// Normal cache entries outside `adapters/` are never touched.
    ///
    /// Adapter ownership protocol (single pass): there is NO discovery snapshot
    /// and NO age-only fallback. The sweeper NEVER decides from lock-file
    /// EXISTENCE — only from lock OWNERSHIP, taken at a single protocol point
    /// per candidate directory:
    ///
    /// 1. Live-walk `adapters/`, grouping aged (>= `min_age`) non-lock
    ///    candidate files by their containing directory. The pre-lock mtime
    ///    read is only a FILTER; classification is re-done authoritatively
    ///    under the directory's lock (step 3).
    /// 2. For each directory owning at least one candidate: open-or-create
    ///    its `.run.lock` through the shared inode-safe
    ///    [`open_persistent_lock_file`] (the SAME function the run side's
    ///    acquisition uses, so a first registration and this sweep race on
    ///    ONE inode, never two) and `try_lock` it EXCLUSIVE. This
    ///    open+create+try_lock is the entire decision: acquirable means no
    ///    live owner exists (the OS released the lock on owner death).
    /// 3. Owned: re-stat EVERY candidate file NOW, under the lock, and
    ///    delete the aged non-lock ones while still holding it — no run can
    ///    begin unprotected file use in this directory during the window.
    /// 4. Contended (`WouldBlock`) means a LIVE run — the whole directory
    ///    is skipped regardless of file age (age is not owner death, the
    ///    A07 lesson). An OPEN error means unknown ownership — treated as
    ///    live too; the sweep fails toward preservation. Both count in
    ///    [`ScratchSweepReport::skipped_live_dirs`].
    ///
    /// This closes the registration race: a legacy (lockless)
    /// directory whose first `.run.lock` appears between candidate
    /// discovery and per-dir ownership is resolved by lock ownership at the
    /// per-dir point, not by the stale discovery observation — the new
    /// owner holds the lock, the sweeper observes `WouldBlock`, and the
    /// owner's files survive. There is no check-then-delete window: every
    /// deletion happens while this process holds the directory's exclusive
    /// lock, and a run can only enter the directory by acquiring that same
    /// lock (which blocks until the sweeper releases it).
    ///
    /// Sweeper-created `.run.lock` consequence: when the sweeper opens the
    /// FIRST `.run.lock` of a previously-legacy directory, that file is
    /// persistent (never unlinked, A06). All future sweeps classify the
    /// directory as a run directory and take its lock before touching
    /// anything, and the directory can never be pruned while it holds only
    /// its lock file (the never-empty contract below). This is the accepted
    /// cost of persistent inode identity.
    ///
    /// Lock order / ownership scope:
    /// the per-directory `.run.lock` is EXCLUSIVE; it is held for the run's
    /// lifetime on the run side (`acquire_adapter_run_lock`, bounded-wait
    /// then retryable failure) and briefly (single `try_lock`, never waits)
    /// on the sweep side. It does NOT nest with batch state locks, cache
    /// entry locks (`EntryLock`), or the temporary-copy reclamation lock —
    /// no code path takes two of these locks at once, and neither side
    /// blocks while holding another lock (the sweep never waits; the run
    /// side waits only for a `.run.lock` and fails retryably past its
    /// budget), so no lock cycle — hence no deadlock — is possible with the
    /// existing run serialization.
    ///
    /// The `.run.lock` files themselves are never removed or unlinked
    /// (persistent lock inode identity, A06). Empty-directory pruning is
    /// unchanged: a directory holding ANY `.lock` file is not empty and is
    /// never pruned; only genuinely empty directories are removed.
    pub fn sweep_adapter_scratch(
        &self,
        min_age: std::time::Duration,
    ) -> anyhow::Result<ScratchSweepReport> {
        self.sweep_adapter_scratch_inner(min_age, None, None)
    }

    /// Test seam: identical sweep with callbacks at the two protocol
    /// interleaving points — `after_discovery` (after candidate collection,
    /// BEFORE any per-directory ownership: the registration-race
    /// window) and `in_ownership` (while a directory's exclusive lock is
    /// held, after ownership, BEFORE deletion). Lets tests interleave run
    /// activity deterministically at the exact protocol points.
    #[cfg(test)]
    fn sweep_adapter_scratch_with_pause(
        &self,
        min_age: std::time::Duration,
        after_discovery: Option<&dyn Fn()>,
        in_ownership: Option<&dyn Fn()>,
    ) -> anyhow::Result<ScratchSweepReport> {
        self.sweep_adapter_scratch_inner(min_age, after_discovery, in_ownership)
    }

    fn sweep_adapter_scratch_inner(
        &self,
        min_age: std::time::Duration,
        after_discovery: Option<&dyn Fn()>,
        in_ownership: Option<&dyn Fn()>,
    ) -> anyhow::Result<ScratchSweepReport> {
        self.require_safe_marked_cache_root_for_mutation()?;
        let mut report = ScratchSweepReport::default();
        let adapters_root = self.adapters_scratch_root();
        if !adapters_root.is_dir() {
            return Ok(report);
        }

        let now = std::time::SystemTime::now();

        // Pass 1 (discovery): live-walk and group aged candidate files by
        // their containing directory. No lock existence is consulted — a
        // directory qualifies purely by owning an aged non-lock file. The
        // mtime read here is a FILTER only; classification is redone under
        // the directory lock. Metadata/discovery errors preserve the file
        // (it is never made a candidate).
        let mut candidates: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
        let mut dirs: Vec<PathBuf> = Vec::new();
        for entry in walkdir::WalkDir::new(&adapters_root)
            .into_iter()
            .filter_map(Result::ok)
        {
            let p = entry.path();
            if p.is_dir() {
                if p != adapters_root {
                    dirs.push(p.to_path_buf());
                }
                continue;
            }
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.ends_with(".lock") {
                // Synchronization files (`.run.lock`, entry `.lock`s) are
                // never candidates and never deleted by this sweep.
                continue;
            }
            let md = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue, // unobservable -> preserved, not swept
            };
            let older_than_min_age = md
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .map(|age| age >= min_age)
                .unwrap_or(false);
            if !older_than_min_age {
                continue;
            }
            if let Some(parent) = p.parent() {
                candidates
                    .entry(parent.to_path_buf())
                    .or_default()
                    .push(p.to_path_buf());
            }
        }

        // Registration-race window: everything observed above
        // is now potentially stale; the per-dir lock ownership below is the
        // only decision point. Tests pause here to inject a first
        // registration.
        if let Some(cb) = after_discovery {
            cb();
        }

        // Pass 2 (per-directory ownership): every deletion happens while
        // this process holds the candidate directory's exclusive
        // `.run.lock`, acquired through the shared inode-safe opener so a
        // concurrent first registration and this sweep contend on ONE
        // inode.
        for (dir, files) in &candidates {
            let lock_path = dir.join(".run.lock");
            let file = match crate::open_persistent_lock_file(&lock_path) {
                Ok(f) => f,
                Err(_) => {
                    // Conservative: cannot observe ownership -> treat as
                    // live and skip the whole directory (preservation).
                    report.skipped_live_dirs = report.skipped_live_dirs.saturating_add(1);
                    continue;
                }
            };
            match file.try_lock() {
                Ok(()) => {}
                Err(_) => {
                    // Contended (live run) or OS lock error: the whole
                    // directory is skipped regardless of file age.
                    drop(file);
                    report.skipped_live_dirs = report.skipped_live_dirs.saturating_add(1);
                    continue;
                }
            }
            // Sweep owned: authoritative classification + deletion happen
            // while this handle holds the lock. The test pause sits here
            // (inside sweep ownership, before any deletion).
            if let Some(cb) = in_ownership {
                cb();
            }
            for p in files {
                // Re-read every candidate's metadata NOW, under the lock —
                // the pre-lock observation is not authority. Any stat
                // failure preserves the file.
                let md = match std::fs::metadata(p) {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                if md.is_dir() {
                    continue;
                }
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name.ends_with(".lock") {
                    continue; // defensive: candidates never include these
                }
                let older_than_min_age = md
                    .modified()
                    .ok()
                    .and_then(|m| now.duration_since(m).ok())
                    .map(|age| age >= min_age)
                    .unwrap_or(false);
                if !older_than_min_age {
                    continue;
                }
                let len = md.len();
                if std::fs::remove_file(p).is_ok() {
                    report.removed_files = report.removed_files.saturating_add(1);
                    report.removed_bytes = report.removed_bytes.saturating_add(len);
                }
            }
            // The lock releases when `file` drops at the end of this
            // iteration.
        }

        // Prune now-empty directories, deepest first. A directory still
        // holding its persistent `.run.lock` (or any `.lock` file) is not
        // empty, so lock-file identity survives pruning; only genuinely
        // empty directories are removed.
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in dirs {
            let _ = std::fs::remove_dir(&d);
        }

        Ok(report)
    }

    /// Default minimum age before adapter scratch data/temp files are swept.
    pub const ADAPTER_SCRATCH_MIN_AGE: std::time::Duration =
        std::time::Duration::from_secs(7 * 24 * 3600);

    /// Prune cache content to `max_bytes` (LRU by mtime) *and* sweep adapter
    /// scratch leftovers with the default age threshold.
    ///
    /// Returns the bytes removed by the LRU prune plus the scratch sweep
    /// report. Opt-in replacement for `prune_to_max_bytes` for entry points
    /// that also own adapter scratch hygiene.
    pub fn prune_with_scratch(&self, max_bytes: u64) -> anyhow::Result<(u64, ScratchSweepReport)> {
        let removed = self.prune_to_max_bytes(max_bytes)?;
        let scratch = self.sweep_adapter_scratch(Self::ADAPTER_SCRATCH_MIN_AGE)?;
        Ok((removed, scratch))
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct CacheIntegrityReport {
    pub total_files: u64,
    pub total_bytes: u64,
    pub missing_meta: u64,
    #[serde(default)]
    pub orphan_meta: u64,
    pub bytes_by_namespace: BTreeMap<String, u64>,
    #[serde(default)]
    pub corrupt: Vec<CacheCorruptEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheCorruptEntry {
    pub path: PathBuf,
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn undecodable_json_is_a_cache_miss() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = CacheStore::new(dir.path().to_path_buf());
        let key = CacheKey::hash_str("invalid-json");
        cache.put_bytes("test", &key, "json", b"{broken").unwrap();
        assert!(cache
            .get_json::<serde_json::Value>("test", &key)
            .unwrap()
            .is_none());
        cache
            .put_json("test", &key, &serde_json::json!({"recomputed": true}))
            .unwrap();
        assert_eq!(
            cache
                .get_json::<serde_json::Value>("test", &key)
                .unwrap()
                .unwrap()["recomputed"],
            true
        );
    }

    #[test]
    fn cache_key_is_deterministic() {
        assert_eq!(CacheKey::hash_str("abc"), CacheKey::hash_str("abc"));
        assert_ne!(CacheKey::hash_str("abc"), CacheKey::hash_str("abcd"));
    }

    #[test]
    fn cache_key_parse_validates_hex() {
        assert!("abc".parse::<CacheKey>().is_err());
        assert!("g".repeat(64).parse::<CacheKey>().is_err());
        assert!("A".repeat(64).parse::<CacheKey>().is_ok());
    }

    #[test]
    fn put_then_get_json_roundtrips() {
        #[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
        struct X {
            a: u32,
            b: String,
        }

        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        let key = CacheKey::hash_str("k");
        store
            .put_json(
                "unit",
                &key,
                &X {
                    a: 1,
                    b: "x".into(),
                },
            )
            .unwrap();
        let got: Option<X> = store.get_json("unit", &key).unwrap();
        assert_eq!(
            got,
            Some(X {
                a: 1,
                b: "x".into()
            })
        );
        assert!(store.stats().hits.get("unit").copied().unwrap_or(0) >= 1);
    }

    #[test]
    fn io_byte_counters_track_reads_and_writes() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        let key = CacheKey::hash_str("io-bytes");
        store.put_bytes("unit", &key, "bin", b"abcd").unwrap();
        let _ = store.get_bytes("unit", &key, "bin").unwrap().unwrap();

        assert_eq!(store.stats().write_bytes.get("unit").copied(), Some(4));
        assert_eq!(store.stats().read_bytes.get("unit").copied(), Some(4));
    }

    #[test]
    fn integrity_check_detects_checksum_mismatch_and_can_fix() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        let key = CacheKey::hash_str("k");
        store.put_bytes("unit", &key, "bin", b"hello").unwrap();
        let path = store.path_for("unit", &key, "bin").unwrap();
        // Corrupt the data file without updating metadata.
        std::fs::write(&path, b"HELLO").unwrap();
        let report = store.integrity_check(false).unwrap();
        assert!(report.corrupt.iter().any(|c| c.path == path));

        let report2 = store.integrity_check(true).unwrap();
        assert!(report2.corrupt.iter().any(|c| c.path == path));
        assert!(!path.is_file());
    }

    #[test]
    fn destructive_cache_ops_refuse_unmarked_directories() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("not_cache_data.bin"), b"keep").unwrap();
        let store = CacheStore::new(dir.path().to_path_buf());

        assert!(store.prune_to_max_bytes(0).is_err());
        assert!(store.integrity_check(true).is_err());
        assert!(dir.path().join("not_cache_data.bin").is_file());
    }

    #[test]
    fn destructive_cache_ops_allow_marked_app_cache() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        let key = CacheKey::hash_str("marked");
        let data_path = store.put_bytes("unit", &key, "bin", b"hello").unwrap();

        assert!(dir.path().join(CacheStore::ROOT_MARKER_FILE).is_file());
        let removed = store.prune_to_max_bytes(0).unwrap();
        assert!(removed > 0);
        assert!(!data_path.is_file());
    }

    #[test]
    fn destructive_cache_ops_refuse_dangerous_roots_even_if_marked() {
        let cwd = std::env::current_dir().unwrap();
        let store = CacheStore::new(cwd);
        assert!(store.prune_to_max_bytes(0).is_err());
    }

    #[test]
    fn compression_roundtrip_reduces_disk_bytes_for_repetitive_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        store.set_compression(CacheCompression::Deflate);

        let key = CacheKey::hash_str("compress");
        let payload = vec![b'a'; 128 * 1024];
        store.put_bytes("unit", &key, "bin", &payload).unwrap();
        let got = store.get_bytes("unit", &key, "bin").unwrap().unwrap();
        assert_eq!(got, payload);

        let data_path = store.path_for("unit", &key, "bin").unwrap();
        let data_len = std::fs::metadata(&data_path).unwrap().len();
        assert!(
            data_len < payload.len() as u64,
            "expected compressed payload on disk"
        );

        let meta_path = CacheStore::meta_path_for_data_path(&data_path);
        let meta_bytes = std::fs::read(meta_path).unwrap();
        let meta: CacheEntryMetaV2 = serde_json::from_slice(&meta_bytes).unwrap();
        assert_eq!(meta.version, 2);
        assert_eq!(meta.compression, "deflate");
    }

    #[test]
    fn v1_metadata_is_accepted_and_migrated_to_v2() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        store.set_verify_mode(CacheVerifyMode::Sha256);

        let key = CacheKey::hash_str("legacy-v1");
        let data_path = store.path_for("unit", &key, "bin").unwrap();
        std::fs::create_dir_all(data_path.parent().unwrap()).unwrap();
        std::fs::write(&data_path, b"hello-v1").unwrap();

        let v1 = CacheEntryMetaV1 {
            version: 1,
            len: 8,
            sha256_hex: CacheStore::compute_sha256_hex(b"hello-v1"),
        };
        let meta_path = CacheStore::meta_path_for_data_path(&data_path);
        std::fs::write(&meta_path, serde_json::to_vec_pretty(&v1).unwrap()).unwrap();

        let got = store.get_bytes("unit", &key, "bin").unwrap().unwrap();
        assert_eq!(got, b"hello-v1");

        let migrated_meta: CacheEntryMetaV2 =
            serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
        assert_eq!(migrated_meta.version, 2);
        assert_eq!(migrated_meta.compression, "none");
        assert_eq!(migrated_meta.raw_len, 8);
    }

    #[test]
    fn compressed_corruption_is_detected_and_purged() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        store.set_compression(CacheCompression::Deflate);
        store.set_verify_mode(CacheVerifyMode::Sha256);

        let key = CacheKey::hash_str("compressed-corrupt");
        let payload = vec![42u8; 64 * 1024];
        store.put_bytes("unit", &key, "bin", &payload).unwrap();
        let data_path = store.path_for("unit", &key, "bin").unwrap();

        std::fs::write(&data_path, b"corrupt").unwrap();
        let got = store.get_bytes("unit", &key, "bin").unwrap();
        assert!(got.is_none());
        assert!(!data_path.is_file());
    }

    #[test]
    fn concurrent_puts_do_not_corrupt_shared_entry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let payload = vec![b'x'; 256 * 1024];
        let key = CacheKey::from_bytes(&payload);

        let threads = 8;
        let payload = Arc::new(payload);
        let mut handles = Vec::new();
        for _ in 0..threads {
            let root = root.clone();
            let payload = payload.clone();
            let key = key.clone();
            handles.push(thread::spawn(move || {
                let mut s = CacheStore::new(root);
                s.set_compression(CacheCompression::Deflate);
                s.set_verify_mode(CacheVerifyMode::Sha256);
                s.set_require_meta(true);
                s.put_bytes("unit", &key, "bin", &payload).unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let mut s = CacheStore::new(dir.path().to_path_buf());
        s.set_verify_mode(CacheVerifyMode::Sha256);
        s.set_require_meta(true);
        let got = s.get_bytes("unit", &key, "bin").unwrap().unwrap();
        assert_eq!(got.len(), 256 * 1024);
        assert!(got.iter().all(|&b| b == b'x'));

        let report = s.integrity_check(false).unwrap();
        assert!(
            report.corrupt.is_empty(),
            "unexpected corrupt entries: {:?}",
            report.corrupt
        );
    }

    #[test]
    fn maintenance_skips_locked_entries_and_can_prune_after_release() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        store.enable_shared_cache_mode();
        let key = CacheKey::hash_str("maintenance-in-flight");
        let data = store.put_bytes("unit", &key, "bin", b"previous").unwrap();
        let lock = match store.acquire_entry_lock_with_timeout(&data, 0).unwrap() {
            EntryLockOutcome::Acquired(lock) => lock,
            EntryLockOutcome::Contended => panic!("unexpected contention"),
        };
        // Model the interval after the writer replaces data but before it
        // commits the matching metadata. Maintenance must not purge it.
        std::fs::write(&data, b"new payload, metadata pending").unwrap();
        let maintenance = CacheStore::new(dir.path().to_path_buf());
        let report = maintenance.integrity_check(true).unwrap();
        assert!(report.corrupt.is_empty());
        assert_eq!(maintenance.prune_to_max_bytes(0).unwrap(), 0);
        assert!(data.is_file());
        assert!(CacheStore::meta_path_for_data_path(&data).is_file());
        drop(lock);
        assert!(store.prune_to_max_bytes(0).unwrap() > 0);
        assert!(!data.exists());
        // The lock inode must survive maintenance; deleting it would allow
        // a waiter holding the old inode and a newcomer to own separate locks.
        let next = store.acquire_entry_lock_with_timeout(&data, 0).unwrap();
        assert!(matches!(next, EntryLockOutcome::Acquired(Some(_))));
    }

    #[test]
    fn require_meta_purges_data_without_meta() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        store.set_verify_mode(CacheVerifyMode::Sha256);
        store.set_require_meta(true);

        let key = CacheKey::hash_str("no-meta");
        let data_path = store.path_for("unit", &key, "bin").unwrap();
        std::fs::create_dir_all(data_path.parent().unwrap()).unwrap();
        std::fs::write(&data_path, b"raw").unwrap();
        // Intentionally do not create metadata.

        let got = store.get_bytes("unit", &key, "bin").unwrap();
        assert!(got.is_none());
        assert!(!data_path.is_file());
    }

    #[test]
    fn cache_names_reject_path_separators() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        let key = CacheKey::hash_str("name-validation");

        assert!(store.put_bytes("../bad", &key, "bin", b"x").is_err());
        assert!(store.put_bytes("unit", &key, "../bad", b"x").is_err());
        assert!(!store.exists("../bad", &key, "bin"));
    }

    #[test]
    fn exists_respects_shared_cache_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        store.enable_shared_cache_mode();
        let key = CacheKey::hash_str("exists-verified");
        let data_path = store.put_bytes("unit", &key, "bin", b"ok").unwrap();
        assert!(store.exists("unit", &key, "bin"));

        std::fs::remove_file(CacheStore::meta_path_for_data_path(&data_path)).unwrap();
        assert!(!store.exists("unit", &key, "bin"));
        assert!(!data_path.is_file());
    }

    #[test]
    fn shared_mode_respects_entry_lock_and_does_not_purge_mid_commit() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().to_path_buf());
        store.set_verify_mode(CacheVerifyMode::Sha256);
        store.set_require_meta(true);

        let key = CacheKey::hash_str("locked");
        let payload = b"hello".to_vec();
        let data_path = store.put_bytes("unit", &key, "bin", &payload).unwrap();
        let meta_path = CacheStore::meta_path_for_data_path(&data_path);
        assert!(data_path.is_file());
        assert!(meta_path.is_file());

        // Simulate an in-progress writer.
        let lock_path = CacheStore::lock_path_for_data_path(&data_path);
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        held.lock().unwrap();

        let got = store.get_bytes("unit", &key, "bin").unwrap();
        assert!(got.is_none());
        assert!(data_path.is_file());
        assert!(meta_path.is_file());

        drop(held);
        let got2 = store.get_bytes("unit", &key, "bin").unwrap().unwrap();
        assert_eq!(got2, payload);
    }

    /// A LIVE run's aged files
    /// survive the sweep while a DEAD run's aged files are swept, and each
    /// directory's persistent lock file is retained and reusable afterward.
    #[test]
    fn sweep_spares_the_live_run_and_reclaims_the_dead_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        let key = CacheKey::hash_str("normal-entry");
        store.put_bytes("seam", &key, "json", b"payload").unwrap();
        let live_dir = store
            .root_dir()
            .join("adapters")
            .join("blend")
            .join("key-live");
        let dead_dir = store
            .root_dir()
            .join("adapters")
            .join("blend")
            .join("key-dead");
        for d in [&live_dir, &dead_dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let live_file = live_dir.join("plate.tmp");
        let dead_file = dead_dir.join("plate.tmp");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600);
        for p in [&live_file, &dead_file] {
            std::fs::write(p, b"x".repeat(32)).unwrap();
            std::fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        // Run A owns the live dir; the dead dir's owner is gone.
        let live_lock = live_dir.join(".run.lock");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&live_lock)
            .unwrap();
        held.try_lock().unwrap();
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dead_dir.join(".run.lock"))
            .unwrap();

        let report = store
            .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
            .unwrap();
        assert_eq!(report.skipped_live_dirs, 1);
        assert!(
            live_file.exists(),
            "B's inputs/outputs survive while B is active"
        );
        assert!(
            !dead_file.exists(),
            "the dead run's aged files are reclaimable"
        );
        assert!(live_lock.exists() && dead_dir.join(".run.lock").exists());

        // A finishes; the same persistent lock path is reusable and the
        // directory becomes reclaimable.
        drop(held);
        let reacquired = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&live_lock)
            .unwrap();
        reacquired
            .try_lock()
            .expect("the persistent lock path is reusable");
        drop(reacquired);
        let report = store
            .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
            .unwrap();
        assert!(
            !live_file.exists(),
            "after A finishes the aged files are reclaimable"
        );
        assert_eq!(report.skipped_live_dirs, 0);
        assert!(live_lock.exists(), "the lock file is retained");
    }

    /// While the sweep
    /// owns a run directory's lock — after eligibility classification and
    /// before deletion — an adapter run start CANNOT acquire the lock, so
    /// it cannot begin unprotected file use inside the swept directory, and
    /// deletion completes under the same ownership.
    #[test]
    fn a_run_cannot_start_while_the_sweep_owns_the_run_dir() {
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        let key = CacheKey::hash_str("normal-entry");
        store.put_bytes("seam", &key, "json", b"payload").unwrap();
        let run_dir = store
            .root_dir()
            .join("adapters")
            .join("blend")
            .join("key-pause");
        std::fs::create_dir_all(&run_dir).unwrap();
        let aged = run_dir.join("plate.tmp");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600);
        std::fs::write(&aged, b"x".repeat(32)).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&aged)
            .unwrap()
            .set_modified(old)
            .unwrap();
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(run_dir.join(".run.lock"))
            .unwrap();

        let (sweep_in_ownership_tx, sweep_in_ownership_rx) = mpsc::channel::<()>();
        let (run_attempted_tx, run_attempted_rx) = mpsc::channel::<bool>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let sweep_dir = dir.path().to_path_buf();
        let sweep_thread = std::thread::spawn(move || {
            let store = CacheStore::new(sweep_dir.join("cache"));
            let pause = move || {
                // The sweep is inside its exclusive ownership, before any
                // deletion: report and wait for the run-start observation.
                sweep_in_ownership_tx.send(()).unwrap();
                let blocked = run_attempted_rx.recv().unwrap();
                assert!(blocked, "the run must be blocked during sweep ownership");
            };
            let report = store
                .sweep_adapter_scratch_with_pause(
                    std::time::Duration::from_secs(7 * 24 * 3600),
                    None,
                    Some(&pause),
                )
                .unwrap();
            assert_eq!(report.removed_files, 1);
            assert_eq!(report.skipped_live_dirs, 0);
            done_tx.send(()).unwrap();
        });
        sweep_in_ownership_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("sweep reached owned classification");

        // While the sweep owns the dir, a run start must be blocked.
        let probe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(run_dir.join(".run.lock"))
            .unwrap();
        let blocked = matches!(probe.try_lock(), Err(std::fs::TryLockError::WouldBlock));
        assert!(blocked, "the run lock must be held by the sweep");
        run_attempted_tx.send(blocked).unwrap();

        // Deletion happens under the same ownership; wait for completion.
        done_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        sweep_thread.join().unwrap();
        assert!(
            !aged.exists(),
            "deletion completed under the held ownership"
        );
    }

    /// The registration race, exercised
    /// through the PRODUCTION sweep with the discovery-window seam:
    ///
    /// A. Sweep discovers a LEGACY (lockless) directory's aged file and
    ///    pauses AFTER candidate discovery, BEFORE per-dir ownership.
    /// B. During the pause, an adapter run performs its FIRST registration
    ///    in that directory — creation through
    ///    `open_persistent_lock_file` (the exact production lock-creation
    ///    function `acquire_adapter_run_lock` calls) plus the exclusive
    ///    `try_lock` — and begins USING the aged file (holds it open).
    /// C. The sweep resumes: the legacy directory is resolved by lock
    ///    OWNERSHIP at the per-dir protocol point (not by the stale
    ///    discovery observation) — the sweeper observes `WouldBlock`, skips
    ///    the whole directory, and the active file survives.
    /// D. After the owner exits, a later sweep reclaims the (still aged)
    ///    file through the SAME persistent lock inode; a control directory
    ///    with no live registration is swept in pass A->C as usual.
    #[test]
    fn first_registration_during_the_discovery_window_survives_the_sweep() {
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        // The sweep mutates the cache root, which requires the safety
        // marker (written by the first normal entry, like every test here).
        let key = CacheKey::hash_str("normal-entry");
        store.put_bytes("seam", &key, "json", b"payload").unwrap();

        let legacy_dir = store
            .root_dir()
            .join("adapters")
            .join("legacy")
            .join("oldkey");
        let control_dir = store
            .root_dir()
            .join("adapters")
            .join("other")
            .join("stalekey");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::create_dir_all(&control_dir).unwrap();
        let active_file = legacy_dir.join("plate.tmp");
        let control_file = control_dir.join("stale.tmp");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600);
        for p in [&active_file, &control_file] {
            std::fs::write(p, b"x".repeat(32)).unwrap();
            std::fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        assert!(
            !legacy_dir.join(".run.lock").exists(),
            "fixture: the legacy directory must be lockless at discovery"
        );

        let (paused_tx, paused_rx) = mpsc::channel::<()>();
        let (registered_tx, registered_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<ScratchSweepReport>();
        let sweep_root = dir.path().to_path_buf();
        let sweep_thread = std::thread::spawn(move || {
            let store = CacheStore::new(sweep_root.join("cache"));
            let after_discovery = move || {
                paused_tx.send(()).unwrap();
                registered_rx.recv().unwrap();
            };
            let report = store
                .sweep_adapter_scratch_with_pause(
                    std::time::Duration::from_secs(7 * 24 * 3600),
                    Some(&after_discovery),
                    None,
                )
                .unwrap();
            done_tx.send(report).unwrap();
        });

        // A: the sweep finished discovery (the legacy file is a candidate)
        // and is paused before any ownership decision.
        paused_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("sweep reached the discovery window");

        // B: first registration through the production lock-creation
        // function, then file use begins.
        let legacy_lock = legacy_dir.join(".run.lock");
        let registered = crate::open_persistent_lock_file(&legacy_lock)
            .expect("the run registers its first lock");
        registered
            .try_lock()
            .expect("the lockless dir is free: first registration acquires");
        #[cfg(unix)]
        let first_inode = {
            use std::os::unix::fs::MetadataExt;
            let md = std::fs::metadata(&legacy_lock).unwrap();
            (md.dev(), md.ino())
        };
        // The run now USES the aged shared file (holds it open).
        let _use_handle = std::fs::File::open(&active_file).unwrap();
        registered_tx.send(()).unwrap();

        // C: the sweep resolves the legacy dir by lock ownership.
        let report = done_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        sweep_thread.join().unwrap();
        assert_eq!(
            report.skipped_live_dirs, 1,
            "the newly-registered legacy dir must be skipped as live"
        );
        assert_eq!(
            report.removed_files, 1,
            "only the control dir's file is swept in this pass"
        );
        assert!(
            active_file.exists(),
            "the active file of a run that registered during the discovery window must survive"
        );
        assert!(
            !control_file.exists(),
            "the unregistered control dir's aged file is swept normally"
        );
        assert!(
            legacy_lock.is_file(),
            "the first registration's lock file is persistent"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let md = std::fs::metadata(&legacy_lock).unwrap();
            assert_eq!(
                (md.dev(), md.ino()),
                first_inode,
                "the sweeper must not have replaced the lock inode"
            );
        }
        assert!(
            control_dir.join(".run.lock").is_file(),
            "the sweeper-created control-dir lock persists (never unlinked)"
        );

        // D: the owner exits (drop releases the flock and the file use);
        // the aged file becomes reclaimable through the SAME lock inode.
        drop(_use_handle);
        drop(registered);
        let report = store
            .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
            .unwrap();
        assert_eq!(
            report.removed_files, 1,
            "the aged active file is reclaimed after the final owner exits"
        );
        assert_eq!(report.skipped_live_dirs, 0);
        assert!(!active_file.exists());
        assert!(
            legacy_lock.is_file(),
            "the persistent lock file is never removed, even after reclamation"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let md = std::fs::metadata(&legacy_lock).unwrap();
            assert_eq!(
                (md.dev(), md.ino()),
                first_inode,
                "reclamation happens on the SAME persistent lock inode"
            );
        }
    }

    /// Unknown ownership fails toward
    /// preservation: a legacy directory whose `.run.lock` cannot be opened
    /// (here: the path is a directory) is skipped with its contents intact;
    /// the sweeper never falls back to age-only deletion.
    #[test]
    fn unopenable_run_lock_preserves_the_legacy_dir() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        let key = CacheKey::hash_str("normal-entry");
        store.put_bytes("seam", &key, "json", b"payload").unwrap();
        let run_dir = store.root_dir().join("adapters").join("broken").join("key");
        // `.run.lock` as a non-empty DIRECTORY: open fails on every
        // supported platform (directories cannot be opened read+write), a
        // deterministic unopenable-ownership fixture; the marker file keeps
        // the broken lock path itself alive through empty-dir pruning.
        std::fs::create_dir_all(run_dir.join(".run.lock")).unwrap();
        std::fs::write(run_dir.join(".run.lock").join("marker"), b"").unwrap();
        let aged = run_dir.join("plate.tmp");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600);
        std::fs::write(&aged, b"x".repeat(32)).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&aged)
            .unwrap()
            .set_modified(old)
            .unwrap();

        let report = store
            .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
            .unwrap();
        assert_eq!(
            report.skipped_live_dirs, 1,
            "unopenable ownership is counted as preserved"
        );
        assert_eq!(report.removed_files, 0);
        assert!(
            aged.exists(),
            "unknown ownership must preserve files, never age-delete them"
        );
        assert!(run_dir.join(".run.lock").is_dir());
    }

    /// Pruning contract: a directory
    /// holding ANY `.lock` file (an entry `.lock` or a persistent
    /// `.run.lock`, sweeper-created or not) is never pruned; only genuinely
    /// empty directories are removed.
    #[test]
    fn prune_never_removes_directories_holding_lock_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        let key = CacheKey::hash_str("normal-entry");
        store.put_bytes("seam", &key, "json", b"payload").unwrap();
        let adapters = store.root_dir().join("adapters");
        let with_entry_lock = adapters.join("entry-locked");
        let with_run_lock = adapters.join("run-locked");
        let empty_dir = adapters.join("genuinely-empty");
        for d in [&with_entry_lock, &with_run_lock, &empty_dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600);
        let age = |p: &Path| {
            std::fs::write(p, b"x").unwrap();
            std::fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(old)
                .unwrap();
        };
        let aged_a = with_entry_lock.join("x.tmp");
        age(&aged_a);
        std::fs::write(with_entry_lock.join("render.png.lock"), b"").unwrap();
        let aged_b = with_run_lock.join("y.tmp");
        age(&aged_b);

        let report = store
            .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
            .unwrap();
        assert_eq!(report.removed_files, 2, "both aged files are swept");
        assert!(
            with_entry_lock.is_dir() && with_entry_lock.join("render.png.lock").is_file(),
            "an entry .lock file keeps its directory alive"
        );
        assert!(
            with_run_lock.is_dir() && with_run_lock.join(".run.lock").is_file(),
            "a sweeper-created persistent .run.lock keeps its directory alive"
        );
        assert!(!empty_dir.exists(), "a genuinely empty directory is pruned");
    }

    /// Classification uncertainty fails
    /// toward preservation: a file whose modification time cannot be
    /// interpreted as age (here: a future mtime) is never a deletion
    /// candidate, in discovery or under the directory lock.
    #[test]
    fn unclassifiable_mtime_is_preserved_not_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        let key = CacheKey::hash_str("normal-entry");
        store.put_bytes("seam", &key, "json", b"payload").unwrap();
        let run_dir = store.root_dir().join("adapters").join("clock").join("key");
        std::fs::create_dir_all(&run_dir).unwrap();
        let weird = run_dir.join("plate.tmp");
        std::fs::write(&weird, b"x".repeat(32)).unwrap();
        let future = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&weird)
            .unwrap()
            .set_modified(future)
            .unwrap();

        let report = store
            .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
            .unwrap();
        assert_eq!(report.removed_files, 0);
        assert!(
            weird.exists(),
            "an mtime that cannot prove age must be preserved"
        );
    }

    /// Adapter run-lifetime protocol: a
    /// held `.run.lock` marks a LIVE adapter run and the sweep must skip
    /// the whole directory regardless of file age; once the run ends (the
    /// OS releases the lock on process exit) the aged contents are
    /// sweepable, and the lock file itself is never removed.
    #[test]
    fn live_adapter_run_lock_blocks_the_scratch_sweep_until_released() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        let run_dir = store
            .root_dir()
            .join("adapters")
            .join("probe-adapter")
            .join("input-key");
        std::fs::create_dir_all(&run_dir).unwrap();
        // The sweep mutates the cache root, which requires the safety
        // marker (written by the first normal entry, like every test here).
        let key = CacheKey::hash_str("normal-entry");
        store.put_bytes("seam", &key, "json", b"payload").unwrap();
        let aged = run_dir.join("leftover.tmp");
        std::fs::write(&aged, b"x".repeat(64)).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600);
        std::fs::File::options()
            .write(true)
            .open(&aged)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let lock_path = run_dir.join(".run.lock");

        // Live run: the lock is held.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        held.try_lock().unwrap();

        let report = store
            .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
            .unwrap();
        assert_eq!(
            report.removed_files, 0,
            "a live run's aged scratch files must survive"
        );
        assert!(aged.exists());
        assert!(lock_path.exists());

        // Run ended: the lock is released (process death equivalent).
        drop(held);
        let report = store
            .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
            .unwrap();
        assert_eq!(report.removed_files, 1, "the aged leftover is sweepable");
        assert!(!aged.exists());
        assert!(lock_path.exists(), "the run lock file is never removed");
    }

    #[test]
    fn scratch_sweep_removes_leftovers_and_aged_files_keeps_fresh_and_normal_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        store.set_require_meta(true);

        // A normal cache entry must survive the sweep.
        let key = CacheKey::hash_str("normal-entry");
        store.put_bytes("seam", &key, "json", b"payload").unwrap();

        // Adapter scratch tree with: an aged file, a fresh file, and orphaned
        // .tmp/.lock leftovers.
        let scratch = dir
            .path()
            .join("cache")
            .join("adapters")
            .join("my-plugin")
            .join("inputkey");
        std::fs::create_dir_all(&scratch).unwrap();
        let aged = scratch.join("render.png");
        std::fs::write(&aged, b"old-output").unwrap();
        let fresh = scratch.join("fresh.png");
        std::fs::write(&fresh, b"new-output").unwrap();
        let tmp = scratch.join("render.png.1234.0.tmp");
        std::fs::write(&tmp, b"partial").unwrap();
        let lock = scratch.join("render.png.lock");
        std::fs::write(&lock, b"").unwrap();

        // Age `aged` beyond the sweep threshold (8 days).
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600);
        let f = std::fs::File::options().write(true).open(&aged).unwrap();
        f.set_times(
            std::fs::FileTimes::new()
                .set_accessed(old)
                .set_modified(old),
        )
        .unwrap();
        drop(f);

        let report = store
            .sweep_adapter_scratch(CacheStore::ADAPTER_SCRATCH_MIN_AGE)
            .unwrap();
        assert_eq!(
            report.removed_files, 1,
            "only the aged data file is removed"
        );
        assert!(!aged.exists());
        assert!(
            tmp.exists(),
            "fresh temporary files may belong to a live adapter"
        );
        assert!(lock.exists(), "synchronization files must not be unlinked");
        assert!(fresh.exists(), "fresh scratch file must survive");
        assert!(
            store.get_bytes("seam", &key, "json").unwrap().is_some(),
            "normal cache entry must survive"
        );
        // Empty input-key dirs got pruned only after their files went away;
        // the fresh file keeps its directory alive.
        assert!(scratch.is_dir());
    }

    #[test]
    fn prune_with_scratch_combines_both_passes() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        store.set_require_meta(true);
        let key = CacheKey::hash_str("abc");
        store.put_bytes("ns", &key, "bin", b"0123456789").unwrap();
        let scratch = dir.path().join("cache").join("adapters").join("p");
        std::fs::create_dir_all(&scratch).unwrap();
        let leftover = scratch.join("x.tmp");
        std::fs::write(&leftover, b"zz").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&leftover)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(
                std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600),
            ))
            .unwrap();

        let (removed, scratch_report) = store.prune_with_scratch(u64::MAX).unwrap();
        assert_eq!(removed, 0, "no LRU pruning under a huge cap");
        assert_eq!(scratch_report.removed_files, 1);
        assert!(!leftover.exists());
    }

    #[test]
    fn contended_entry_lock_degrades_to_cache_skip() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        store.set_require_meta(true);
        store.set_lock_acquire_timeout_ms(50);

        let key = CacheKey::hash_str("locked-entry");
        store.put_bytes("ns", &key, "bin", b"v1").unwrap();

        // Simulate another writer holding the entry lock. Using our own pid
        // means the owner is definitely alive, so the theft path must not fire.
        let data_path = store.path_for("ns", &key, "bin").unwrap();
        let lock_path = CacheStore::lock_path_for_data_path(&data_path);
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        held.lock().unwrap();

        // The write must degrade to a cache-skip (Ok), not fail the caller.
        store.put_bytes("ns", &key, "bin", b"v2").unwrap();
        drop(held);
        let got = store.get_bytes("ns", &key, "bin").unwrap().unwrap();
        assert_eq!(got, b"v1", "contended write must not clobber the entry");
    }

    #[cfg(unix)]
    #[test]
    fn old_active_locks_are_not_stolen_and_released_locks_are_reusable() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CacheStore::new(dir.path().join("cache"));
        store.enable_shared_cache_mode();
        store.set_lock_acquire_timeout_ms(10);
        let key = CacheKey::hash_str("old-active-lock");
        let data = store.put_bytes("ns", &key, "bin", b"original").unwrap();
        let EntryLockOutcome::Acquired(held) = store.acquire_entry_lock(&data).unwrap() else {
            panic!("lock")
        };
        let lock_path = CacheStore::lock_path_for_data_path(&data);
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(&lock_path)
            .unwrap();
        f.set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600)),
        )
        .unwrap();
        store.put_bytes("ns", &key, "bin", b"wrong").unwrap();
        assert_eq!(std::fs::read(&data).unwrap(), b"original");
        assert!(store.get_bytes("ns", &key, "bin").unwrap().is_none());
        assert!(lock_path.exists());
        drop(held);
        store.put_bytes("ns", &key, "bin", b"replacement").unwrap();
        assert_eq!(
            store.get_bytes("ns", &key, "bin").unwrap().unwrap(),
            b"replacement"
        );
    }
}
