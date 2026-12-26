use std::path::{Path, PathBuf};

use anyhow::Context as _;
use aurastitch_metrics::now_rfc3339_utc;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct ProjectSaveOptions {
    /// Keep the last N rolling backups for the primary project file.
    ///
    /// Backups are created only when the destination exists and `backup_keep_n > 0`.
    pub backup_keep_n: usize,
    /// Write durability: fsync the temp file and (where supported) the containing directory.
    pub durable: bool,
    /// If true, do not create a rolling backup.
    pub disable_backups: bool,
}

impl Default for ProjectSaveOptions {
    fn default() -> Self {
        Self {
            backup_keep_n: 10,
            durable: true,
            disable_backups: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryPointKind {
    Backup,
    Autosave,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryPointMetaV1 {
    pub version: u32,
    pub kind: RecoveryPointKind,
    pub created_at: Option<String>,
    pub bytes: u64,
    #[serde(default)]
    pub changed_fields: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RecoveryPoint {
    pub kind: RecoveryPointKind,
    pub project_path: PathBuf,
    pub snapshot_path: PathBuf,
    pub meta_path: Option<PathBuf>,
    pub meta: Option<RecoveryPointMetaV1>,
}

fn now_filename_utc() -> String {
    // Avoid characters that are problematic on Windows (e.g. ':').
    // Example: 20260215_174530_123Z
    let t = time::OffsetDateTime::now_utc();
    let year = t.year();
    let month = u8::from(t.month());
    let day = t.day();
    let hour = t.hour();
    let minute = t.minute();
    let second = t.second();
    let ms = t.nanosecond() / 1_000_000;
    format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}_{ms:03}Z")
}

pub fn backups_dir_for_project_file(project_path: &Path) -> PathBuf {
    let dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let name = project_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project.json");
    dir.join(".aurastitch").join("backups").join(name)
}

pub fn autosaves_dir_for_project_file(project_path: &Path) -> PathBuf {
    let dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let name = project_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project.json");
    dir.join(".aurastitch").join("autosaves").join(name)
}

pub fn save_project_bytes(
    path: &Path,
    bytes: &[u8],
    opts: &ProjectSaveOptions,
) -> anyhow::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;

    if path.is_file() && !opts.disable_backups && opts.backup_keep_n > 0 {
        let _ = create_rolling_backup(path, opts.backup_keep_n);
    }

    write_file_atomic(path, bytes, opts.durable)
}

pub fn create_rolling_backup(
    project_path: &Path,
    keep_n: usize,
) -> anyhow::Result<Option<PathBuf>> {
    if !project_path.is_file() {
        return Ok(None);
    }
    let dir = backups_dir_for_project_file(project_path);
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;

    let fname = project_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project.json");
    let ts = now_filename_utc();
    let backup_path = dir.join(format!("{ts}.{fname}"));
    std::fs::copy(project_path, &backup_path).with_context(|| {
        format!(
            "backup {} -> {}",
            project_path.display(),
            backup_path.display()
        )
    })?;

    prune_oldest_files(&dir, keep_n).ok();
    Ok(Some(backup_path))
}

fn prune_oldest_files(dir: &Path, keep_n: usize) -> anyhow::Result<()> {
    if keep_n == 0 {
        return Ok(());
    }
    let mut files: Vec<(PathBuf, std::time::SystemTime)> = Vec::new();
    for e in std::fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let e = e?;
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        // Only consider snapshot files; sidecar metadata should follow snapshot lifecycle.
        if p.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with(".meta.json") || s.ends_with(".tmp"))
        {
            continue;
        }
        let m = e.metadata().ok();
        let t = m
            .and_then(|m| m.modified().ok())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        files.push((p, t));
    }
    files.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    while files.len() > keep_n {
        let (p, _) = files.remove(0);
        let _ = std::fs::remove_file(&p);
        let meta = meta_path_for_snapshot(&p);
        let _ = std::fs::remove_file(&meta);
    }
    Ok(())
}

fn meta_path_for_snapshot(snapshot_path: &Path) -> PathBuf {
    // sidecar: <snapshot>.meta.json
    let mut s = snapshot_path.as_os_str().to_os_string();
    s.push(".meta.json");
    PathBuf::from(s)
}

pub fn summarize_changed_fields_json(before: &[u8], after: &[u8]) -> Vec<String> {
    summarize_changed_fields(Some(before), Some(after))
}

pub fn save_autosave_snapshot(
    project_path: &Path,
    current_project_bytes: &[u8],
    previous_project_bytes: Option<&[u8]>,
    keep_n: usize,
    durable: bool,
) -> anyhow::Result<PathBuf> {
    let dir = autosaves_dir_for_project_file(project_path);
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;

    let fname = project_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project.json");
    let ts = now_filename_utc();
    let snap_path = dir.join(format!("{ts}.{fname}"));
    write_file_atomic(&snap_path, current_project_bytes, durable)?;

    let changed_fields =
        summarize_changed_fields(previous_project_bytes, Some(current_project_bytes));
    let bytes_len = current_project_bytes.len() as u64;
    let meta = RecoveryPointMetaV1 {
        version: 1,
        kind: RecoveryPointKind::Autosave,
        created_at: now_rfc3339_utc(),
        bytes: bytes_len,
        changed_fields,
    };
    let meta_path = meta_path_for_snapshot(&snap_path);
    write_file_atomic(&meta_path, &serde_json::to_vec_pretty(&meta)?, durable)?;

    prune_oldest_files(&dir, keep_n).ok();
    Ok(snap_path)
}

pub fn list_recovery_points(project_path: &Path) -> anyhow::Result<Vec<RecoveryPoint>> {
    let mut out = Vec::new();

    for (kind, dir) in [
        (
            RecoveryPointKind::Backup,
            backups_dir_for_project_file(project_path),
        ),
        (
            RecoveryPointKind::Autosave,
            autosaves_dir_for_project_file(project_path),
        ),
    ] {
        if !dir.is_dir() {
            continue;
        }
        for e in std::fs::read_dir(&dir).with_context(|| format!("read {}", dir.display()))? {
            let e = e?;
            let p = e.path();
            if !p.is_file() {
                continue;
            }
            // Skip sidecar meta.
            if p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with(".meta.json"))
            {
                continue;
            }
            let meta_path = meta_path_for_snapshot(&p);
            let meta = if meta_path.is_file() {
                std::fs::read(&meta_path)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<RecoveryPointMetaV1>(&b).ok())
            } else {
                None
            };
            out.push(RecoveryPoint {
                kind,
                project_path: project_path.to_path_buf(),
                snapshot_path: p,
                meta_path: meta_path.is_file().then_some(meta_path),
                meta,
            });
        }
    }

    // Newest first by path name (timestamp prefix) as a stable proxy.
    out.sort_by(|a, b| b.snapshot_path.cmp(&a.snapshot_path));
    Ok(out)
}

