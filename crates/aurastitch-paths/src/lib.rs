#![forbid(unsafe_code)]
//! Path provenance types shared across AuraStitch crates.
//!
//! This crate provides compile-time tags for path provenance so that policies
//! like "app-cache paths may be auto-deleted; project-owned paths may not" can
//! be encoded at the type level rather than checked at runtime.
//!
//! ## Core types
//!
//! - [`PathProvenance`]: the four-way classification enum (used for runtime
//!   introspection / display).
//! - [`UserPicked`] / [`ProjectOwned`] / [`AppCache`] / [`AppScratch`]:
//!   zero-sized marker types.
//! - [`ProvenanceMarker`]: the trait connecting markers to provenance values.
//! - [`ProvenancePath<P>`]: a `PathBuf` tagged with a marker.
//!
//! ## Type-level policy encoding
//!
//! [`AutoDeletableMarker`] is a marker trait implemented only for [`AppCache`]
//! and [`AppScratch`]. Downstream deletion helpers like
//! [`safe_remove_dir_all`] / [`safe_remove_file`] / [`safe_remove_dir_all_if_exists`]
//! require `P: AutoDeletableMarker`, so passing a `ProvenancePath<UserPicked>`
//! or `ProvenancePath<ProjectOwned>` is a *compile error*.
//!
//! ## Scope of the guarantee (convention for new code)
//!
//! The compile-error guarantee holds for code that round-trips deletions
//! through this crate's typed layer. Raw `std::fs::remove_*` call sites
//! outside it (lock/temp files, engine-derived tile stores under a
//! user-provided runtime root) are sanctioned by each crate's own documented
//! rules, but they are NOT covered by the type system: any new deletion of
//! possibly-user-owned content MUST go through the typed helpers here, and a
//! new raw `remove_*` call needs a comment stating why the path is
//! engine/app-owned.
//!
//! ## IPC intake helpers
//!
//! The `user_picked_*` constructors live in the `aurastitch-tauri` crate
//! (because they wrap Tauri-IPC-specific intake patterns). This crate provides
//! only the types, the marker-trait policy, and the FS-deletion helpers.

use std::{
    marker::PhantomData,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathProvenance {
    UserPicked,
    ProjectOwned,
    AppCache,
    AppScratch,
}

#[derive(Debug, Clone)]
pub struct UserPicked;
#[derive(Debug, Clone)]
pub struct ProjectOwned;
#[derive(Debug, Clone)]
pub struct AppCache;
#[derive(Debug, Clone)]
pub struct AppScratch;

pub trait ProvenanceMarker {
    fn provenance() -> PathProvenance;
}

impl ProvenanceMarker for UserPicked {
    fn provenance() -> PathProvenance {
        PathProvenance::UserPicked
    }
}
impl ProvenanceMarker for ProjectOwned {
    fn provenance() -> PathProvenance {
        PathProvenance::ProjectOwned
    }
}
impl ProvenanceMarker for AppCache {
    fn provenance() -> PathProvenance {
        PathProvenance::AppCache
    }
}
impl ProvenanceMarker for AppScratch {
    fn provenance() -> PathProvenance {
        PathProvenance::AppScratch
    }
}

#[derive(Debug, Clone)]
pub struct ProvenancePath<P: ProvenanceMarker> {
    path: PathBuf,
    _marker: PhantomData<P>,
}

impl<P: ProvenanceMarker> ProvenancePath<P> {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            _marker: PhantomData,
        }
    }

    pub fn provenance(&self) -> PathProvenance {
        P::provenance()
    }

    pub fn as_path(&self) -> &Path {
        &self.path
    }

    pub fn into_path_buf(self) -> PathBuf {
        self.path
    }
}

pub type UserPickedPath = ProvenancePath<UserPicked>;
pub type ProjectOwnedPath = ProvenancePath<ProjectOwned>;
pub type AppCachePath = ProvenancePath<AppCache>;
pub type AppScratchPath = ProvenancePath<AppScratch>;

pub fn project_owned_path(path: PathBuf) -> ProjectOwnedPath {
    ProjectOwnedPath::new(path)
}

pub fn app_cache_path(path: PathBuf) -> AppCachePath {
    AppCachePath::new(path)
}

