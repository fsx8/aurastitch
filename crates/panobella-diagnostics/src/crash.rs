//! Crash-report persistence: panic-hook support, local-first.
//!
//! Reports are small JSON files under `<config_dir>/crashes/`, written
//! best-effort from a panic hook (crash paths must never panic themselves).
//! Sharing stays opt-in: reports leave the machine only via a support
//! bundle the user builds or the copy-report button in the app.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Directory holding crash reports: `<config_dir>/crashes`.
pub fn crash_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("crashes")
}

/// Newest-first summary of one crash report on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashReportMeta {
    pub file: String,
    pub created_at: String,
    pub message: String,
}

#[derive(Debug, Serialize)]
struct CrashReportV1<'a> {
    schema: &'a str,
    created_at: &'a str,
    app_version: &'a str,
    os: &'a str,
    arch: &'a str,
    thread: Option<String>,
    message: &'a str,
    location: Option<String>,
    backtrace: String,
}

/// Install a global panic hook writing crash reports into
/// `<config_dir>/crashes/`. Chains to the previously installed hook so
/// existing stderr behavior is preserved. Best-effort by construction.
pub fn install_panic_hook(config_dir: &Path, app_version: &str) {
    let config_dir = config_dir.to_path_buf();
    let app_version = app_version.to_string();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = thread.name().map(|name| name.to_string());
        let location = info.location();
        let payload = info.payload();
        let _ = write_crash_report(&config_dir, &app_version, thread_name, payload, location);
        previous(info);
    }));
}

/// Write one crash report for a panic payload. Best-effort: any IO failure
/// is swallowed (a panic hook must not panic). Returns the written path.
pub fn write_crash_report(
    config_dir: &Path,
    app_version: &str,
    thread: Option<String>,
    payload: &dyn std::any::Any,
    panic_location: Option<&std::panic::Location<'_>>,
) -> anyhow::Result<PathBuf> {
    let message: String = if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    };
    let created_at = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "unknown".to_string());
    let report = CrashReportV1 {
        // kept: schema identifier of stored crash records.
        schema: "aurastitch.crash.v1",
        created_at: &created_at,
        app_version,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        thread,
        message: &message,
        location: panic_location.map(|l| l.to_string()),
        backtrace: std::backtrace::Backtrace::force_capture().to_string(),
    };

    let dir = crash_dir(config_dir);
    std::fs::create_dir_all(&dir)?;
    // Filename is time-ordered with a pid suffix for same-instant panics.
    let file = format!(
        "crash-{}.json",
        created_at.replace(':', "-").replace('+', "plus")
    ) + &format!("-{}.json", std::process::id());
    let path = dir.join(file);
    let bytes = serde_json::to_vec_pretty(&report)?;
    std::fs::write(&path, bytes)?;
    prune(&dir, 20)?;
    Ok(path)
}

