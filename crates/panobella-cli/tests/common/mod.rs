use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A command for the program under test with a settings folder of its own, so
/// that no test writes into the user's. A test that shares one between calls
/// sets `PANOBELLA_CONFIG_DIR` itself.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "config-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut command = Command::new(program);
    command.env("PANOBELLA_CONFIG_DIR", dir);
    command
}
