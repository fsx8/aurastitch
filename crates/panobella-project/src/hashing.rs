//! Content identity of images and masks, and refreshing the recorded hashes.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use panobella_core::input_guard::{open_regular_file, read_regular_file};
use sha2::Digest as _;

use crate::{ImageRef, MaskRefV1, PanobellaProjectV1};

/// Hash algorithm id recorded on [`ImageRef::hash_algorithm`] for the LEGACY
/// identity digest: SHA-256 over the first 1 MiB prefix only. This is NOT
/// full-content identity — an edit below the first MiB keeps the same digest.
/// It remains the serde default for projects written before the
/// v2 policy existed, and the pipeline's hash refresh migrates v1 images to
/// [`HASH_ALGORITHM_FULL_V2`] on load.
pub const HASH_ALGORITHM_PREFIX_1MB_V1: &str = "sha256-first-1mb";

/// Hash algorithm id recorded on [`ImageRef::hash_algorithm`] for the
/// full-content identity digest produced by [`compute_image_hash_v2`]:
/// streaming SHA-256 over the complete file with the hashed byte count mixed
/// in. Truncation, extension, and edits anywhere in the file all
/// change the digest.
pub const HASH_ALGORITHM_FULL_V2: &str = "sha256-full-v2";

/// LEGACY v1 identity digest: SHA-256 over the first 1 MiB of
/// `path`. Kept so the legacy writer call sites (and the
/// `first_1mb_hash_bounds_and_prefix_match` pin) stay byte-identical, but it
/// must NOT be treated as full-content identity anymore: the hash refresh
/// migrates images carrying this algorithm to [`compute_image_hash_v2`] on
/// the next load. New code should record hashes through
/// [`compute_image_hash_v2`] + [`record_image_hash_v2`].
pub fn compute_image_hash_first_1mb(path: &Path) -> anyhow::Result<String> {
    let mut f = open_regular_file(path).with_context(|| format!("open {}", path.display()))?;
    use std::io::Read as _;
    let mut buf = vec![0u8; 1024 * 1024];
    // A single `read()` may return short (e.g. on pipes/slow fds), which would
    // silently hash a truncated prefix and cause spurious cache invalidation.
    // Loop until the 1 MiB prefix is filled or EOF is reached.
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = f
            .read(&mut buf[filled..])
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);

    let mut hasher = sha2::Sha256::new();
    hasher.update(&buf);
    Ok(hex::encode(hasher.finalize()))
}

/// v2 full-content identity digest: streaming SHA-256 over the
/// complete file, then the number of hashed bytes mixed into the same hasher
/// as a little-endian u64 before finalization. The length term makes
/// truncation and extension distinguishable even when the byte streams would
/// otherwise be ambiguous, and streaming keeps memory flat for multi-gigabyte
/// RAW/DNG inputs. Identity is content-only: paths, mtimes, and metadata are
/// never mixed in (path-provenance and deletion policy are orthogonal —
/// `panobella-paths` semantics are untouched).
pub fn compute_image_hash_v2(path: &Path) -> anyhow::Result<String> {
    let mut f = open_regular_file(path).with_context(|| format!("open {}", path.display()))?;
    use std::io::Read as _;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut hashed_len: u64 = 0;
    loop {
        let n = f
            .read(&mut buf)
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        hashed_len += n as u64;
    }
    // Mix the ACTUAL hashed byte count (not the metadata size) so a file
    // changing between the metadata read and the hash cannot produce a
    // digest that disagrees with the bytes that were hashed.
    hasher.update(hashed_len.to_le_bytes());
    Ok(hex::encode(hasher.finalize()))
}

/// Record a v2 full-content identity digest on an [`ImageRef`], keeping the
/// digest, the [`ImageRef::hash_algorithm`] discriminator, and the freshness
/// metadata ([`ImageRef::hash_mtime`] + [`ImageRef::hash_size`]) consistent.
/// Call sites materializing hashes before a fingerprint (the CLI/align and
/// pipeline refresh ordering invariant) must go through this so a freshly
/// recorded hash is never mislabeled with the legacy v1 algorithm. `size`
/// should be the file length observed at hashing time (a stat is enough);
/// passing `None` marks the record as not size-verified, which makes the
/// refresh re-verify the bytes once before it can take the fast path.
pub fn record_image_hash_v2(
    img: &mut ImageRef,
    digest: String,
    hash_mtime: Option<u64>,
    hash_size: Option<u64>,
) {
    img.content_hash = Some(digest);
    img.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();
    img.hash_mtime = hash_mtime;
    img.hash_size = hash_size;
}

