//! Native dialog and system-open commands: file/folder pickers, reading
//! user-picked text files, and opening paths/URLs with the OS handler.

use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::ipc;
use crate::paths;
use crate::services::fs::{canonical_existing_local_file, canonical_existing_local_path};

/// Per-window single-flight guard for native dialogs: no code
/// path may stack a second native panel on a window that already has one. A
/// second concurrent dialog command for the same window reports "cancelled"
/// (empty selection / None) instead of opening its own sheet, so callers take
/// the ordinary cancel path while only one native panel exists. Stacked
/// modal panels also wedge macOS menu handling until every layer is
/// dismissed (the review's), which is why this is belt-and-braces rather
/// than optional.
fn dialog_slots() -> &'static Mutex<HashSet<String>> {
    static SLOTS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SLOTS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// RAII slot: acquired on construction, released on drop (panic-safe).
struct DialogSlot {
    window_label: String,
}

impl DialogSlot {
    fn acquire(window_label: &str) -> Option<DialogSlot> {
        let mut slots = dialog_slots().lock().ok()?;
        if !slots.insert(window_label.to_string()) {
            return None;
        }
        Some(DialogSlot {
            window_label: window_label.to_string(),
        })
    }
}

impl Drop for DialogSlot {
    fn drop(&mut self) {
        if let Ok(mut slots) = dialog_slots().lock() {
            slots.remove(&self.window_label);
        }
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn open_path(window: tauri::Window, path: String) -> Result<(), String> {
    ipc::authorize_in_window(
        "open_path",
        ipc::CommandCapability::OpenExternal,
        window.label(),
    )?;
    let path = canonical_existing_local_path(&path)?;

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn read_text_file(
    window: tauri::Window,
    path: String,
    max_bytes: Option<u64>,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "read_text_file",
        ipc::CommandCapability::AppRead,
        window.label(),
    )?;
    read_text_file_checked(window.label(), path, max_bytes)
}

/// `read_text_file` body with the `requires_user_path` policy enforced
/// (threat model F2): the path must have been picked through a native file
/// dialog in this session by the calling window. Window-label parameterized
/// so tests can drive the check headlessly.
pub(crate) fn read_text_file_checked(
    window_label: &str,
    path: String,
    max_bytes: Option<u64>,
) -> Result<String, String> {
    let canonical = canonical_existing_local_file(&path)?;
    if !crate::dialog_picks::is_dialog_picked(window_label, &canonical) {
        return Err(format!(
            "read_text_file refused: {} was not picked through a file dialog in this session; \
             select the file via the open dialog before reading it",
            canonical.display()
        ));
    }
    read_limited_text_file(&canonical, max_bytes)
}

fn read_limited_text_file(path: &Path, max_bytes: Option<u64>) -> Result<String, String> {
    const MAX_TEXT_FILE_BYTES: u64 = 8 * 1024 * 1024;
    let max = max_bytes
        .unwrap_or(MAX_TEXT_FILE_BYTES)
        .min(MAX_TEXT_FILE_BYTES);
    let meta = std::fs::metadata(path).map_err(|e| format!("stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    if meta.len() > max {
        return Err(format!(
            "file too large ({} bytes > max {}): {}",
            meta.len(),
            max,
            path.display()
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

pub(crate) fn validate_external_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("url is empty".to_string());
    }
    if trimmed.len() > 4096 || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("url contains invalid control characters or is too long".to_string());
    }
    let Some((scheme, rest)) = trimmed.split_once(':') else {
        return Err("url must include a scheme".to_string());
    };
    let scheme = scheme.to_ascii_lowercase();
    match scheme.as_str() {
        "http" | "https" => {
            if !rest.starts_with("//") {
                return Err("http/https url must include a host".to_string());
            }
            let authority = rest[2..].split(['/', '?', '#']).next().unwrap_or("");
            if authority.is_empty() || authority.contains('@') && authority.ends_with('@') {
                return Err("http/https url must include a host".to_string());
            }
        }
        "mailto" => {
            if rest.trim().is_empty() || rest.starts_with("//") {
                return Err("mailto url must include a recipient".to_string());
            }
        }
        _ => return Err(format!("unsupported external URL scheme '{scheme}'")),
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DialogFilter {
    name: String,
    extensions: Vec<String>,
}

fn apply_dialog_filters(
    mut dialog: rfd::FileDialog,
    filters: Option<Vec<DialogFilter>>,
) -> rfd::FileDialog {
    if let Some(filters) = filters {
        for filter in filters {
            let exts: Vec<&str> = filter.extensions.iter().map(|s| s.as_str()).collect();
            if !exts.is_empty() {
                dialog = dialog.add_filter(filter.name, &exts);
            }
        }
    }
    dialog
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn dialog_open_files(
    window: tauri::Window,
    title: String,
    multiple: bool,
    filters: Option<Vec<DialogFilter>>,
) -> Result<Vec<String>, String> {
    ipc::authorize_in_window(
        "dialog_open_files",
        ipc::CommandCapability::FileDialog,
        window.label(),
    )?;
    // A second concurrent picker for this window reports an
    // empty selection instead of stacking another native panel.
    let Some(_slot) = DialogSlot::acquire(window.label()) else {
        eprintln!(
            "dialog_open_files refused: window '{}' already has a dialog open",
            window.label()
        );
        return Ok(Vec::new());
    };
    let dialog = rfd::FileDialog::new().set_title(&title);
    let dialog = apply_dialog_filters(dialog, filters);

    let picked: Vec<PathBuf> = if multiple {
        dialog.pick_files().unwrap_or_default()
    } else {
        dialog.pick_file().into_iter().collect()
    };

    // Threat model F2: register every returned path so downstream
    // `requires_user_path` readers (e.g. `read_text_file`) accept exactly the
    // paths the user picked in this dialog.
    crate::dialog_picks::stamp_dialog_picked(window.label(), &picked);

    Ok(picked
        .into_iter()
        .map(|p| p.display().to_string())
        .collect())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn dialog_open_folder(
    window: tauri::Window,
    title: String,
    default_path: Option<String>,
) -> Option<String> {
    ipc::authorize_in_window(
        "dialog_open_folder",
        ipc::CommandCapability::FileDialog,
        window.label(),
    )
    .ok()?;
    let Some(_slot) = DialogSlot::acquire(window.label()) else {
        eprintln!(
            "dialog_open_folder refused: window '{}' already has a dialog open",
            window.label()
        );
        return None;
    };
    let mut dialog = rfd::FileDialog::new().set_title(&title);
    if let Some(p) = default_path {
        let pb = PathBuf::from(p);
        if pb.is_dir() {
            dialog = dialog.set_directory(pb);
        } else if let Some(parent) = pb.parent() {
            if !parent.as_os_str().is_empty() {
                dialog = dialog.set_directory(parent);
            }
        }
    }
    dialog
        .pick_folder()
        .inspect(|picked| {
            crate::dialog_picks::stamp_dialog_picked_one(window.label(), picked);
        })
        .map(|p| p.display().to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn dialog_save_file(
    window: tauri::Window,
    title: String,
    default_path: Option<String>,
    filters: Option<Vec<DialogFilter>>,
) -> Option<String> {
    ipc::authorize_in_window(
        "dialog_save_file",
        ipc::CommandCapability::FileDialog,
        window.label(),
    )
    .ok()?;
    let Some(_slot) = DialogSlot::acquire(window.label()) else {
        eprintln!(
            "dialog_save_file refused: window '{}' already has a dialog open",
            window.label()
        );
        return None;
    };
    let mut dialog = rfd::FileDialog::new().set_title(&title);
    dialog = apply_dialog_filters(dialog, filters);

    if let Some(p) = default_path {
        let pb = PathBuf::from(p);
        if pb.is_dir() {
            dialog = dialog.set_directory(pb);
        } else {
            if let Some(parent) = pb.parent() {
                if !parent.as_os_str().is_empty() {
                    dialog = dialog.set_directory(parent);
                }
            }
            if let Some(name) = pb.file_name().and_then(|s| s.to_str()) {
                if !name.is_empty() {
                    dialog = dialog.set_file_name(name);
                }
            }
        }
    }

    dialog
        .save_file()
        .inspect(|picked| {
            crate::dialog_picks::stamp_dialog_picked_one(window.label(), picked);
        })
        .map(|p| p.display().to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn open_external(window: tauri::Window, url: String) -> Result<(), String> {
    ipc::authorize_in_window(
        "open_external",
        ipc::CommandCapability::OpenExternal,
        window.label(),
    )?;
    validate_external_url(&url)?;
    let url = url.trim().to_string();

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", &url])
            .spawn()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn open_containing_folder(window: tauri::Window, path: String) -> Result<(), String> {
    ipc::authorize_in_window(
        "open_containing_folder",
        ipc::CommandCapability::OpenExternal,
        window.label(),
    )?;
    let path = paths::user_picked_existing_path(&path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let dir = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    open_path(window, dir.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_url_validation_allows_only_safe_schemes() {
        assert!(validate_external_url("https://example.com/docs").is_ok());
        assert!(validate_external_url("http://example.com").is_ok());
        assert!(validate_external_url("mailto:support@example.com").is_ok());
        assert!(validate_external_url("file:///etc/passwd").is_err());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("https:///missing-host").is_err());
    }

    fn unique_window_label(tag: &str) -> String {
        // The stamp store is a process-global keyed by window label; unique
        // labels keep these tests independent under parallel execution.
        let suffix = crate::services::fs::compute_sha256_hex(
            format!(
                "{tag}:{}",
                std::time::SystemTime::now()
                    .elapsed()
                    .unwrap_or_default()
                    .as_nanos()
            )
            .as_bytes(),
        );
        format!("test-window-{tag}-{suffix}")
    }

    /// Threat model F2: a path the user never picked in a dialog must be
    /// refused even though it exists and the AppRead capability needs no
    /// grant; URL-shaped input still fails intake validation first.
    #[test]
    fn read_text_file_refuses_paths_not_picked_in_a_dialog() {
        let _guard = crate::dialog_picks::test_serial_lock();
        crate::dialog_picks::reset_for_tests();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.txt");
        std::fs::write(&path, b"contents").unwrap();

        let err = read_text_file_checked("main", path.display().to_string(), Some(32))
            .expect_err("unstamped path must be refused");
        assert!(
            err.contains("not picked through a file dialog"),
            "err={err}"
        );
        assert!(read_text_file_checked("main", "file:///tmp/note.txt".to_string(), None).is_err());
        crate::dialog_picks::reset_for_tests();
    }

    /// The dialog flow still works end-to-end: `dialog_open_files` stamps the
    /// picked path (simulated here via the same stamp entry point), and the
    /// checked read accepts it while the per-window isolation holds.
    #[test]
    fn read_text_file_accepts_dialog_picked_paths() {
        let _guard = crate::dialog_picks::test_serial_lock();
        crate::dialog_picks::reset_for_tests();
        let label = unique_window_label("picked");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.json");
        std::fs::write(&path, b"{\"ok\": true}").unwrap();

        // Stamp exactly as the dialog_open_files command would.
        crate::dialog_picks::stamp_dialog_picked_one(&label, &path);

        let text = read_text_file_checked(&label, path.display().to_string(), Some(32)).unwrap();
        assert_eq!(text, "{\"ok\": true}");

        // A different window that never picked the file is still refused.
        let err = read_text_file_checked(
            &unique_window_label("other"),
            path.display().to_string(),
            None,
        )
        .unwrap_err();
        assert!(
            err.contains("not picked through a file dialog"),
            "err={err}"
        );

        // Size caps still apply to stamped paths.
        assert!(read_text_file_checked(&label, path.display().to_string(), Some(1)).is_err());
        crate::dialog_picks::reset_for_tests();
    }

    /// A save-dialog stamp taken before the file exists still admits a later
    /// read of that exact path (the user picked that path this session).
    #[test]
    fn read_text_file_accepts_paths_stamped_by_the_save_dialog() {
        let _guard = crate::dialog_picks::test_serial_lock();
        crate::dialog_picks::reset_for_tests();
        let label = unique_window_label("save");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out").join("later.txt");
        crate::dialog_picks::stamp_dialog_picked_one(&label, &path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"written").unwrap();

        assert_eq!(
            read_text_file_checked(&label, path.display().to_string(), None).unwrap(),
            "written"
        );
        crate::dialog_picks::reset_for_tests();
    }

    /// A second concurrent dialog for the same window cannot
    /// acquire a slot (no stacked native panels); the slot is released when
    /// the first dialog closes so the next one opens normally.
    #[test]
    fn dialog_slot_is_single_flight_per_window() {
        let label = unique_window_label("single-flight");
        let first = DialogSlot::acquire(&label).expect("first dialog acquires the slot");
        assert!(
            DialogSlot::acquire(&label).is_none(),
            "second concurrent dialog for the same window must be refused"
        );
        // A different window is unaffected (per-window guard, not global).
        assert!(DialogSlot::acquire(&unique_window_label("other")).is_some());
        drop(first);
        assert!(
            DialogSlot::acquire(&label).is_some(),
            "released slot must be acquirable again"
        );
    }
}