pub fn recovery_suggestion_message(project_path: &Path) -> String {
    let mut msg = String::new();
    if let Ok(points) = list_recovery_points(project_path) {
        if points.is_empty() {
            return msg;
        }
        msg.push_str("recovery points found:\n");
        for p in points.into_iter().take(8) {
            let kind = match p.kind {
                RecoveryPointKind::Backup => "backup",
                RecoveryPointKind::Autosave => "autosave",
            };
            msg.push_str(&format!("- {kind}: {}\n", p.snapshot_path.display()));
        }
        msg.push_str("(use the UI/CLI restore command to recover one of these)\n");
    }
    msg
}

fn summarize_changed_fields(before: Option<&[u8]>, after: Option<&[u8]>) -> Vec<String> {
    let Some(before) = before else {
        return Vec::new();
    };
    let Some(after) = after else {
        return Vec::new();
    };

    // A lightweight, stable, high-level diff.
    // We avoid full structural diff and instead compare a curated set of fields.
    let bv: serde_json::Value = serde_json::from_slice(before).unwrap_or(serde_json::Value::Null);
    let av: serde_json::Value = serde_json::from_slice(after).unwrap_or(serde_json::Value::Null);

    let mut changed = Vec::new();
    let keys = [
        "images",
        "lens_groups",
        "optimize",
        "control_points",
        "masks",
        "patches",
        "photometric",
        "output",
        "editor",
        "straighten_constraints",
        "stitch_params",
    ];
    for k in keys {
        let b = bv.get(k);
        let a = av.get(k);
        if b != a {
            changed.push(k.to_string());
        }
    }
    changed
}

pub fn write_file_atomic(path: &Path, bytes: &[u8], durable: bool) -> anyhow::Result<()> {
    write_file_atomic_with(path, durable, |tmp| {
        use std::io::Write as _;
        tmp.write_all(bytes)
            .with_context(|| format!("write temp for {}", path.display()))?;
        Ok(())
    })
}