/// Compact freshness key for a file mtime: nanoseconds since the Unix epoch
/// (whole-second mtimes collide when a source image is re-saved within the
/// same second as its last hash, so the nanoseconds must be mixed in for the
/// refresh fast path to only match truly untouched files).
pub fn image_mtime_key(d: &std::time::Duration) -> u64 {
    d.as_secs()
        .wrapping_mul(1_000_000_000)
        .wrapping_add(d.subsec_nanos() as u64)
}

/// Size and modification time of a file, `None` when it cannot be read. They
/// stand for the content where hashing the file on every use would cost more
/// than the check is worth: previews and thumbnails.
pub fn file_stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| image_mtime_key(&d));
    Some((meta.len(), mtime))
}

/// Summary of one [`refresh_image_hash_identities`] pass, for caller logging
/// and tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImageHashRefreshSummaryV1 {
    /// Images whose recorded identity matched the file's current metadata
    /// (v2 algorithm + mtime + size) and skipped re-hashing — the warm
    /// metadata-hint path.
    pub verified_hint: usize,
    /// Images fully re-hashed whose digest CHANGED (or migrated v1 -> v2):
    /// the identity (and therefore cache keys and the camera-solution
    /// inputs fingerprint) changes exactly once per such event.
    pub rehashed_changed: usize,
    /// Images fully re-hashed whose digest came back identical
    /// (content-identical touch): no invalidation, caches stay warm.
    pub rehashed_same_digest: usize,
    /// Images whose identity could NOT be verified (file missing, stat
    /// failed, or re-hash read failed). The recorded digest is DROPPED so no
    /// consumer can silently reuse it as if it were current; downstream
    /// signatures fall back to decoded-pixel identity and a stored camera
    /// solution is invalidated (fresh re-solve) or the load errors out.
    pub invalidated: usize,
    /// Paths of the invalidated images, for caller diagnostics.
    pub invalidated_paths: Vec<std::path::PathBuf>,
}

/// Source-identity verification policy. Verifies every recorded image identity
/// against the file on disk and re-hashes or invalidates in place:
///
/// - Filesystem metadata (mtime + size) is a PERFORMANCE HINT, never proof of
///   content. The recorded digest is reused without reading bytes only when
///   ALL of the following match the file's current stat: the recorded
///   algorithm is [`HASH_ALGORITHM_FULL_V2`], the recorded mtime, and the
///   recorded size. A v2 digest recorded without size metadata (pre-P1
///   policy) can never take the hint — it is re-verified once and upgraded.
/// - Any mismatch (mtime OR size), any non-v2 file-content algorithm (the
///   legacy `sha256-first-1mb` prefix digest), or a read/stat failure
///   triggers a FULL re-hash of the fresh bytes. Re-hashing is at most once
///   per image per call (refresh-once): after a successful v2 + size record,
///   unchanged files take the hint on subsequent operations.
/// - A failed verification (missing file, unreadable, transient read error)
///   is a SAFE failure: the recorded digest is dropped
///   (`content_hash = None`), never silently kept as if current. Consumers
///   then either fail on decode (missing/unreadable file) or key caches on
///   decoded-pixel identity; a stored camera solution invalidates and the
///   workflow re-solves.
/// - Images without a recorded content hash, and images whose algorithm is
///   not a known file-content algorithm (e.g. the synthetic bracket-merge
///   digests), are left untouched — derived digests must never be re-hashed
///   from disk, and hashless images already carry no identity to defend.
///
/// The pipeline's `refresh_stale_image_hashes` is a thin wrapper around this;
/// the desktop save path calls it directly so a workflow that saves the
/// project persists refreshed identities (see the AGENTS.md image-identity
/// note for the full persistence semantics).
pub fn refresh_image_hash_identities(
    project_dir: &Path,
    project: &mut PanobellaProjectV1,
) -> ImageHashRefreshSummaryV1 {
    let mut summary = ImageHashRefreshSummaryV1::default();
    for info in &mut project.images {
        if info.image.content_hash.is_none() {
            // No recorded identity: nothing to defend; decoded-pixel
            // signatures cover these downstream.
            continue;
        }
        // Only file-content algorithms are refreshable; derived/synthetic
        // digests (bracket merges) would be corrupted by a re-hash.
        if !is_known_image_hash_algorithm(&info.image.hash_algorithm) {
            continue;
        }
        let abs = project_dir.join(&info.image.path);
        let stat = std::fs::metadata(&abs);
        let stat = match stat {
            Ok(m) => m,
            Err(_) => {
                // Source missing/unreadable: drop the recorded identity so
                // nothing downstream can treat the stale digest as current.
                drop_identity(info, &abs, &mut summary);
                continue;
            }
        };
        let mtime = stat
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| image_mtime_key(&d));
        let Some(mtime) = mtime else {
            drop_identity(info, &abs, &mut summary);
            continue;
        };
        let size = stat.len();
        // Policy-version gate: a v2 digest recorded by the CURRENT policy
        // carries both mtime and size; anything else (legacy v1 prefix
        // digest, pre-P1 v2 without size) must be re-verified from bytes.
        let policy_hint_hit = info.image.hash_algorithm == HASH_ALGORITHM_FULL_V2
            && info.image.hash_mtime == Some(mtime)
            && info.image.hash_size == Some(size);
        if policy_hint_hit {
            summary.verified_hint += 1;
            continue;
        }
        match compute_image_hash_v2(&abs) {
            Ok(h) => {
                let changed = info.image.content_hash.as_deref() != Some(h.as_str());
                if changed {
                    summary.rehashed_changed += 1;
                } else {
                    summary.rehashed_same_digest += 1;
                }
                record_image_hash_v2(&mut info.image, h, Some(mtime), Some(size));
            }
            Err(_) => {
                // Could not verify the current bytes (e.g. permissions,
                // EISDIR, transient I/O): safe failure — drop the digest
                // instead of silently reusing it as if current.
                drop_identity(info, &abs, &mut summary);
            }
        }
    }
    summary
}

