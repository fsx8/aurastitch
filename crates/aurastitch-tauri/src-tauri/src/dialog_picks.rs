//! Session-scoped registry of paths the user actually picked in a native
//! file dialog (threat model Finding F2).
//!
//! `requires_user_path` in [`crate::ipc::CommandPolicy`] was advisory-only
//! metadata: `read_text_file` happily read any existing local file the
//! renderer named, making it a grant-free arbitrary-file read. The policy is
//! now enforced for the commands that read user-picked file *contents* back
//! to the renderer: the file-dialog commands stamp every path they return
//! into this per-window registry, and the reading commands refuse paths that
//! were not picked this session.
//!
//! Lifetime mirrors a user gesture: entries live for the process (one app
//! session) and are scoped per window label like [`crate::ipc::WindowGrants`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

fn store() -> &'static Mutex<HashMap<String, HashSet<PathBuf>>> {
    static STORE: OnceLock<Mutex<HashMap<String, HashSet<PathBuf>>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The canonical identity of a path for stamp/check purposes. Dialogs return
/// existing absolute paths, so canonicalization succeeds; save paths may not
/// exist yet, in which case the deepest existing ancestor is canonicalized
/// and the unwritten tail appended (so symlinked parents such as macOS's
/// `/var` -> `/private/var` resolve identically at stamp and check time).
fn path_identity(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut cur: &Path = path;
    loop {
        match cur.canonicalize() {
            Ok(canon) => {
                let mut out = canon;
                for component in missing.iter().rev() {
                    out.push(component);
                }
                return out;
            }
            Err(_) => match (cur.file_name(), cur.parent()) {
                (Some(name), Some(parent)) => {
                    missing.push(name.to_os_string());
                    cur = parent;
                }
                // Nothing canonicalized (root-less relative path); fall back
                // to the lexically absolute form.
                _ => {
                    return if path.is_absolute() {
                        path.to_path_buf()
                    } else {
                        std::env::current_dir()
                            .map(|cwd| cwd.join(path))
                            .unwrap_or_else(|_| path.to_path_buf())
                    };
                }
            },
        }
    }
}

/// Register paths returned by a file dialog for `window_label`. Idempotent;
/// re-picking the same path just re-stamps it.
pub fn stamp_dialog_picked(window_label: &str, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    if let Ok(mut map) = store().lock() {
        let entry = map.entry(window_label.to_string()).or_default();
        for path in paths {
            entry.insert(path_identity(path));
        }
    }
}

/// Single-path convenience wrapper for dialog callbacks that hand back one
/// optional path (folder picker, save dialog).
pub fn stamp_dialog_picked_one(window_label: &str, path: &Path) {
    if let Ok(mut map) = store().lock() {
        map.entry(window_label.to_string())
            .or_default()
            .insert(path_identity(path));
    }
}

/// Whether `path` was picked via a file dialog in this session by
/// `window_label`. Both the canonical and lexical forms are consulted so a
/// stamp taken before the file existed (save dialog) still matches.
pub fn is_dialog_picked(window_label: &str, path: &Path) -> bool {
    let Ok(map) = store().lock() else {
        return false;
    };
    let Some(entry) = map.get(window_label) else {
        return false;
    };
    if entry.contains(&path_identity(path)) {
        return true;
    }
    // Fallback for a stamp captured before the file existed, when
    // canonicalization could not resolve symlinks/hardlinks.
    let lexical = if path.is_absolute() {
        path.to_path_buf()
    } else {
        return false;
    };
    entry.contains(&lexical)
}

/// Drop every stamp (all windows). Test-only: enforcement is session state.
#[cfg(test)]
pub fn reset_for_tests() {
    if let Ok(mut map) = store().lock() {
        map.clear();
    }
}

/// Serializes the stamp store across every test that uses it (the store is a
/// process global; see the matching `GRANT_TEST_SERIAL` pattern in ipc.rs).
#[cfg(test)]
pub(crate) fn test_serial_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_per_window_and_survive_re_stat() {
        let _guard = test_serial_lock();
        reset_for_tests();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("report.json");
        std::fs::write(&file, b"{}").unwrap();

        // Unstamped path -> refused.
        assert!(!is_dialog_picked("main", &file));

        // Stamped for "main" -> accepted there, refused elsewhere.
        stamp_dialog_picked_one("main", &file);
        assert!(is_dialog_picked("main", &file));
        assert!(!is_dialog_picked("viewer", &file));

        // Re-stamping another path keeps the first.
        let other = dir.path().join("other.json");
        std::fs::write(&other, b"{}").unwrap();
        stamp_dialog_picked_one("main", &other);
        assert!(is_dialog_picked("main", &file));
        assert!(is_dialog_picked("main", &other));

        reset_for_tests();
        assert!(!is_dialog_picked("main", &file));
    }

    #[test]
    fn save_dialog_stamps_match_after_the_file_is_created() {
        let _guard = test_serial_lock();
        reset_for_tests();
        let dir = tempfile::tempdir().unwrap();
        let not_yet = dir.path().join("out").join("manifest.json");
        // Parent may not exist at save-dialog time; the lexical path stamps.
        stamp_dialog_picked_one("main", &not_yet);
        std::fs::create_dir_all(not_yet.parent().unwrap()).unwrap();
        std::fs::write(&not_yet, b"{}").unwrap();
        assert!(is_dialog_picked("main", &not_yet));
        reset_for_tests();
    }
}
