//! Cross-process session-runtime file (session_runtime.json): load, save,
//! stale-window pruning, and liveness probes. Used by the startup glue and
//! the app-session commands.

use serde::Serialize;
use std::path::PathBuf;

use crate::atomic_fs;
use crate::paths;
use crate::settings;

#[derive(Debug, Default, Serialize, serde::Deserialize)]
pub(crate) struct SessionRuntimeStateV1 {
    #[serde(default)]
    pub(crate) windows: Vec<SessionRuntimeEntryV1>,
}
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub(crate) struct SessionRuntimeEntryV1 {
    pub(crate) pid: u32,
    pub(crate) path: PathBuf,
    pub(crate) kind: settings::RecentFileKindV1,
    pub(crate) updated_unix_sec: i64,
}
pub(crate) fn session_runtime_now_unix_sec() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}
pub(crate) fn load_session_runtime() -> SessionRuntimeStateV1 {
    let Ok(path) = paths::session_runtime_path() else {
        return SessionRuntimeStateV1::default();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return SessionRuntimeStateV1::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}
pub(crate) fn save_session_runtime(runtime: &SessionRuntimeStateV1) -> Result<(), String> {
    let path = paths::session_runtime_path().map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(runtime).map_err(|e| e.to_string())?;
    atomic_fs::write_file_atomic(&path, &bytes).map_err(|e| e.to_string())
}
#[cfg(unix)]
pub(crate) fn pid_is_alive(pid: u32) -> bool {
    // Zero and negative numbers address groups of processes, so a number that
    // does not fit is no process either.
    let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|&pid| pid > 0) else {
        return false;
    };
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    matches!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    )
}
#[cfg(windows)]
pub(crate) fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }

    type Handle = *mut std::ffi::c_void;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn GetExitCodeProcess(process: Handle, exit_code: *mut u32) -> i32;
        fn CloseHandle(object: Handle) -> i32;
    }

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut exit_code = 0u32;
    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) } != 0;
    let _ = unsafe { CloseHandle(handle) };
    ok && exit_code == STILL_ACTIVE
}
pub(crate) fn prune_stale_runtime_windows_with<F>(
    runtime: &mut SessionRuntimeStateV1,
    now_unix_sec: i64,
    mut is_pid_alive: F,
) where
    F: FnMut(u32) -> bool,
{
    const STALE_WINDOW_SEC: i64 = 300;
    runtime.windows.retain(|entry| {
        now_unix_sec.saturating_sub(entry.updated_unix_sec) <= STALE_WINDOW_SEC
            && is_pid_alive(entry.pid)
    });
}
pub(crate) fn prune_stale_runtime_windows(runtime: &mut SessionRuntimeStateV1, now_unix_sec: i64) {
    prune_stale_runtime_windows_with(runtime, now_unix_sec, pid_is_alive);
}
pub(crate) fn runtime_targets(
    runtime: &SessionRuntimeStateV1,
) -> Vec<settings::SessionWindowEntryV1> {
    runtime
        .windows
        .iter()
        .map(|entry| settings::SessionWindowEntryV1 {
            path: entry.path.clone(),
            kind: entry.kind,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings;
    use std::path::PathBuf;

    /// On Unix a number above `i32::MAX` would turn into a group of processes.
    #[test]
    fn numbers_that_are_no_process_are_not_alive() {
        assert!(pid_is_alive(std::process::id()));
        assert!(!pid_is_alive(0));
        #[cfg(unix)]
        for pid in [u32::MAX, i32::MAX as u32 + 1] {
            assert!(!pid_is_alive(pid));
        }
    }

    #[test]
    fn prune_runtime_windows_removes_dead_and_stale_entries() {
        let mut runtime = SessionRuntimeStateV1 {
            windows: vec![
                SessionRuntimeEntryV1 {
                    pid: 1,
                    path: PathBuf::from("/tmp/alive"),
                    kind: settings::RecentFileKindV1::Viewer,
                    updated_unix_sec: 100,
                },
                SessionRuntimeEntryV1 {
                    pid: 2,
                    path: PathBuf::from("/tmp/dead"),
                    kind: settings::RecentFileKindV1::Project,
                    updated_unix_sec: 100,
                },
                SessionRuntimeEntryV1 {
                    pid: 3,
                    path: PathBuf::from("/tmp/stale"),
                    kind: settings::RecentFileKindV1::BatchList,
                    updated_unix_sec: -1000,
                },
            ],
        };
        prune_stale_runtime_windows_with(&mut runtime, 200, |pid| pid == 1 || pid == 3);
        assert_eq!(runtime.windows.len(), 1);
        assert_eq!(runtime.windows[0].pid, 1);
    }
}
