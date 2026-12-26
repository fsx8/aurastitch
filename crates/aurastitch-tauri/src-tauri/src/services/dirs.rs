//! Cache/scratch directory resolution from user preferences, shared by the
//! startup glue, settings commands, and the render/batch domains.

use crate::paths;
use crate::settings;
use std::path::PathBuf;

pub(crate) fn resolved_cache_dir(prefs: &settings::PreferencesV1) -> PathBuf {
    resolved_cache_dir_typed(prefs).into_path_buf()
}
/// Typed variant of [`resolved_cache_dir`] that preserves the
/// [`paths::AppCachePath`] marker so callers that need the type-level
/// "auto-deletable" guarantee can use [`paths::safe_remove_dir_all`] etc.
/// directly. Existing callers should keep using [`resolved_cache_dir`]; new
/// deletion/cleanup sites should use this typed variant.
pub(crate) fn resolved_cache_dir_typed(prefs: &settings::PreferencesV1) -> paths::AppCachePath {
    let raw = prefs
        .cache_dir
        .clone()
        .or_else(|| paths::default_cache_dir().ok())
        .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
    paths::app_cache_path(raw)
}
pub(crate) fn resolved_scratch_dir(prefs: &settings::PreferencesV1) -> PathBuf {
    resolved_scratch_dir_typed(prefs).into_path_buf()
}
/// Typed variant of [`resolved_scratch_dir`]; see [`resolved_cache_dir_typed`].
pub(crate) fn resolved_scratch_dir_typed(prefs: &settings::PreferencesV1) -> paths::AppScratchPath {
    let raw = prefs
        .scratch_dir
        .clone()
        .or_else(|| paths::default_scratch_dir().ok())
        .unwrap_or_else(|| PathBuf::from(".aurastitch-scratch"));
    paths::app_scratch_path(raw)
}
