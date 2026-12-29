//! Path provenance wrappers and intake helpers for Panobella IPC.
//!
//! This module re-exports the cross-crate provenance types from
//! [`panobella_paths`] (so existing `paths::UserPickedPath` etc. references
//! keep working) and defines the Tauri-specific intake helpers and
//! OS-path-resolution helpers that depend on `directories_next::ProjectDirs`.
//!
//! ## Scope
//!
//! Only [`panobella_paths::UserPicked`] is enforced at IPC command intake
//! via the `user_picked_*` constructors below. The other markers
//! ([`panobella_paths::ProjectOwned`] / [`panobella_paths::AppCache`] /
//! [`panobella_paths::AppScratch`]) are construction-time tags used at
//! canonical construction sites; downstream APIs that need the type-level
//! "auto-deletable" guarantee use [`panobella_paths::AutoDeletableMarker`]
//! and the `safe_remove_*` helpers directly.
//!
//! Non-goal for now: distinguishing a fifth "pasted from arbitrary text"
//! category. Every IPC path String from the renderer is currently routed
//! through a `user_picked_*` helper that requires the path to exist (or, for
//! save paths, requires the parent to exist) and rejects URL-like input.

use std::path::PathBuf;

use anyhow::Context as _;

// Re-export the cross-crate provenance surface so existing
// `paths::UserPickedPath`, `paths::AppCache`, etc. references keep working.
// `#[allow(unused_imports)]` because this is a binary crate and some of these
// are only consumed by tests or are part of the documented re-export surface.
#[allow(unused_imports)]
pub use panobella_paths::{
    app_cache_path, app_scratch_path, project_owned_path, safe_remove_dir_all,
    safe_remove_dir_all_if_exists, safe_remove_file, AppCache, AppCachePath, AppScratch,
    AppScratchPath, AutoDeletableMarker, PathProvenance, ProjectOwned, ProjectOwnedPath,
    ProvenanceMarker, ProvenancePath, UserPicked, UserPickedPath,
};

const APP_DIR_NAME: &str = if cfg!(debug_assertions) {
    "Panobella-Dev"
} else {
    "Panobella"
};

fn project_dirs() -> anyhow::Result<directories_next::ProjectDirs> {
    directories_next::ProjectDirs::from("com", "panobella", APP_DIR_NAME)
        .context("resolve user config directory")
}

pub fn config_dir() -> anyhow::Result<PathBuf> {
    if let Ok(p) = std::env::var("PANOBELLA_CONFIG_DIR") {
        return Ok(PathBuf::from(p));
    }
    // Tests must not write into the user's real settings folder.
    #[cfg(test)]
    return Ok(std::env::temp_dir().join(format!("panobella-test-config-{}", std::process::id())));
    #[cfg(not(test))]
    Ok(project_dirs()?.config_dir().to_path_buf())
}

pub fn settings_path() -> anyhow::Result<PathBuf> {
    Ok(config_dir()?.join("settings.json"))
}

pub fn session_runtime_path() -> anyhow::Result<PathBuf> {
    Ok(config_dir()?.join("session_runtime.json"))
}

pub fn default_cache_dir() -> anyhow::Result<PathBuf> {
    if let Ok(p) = std::env::var("PANOBELLA_CACHE_DIR") {
        return Ok(PathBuf::from(p));
    }
    Ok(project_dirs()?.cache_dir().to_path_buf())
}

pub fn default_scratch_dir() -> anyhow::Result<PathBuf> {
    if let Ok(p) = std::env::var("PANOBELLA_SCRATCH_DIR") {
        return Ok(PathBuf::from(p));
    }
    Ok(project_dirs()?.cache_dir().join("scratch"))
}

/// Reject URL-like strings; thin wrapper around
/// [`panobella_paths::reject_url_like_path`] for callers in this module.
pub fn reject_url_like_path(path: &str) -> anyhow::Result<()> {
    panobella_paths::reject_url_like_path(path)
}

pub fn user_picked_existing_file(path: &str) -> anyhow::Result<UserPickedPath> {
    reject_url_like_path(path)?;
    let path = PathBuf::from(path);
    if !path.is_file() {
        anyhow::bail!("file not found: {}", path.display());
    }
    Ok(UserPickedPath::new(path.canonicalize().with_context(
        || format!("canonicalize {}", path.display()),
    )?))
}

pub fn user_picked_existing_path(path: &str) -> anyhow::Result<UserPickedPath> {
    reject_url_like_path(path)?;
    let path = PathBuf::from(path);
    if !path.exists() {
        anyhow::bail!("path not found: {}", path.display());
    }
    Ok(UserPickedPath::new(path.canonicalize().with_context(
        || format!("canonicalize {}", path.display()),
    )?))
}

pub fn user_picked_save_path(path: &str) -> anyhow::Result<UserPickedPath> {
    reject_url_like_path(path)?;
    let path = PathBuf::from(path);
    if path.as_os_str().is_empty() {
        anyhow::bail!("save path is empty");
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            anyhow::bail!("save path parent does not exist: {}", parent.display());
        }
    }
    Ok(UserPickedPath::new(path))
}

#[cfg(test)]
mod tests {
    use crate::paths;
    use crate::services::dirs::{resolved_cache_dir, resolved_scratch_dir};
    use crate::settings;
    #[test]
    fn path_provenance_distinguishes_user_picked_and_internal_markers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, b"hello").unwrap();
        let picked = paths::user_picked_existing_file(path.to_str().unwrap()).unwrap();
        assert_eq!(picked.provenance(), paths::PathProvenance::UserPicked);
        assert!(picked.as_path().is_absolute());
        assert!(paths::user_picked_existing_file("file:///tmp/note.txt").is_err());
        // Internal-path markers are construction-time tags (see paths.rs module docs).
        assert_eq!(
            paths::project_owned_path(dir.path().join("project.panobella")).provenance(),
            paths::PathProvenance::ProjectOwned
        );
        assert_eq!(
            paths::app_cache_path(dir.path().join("cache")).provenance(),
            paths::PathProvenance::AppCache
        );
        assert_eq!(
            paths::app_scratch_path(dir.path().join("scratch")).provenance(),
            paths::PathProvenance::AppScratch
        );
        // resolved_cache_dir / resolved_scratch_dir must round-trip through the markers
        // without changing observable behavior.
        let prefs = settings::PreferencesV1::default();
        let cache = resolved_cache_dir(&prefs);
        let scratch = resolved_scratch_dir(&prefs);
        assert!(cache.is_absolute() || cache == std::path::Path::new(".panobella-cache"));
        assert!(scratch.is_absolute() || scratch == std::path::Path::new(".panobella-scratch"));
    }
}