/// Keep the newest `keep` reports (filename-sorted = time-ordered).
fn prune(dir: &Path, keep: usize) -> anyhow::Result<()> {
    let mut files = list_report_files(dir);
    if files.len() <= keep {
        return Ok(());
    }
    // list_report_files sorts ascending; remove the oldest head.
    for path in files.drain(..files.len() - keep) {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

fn list_report_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    paths.sort();
    paths
}

/// Newest-first metadata for the copy-report workflow.
pub fn recent_reports(config_dir: &Path, limit: usize) -> Vec<CrashReportMeta> {
    let mut metas: Vec<CrashReportMeta> = list_report_files(&crash_dir(config_dir))
        .into_iter()
        .rev()
        .filter_map(|path| {
            let bytes = std::fs::read(&path).ok()?;
            let report: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            Some(CrashReportMeta {
                file: path.file_name()?.to_str()?.to_string(),
                created_at: report.get("created_at")?.as_str()?.to_string(),
                message: report.get("message")?.as_str()?.to_string(),
            })
        })
        .collect();
    metas.truncate(limit);
    metas
}

/// Read one report by bare filename (path-traversal safe: the name is
/// rejected if it contains any separator or parent component).
pub fn read_report(config_dir: &Path, file: &str) -> anyhow::Result<String> {
    if file.is_empty()
        || file.contains('/')
        || file.contains('\\')
        || file.contains("..")
        || file
            != Path::new(file)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or("")
    {
        anyhow::bail!("invalid crash report name");
    }
    let path = crash_dir(config_dir).join(file);
    Ok(String::from_utf8(std::fs::read(&path)?)?)
}

/// Support-bundle entries (`crashes/<name>`) for the newest `limit` reports.
pub fn bundle_entries(config_dir: &Path, limit: usize) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for meta in recent_reports(config_dir, limit) {
        if let Ok(bytes) = std::fs::read(crash_dir(config_dir).join(&meta.file)) {
            out.push((format!("crashes/{}", meta.file), bytes));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_read_prune_and_bundle_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = dir.path();

        for i in 0..3u64 {
            // Sleep 2ms between writes: RFC3339 truncates trailing zeros, so
            // same-millisecond filenames can sort ambiguously — real crashes
            // are minutes apart; the gate here just needs distinct stamps.
            std::thread::sleep(std::time::Duration::from_millis(2));
            let payload = Box::new(format!("boom {i}")) as Box<dyn std::any::Any + Send>;
            write_crash_report(config, "0.1.0", Some(format!("main-{i}")), &*payload, None)
                .expect("write crash report");
        }

        let recent = recent_reports(config, 10);
        assert_eq!(recent.len(), 3);
        assert!(
            recent[0].message.starts_with("boom"),
            "newest first: {recent:?}"
        );
        assert!(
            recent[2].message.contains("boom 0"),
            "oldest last: {recent:?}"
        );

        // Traversal-safe read.
        assert!(read_report(config, "../secrets.json").is_err());
        assert!(read_report(config, "sub/dir.json").is_err());
        let content = read_report(config, &recent[0].file).expect("read latest");
        assert!(content.contains("aurastitch.crash.v1"));

        // Pruning keeps the newest `keep`.
        for i in 0..25u64 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            let payload = Box::new(format!("overflow {i}")) as Box<dyn std::any::Any + Send>;
            write_crash_report(config, "0.1.0", None, &*payload, None).expect("write extra");
        }
        let after_prune = recent_reports(config, 100);
        assert_eq!(after_prune.len(), 20);
        assert!(
            after_prune[0].message.contains("overflow"),
            "old ones pruned"
        );

        let bundle = bundle_entries(config, 2);
        assert_eq!(bundle.len(), 2);
        assert!(bundle[0].0.starts_with("crashes/crash-"));
    }

    #[test]
    fn empty_config_dir_reports_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(recent_reports(dir.path(), 5).is_empty());
        assert!(bundle_entries(dir.path(), 5).is_empty());
        assert!(read_report(dir.path(), "missing.json").is_err());
    }

    #[test]
    fn panic_hook_writes_record_and_chains_previous() {
        let dir = tempfile::tempdir().expect("tempdir");
        let previous = std::panic::take_hook();
        // The hook is global process state: restore the original no matter
        // how the assertions below behave, and never leave our hook behind.
        type BoxedHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send>;
        struct RestoreHook(Option<BoxedHook>);
        impl Drop for RestoreHook {
            fn drop(&mut self) {
                let _ = std::panic::take_hook(); // drop ours
                std::panic::set_hook(self.0.take().expect("hook restored once"));
            }
        }
        let _guard = RestoreHook(Some(previous));
        install_panic_hook(dir.path(), "test-0.1.0");

        let handle = std::thread::Builder::new()
            .name("crash-hook-test".to_string())
            .spawn(|| panic!("hook-test boom"))
            .expect("spawn panicking thread");
        // The hook runs synchronously at unwind start, so the record is on
        // disk by the time the panicking thread has finished.
        let _ = handle.join();

        let recent = recent_reports(dir.path(), 5);
        assert_eq!(recent.len(), 1, "exactly one record written: {recent:?}");
        assert!(
            recent[0].message.contains("hook-test boom"),
            "payload message recorded: {recent:?}"
        );
        let content = read_report(dir.path(), &recent[0].file).expect("read record");
        assert!(content.contains("aurastitch.crash.v1"));
        assert!(
            content.contains("crash-hook-test"),
            "thread name recorded: {content}"
        );
        assert!(content.contains("test-0.1.0"), "app version recorded");
    }
}
