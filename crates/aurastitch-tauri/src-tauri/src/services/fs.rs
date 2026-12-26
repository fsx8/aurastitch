//! Filesystem helpers shared across command domains: provenance-checked
//! local paths and SHA-256 digests.

use crate::paths;
use std::path::{Path, PathBuf};

pub(crate) fn compute_sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}
pub(crate) fn canonical_existing_local_file(path: &str) -> Result<PathBuf, String> {
    paths::user_picked_existing_file(path)
        .map(|p| p.into_path_buf())
        .map_err(|e| e.to_string())
}
pub(crate) fn canonical_existing_local_path(path: &str) -> Result<PathBuf, String> {
    paths::user_picked_existing_path(path)
        .map(|p| p.into_path_buf())
        .map_err(|e| e.to_string())
}

/// Sanitize a user/job-provided name into a safe file stem.
pub(crate) fn sanitize_file_stem(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        let ok = ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.';
        out.push(if ok { ch } else { '_' });
        if out.len() >= 96 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').trim().to_string();
    if trimmed.is_empty() {
        "panorama".to_string()
    } else {
        trimmed
    }
}

/// Return `candidate` unchanged when free, otherwise the first free
/// `<stem>.<n>.<ext>` sibling (`pano.png` -> `pano.2.png` -> `pano.3.png` ...).
pub(crate) fn next_free_numbered_path(candidate: PathBuf) -> PathBuf {
    if !candidate.exists() {
        return candidate;
    }
    let dir = candidate
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let stem = candidate
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output")
        .to_string();
    let ext = candidate
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{s}"))
        .unwrap_or_default();
    for n in 2u32.. {
        let p = dir.join(format!("{stem}.{n}{ext}"));
        if !p.exists() {
            return p;
        }
    }
    unreachable!("u32 suffix space exhausted")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_free_numbered_path_bumps_only_when_taken() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("pano.png");
        assert_eq!(next_free_numbered_path(base.clone()), base);
        std::fs::write(&base, b"x").unwrap();
        let bumped = next_free_numbered_path(base.clone());
        assert_eq!(bumped, dir.path().join("pano.2.png"));
        std::fs::write(dir.path().join("pano.2.png"), b"x").unwrap();
        assert_eq!(
            next_free_numbered_path(base.clone()),
            dir.path().join("pano.3.png")
        );
    }
}
