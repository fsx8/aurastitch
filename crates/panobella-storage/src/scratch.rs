use std::fs::OpenOptions;
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

const MAX_CREATE_ATTEMPTS: u32 = 1024;

#[cfg(windows)]
trait PositionalIo {
    fn write_all_at(&self, buf: &[u8], offset: u64) -> std::io::Result<()>;
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()>;
}

#[cfg(windows)]
impl PositionalIo for std::fs::File {
    fn write_all_at(&self, mut buf: &[u8], mut offset: u64) -> std::io::Result<()> {
        use std::os::windows::fs::FileExt;
        while !buf.is_empty() {
            match self.seek_write(buf, offset) {
                Ok(0) => return Err(std::io::Error::from(ErrorKind::WriteZero)),
                Ok(n) => {
                    buf = &buf[n..];
                    offset += n as u64;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn read_exact_at(&self, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
        use std::os::windows::fs::FileExt;
        while !buf.is_empty() {
            match self.seek_read(buf, offset) {
                Ok(0) => return Err(std::io::Error::from(ErrorKind::UnexpectedEof)),
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ScratchError {
    #[error("io error: {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("simulated disk full: {path}")]
    SimulatedFull { path: PathBuf },
    #[error("scratch file already exists: {path}")]
    AlreadyExists { path: PathBuf },
    #[error("scratch file closed")]
    Closed,
}

#[derive(Debug)]
pub struct ScratchPool {
    dir: PathBuf,
    prefix: String,
    counter: AtomicU64,
    fail_after: AtomicI64,
}

impl ScratchPool {
    /// Age makes a file eligible for cleanup; an OS lock independently
    /// proves that no live pool still owns it (including suspended renders).
    const STALE_SWEEP_AGE_SECS: u64 = 24 * 60 * 60;

    pub fn new(dir: impl Into<PathBuf>, prefix: impl Into<String>) -> Self {
        let pool = Self {
            dir: dir.into(),
            prefix: prefix.into(),
            counter: AtomicU64::new(0),
            fail_after: AtomicI64::new(-1),
        };
        pool.sweep_stale_files();
        pool
    }

    /// Best-effort startup sweep: a SIGKILL skips `ScratchFile`'s Drop, so
    /// `<prefix>_<pid>_<n>.tmp` files from dead runs would otherwise leak
    /// forever (the cache crate's adapter sweep only covers its own
    /// subtree). Never infer owner death from age: live files carry an
    /// exclusive OS lock for their entire lifetime.
    fn sweep_stale_files(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let now = std::time::SystemTime::now();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(tail) = name
                .strip_prefix(&format!("{}_", self.prefix))
                .and_then(|s| s.strip_suffix(".tmp"))
            else {
                continue;
            };
            let Some((pid, counter)) = tail.split_once('_') else {
                continue;
            };
            if pid.parse::<u32>().is_err() || counter.parse::<u64>().is_err() {
                continue;
            }
            let Ok(file) = OpenOptions::new().read(true).write(true).open(entry.path()) else {
                continue;
            };
            if file.try_lock().is_err() {
                continue;
            }
            let Ok(meta) = file.metadata() else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let Ok(age) = now.duration_since(modified) else {
                continue;
            };
            if age.as_secs() > Self::STALE_SWEEP_AGE_SECS {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    pub fn set_simulated_full_after(&self, n: i64) {
        self.fail_after.store(n, Ordering::Relaxed);
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn scratch_path(&self, n: u64) -> PathBuf {
        self.dir
            .join(format!("{}_{}_{}.tmp", self.prefix, std::process::id(), n))
    }

    pub fn create(&self) -> Result<ScratchFile, ScratchError> {
        std::fs::create_dir_all(&self.dir).map_err(|source| ScratchError::Io {
            path: self.dir.clone(),
            source,
        })?;
        for _ in 0..MAX_CREATE_ATTEMPTS {
            let n = self.counter.fetch_add(1, Ordering::Relaxed);
            let path = self.scratch_path(n);
            let fail_after = self.fail_after.load(Ordering::Relaxed);
            if fail_after >= 0 && n >= fail_after as u64 {
                return Err(ScratchError::SimulatedFull { path });
            }
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    if let Err(source) = file.try_lock() {
                        let source = match source {
                            std::fs::TryLockError::Error(e) => e,
                            std::fs::TryLockError::WouldBlock => {
                                std::io::Error::from(ErrorKind::WouldBlock)
                            }
                        };
                        drop(file);
                        let _ = std::fs::remove_file(&path);
                        return Err(ScratchError::Io { path, source });
                    }
                    return Ok(ScratchFile {
                        file: Some(file),
                        path,
                    });
                }
                Err(source) if source.kind() == ErrorKind::AlreadyExists => continue,
                Err(source) => return Err(ScratchError::Io { path, source }),
            }
        }
        Err(ScratchError::AlreadyExists {
            path: self.scratch_path(self.counter.load(Ordering::Relaxed)),
        })
    }
}

#[derive(Debug)]
pub struct ScratchFile {
    file: Option<std::fs::File>,
    path: PathBuf,
}

impl ScratchFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_closed(&self) -> bool {
        self.file.is_none()
    }

    pub fn write_all_at(&self, offset: u64, buf: &[u8]) -> Result<(), ScratchError> {
        let file = self.handle()?;
        file.write_all_at(buf, offset)
            .map_err(|source| ScratchError::Io {
                path: self.path.clone(),
                source,
            })
    }

    pub fn read_all(&self) -> Result<Vec<u8>, ScratchError> {
        let file = self.handle()?;
        let size = file
            .metadata()
            .map_err(|source| ScratchError::Io {
                path: self.path.clone(),
                source,
            })?
            .len();
        let size = usize::try_from(size).map_err(|_| ScratchError::Io {
            path: self.path.clone(),
            source: std::io::Error::new(ErrorKind::InvalidData, "scratch file too large"),
        })?;
        let mut buf = vec![0u8; size];
        file.read_exact_at(&mut buf, 0)
            .map_err(|source| ScratchError::Io {
                path: self.path.clone(),
                source,
            })?;
        Ok(buf)
    }

    pub fn len(&self) -> Result<u64, ScratchError> {
        let file = self.handle()?;
        Ok(file
            .metadata()
            .map_err(|source| ScratchError::Io {
                path: self.path.clone(),
                source,
            })?
            .len())
    }

    pub fn is_empty(&self) -> Result<bool, ScratchError> {
        Ok(self.len()? == 0)
    }

    pub fn close(&mut self) -> Result<(), ScratchError> {
        let _file = self.file.take().ok_or(ScratchError::Closed)?;
        // Keep ownership until unlink completes; a sweeper must not race
        // this removal with a replacement created under the same name.
        std::fs::remove_file(&self.path).map_err(|source| ScratchError::Io {
            path: self.path.clone(),
            source,
        })
    }

    fn handle(&self) -> Result<&std::fs::File, ScratchError> {
        self.file.as_ref().ok_or(ScratchError::Closed)
    }
}

impl Drop for ScratchFile {
    fn drop(&mut self) {
        if let Some(_file) = self.file.take() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Arc;

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    fn test_dir(name: &str) -> PathBuf {
        let n = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "panobella_scratch_{}_{}_{}",
            name,
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stale_sweep_preserves_live_files_and_other_prefixes() {
        let dir = test_dir("stale-live");
        let pool = ScratchPool::new(&dir, "scr");
        let live = pool.create().unwrap();
        live.write_all_at(0, b"still needed").unwrap();
        let orphan = dir.join("scr_123_456.tmp");
        let unrelated = dir.join("scratch_123_456.tmp");
        for path in [&orphan, &unrelated] {
            std::fs::write(path, b"old").unwrap();
        }
        let old = std::time::SystemTime::now()
            - std::time::Duration::from_secs(2 * ScratchPool::STALE_SWEEP_AGE_SECS);
        for path in [live.path(), orphan.as_path(), unrelated.as_path()] {
            OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let _other_pool = ScratchPool::new(&dir, "scr");
        assert!(live.path().is_file());
        assert_eq!(live.read_all().unwrap(), b"still needed");
        assert!(!orphan.exists());
        assert!(unrelated.exists());
        drop(live);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn create_write_read_roundtrip() {
        let dir = test_dir("roundtrip");
        let pool = ScratchPool::new(&dir, "scr");
        let file = pool.create().unwrap();
        file.write_all_at(0, b"hello world").unwrap();
        file.write_all_at(11, b"!").unwrap();
        assert_eq!(file.read_all().unwrap(), b"hello world!");
        assert_eq!(file.len().unwrap(), 12);
        assert!(file.path().exists());
        drop(file);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn drop_deletes_file() {
        let dir = test_dir("drop");
        let pool = ScratchPool::new(&dir, "scr");
        let path;
        {
            let file = pool.create().unwrap();
            path = file.path().to_path_buf();
            file.write_all_at(0, b"data").unwrap();
            assert!(path.exists());
        }
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn simulated_full_triggers_after_n_and_can_be_disabled() {
        let dir = test_dir("simfull");
        let pool = ScratchPool::new(&dir, "scr");
        pool.set_simulated_full_after(2);
        let f1 = pool.create().unwrap();
        let f2 = pool.create().unwrap();
        match pool.create().unwrap_err() {
            ScratchError::SimulatedFull { .. } => {}
            other => panic!("unexpected error: {other:?}"),
        }
        pool.set_simulated_full_after(-1);
        let f3 = pool.create().unwrap();
        assert!(f3.path().exists());
        drop(f1);
        drop(f2);
        drop(f3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn name_format_matches_prefix_pid_counter() {
        let dir = test_dir("names");
        let pool = ScratchPool::new(&dir, "panobellapool");
        let f0 = pool.create().unwrap();
        let f1 = pool.create().unwrap();
        let pid = std::process::id();
        assert_eq!(
            f0.path().file_name().unwrap().to_str().unwrap(),
            format!("panobellapool_{pid}_0.tmp")
        );
        assert_eq!(
            f1.path().file_name().unwrap().to_str().unwrap(),
            format!("panobellapool_{pid}_1.tmp")
        );
        drop(f0);
        drop(f1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn concurrent_creates_get_unique_paths() {
        let dir = test_dir("concurrent");
        let pool = Arc::new(ScratchPool::new(&dir, "multi"));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let pool = Arc::clone(&pool);
            handles.push(std::thread::spawn(move || {
                let mut files = Vec::new();
                for _ in 0..8 {
                    files.push(pool.create().unwrap());
                }
                files
            }));
        }
        let mut paths = Vec::new();
        let mut files = Vec::new();
        for handle in handles {
            for file in handle.join().unwrap() {
                paths.push(file.path().to_path_buf());
                files.push(file);
            }
        }
        let unique: HashSet<&PathBuf> = paths.iter().collect();
        assert_eq!(unique.len(), 32);
        for path in &paths {
            assert!(path.exists());
        }
        drop(files);
        let remaining = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(remaining, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dropping_closed_file_does_not_delete_reused_name() {
        let dir = test_dir("reuse");
        let pool = ScratchPool::new(&dir, "scr");
        let mut closed = pool.create().unwrap();
        closed.close().unwrap();
        let other = ScratchPool::new(&dir, "scr").create().unwrap();
        assert_eq!(closed.path(), other.path());
        other.write_all_at(0, b"new owner").unwrap();
        drop(closed);
        assert!(other.path().exists());
        assert_eq!(other.read_all().unwrap(), b"new owner");
        drop(other);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn closed_file_ops_return_closed() {
        let dir = test_dir("closed");
        let pool = ScratchPool::new(&dir, "scr");
        let mut file = pool.create().unwrap();
        file.write_all_at(0, b"abc").unwrap();
        file.close().unwrap();
        assert!(file.is_closed());
        assert!(!file.path().exists());
        assert!(matches!(file.read_all(), Err(ScratchError::Closed)));
        assert!(matches!(
            file.write_all_at(0, b"x"),
            Err(ScratchError::Closed)
        ));
        assert!(matches!(file.len(), Err(ScratchError::Closed)));
        assert!(file.close().is_err());
        drop(file);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