fn write_file_atomic_with<F>(path: &Path, durable: bool, write_fn: F) -> anyhow::Result<()>
where
    F: FnOnce(&mut tempfile::NamedTempFile) -> anyhow::Result<()>,
{
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;

    let mut tmp = tempfile::Builder::new()
        .prefix(
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("project"),
        )
        .suffix(".tmp")
        .tempfile_in(dir)
        .with_context(|| format!("create temp file in {}", dir.display()))?;

    write_fn(&mut tmp)?;

    use std::io::Write as _;
    tmp.flush()
        .with_context(|| format!("flush temp for {}", path.display()))?;
    if durable {
        tmp.as_file()
            .sync_all()
            .with_context(|| format!("fsync temp for {}", path.display()))?;
    }

    let tmp_path = tmp.into_temp_path();
    atomic_replace_file(tmp_path.as_ref(), path)
        .with_context(|| format!("commit {}", path.display()))?;
    if durable {
        let _ = fsync_dir(dir);
    }
    // Best-effort cleanup: TempPath will attempt to remove its original path.
    let _ = tmp_path.close();
    Ok(())
}

#[cfg(unix)]
fn fsync_dir(dir: &Path) -> anyhow::Result<()> {
    use std::fs::File;
    let f = File::open(dir).with_context(|| format!("open dir {}", dir.display()))?;
    f.sync_all()
        .with_context(|| format!("fsync dir {}", dir.display()))
}

#[cfg(not(unix))]
fn fsync_dir(_dir: &Path) -> anyhow::Result<()> {
    Ok(())
}

/// Commit `src` onto `dst` atomically where the platform allows: POSIX
/// rename replaces in one step; Windows uses MoveFileExW with
/// REPLACE_EXISTING. A failed replacement must preserve the destination;
/// deleting it before retrying would turn an I/O error into data loss.
pub fn atomic_replace_file(src: &Path, dst: &Path) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        use windows_sys::Win32::Foundation::BOOL;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        fn to_wide(p: &Path) -> Vec<u16> {
            let mut v: Vec<u16> = p.as_os_str().encode_wide().collect();
            v.push(0);
            v
        }
        let src_w = to_wide(src);
        let dst_w = to_wide(dst);
        let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
        let ok: BOOL = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), flags) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error()).context("atomic file replacement failed");
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        std::fs::rename(src, dst)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_does_not_delete_destination_on_failure_to_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.json");
        write_file_atomic(&path, b"{\"version\":1}", true).unwrap();
        let a = std::fs::read(&path).unwrap();
        assert_eq!(a, b"{\"version\":1}");
        let missing = dir.path().join("missing.tmp");
        assert!(atomic_replace_file(&missing, &path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), a);
    }

    #[test]
    fn rolling_backups_prune_to_keep_n() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project.json");
        write_file_atomic(&path, b"a", false).unwrap();
        for i in 0..6 {
            std::fs::write(&path, format!("v{i}")).unwrap();
            create_rolling_backup(&path, 3).unwrap();
        }
        let bdir = backups_dir_for_project_file(&path);
        let files: Vec<_> = std::fs::read_dir(&bdir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .filter(|e| {
                !e.path()
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.ends_with(".meta.json"))
            })
            .collect();
        assert!(files.len() <= 3);
    }

    #[test]
    fn autosave_meta_records_changed_fields() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");
        let before = br#"{"version":1,"images":[],"photometric":{}}"#;
        let after = br#"{"version":1,"images":[1],"photometric":{}}"#;
        let snap = save_autosave_snapshot(&project_path, after, Some(before), 10, false).unwrap();
        let meta_path = meta_path_for_snapshot(&snap);
        let meta: RecoveryPointMetaV1 =
            serde_json::from_slice(&std::fs::read(meta_path).unwrap()).unwrap();
        assert_eq!(meta.kind, RecoveryPointKind::Autosave);
        assert!(meta.changed_fields.iter().any(|x| x == "images"));
    }

    #[test]
    fn atomic_write_preserves_existing_file_when_temp_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project.json");
        write_file_atomic(&path, b"stable-project", false).unwrap();

        let err = write_file_atomic_with(&path, false, |tmp| {
            use std::io::Write as _;
            tmp.write_all(b"partial")?;
            Err(std::io::Error::new(std::io::ErrorKind::StorageFull, "simulated disk full").into())
        })
        .unwrap_err();

        assert!(err.to_string().contains("simulated disk full"));
        assert_eq!(std::fs::read(&path).unwrap(), b"stable-project");
    }
}