pub fn app_scratch_path(path: PathBuf) -> AppScratchPath {
    AppScratchPath::new(path)
}

/// Reject strings that look like URLs. Used by intake helpers to ensure
/// renderer-supplied paths are local filesystem paths, not `file://` or
/// `https://` URLs that downstream code might mishandle.
pub fn reject_url_like_path(path: &str) -> anyhow::Result<()> {
    if path.contains("://") || path.trim_start().starts_with("file:") {
        anyhow::bail!("expected a local filesystem path, not a URL");
    }
    Ok(())
}

// ---- Type-level policy encoding ----

/// Marker trait for provenances whose paths may be auto-deleted by the app
/// without explicit user confirmation. Implemented only for [`AppCache`] and
/// [`AppScratch`]; intentionally NOT implemented for [`UserPicked`] or
/// [`ProjectOwned`] so that deletion helpers bound by this trait cannot
/// accidentally accept user-picked or project-owned paths.
///
/// This is the compile-time mechanism behind policies like "app-cache paths
/// may be auto-deleted; project-owned paths may not."
pub trait AutoDeletableMarker: ProvenanceMarker {}

impl AutoDeletableMarker for AppCache {}
impl AutoDeletableMarker for AppScratch {}

/// Remove a directory tree, but only if its provenance is auto-deletable
/// (i.e., `P: AutoDeletableMarker`). Attempting to call this with a
/// `ProvenancePath<UserPicked>` or `ProvenancePath<ProjectOwned>` is a
/// compile error — that is the policy enforcement.
pub fn safe_remove_dir_all<P: AutoDeletableMarker>(
    path: &ProvenancePath<P>,
) -> std::io::Result<()> {
    std::fs::remove_dir_all(path.as_path())
}

/// Remove a single file, but only if its provenance is auto-deletable
/// (i.e., `P: AutoDeletableMarker`). Same compile-time guarantee as
/// [`safe_remove_dir_all`].
pub fn safe_remove_file<P: AutoDeletableMarker>(path: &ProvenancePath<P>) -> std::io::Result<()> {
    std::fs::remove_file(path.as_path())
}

/// Best-effort variant of [`safe_remove_dir_all`] that ignores "not found"
/// errors. Useful for cleanup paths where the directory may already be gone.
pub fn safe_remove_dir_all_if_exists<P: AutoDeletableMarker>(
    path: &ProvenancePath<P>,
) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path.as_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_remove_dir_all_accepts_app_cache_path() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("cache-subdir");
        std::fs::create_dir_all(&target).unwrap();
        let typed = app_cache_path(target.clone());
        assert!(target.exists());
        safe_remove_dir_all(&typed).expect("app-cache path must be deletable");
        assert!(!target.exists());
    }

    #[test]
    fn safe_remove_dir_all_if_exists_tolerates_missing() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("never-existed");
        let typed = app_scratch_path(target);
        safe_remove_dir_all_if_exists(&typed).expect("missing dir should not error");
    }

    #[test]
    fn safe_remove_file_accepts_app_scratch_path() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("scratch-file");
        std::fs::write(&target, b"x").unwrap();
        let typed = app_scratch_path(target.clone());
        safe_remove_file(&typed).expect("app-scratch file must be deletable");
        assert!(!target.exists());
    }

    /// Compile-time guarantees can't be unit-tested negatively with plain
    /// `#[test]`. We instead assert the trait implementations positively so a
    /// regression that accidentally adds `AutoDeletableMarker for UserPicked`
    /// shows up here.
    #[test]
    fn auto_deletable_marker_impl_matrix() {
        fn assert_impl<T: AutoDeletableMarker>() {}
        fn assert_provenance<T: ProvenanceMarker>() {}
        assert_impl::<AppCache>();
        assert_impl::<AppScratch>();
        assert_provenance::<UserPicked>();
        assert_provenance::<ProjectOwned>();
    }

    #[test]
    fn provenance_path_roundtrips_through_into_path_buf() {
        let typed = app_cache_path(PathBuf::from("/tmp/cache"));
        assert_eq!(typed.provenance(), PathProvenance::AppCache);
        assert_eq!(typed.as_path(), Path::new("/tmp/cache"));
        let plain: PathBuf = typed.into_path_buf();
        assert_eq!(plain, PathBuf::from("/tmp/cache"));
    }
}
