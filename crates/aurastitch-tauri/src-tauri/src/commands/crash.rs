//! Crash-report commands: local-first listing + read for the
//! "copy report" workflow. Sharing stays manual (the user copies the text).

use std::path::Path;

use crate::ipc;
use crate::paths;
use aurastitch_diagnostics::crash::{self, CrashReportMeta};

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn crash_reports_recent(window: tauri::Window) -> Result<Vec<CrashReportMeta>, String> {
    ipc::authorize_in_window(
        "crash_reports_recent",
        ipc::CommandCapability::AppRead,
        window.label(),
    )?;
    let config_dir = paths::config_dir().map_err(|e| e.to_string())?;
    crash_reports_recent_in(&config_dir)
}

/// Config-dir core of [`crash_reports_recent`]: the newest 5, matching the
/// support bundle's crash-context budget.
fn crash_reports_recent_in(config_dir: &Path) -> Result<Vec<CrashReportMeta>, String> {
    Ok(crash::recent_reports(config_dir, 5))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn crash_report_read(window: tauri::Window, file: String) -> Result<String, String> {
    ipc::authorize_in_window(
        "crash_report_read",
        ipc::CommandCapability::AppRead,
        window.label(),
    )?;
    let config_dir = paths::config_dir().map_err(|e| e.to_string())?;
    crash_report_read_in(&config_dir, &file)
}

/// Config-dir core of [`crash_report_read`]: raw record text; the
/// traversal-safe filename check lives in [`crash::read_report`].
fn crash_report_read_in(config_dir: &Path, file: &str) -> Result<String, String> {
    crash::read_report(config_dir, file).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_report(config: &Path, message: &str) {
        // Two sleeps apart like the diagnostics tests: RFC3339 truncates
        // trailing zeros, so same-millisecond filenames sort ambiguously.
        std::thread::sleep(std::time::Duration::from_millis(2));
        let payload = Box::new(message.to_string()) as Box<dyn std::any::Any + Send>;
        crash::write_crash_report(config, "0.1.0", Some("main".to_string()), &*payload, None)
            .expect("seed crash report");
    }

    #[test]
    fn recent_lists_newest_first_and_read_returns_record_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = dir.path();
        seed_report(config, "older boom");
        seed_report(config, "newer boom");

        let recent = crash_reports_recent_in(config).expect("recent");
        assert_eq!(recent.len(), 2);
        assert!(
            recent[0].message.contains("newer"),
            "newest first: {recent:?}"
        );

        let text = crash_report_read_in(config, &recent[0].file).expect("read");
        assert!(text.contains("aurastitch.crash.v1"));
        assert!(text.contains("newer boom"));
    }

    #[test]
    fn read_rejects_traversal_and_missing_names_as_command_errors() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = dir.path();
        seed_report(config, "present boom");

        let err = crash_report_read_in(config, "../secrets.json").expect_err("traversal");
        assert!(err.contains("invalid crash report name"), "{err}");
        let err = crash_report_read_in(config, "missing.json").expect_err("missing");
        // Error surfaces as a string for IPC, never a panic.
        assert!(!err.is_empty());
    }
}
