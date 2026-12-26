#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::{Child, Command, Stdio};
use std::{fs::OpenOptions, io::Write as _};

fn record_test_event(event: &str, reason: &str) {
    let Ok(path) = std::env::var("AURASTITCH_SLEEP_INHIBIT_TEST_FILE") else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{event}:{reason}");
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn spawn_detached(cmd: &mut Command) -> Option<Child> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

enum SleepInhibitKind {
    Noop,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Child(Child),
    #[cfg(windows)]
    WindowsExecutionState,
}

pub struct SleepInhibitor {
    reason: String,
    kind: SleepInhibitKind,
}

impl SleepInhibitor {
    pub fn acquire_best_effort(reason: &str) -> Self {
        record_test_event("acquire", reason);

        #[cfg(target_os = "macos")]
        {
            let mut cmd = Command::new("caffeinate");
            cmd.args(["-dimsu"]);
            if let Some(child) = spawn_detached(&mut cmd) {
                return Self {
                    reason: reason.to_string(),
                    kind: SleepInhibitKind::Child(child),
                };
            }
        }

        #[cfg(target_os = "linux")]
        {
            let mut cmd = Command::new("systemd-inhibit");
            cmd.args([
                "--what=sleep",
                "--mode=block",
                "--why",
                reason,
                "sh",
                "-c",
                "while :; do sleep 3600; done",
            ]);
            if let Some(child) = spawn_detached(&mut cmd) {
                return Self {
                    reason: reason.to_string(),
                    kind: SleepInhibitKind::Child(child),
                };
            }
        }

        #[cfg(windows)]
        {
            const ES_CONTINUOUS: u32 = 0x8000_0000;
            const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
            const ES_AWAYMODE_REQUIRED: u32 = 0x0000_0040;

            extern "system" {
                fn SetThreadExecutionState(es_flags: u32) -> u32;
            }

            let flags = ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_AWAYMODE_REQUIRED;
            let rc = unsafe { SetThreadExecutionState(flags) };
            if rc != 0 {
                return Self {
                    reason: reason.to_string(),
                    kind: SleepInhibitKind::WindowsExecutionState,
                };
            }
        }

        Self {
            reason: reason.to_string(),
            kind: SleepInhibitKind::Noop,
        }
    }
}

impl Drop for SleepInhibitor {
    fn drop(&mut self) {
        record_test_event("release", &self.reason);
        match &mut self.kind {
            SleepInhibitKind::Noop => {}
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            SleepInhibitKind::Child(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(windows)]
            SleepInhibitKind::WindowsExecutionState => {
                const ES_CONTINUOUS: u32 = 0x8000_0000;
                extern "system" {
                    fn SetThreadExecutionState(es_flags: u32) -> u32;
                }
                let _ = unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hook_records_acquire_and_release() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sleep-hook.log");
        std::env::set_var("AURASTITCH_SLEEP_INHIBIT_TEST_FILE", &path);
        {
            let _guard = SleepInhibitor::acquire_best_effort("unit-test");
        }
        std::env::remove_var("AURASTITCH_SLEEP_INHIBIT_TEST_FILE");
        let contents = std::fs::read_to_string(path).unwrap();
        assert!(contents.contains("acquire:unit-test"));
        assert!(contents.contains("release:unit-test"));
    }
}