/// The bytes of an included source could not be verified. The digest of a
/// photo that is left out stays: nothing reads its pixels, and losing it would
/// make the positions of all the others look old.
fn drop_identity(
    info: &mut crate::ProjectImageV1,
    path: &Path,
    summary: &mut ImageHashRefreshSummaryV1,
) {
    if !info.enabled {
        return;
    }
    summary.invalidated += 1;
    summary.invalidated_paths.push(path.to_path_buf());
    info.image.content_hash = None;
    info.image.hash_mtime = None;
    info.image.hash_size = None;
}

/// True when [`ImageRef`]'s recorded identity was produced by a hash
/// algorithm the pipeline's refresh knows how to re-verify (v1 legacy prefix
/// or v2 full content). Unknown algorithms (e.g. the synthetic bracket-merge
/// digests) carry derived, not file, identity and must never be re-hashed
/// from disk.
pub fn is_known_image_hash_algorithm(algorithm: &str) -> bool {
    algorithm == HASH_ALGORITHM_PREFIX_1MB_V1 || algorithm == HASH_ALGORITHM_FULL_V2
}

pub fn compute_image_hash_full(path: &Path) -> anyhow::Result<String> {
    let bytes = read_regular_file(path).with_context(|| format!("read {}", path.display()))?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

pub fn compute_mask_hash(mask: &panobella_core::render::MaskImage) -> String {
    let mut hasher = sha2::Sha256::new();
    hasher.update(mask.width.to_le_bytes());
    hasher.update(mask.height.to_le_bytes());
    hasher.update(&mask.values);
    hex::encode(hasher.finalize())
}

pub fn write_mask_asset_png(
    project_dir: &Path,
    image_id: u32,
    image_content_hash: &str,
    mask: &panobella_core::render::MaskImage,
) -> anyhow::Result<MaskRefV1> {
    let assets = project_dir.join("assets");
    std::fs::create_dir_all(&assets).with_context(|| format!("create {}", assets.display()))?;

    let mask_hash = compute_mask_hash(mask);
    let filename = format!("mask_{image_id}_{image_content_hash}_{mask_hash}.png");
    let rel = PathBuf::from("assets").join(filename);
    let abs = project_dir.join(&rel);

    let mut img = image::RgbImage::new(mask.width, mask.height);
    for y in 0..mask.height {
        for x in 0..mask.width {
            let i = ((y as usize) * (mask.width as usize) + (x as usize)) * 3;
            img.put_pixel(
                x,
                y,
                image::Rgb([mask.values[i], mask.values[i + 1], mask.values[i + 2]]),
            );
        }
    }
    img.save(&abs)
        .with_context(|| format!("write {}", abs.display()))?;

    Ok(MaskRefV1 {
        path: rel,
        content_hash: Some(mask_hash),
        width: Some(mask.width),
        height: Some(mask.height),
    })
}
