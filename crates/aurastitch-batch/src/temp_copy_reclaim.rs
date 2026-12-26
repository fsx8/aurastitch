//! Reference-aware reclamation for the desktop "temporary copies" directory.
//!
//! The `send-temporary-copy` flow (desktop `save_temporary_project_copy`)
//! writes `<config>/temporary-copies/<stem>-send-<random>.project.json`
//! handoff snapshots whose batch list, per-job output dir, and report all
//! land in the same directory named off the copy's stem. The 2026-11-11
//! audit (A02) removed the unsafe newest-N pruning; snapshots accumulated
//! forever because deleting a queued job's input was unsafe. This module
//! makes reclamation safe by consulting every liveness record that exists
//! — the persisted `BatchState` files AND the durable registration index —
//! instead of age alone:
//!
//! - a copy is **referenced** when any job in any readable `.batch.json` in
//!   the directory names it as `project_path` (queued, running, done,
//!   failed, retryable — every persisted state pins its input), or when a
//!   live registration-index entry's queue names it (the index extends the
//!   reference domain to queues outside the directory);
//! - a copy is **uncertain** when any `.batch.json` in the directory cannot
//!   be read (whether or not its name matches the copy's stem — THE NAMING
//!   CONVENTION IS NOT A REFERENCE BOUND), when the
//!   registration index cannot be read (fail-safe unknown states), when an
//!   index-referenced queue exists but cannot be read, or when an index
//!   entry's queue is missing (including a crash between
//!   registration and publication). Unreadable references must stay
//!   unknown — unknown is never resolved by age;
//! - a copy is **legacy/out-of-protocol** when the registration index has NO
//!   entry for it. Its reference domain cannot be proven complete: it may be
//!   the input of a queue written by an older desktop build (whose enqueue IPC
//!   accepted any queue path), or of a queue that was later moved/deleted. Such
//!   copies are NEVER reclaimable — they sit in their own `legacy_retained`
//!   bucket (conservative retention by policy, reported separately so the
//!   desktop shows why nothing was deleted). It is not assumed that all
//!   existing queues were same-directory;
//! - a copy is **reclaimable** only when it is registered (known reference
//!   domain), every one of its index entries is stale-by-proof
//!   (see below), no readable or unreadable queue can name it, no state
//!   file is unreadable, and it is older than a conservative minimum age.
//!   The age floor is an additional retention rule for the enqueue race (a
//!   fresh copy may be about to be referenced by a state file that has not
//!   been written yet); it is never synchronization or proof of liveness
//!   (the A06/A07 lesson: age is not ownership);
//! - the whole scan+delete phase runs under an exclusive OS file lock
//!   (`.reclaim.lock`, persistent, never unlinked — same inode-identity
//!   contract as every other sync file), and the desktop enqueue path takes
//!   the same lock MANDATORILY while it registers the reference and saves a
//!   queue referencing a temporary copy (no protected
//!   enqueue proceeds without ownership; contention past the retry budget
//!   is a retryable error, never a fall-through);
//! - per-job output directories, `.batch.json` state files, and the
//!   registration index itself are retained by policy (job history +
//!   owner-visible rendered results + the ownership record). The index file
//!   matches neither the copy shape (`*-send-*.project.json`) nor the queue
//!   shape (`*.batch.json`) and is never enumerated, classified, or
//!   deleted by this module;
//! - deletions route through the typed provenance layer
//!   (`AppScratch` implements `AutoDeletableMarker`), so user-picked or
//!   project-owned paths stay compile-time undeletable.
//!
//! # Durable reference registration
//!
//! `<copies dir>/references-v1.json` records one entry per
//! `{copy, queue}` pair at enqueue time: the temporary copy, the queue file
//! it was published into, and the registration timestamp. Registration
//! happens INSIDE the enqueue critical section (the reclamation lock is
//! held) and BEFORE the queue file is published, so a crash between the two
//! leaves an entry whose queue never appears — over-protection, the safe
//! direction. Missing queues remain uncertain indefinitely: a moved queue,
//! unavailable volume, and an unpublished crash leftover cannot be distinguished
//! safely by elapsed time. A readable queue which no longer names the copy is
//! affirmative release evidence. Historical grace parameters remain accepted for
//! API compatibility but never authorize deletion of an unavailable queue's input.
//!
//! Path identity is canonicalize-aware everywhere (queue job paths,
//! index entries): a relative job path resolves against its QUEUE file's
//! directory, then both sides resolve through `std::fs::canonicalize`
//! before equality, falling back to the raw path when canonicalization
//! fails (missing file, permission) — the same contract as
//! `path_is_inside` below. On macOS-style `/var` → `/private/var` symlink
//! roots the canonical form is the comparison basis; raw-string equality
//! covers the deleted-file case where canonicalization can no longer
//! resolve.
//!
//! # Guard-bound plans and file identity
//!
//! A [`ReclamationPlan`] is no longer plain public data: it is produced by
//! a [`ReclaimSession`], carries that session's private token (no public
//! constructor — a plan cannot be forged outside this module), and embeds
//! the retention policy it was built with (`min_age`; grace is legacy metadata)
//! plus the observed file identity of every candidate (size + mtime;
//! unix: device + inode). Only the owning session's
//! [`ReclaimSession::execute`] can act on it, and execution re-evaluates
//! every entry under the held lock:
//!
//! 1. **identity** — the current file at the path must match the planned
//!    identity (size+mtime equal; unix dev+ino equal). A replacement at
//!    the same path — even one back-dated with `set_modified` to pass the
//!    age floor — is skipped and reported, never deleted;
//! 2. **fresh reference + uncertainty re-evaluation** — the queue scan and
//!    the registration index are re-read under the lock; an entry that no
//!    longer classifies as reclaimable (a reference was added, a queue
//!    became unreadable, the index became unreadable, the entry's queue
//!    reappeared) is skipped and reported;
//! 3. **retention re-application** — the plan's ORIGINAL `min_age` is
//!    reapplied against the CURRENT mtime, so a file touched fresh between
//!    plan and execute is preserved. (For mtime-touches the identity check
//!    already skips the entry — the two guards overlap deliberately:
//!    defense in depth against filesystems with coarse mtimes, where a
//!    same-size overwrite could keep the old timestamp.)
//!
//! ## Concurrent-replacement invariant and its honest boundary
//!
//! Cooperating writers (the desktop enqueue critical section, a
//! reclamation session) hold the SAME exclusive `.reclaim.lock` across
//! their whole read/write of queue + copy state, so within the protocol no
//! replacement or deletion can interleave between the final verification
//! and the `remove(2)`. An UNCOOPERATIVE external process does not hold
//! that lock and can still replace a file between the execute-time
//! identity check and the removal — stat-then-delete is not atomic, and
//! this module does not claim otherwise. Identity matching bounds that
//! residual race: the deleted file is the aged, unreferenced, registered
//! file observed at plan time (or the removal targets a path whose current
//! file no longer matches, in which case nothing is deleted). The
//! documented granularity limit: an in-place overwrite that keeps size AND
//! mtime (and, on unix, the inode) is theoretically undetectable — a
//! path-swap replacement always changes the inode on unix and is always
//! caught there.
//!
//! # Deletion-safety evidence table
//!
//! | Deletion claim | Evidence that proves it safe |
//! |---|---|
//! | copy unreferenced | every readable same-dir `.batch.json` enumerated (canonicalized equality, relative job paths resolved against the queue's dir); none names the copy |
//! | copy not referenced from outside the directory | the readable `references-v1.json` index has been consulted: every entry for the copy is stale-by-proof (its readable queue does not name it) |
//! | copy is in the known reference domain at all | the index HAS an entry for the copy; an unregistered copy is legacy and retained by policy, never a deletion candidate |
//! | copy not referenced by an unreadable state | zero unreadable same-dir `.batch.json` files AND a readable index (a corrupt index makes every copy uncertain) |
//! | copy not about to be referenced (enqueue race) | age >= floor AND the enqueue path holds the same exclusive lock through registration AND publication, so no queue can appear mid-scan |
//! | the file deleted is the planned file | per-entry identity (size+mtime, unix dev+ino) captured at plan time, re-verified at execute time under the lock; mismatch => skip + report |
//! | the policy applied is the policy promised | the plan embeds its original `min_age`; execute reapplies it against current state |
//! | stale/foreign/forged plans | plans are bound to their owning session by a private token; a foreign plan is rejected outright, a stale entry is skipped after fresh re-evaluation |
//!
//! Unknown ownership stays unknown: uncertainty is preserved, never
//! converted into an age-based deletion decision.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use aurastitch_paths::app_scratch_path;

/// The copy-file naming convention (`save_temporary_project_copy`):
/// `<sanitized stem>-send-<tempfile random>.project.json`.
pub fn is_temporary_copy_file_name(name: &str) -> bool {
    name.ends_with(".project.json") && name.contains("-send-")
}

/// The persistent registration index file. Never
/// deleted by this module: it matches neither the copy shape nor the queue
/// shape and is therefore never enumerated as either.
pub const REFERENCES_INDEX_FILE_NAME: &str = "references-v1.json";

/// Legacy API default, retained for compatibility. Missing queues never expire.
pub const DEFAULT_REFERENCE_GRACE: Duration = Duration::from_secs(24 * 60 * 60);

/// The persistent registration index for a copies directory.
pub fn references_index_path(dir: &Path) -> PathBuf {
    dir.join(REFERENCES_INDEX_FILE_NAME)
}

/// Enqueue-side reference-domain policy: a temporary-copy
/// file must be enqueued into a batch list in the SAME directory — queues
/// elsewhere would be invisible to the reclamation scan and could reference
/// a copy that is later reclaimed. Returns an actionable error for the
/// unsupported reference form. Non-copy projects are unrestricted (only
/// app-created copies are reclaimable).
pub fn ensure_queue_location_supported(
    project_path: &Path,
    list_path: &Path,
) -> anyhow::Result<()> {
    let is_copy = project_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(is_temporary_copy_file_name)
        .unwrap_or(false);
    if !is_copy {
        return Ok(());
    }
    let project_dir = project_path.parent();
    let list_dir = list_path.parent();
    if project_dir.is_some() && project_dir == list_dir {
        return Ok(());
    }
    anyhow::bail!(
        "E_CROSS_DIRECTORY_QUEUE_REFERENCE: a temporary copy ({}) may only be \
         enqueued into a batch list inside the same directory ({}) — the \
         temporary-copies reclamation scans that directory for references; \
         re-send the copy from the Batch Stitcher or move both files together",
        project_path.display(),
        project_dir
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
    )
}

/// True when `candidate` resolves inside `root` (canonicalize-aware, same
/// contract as `delete_after::path_is_inside`).
fn path_is_inside(root: &Path, candidate: &Path) -> bool {
    let resolve = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    resolve(candidate).starts_with(resolve(root))
}

/// Canonicalize-aware identity key for path equality (references, index
/// entries, queue job paths). Falls back to the raw path when
/// canonicalization fails (missing file, permission) — callers comparing a
/// deleted file's key must rely on raw-string/display equality instead
/// (see `prune_reference_index`).
fn path_identity_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Resolve a recorded reference path for identity comparison: a RELATIVE
/// path resolves against `base` (the queue file's directory for queue job
/// paths, the copies directory for index entries), an absolute path is used
/// as-is; canonicalization happens in [`path_identity_key`].
fn resolve_reference_identity(raw: &Path, base: &Path) -> PathBuf {
    if raw.is_relative() {
        base.join(raw)
    } else {
        raw.to_path_buf()
    }
}

// ---------------------------------------------------------------------------
// Durable registration index
// ---------------------------------------------------------------------------

/// One durable `{copy, queue, registered_at_unix}` record.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CopyReferenceEntryV1 {
    /// The temporary copy this record owns (absolute at registration time).
    pub copy: PathBuf,
    /// The queue file the copy was published into (absolute at registration
    /// time).
    pub queue: PathBuf,
    /// Unix-seconds registration timestamp (historical registration metadata). Deliberately not an RFC 3339 string: the workspace `time`
    /// dependency does not enable parsing, and a machine ownership record
    /// needs only a deterministic comparable form.
    pub registered_at_unix: i64,
}

/// The `references-v1.json` schema.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CopyReferenceIndexV1 {
    pub version: u32, // = 1
    pub entries: Vec<CopyReferenceEntryV1>,
}

fn unix_seconds(now: SystemTime) -> i64 {
    now.duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferenceIndexState {
    /// No index file exists (no copy was ever registered here).
    Missing,
    Readable,
    Unreadable,
}

impl ReferenceIndexState {
    fn label(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Readable => "readable",
            Self::Unreadable => "unreadable",
        }
    }
}

#[derive(Debug, Clone)]
struct ReferenceIndexView {
    state: ReferenceIndexState,
    entries: Vec<CopyReferenceEntryV1>,
}

fn load_reference_index(dir: &Path) -> ReferenceIndexView {
    let path = references_index_path(dir);
    if !path.is_file() {
        return ReferenceIndexView {
            state: ReferenceIndexState::Missing,
            entries: Vec::new(),
        };
    }
    match std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<CopyReferenceIndexV1>(&bytes).ok())
    {
        Some(index) if index.version == 1 => ReferenceIndexView {
            state: ReferenceIndexState::Readable,
            entries: index.entries,
        },
        // A future version, or a corrupt/partial file: the registration
        // states are unknown — the planner treats every copy as uncertain
        // (fail-safe unknown states), and registration refuses to append.
        _ => ReferenceIndexView {
            state: ReferenceIndexState::Unreadable,
            entries: Vec::new(),
        },
    }
}

fn write_reference_index(dir: &Path, index: &CopyReferenceIndexV1) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    crate::write_json_atomic(&references_index_path(dir), index)
}

/// Register one `{copy, queue}` ownership pair in the copies directory's
/// persistent index. The caller MUST hold the reclamation lock for `dir`
/// (the desktop enqueue critical section does). Idempotent per pair: a
/// re-registration keeps the FIRST timestamp (the ownership start).
///
/// A corrupt/unreadable existing index FAILS the registration: the enqueue
/// must not publish a copy reference into an index whose state is unknown
/// (fail-safe; the actionable repair is deleting/repairing
/// `references-v1.json`).
pub fn register_copy_reference(
    copies_dir: &Path,
    copy: &Path,
    queue: &Path,
    now: SystemTime,
) -> anyhow::Result<()> {
    let mut view = load_reference_index(copies_dir);
    match view.state {
        ReferenceIndexState::Missing => {}
        ReferenceIndexState::Readable => {}
        ReferenceIndexState::Unreadable => {
            anyhow::bail!(
                "E_COPY_REFERENCE_INDEX_UNREADABLE: the copy reference index {} \
                 cannot be read; repair or remove it before enqueueing temporary \
                 copies (the durable ownership record must stay trustworthy)",
                references_index_path(copies_dir).display()
            );
        }
    }
    let copy_key = path_identity_key(copy);
    let queue_key = path_identity_key(queue);
    let already = view.entries.iter().any(|e| {
        path_identity_key(&resolve_reference_identity(&e.copy, copies_dir)) == copy_key
            && path_identity_key(&resolve_reference_identity(&e.queue, copies_dir)) == queue_key
    });
    if already {
        return Ok(());
    }
    view.entries.push(CopyReferenceEntryV1 {
        copy: copy.to_path_buf(),
        queue: queue.to_path_buf(),
        registered_at_unix: unix_seconds(now),
    });
    write_reference_index(
        copies_dir,
        &CopyReferenceIndexV1 {
            version: 1,
            entries: view.entries,
        },
    )
}

/// Enqueue-side registration: when `project_path` is a
/// temporary copy, record the `{copy, queue}` pair in the copies directory
/// (`project_path.parent()`) BEFORE the caller publishes the queue file.
/// Non-copy sources are a no-op. The caller MUST hold the reclamation lock
/// (the desktop enqueue critical section does), so registration and
/// publication are atomic with respect to any reclamation, and a crash
/// between them leaves only over-protection.
pub fn register_temporary_copy_reference(
    project_path: &Path,
    list_path: &Path,
    now: SystemTime,
) -> anyhow::Result<()> {
    let is_copy = project_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(is_temporary_copy_file_name)
        .unwrap_or(false);
    if !is_copy {
        return Ok(());
    }
    let Some(copies_dir) = project_path.parent() else {
        anyhow::bail!(
            "E_COPY_REFERENCE_REGISTRATION: temporary copy {} has no parent directory",
            project_path.display()
        );
    };
    register_copy_reference(copies_dir, project_path, list_path, now)
}

// ---------------------------------------------------------------------------
// File identity
// ---------------------------------------------------------------------------

/// The observed identity of a file at plan time. Execute-time equality
/// (size + mtime, plus device + inode on unix) detects a replacement at the
/// same path — the planned file is the file that gets deleted, or nothing
/// is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIdentity {
    size: u64,
    mtime: SystemTime,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl FileIdentity {
    fn capture(path: &Path) -> anyhow::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path)?;
        Ok(Self {
            size: meta.len(),
            mtime: meta.modified()?,
            #[cfg(unix)]
            dev: meta.dev(),
            #[cfg(unix)]
            ino: meta.ino(),
        })
    }

    /// True when the CURRENT file at `path` is still the file this identity
    /// was captured from. (Execute uses `capture` + equality directly so a
    /// vanished file stays distinguishable from a mismatched one.)
    #[allow(dead_code)]
    fn matches_current(&self, path: &Path) -> bool {
        Self::capture(path)
            .map(|current| current == *self)
            .unwrap_or(false)
    }
}

// ---------------------------------------------------------------------------
// Reference scan + classification
// ---------------------------------------------------------------------------

/// What the same-directory queue scan saw.
#[derive(Debug, Default, Clone)]
struct QueueScan {
    scanned_state_files: usize,
    unreadable_state_files: Vec<PathBuf>,
    /// Identity keys (inside the copies dir) pinned by readable queues.
    referenced_identities: HashSet<PathBuf>,
    any_unreadable: bool,
}

fn scan_queues(dir: &Path) -> anyhow::Result<QueueScan> {
    let mut scan = QueueScan::default();
    if !dir.is_dir() {
        return Ok(scan);
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".batch.json") {
            continue;
        }
        match load_references_only(&path) {
            Ok(job_paths) => {
                scan.scanned_state_files += 1;
                let queue_dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
                for r in job_paths {
                    let resolved = resolve_reference_identity(&r, &queue_dir);
                    if path_is_inside(dir, &resolved) {
                        scan.referenced_identities
                            .insert(path_identity_key(&resolved));
                    }
                }
            }
            Err(_) => {
                scan.unreadable_state_files.push(path.clone());
                scan.any_unreadable = true;
            }
        }
    }
    Ok(scan)
}

/// True when the queue at `queue_path` is readable and one of its jobs
/// names the copy whose identity key is `copy_key`. A queue that exists but
/// cannot be read is an ERROR (its references are unknown), not "false".
fn queue_names_copy(queue_path: &Path, copy_key: &Path) -> anyhow::Result<bool> {
    let job_paths = load_references_only(queue_path)?;
    let queue_dir = queue_path.parent().unwrap_or(Path::new(".")).to_path_buf();
    Ok(job_paths
        .iter()
        .any(|r| path_identity_key(&resolve_reference_identity(r, &queue_dir)) == copy_key))
}

/// The fate of ONE index entry, evaluated against the file system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryFate {
    /// The entry's queue is readable and names the copy: live reference.
    Live,
    /// The entry's queue is readable and does NOT name the copy: stale,
    /// prune candidate (proved not-referencing). Classification IGNORES
    /// stale entries; the entry itself is kept until its copy is gone (it
    /// is the copy's known-domain registration evidence).
    Stale,
    /// The entry's queue exists but cannot be read: references unknown.
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyClass {
    /// A readable same-dir queue or a live index entry names the copy.
    Referenced,
    /// Some reference state is unknown (unreadable queue/index, missing
    /// queue, unreadable metadata). Never deleted.
    Uncertain,
    /// No registration entry exists: out-of-protocol copy whose reference
    /// domain cannot be proven complete. Retained by policy, never
    /// reclaimable (reported as its own bucket).
    LegacyRetained,
    /// Registered, unreferenced (proved), aged, identity check pending.
    Reclaimable,
    /// Registered and unreferenced but younger than the age floor.
    Young,
}

fn list_copies(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut copies: Vec<PathBuf> = Vec::new();
    if !dir.is_dir() {
        return Ok(copies);
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_temporary_copy_file_name(name) {
            continue;
        }
        copies.push(path);
    }
    copies.sort();
    Ok(copies)
}

/// Classify one copy under the full policy. Returns the class plus the
/// fates of the copy's index entries (informational; the executor prunes
/// only entries whose copy is gone).
fn classify_copy(
    dir: &Path,
    copy: &Path,
    queues: &QueueScan,
    index: &ReferenceIndexView,
    now: SystemTime,
    min_age: Duration,
    _grace: Duration,
) -> (CopyClass, Vec<EntryFate>) {
    let copy_key = path_identity_key(copy);

    // 1. A readable same-directory queue names the copy.
    if queues.referenced_identities.contains(&copy_key) {
        return (CopyClass::Referenced, Vec::new());
    }
    // 2. Any unreadable same-directory queue: references unknown — unknown
    //    is never resolved by age, whatever the copy's name or registration
    //    state.
    if queues.any_unreadable {
        return (CopyClass::Uncertain, Vec::new());
    }
    // 3. Registration index. Unreadable/corrupt index: every copy's
    //    registration state is unknown -> uncertain (fail-safe).
    if index.state == ReferenceIndexState::Unreadable {
        return (CopyClass::Uncertain, Vec::new());
    }
    let entries: Vec<&CopyReferenceEntryV1> = index
        .entries
        .iter()
        .filter(|e| path_identity_key(&resolve_reference_identity(&e.copy, dir)) == copy_key)
        .collect();
    // 4. No entry: legacy/out-of-protocol — permanently retained by
    //    policy. Reference outranks legacy (1 above), so a legacy copy
    //    named by a readable queue still reports as referenced.
    if entries.is_empty() {
        return (CopyClass::LegacyRetained, Vec::new());
    }
    // 5. Evaluate each entry's queue state.
    let mut live_reference = false;
    let mut any_uncertain = false;
    let mut fates = Vec::with_capacity(entries.len());
    for entry in entries {
        let queue_path = resolve_reference_identity(&entry.queue, dir);
        // Absence is not proof of release: an external queue can be on an
        // unavailable volume, and exists() also hides permission/stat errors.
        // Only a readable queue which no longer names the copy proves release.
        let fate = match queue_names_copy(&queue_path, &copy_key) {
            Ok(true) => EntryFate::Live,
            Ok(false) => EntryFate::Stale,
            Err(_) => EntryFate::Unreadable,
        };
        match fate {
            EntryFate::Live => live_reference = true,
            EntryFate::Unreadable => any_uncertain = true,
            EntryFate::Stale => {}
        }
        fates.push(fate);
    }
    if live_reference {
        return (CopyClass::Referenced, fates);
    }
    if any_uncertain {
        return (CopyClass::Uncertain, fates);
    }
    // 6. Age gate against the CURRENT mtime under the given policy.
    let age_ok = match std::fs::metadata(copy).and_then(|m| m.modified()) {
        Ok(mtime) => now.duration_since(mtime).unwrap_or_default() >= min_age,
        Err(_) => return (CopyClass::Uncertain, fates), // unreadable metadata: unknown state
    };
    if age_ok {
        (CopyClass::Reclaimable, fates)
    } else {
        (CopyClass::Young, fates)
    }
}

// ---------------------------------------------------------------------------
// Summary, plan, report, session
// ---------------------------------------------------------------------------

/// Read-only scan outcome for diagnostics/IPC. Serialization is additive:
/// the guard-bound plan is NOT serializable — only this summary is.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ReclamationSummary {
    /// Copies planned safe to delete (registered, unreferenced, aged).
    pub reclaimable_copies: Vec<String>,
    /// Copies named by at least one readable persisted batch state or a
    /// live index entry.
    pub referenced_copies: Vec<String>,
    /// Copies with unknown reference state (unreadable queue/index,
    /// missing queue, unreadable metadata).
    pub uncertain_copies: Vec<String>,
    /// Copies with NO registration entry: legacy/out-of-protocol,
    /// retained by policy (never reclaimable).
    pub legacy_retained_copies: Vec<String>,
    /// Registered, unreferenced copies younger than the age floor.
    pub young_copies: Vec<String>,
    /// Readable state files scanned (job counts).
    pub scanned_state_files: usize,
    /// Same-directory state files that could not be read.
    pub unreadable_state_files: Vec<String>,
    /// Registration index state: "missing" | "readable" | "unreadable".
    pub index_state: &'static str,
    /// Number of entries in a readable registration index.
    pub index_entries: usize,
    /// Historical grace value (seconds); never permits missing-queue deletion.
    pub reference_grace_secs: u64,
}

/// Per-candidate observed identity for one planned deletion.
#[derive(Debug, Clone)]
struct PlannedEntry {
    path: PathBuf,
    identity: FileIdentity,
}

/// A guard-bound reclamation plan. Produced ONLY by
/// [`ReclaimSession::plan`] (no public constructor, private token field):
/// it is bound to the session and directory that built it and carries the
/// retention policy (`min_age`; grace is legacy metadata) plus the observed file
/// identity of every candidate. A plan is display/diagnostic data through
/// [`ReclamationPlan::summary`]; deletion is only possible through the
/// OWNING session's [`ReclaimSession::execute`]. It is deliberately not
/// `Clone`/`Serialize`/`Deserialize` — a summary can be copied, a plan
/// cannot be forged.
pub struct ReclamationPlan {
    token: SessionToken,
    dir: PathBuf,
    min_age: Duration,
    grace: Duration,
    entries: Vec<PlannedEntry>,
    summary: ReclamationSummary,
}

impl ReclamationPlan {
    /// The scan summary (counts + display paths) for diagnostics/IPC.
    pub fn summary(&self) -> &ReclamationSummary {
        &self.summary
    }

    /// The directory this plan is bound to.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl std::fmt::Debug for ReclamationPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReclamationPlan")
            .field("dir", &self.dir)
            .field("candidates", &self.summary.reclaimable_copies)
            .finish_non_exhaustive()
    }
}

/// Deletion outcome counts for one reclamation execution.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ReclamationReport {
    pub removed_copies: usize,
    pub failed_removals: Vec<(String, String)>,
    /// Plan entries that no longer classified as reclaimable when
    /// re-evaluated under the lock (a reference was added, a queue or the
    /// index became unreadable, the file vanished, the age floor no longer
    /// passes under the plan's ORIGINAL policy). Stale plans are rejected,
    /// never executed.
    pub stale_skipped: Vec<String>,
    /// Plan entries whose CURRENT file at the path no longer matches the
    /// planned identity (size+mtime; unix dev+ino) — a replacement was
    /// observed; it is preserved and reported, never deleted.
    pub identity_skipped: Vec<String>,
    /// The fresh scan summary observed at execution time.
    pub summary: ReclamationSummary,
}

/// Per-session guard token binding plans to their owning session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SessionToken(u64);

static NEXT_SESSION_TOKEN: AtomicU64 = AtomicU64::new(1);

fn next_session_token() -> SessionToken {
    SessionToken(NEXT_SESSION_TOKEN.fetch_add(1, Ordering::Relaxed))
}

/// Owned reclamation lock (persistent file, never unlinked — inode identity
/// is the ownership contract). Dropping the guard releases the lock; the
/// file handle must live for the guard's whole lifetime for that.
#[derive(Debug)]
pub struct ReclaimLockGuard(#[allow(dead_code)] std::fs::File);

/// The persistent reclamation lock file for a directory (never unlinked —
/// inode identity is the ownership contract).
pub fn reclaim_lock_path(dir: &Path) -> PathBuf {
    dir.join(".reclaim.lock")
}

/// Acquire the exclusive reclamation lock for `dir` without waiting.
///
/// `Ok(guard)` means the caller owns the scan+delete phase; `Err` means
/// another reclamation (or an enqueue holding the critical section) is
/// active — the caller must skip and retry later. The file is created if
/// absent and NEVER unlinked (A06: a lock file's existence is not
/// ownership; deleting it would break concurrent holders).
pub fn try_acquire_reclaim_lock(dir: &Path) -> anyhow::Result<ReclaimLockGuard> {
    let lock_path = reclaim_lock_path(dir);
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    match file.try_lock() {
        Ok(()) => Ok(ReclaimLockGuard(file)),
        Err(std::fs::TryLockError::WouldBlock) => {
            anyhow::bail!(
                "E_RECLAIM_LOCKED: reclamation lock {} is held",
                lock_path.display()
            )
        }
        Err(std::fs::TryLockError::Error(e)) => {
            anyhow::bail!("lock {}: {e}", lock_path.display())
        }
    }
}

/// A guard-bound reclamation session: the plan/execute protocol is
/// enforceable by the API — deletion
/// is only possible through a session that owns the reclamation lock, plans
/// are bound to their owning session by a private token, and execution
/// re-evaluates every entry (fresh reference scan + original retention
/// policy + per-entry file identity) under that lock before deleting
/// anything. A bare scan summary is display data, never an authorization.
pub struct ReclaimSession {
    _guard: ReclaimLockGuard,
    token: SessionToken,
    dir: PathBuf,
}

impl ReclaimSession {
    /// Acquire the exclusive reclamation lock for `dir`.
    pub fn acquire(dir: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            _guard: try_acquire_reclaim_lock(dir)?,
            token: next_session_token(),
            dir: dir.to_path_buf(),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Scan and classify without deleting (the lock is held for the whole
    /// session, so the scan is under ownership by construction). Uses the
    /// default reference grace window.
    pub fn plan(&self, now: SystemTime, min_age: Duration) -> anyhow::Result<ReclamationPlan> {
        self.plan_inner(now, min_age, DEFAULT_REFERENCE_GRACE)
    }

    fn plan_inner(
        &self,
        now: SystemTime,
        min_age: Duration,
        grace: Duration,
    ) -> anyhow::Result<ReclamationPlan> {
        let queues = scan_queues(&self.dir)?;
        let index = load_reference_index(&self.dir);
        let mut summary = ReclamationSummary {
            scanned_state_files: queues.scanned_state_files,
            unreadable_state_files: queues
                .unreadable_state_files
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
            index_state: index.state.label(),
            index_entries: index.entries.len(),
            reference_grace_secs: grace.as_secs(),
            ..Default::default()
        };
        let entries = classify_all_copies(
            &self.dir,
            &queues,
            &index,
            now,
            min_age,
            grace,
            &mut summary,
        )?;
        Ok(ReclamationPlan {
            token: self.token,
            dir: self.dir.clone(),
            min_age,
            grace,
            entries,
            summary,
        })
    }

    /// Execute a plan's deletions, re-evaluating every entry under the held
    /// lock first. Requires the plan to be bound to THIS session (a plan
    /// from another session or directory is rejected outright —
    /// `E_PLAN_FOREIGN_SESSION`). Per entry:
    ///
    /// 1. the current file must still match the planned identity
    ///    (size+mtime; unix dev+ino) — a replacement is skipped and
    ///    reported in `identity_skipped`, never deleted;
    /// 2. a FRESH reference/uncertainty scan (queues + registration index)
    ///    must still classify the copy as reclaimable;
    /// 3. the plan's ORIGINAL `min_age` is reapplied against the CURRENT
    ///    mtime — a file touched fresh between plan and execute is
    ///    preserved (the identity check already skips mtime-touches; the
    ///    age check is defense in depth for coarse-mtime filesystems).
    ///
    /// Failed deletions are reported accurately in `failed_removals`;
    /// index entries whose copy was deleted by this run (or is gone) are
    /// pruned from the persistent index — entries whose copy still exists
    /// are kept, because they are what keeps the copy in the KNOWN
    /// reference domain while it ages (pruning them early would silently
    /// reclassify a live copy as legacy).
    pub fn execute(&self, plan: &ReclamationPlan) -> anyhow::Result<ReclamationReport> {
        if plan.token != self.token || plan.dir != self.dir {
            anyhow::bail!(
                "E_PLAN_FOREIGN_SESSION: this reclamation plan belongs to another \
                 session/directory ({}); plans are bound to their owning session \
                 and cannot be executed elsewhere",
                plan.dir.display()
            );
        }
        let now = SystemTime::now();
        let queues = scan_queues(&self.dir)?;
        let index = load_reference_index(&self.dir);
        let mut summary = ReclamationSummary {
            scanned_state_files: queues.scanned_state_files,
            unreadable_state_files: queues
                .unreadable_state_files
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
            index_state: index.state.label(),
            index_entries: index.entries.len(),
            reference_grace_secs: plan.grace.as_secs(),
            ..Default::default()
        };
        // The report's summary is the FRESH classification observed at
        // execution time (same bucket semantics as the plan scan, under the
        // plan's ORIGINAL policy) — not just the scan counts: the desktop
        // cleanup IPC reports these buckets, and a summary that lost the
        // classification would always show zero referenced/legacy copies.
        let _fresh_entries = classify_all_copies(
            &self.dir,
            &queues,
            &index,
            now,
            plan.min_age,
            plan.grace,
            &mut summary,
        )?;
        let mut report = ReclamationReport {
            summary,
            ..Default::default()
        };
        let mut removed_keys: HashSet<PathBuf> = HashSet::new();
        let mut removed_display: HashSet<String> = HashSet::new();
        for entry in &plan.entries {
            let display = entry.path.display().to_string();
            // (1) Identity: the current file must be the planned file.
            match FileIdentity::capture(&entry.path) {
                Ok(current) if current == entry.identity => {}
                Ok(_) => {
                    report.identity_skipped.push(display);
                    continue;
                }
                Err(_) => {
                    // Vanished or unreadable between plan and execute:
                    // nothing matching the plan is at the path.
                    report.stale_skipped.push(format!("{display} (vanished)"));
                    continue;
                }
            }
            // (2) Fresh classification under the plan's ORIGINAL policy.
            let (class, _) = classify_copy(
                &self.dir,
                &entry.path,
                &queues,
                &index,
                now,
                plan.min_age,
                plan.grace,
            );
            if class != CopyClass::Reclaimable {
                report.stale_skipped.push(display);
                continue;
            }
            // (3) Defense in depth: reapply the original age floor against
            // the current mtime (identity equality above implies an
            // unchanged mtime, so this can only fire on filesystems with
            // coarse timestamps).
            let current_mtime = std::fs::metadata(&entry.path)
                .and_then(|m| m.modified())
                .map_err(|e| anyhow::anyhow!("stat {}: {e}", entry.path.display()))?;
            if now.duration_since(current_mtime).unwrap_or_default() < plan.min_age {
                report.stale_skipped.push(display);
                continue;
            }
            removed_keys.insert(path_identity_key(&entry.path));
            removed_display.insert(display.clone());
            if remove_typed(&entry.path, "copy", &mut report) {
                report.removed_copies += 1;
            }
        }
        // Prune index entries whose copy is gone (deletion is the strongest
        // release evidence; entries whose copy lives stay as known-domain
        // registration evidence). Best-effort: a prune failure is reported,
        // never silently swallowed.
        if let Err(e) = prune_reference_index(
            &self.dir,
            &index,
            &removed_keys,
            &removed_display,
            now,
            plan.grace,
        ) {
            report
                .failed_removals
                .push(("index-prune".to_string(), format!("{e:#}")));
        }
        Ok(report)
    }

    /// The complete guarded protocol in one call: plan under ownership,
    /// execute under the same ownership.
    pub fn plan_and_execute(
        self,
        now: SystemTime,
        min_age: Duration,
    ) -> anyhow::Result<ReclamationReport> {
        let plan = self.plan(now, min_age)?;
        self.execute(&plan)
    }
}

/// Classify every copy in `dir` under the given policy, filling `summary`'s
/// per-copy buckets (the shared classification loop behind both the plan
/// scan and the execute-time fresh report). Reclaimable candidates get
/// their plan-time identity captured here: a capture failure (the file
/// vanished between enumeration and stat) demotes the copy to uncertain —
/// never planned from stale observations. Returns the planned entries for
/// the plan builder (the execute-time report ignores them — its guards
/// re-check the plan's own entries).
fn classify_all_copies(
    dir: &Path,
    queues: &QueueScan,
    index: &ReferenceIndexView,
    now: SystemTime,
    min_age: Duration,
    grace: Duration,
    summary: &mut ReclamationSummary,
) -> anyhow::Result<Vec<PlannedEntry>> {
    let mut entries = Vec::new();
    for copy in list_copies(dir)? {
        let (class, _) = classify_copy(dir, &copy, queues, index, now, min_age, grace);
        let display = copy.display().to_string();
        match class {
            CopyClass::Referenced => summary.referenced_copies.push(display),
            CopyClass::Uncertain => summary.uncertain_copies.push(display),
            CopyClass::LegacyRetained => summary.legacy_retained_copies.push(display),
            CopyClass::Young => summary.young_copies.push(display),
            CopyClass::Reclaimable => match FileIdentity::capture(&copy) {
                Ok(identity) => {
                    summary.reclaimable_copies.push(display);
                    entries.push(PlannedEntry {
                        path: copy,
                        identity,
                    });
                }
                Err(_) => summary.uncertain_copies.push(display),
            },
        }
    }
    Ok(entries)
}

/// Drop index entries whose copy is gone — deleted by this execute, or no
/// longer on disk — because a registration entry protects nothing once its
/// copy no longer exists. Entries whose copy STILL exists are deliberately
/// KEPT even when their fate evaluated stale/released: the entry is what
/// keeps the copy in the KNOWN reference domain while it ages toward the
/// age floor, and pruning it early would silently reclassify a live copy as
/// legacy (permanently retained). Stale/released entries are *ignored* by
/// classification (treated as unreferenced), never pruned while the copy
/// lives — and if the queue reappears or is rewritten back, the retained
/// entry correctly turns the copy referenced again. Only runs on a readable
/// index; the write is atomic.
fn prune_reference_index(
    dir: &Path,
    index: &ReferenceIndexView,
    removed_keys: &HashSet<PathBuf>,
    removed_display: &HashSet<String>,
    _now: SystemTime,
    _grace: Duration,
) -> anyhow::Result<()> {
    if index.state != ReferenceIndexState::Readable {
        return Ok(()); // nothing trustworthy to prune (or nothing at all)
    }
    let mut kept: Vec<CopyReferenceEntryV1> = Vec::with_capacity(index.entries.len());
    for entry in &index.entries {
        let copy_resolved = resolve_reference_identity(&entry.copy, dir);
        let copy_display = entry.copy.display().to_string();
        let copy_gone = removed_display.contains(&copy_display)
            || removed_keys.contains(&path_identity_key(&copy_resolved))
            || !copy_resolved.is_file();
        if !copy_gone {
            kept.push(entry.clone());
        }
    }
    if kept.len() == index.entries.len() {
        return Ok(());
    }
    write_reference_index(
        dir,
        &CopyReferenceIndexV1 {
            version: 1,
            entries: kept,
        },
    )
}

fn remove_typed(path: &Path, kind: &str, report: &mut ReclamationReport) -> bool {
    match aurastitch_paths::safe_remove_file(&app_scratch_path(path.to_path_buf())) {
        Ok(()) => true,
        Err(e) => {
            report
                .failed_removals
                .push((format!("{kind}: {}", path.display()), format!("{e:#}")));
            false
        }
    }
}

/// Read the job project paths a state file pins, without full validation.
fn load_references_only(state_path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let state = aurastitch_batch_state(state_path)?;
    Ok(state
        .jobs
        .iter()
        .map(|j| j.job.project_path.clone())
        .collect())
}

fn aurastitch_batch_state(state_path: &Path) -> anyhow::Result<crate::BatchState> {
    let bytes = std::fs::read(state_path)?;
    serde_json::from_slice::<crate::BatchState>(&bytes).map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BatchJob, BatchState};

    const MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);
    /// Comfortably beyond the default grace window.
    const BEYOND_GRACE: Duration = Duration::from_secs(25 * 60 * 60);

    fn copy_path(dir: &Path, stem: &str, rand: &str) -> PathBuf {
        dir.join(format!("{stem}-send-{rand}.project.json"))
    }

    fn age_file(path: &Path, age: Duration) {
        let old = SystemTime::now() - age;
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(old).unwrap();
    }

    /// Register a copy with a controlled registration timestamp (tests only;
    /// production goes through `register_temporary_copy_reference` at
    /// enqueue time with `SystemTime::now()`).
    fn register_at(dir: &Path, copy: &Path, queue: &Path, at: SystemTime) {
        register_copy_reference(dir, copy, queue, at).unwrap();
    }

    /// Register a copy whose readable empty queue proves release.
    fn register_released(dir: &Path, copy: &Path) {
        let ghost_queue = dir.join(format!(
            "ghost-{}.batch.json",
            copy.file_stem().unwrap().to_string_lossy()
        ));
        register_at(dir, copy, &ghost_queue, SystemTime::now() - BEYOND_GRACE);
        // A readable empty queue is affirmative evidence of release.
        std::fs::write(
            &ghost_queue,
            serde_json::to_vec(&BatchState::new(Vec::new())).unwrap(),
        )
        .unwrap();
    }

    fn write_state(dir: &Path, stem: &str, copy: &Path) {
        write_state_at(dir, stem, copy);
    }

    fn write_state_at(dir: &Path, stem: &str, project_path: &Path) {
        write_state_with_status(dir, stem, project_path, crate::JobStatus::Pending);
    }

    fn write_state_with_status(
        dir: &Path,
        stem: &str,
        project_path: &Path,
        status: crate::JobStatus,
    ) {
        let mut state = BatchState::new(Vec::new());
        crate::add_jobs_dedup(
            &mut state,
            vec![BatchJob {
                id: String::new(),
                name: String::new(),
                project_path: project_path.to_path_buf(),
                output_dir: dir.join(stem),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            }],
        );
        state.jobs[0].status = status;
        crate::save_state_atomic(&dir.join(format!("{stem}.batch.json")), &state).unwrap();
    }

    /// Replace the file AT the path with a fresh one (new inode + mtime).
    fn replace_fresh(path: &Path, contents: &[u8]) {
        std::fs::remove_file(path).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn names(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect()
    }

    // ------------------------------------------------------------------
    // Registration index + retention policy
    // ------------------------------------------------------------------

    /// Only REGISTERED copies in the
    /// known domain are reclaimable. A released crash-leftover entry (queue
    /// never appeared, beyond grace) makes its copy reclaimable; an
    /// unregistered copy is legacy-retained even when unreferenced; a
    /// registered released copy that is fresh again sits in the young
    /// bucket (the age floor is reapplied with the plan's policy).
    #[test]
    fn registered_released_copy_is_reclaimable_and_legacy_and_fresh_copies_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let old = copy_path(dir.path(), "proj", "aaaa");
        let fresh = copy_path(dir.path(), "other", "bbbb");
        let young = copy_path(dir.path(), "third", "cccc");
        for p in [&old, &fresh, &young] {
            std::fs::write(p, "{}").unwrap();
        }
        age_file(&old, MIN_AGE + Duration::from_secs(60));
        age_file(&fresh, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &old);
        register_released(dir.path(), &young); // registered but NOT aged

        let now = SystemTime::now();
        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(now, MIN_AGE).unwrap();
        assert_eq!(
            names(
                &plan
                    .summary()
                    .reclaimable_copies
                    .iter()
                    .map(PathBuf::from)
                    .collect::<Vec<_>>()
            ),
            vec!["proj-send-aaaa.project.json".to_string()],
            "only the registered+released+aged copy is reclaimable"
        );
        assert_eq!(
            plan.summary().legacy_retained_copies.len(),
            1,
            "the unregistered copy is legacy-retained"
        );
        assert_eq!(
            plan.summary().young_copies.len(),
            1,
            "the registered released copy below the age floor is young"
        );

        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 1);
        assert!(!old.exists());
        assert!(fresh.exists(), "the legacy copy is never reclaimed");
        assert!(young.exists(), "the young copy is never reclaimed");
        // The executed copy's index entry was pruned.
        let index: CopyReferenceIndexV1 =
            serde_json::from_slice(&std::fs::read(references_index_path(dir.path())).unwrap())
                .unwrap();
        assert_eq!(
            index.entries.len(),
            1,
            "the reclaimed copy's entry is pruned; the young copy's stays"
        );
    }

    /// A LEGACY (unregistered) aged copy referenced only
    /// by a queue OUTSIDE the copies directory is preserved. The planner
    /// cannot see that queue — retention is by policy, not by scan result.
    #[test]
    fn legacy_unregistered_copy_with_outside_queue_reference_is_permanently_retained() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "c2c2");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        // A pre-policy queue outside the copies dir naming the copy (the
        // HEAD-era desktop enqueue accepted any queue path, so such queues
        // may exist; the scan cannot prove it doesn't).
        let outside = tempfile::tempdir().unwrap();
        write_state_at(outside.path(), "legacy-queue", &copy);

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(plan.summary().reclaimable_copies.is_empty());
        assert_eq!(plan.summary().legacy_retained_copies.len(), 1);
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert!(
            copy.exists(),
            "an out-of-protocol copy is never reclaimable: its reference domain \
             cannot be proven complete (the outside queue still names it)"
        );
        assert!(outside.path().join("legacy-queue.batch.json").exists());
    }

    /// Index entry queue states drive classification — live naming
    /// queue => referenced; readable non-naming => stale (reclaimable);
    /// unreadable => uncertain; missing within grace => uncertain; missing
    /// beyond grace => still uncertain.
    #[test]
    fn reference_index_entry_queue_states_drive_classification() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();

        let live = copy_path(dir.path(), "live", "l1");
        let stale = copy_path(dir.path(), "stale", "s1");
        let unread = copy_path(dir.path(), "unread", "u1");
        let grace_c = copy_path(dir.path(), "grace", "g1");
        let released = copy_path(dir.path(), "released", "r1");
        for p in [&live, &stale, &unread, &grace_c, &released] {
            std::fs::write(p, "{}").unwrap();
            age_file(p, MIN_AGE + Duration::from_secs(60));
        }

        // live: an OUTSIDE queue naming the copy (the index extends the
        // reference domain beyond the copies dir).
        let live_queue = outside.path().join("moved-queue.batch.json");
        write_state_at(outside.path(), "moved-queue", &live);
        register_at(dir.path(), &live, &live_queue, SystemTime::now());
        // stale: an outside queue exists but names something else.
        let stale_queue = outside.path().join("rewritten-queue.batch.json");
        write_state_at(
            outside.path(),
            "rewritten-queue",
            &outside.path().join("not-a-copy.json"),
        );
        register_at(dir.path(), &stale, &stale_queue, SystemTime::now());
        // unreadable: the recorded queue exists but cannot be parsed.
        let unread_queue = outside.path().join("corrupt-queue.batch.json");
        std::fs::write(&unread_queue, b"{ not json").unwrap();
        register_at(dir.path(), &unread, &unread_queue, SystemTime::now());
        // within grace: queue missing, registered recently (crash between
        // registration and publication).
        register_at(
            dir.path(),
            &grace_c,
            &outside.path().join("never-published.batch.json"),
            SystemTime::now(),
        );
        // released: queue missing, registered beyond grace.
        register_at(
            dir.path(),
            &released,
            &outside.path().join("also-never-published.batch.json"),
            SystemTime::now() - BEYOND_GRACE,
        );

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        let summary = plan.summary();
        assert_eq!(
            summary.referenced_copies.len(),
            1,
            "live outside queue pins the copy via the index"
        );
        assert_eq!(
            summary.uncertain_copies.len(),
            3,
            "all missing or unreadable queues protect their copies"
        );
        assert_eq!(
            summary.reclaimable_copies.len(),
            1,
            "only the readable non-referencing queue proves release"
        );
        assert_eq!(summary.legacy_retained_copies.len(), 0);
        assert_eq!(summary.index_entries, 5);

        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 1);
        assert!(live.exists(), "index-live referenced copy survives");
        assert!(unread.exists(), "uncertain (unreadable queue) survives");
        assert!(grace_c.exists(), "within-grace crash leftover survives");
        assert!(!stale.exists(), "stale-entry copy is reclaimed");
        assert!(released.exists(), "old missing queue remains uncertain");
    }

    /// Crash between registration and publication is
    /// over-protected (uncertain) inside the grace window and eventually
    /// stays protected afterward: absence cannot prove release.
    #[test]
    fn missing_registered_queue_never_expires_into_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "w1w1");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        let never_published = dir.path().join("never-published.batch.json");
        register_at(dir.path(), &copy, &never_published, SystemTime::now());

        // Inside the grace window (the enqueue crashed after registering):
        // protected.
        {
            let session = ReclaimSession::acquire(dir.path()).unwrap();
            let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
            assert_eq!(plan.summary().uncertain_copies.len(), 1);
            assert_eq!(session.execute(&plan).unwrap().removed_copies, 0);
            assert!(copy.exists());
        }

        // Beyond the old grace window the copy must still survive. The
        // production path reaches this state by the clock advancing past
        // `registered_at`; the test injects the timestamp at registration.
        let dir2 = tempfile::tempdir().unwrap();
        let copy2 = copy_path(dir2.path(), "proj", "w2w2");
        std::fs::write(&copy2, "{}").unwrap();
        age_file(&copy2, MIN_AGE + Duration::from_secs(60));
        let never_published2 = dir2.path().join("never-published.batch.json");
        register_at(
            dir2.path(),
            &copy2,
            &never_published2,
            SystemTime::now() - BEYOND_GRACE,
        );
        let session = ReclaimSession::acquire(dir2.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().uncertain_copies.len(), 1);
        assert_eq!(session.execute(&plan).unwrap().removed_copies, 0);
        assert!(
            copy2.exists(),
            "a missing queue does not prove release, regardless of age"
        );
    }

    /// A corrupt/unreadable registration index makes EVERY copy
    /// uncertain (fail-safe unknown states) — nothing is deleted and the
    /// state is reported.
    #[test]
    fn corrupt_index_file_makes_every_copy_uncertain() {
        let dir = tempfile::tempdir().unwrap();
        let registered = copy_path(dir.path(), "reg", "x1");
        let unregistered = copy_path(dir.path(), "legacy", "x2");
        for p in [&registered, &unregistered] {
            std::fs::write(p, "{}").unwrap();
            age_file(p, MIN_AGE + Duration::from_secs(60));
        }
        register_released(dir.path(), &registered);
        // Corrupt the index AFTER registration.
        std::fs::write(references_index_path(dir.path()), b"{ truncated").unwrap();

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().index_state, "unreadable");
        assert_eq!(plan.summary().uncertain_copies.len(), 2);
        assert!(plan.summary().reclaimable_copies.is_empty());
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert!(registered.exists() && unregistered.exists());
    }

    /// A queue with a RELATIVE project path (resolved against the
    /// queue's own directory) pins the copy.
    #[test]
    fn relative_queue_reference_pins_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "rel1");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy); // known domain, ghost entry

        // Queue job with a RELATIVE project path: same-directory queue.
        let mut state = BatchState::new(Vec::new());
        crate::add_jobs_dedup(
            &mut state,
            vec![BatchJob {
                id: String::new(),
                name: String::new(),
                project_path: PathBuf::from("proj-send-rel1.project.json"),
                output_dir: dir.path().join("out"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            }],
        );
        crate::save_state_atomic(&dir.path().join("relative.batch.json"), &state).unwrap();

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(
            plan.summary().referenced_copies.len() == 1,
            "the relative reference pins the copy: {:?}",
            plan.summary()
        );
        assert!(plan.summary().reclaimable_copies.is_empty());
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert!(copy.exists());
    }

    /// Reference identity is consistent between
    /// the RELATIVE and ABSOLUTE forms: the same copy pinned by a relative
    /// reference in one queue and an absolute reference in another is
    /// REFERENCED (either form alone is sufficient; both scan to the same
    /// canonical identity key, the macOS /var → /private/var root included).
    #[test]
    fn relative_and_absolute_reference_forms_pin_identically() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "id9");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy); // known-domain ghost entry

        // One queue with the RELATIVE form, one with the ABSOLUTE form.
        let mut relative_state = BatchState::new(Vec::new());
        crate::add_jobs_dedup(
            &mut relative_state,
            vec![BatchJob {
                id: String::new(),
                name: String::new(),
                project_path: PathBuf::from("proj-send-id9.project.json"),
                output_dir: dir.path().join("out-rel"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            }],
        );
        crate::save_state_atomic(
            &dir.path().join("relative-form.batch.json"),
            &relative_state,
        )
        .unwrap();
        write_state_at(dir.path(), "absolute-form", &copy);

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(
            plan.summary().referenced_copies.len() == 1,
            "both reference forms resolve to the same identity: {:?}",
            plan.summary()
        );
        assert!(plan.summary().reclaimable_copies.is_empty());
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert!(copy.exists());
    }

    /// Eventual cleanup for genuinely unreferenced
    /// copies in the KNOWN domain — registered-then-released (queue
    /// rewritten without the job); deleted queues remain uncertain
    /// — while an unknown legacy copy in the SAME directory survives the
    /// same run.
    #[test]
    fn known_domain_releases_are_eventually_reclaimed_without_sacrificing_legacy() {
        let dir = tempfile::tempdir().unwrap();
        let rewritten = copy_path(dir.path(), "rewritten", "k1");
        let queue_deleted = copy_path(dir.path(), "qdeleted", "k2");
        let legacy = copy_path(dir.path(), "legacy", "k3");
        for p in [&rewritten, &queue_deleted, &legacy] {
            std::fs::write(p, "{}").unwrap();
            age_file(p, MIN_AGE + Duration::from_secs(60));
        }

        // rewritten: registered -> queue published -> queue rewritten
        // WITHOUT the job (released by rewrite: stale-by-proof).
        let q1 = dir.path().join("rewritten.batch.json");
        register_at(
            dir.path(),
            &rewritten,
            &q1,
            SystemTime::now() - BEYOND_GRACE,
        );
        write_state_at(dir.path(), "rewritten", &rewritten);
        // Rewrite the queue so it no longer names the copy.
        write_state_at(
            dir.path(),
            "rewritten",
            &dir.path().join("something-else.json"),
        );

        // queue_deleted: registered -> queue published -> queue file
        // deleted or moved; age cannot distinguish either case from an
        // unavailable external volume, so its copy must survive.
        let q2 = dir.path().join("qdeleted.batch.json");
        register_at(
            dir.path(),
            &queue_deleted,
            &q2,
            SystemTime::now() - BEYOND_GRACE,
        );
        write_state_at(dir.path(), "qdeleted", &queue_deleted);
        std::fs::remove_file(&q2).unwrap();

        // legacy: never registered (a pre-policy copy whose reference
        // domain cannot be proven).
        // (already written above)

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(
            names(
                &plan
                    .summary()
                    .reclaimable_copies
                    .iter()
                    .map(PathBuf::from)
                    .collect::<Vec<_>>()
            ),
            vec!["rewritten-send-k1.project.json".to_string()]
        );
        assert_eq!(plan.summary().legacy_retained_copies.len(), 1);
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 1);
        assert!(!rewritten.exists() && queue_deleted.exists());
        assert!(
            legacy.exists(),
            "the legacy copy survives the same run that reclaims known-domain releases"
        );
        let index: CopyReferenceIndexV1 =
            serde_json::from_slice(&std::fs::read(references_index_path(dir.path())).unwrap())
                .unwrap();
        assert_eq!(
            index.entries.len(),
            1,
            "missing-queue registration retained; deleted-copy registration pruned"
        );
    }

    #[test]
    fn moved_external_queue_keeps_its_input_after_the_old_grace_period() {
        let dir = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "moved", "retain");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + BEYOND_GRACE);
        let queue = external.path().join("original.batch.json");
        write_state_at(external.path(), "original", &copy);
        register_at(dir.path(), &copy, &queue, SystemTime::now() - BEYOND_GRACE);
        let moved = external.path().join("moved.batch.json");
        std::fs::rename(&queue, &moved).unwrap();
        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().uncertain_copies.len(), 1);
        assert_eq!(session.execute(&plan).unwrap().removed_copies, 0);
        assert!(copy.exists());
        assert!(queue_names_copy(&moved, &path_identity_key(&copy)).unwrap());
    }

    /// Registration is idempotent per {copy, queue} pair (re-sends do not
    /// duplicate entries; the FIRST registration timestamp is kept).
    #[test]
    fn registration_is_idempotent_per_copy_queue_pair() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "id1");
        std::fs::write(&copy, "{}").unwrap();
        let queue = dir.path().join("queue.batch.json");
        let early = SystemTime::now() - Duration::from_secs(3600);
        register_copy_reference(dir.path(), &copy, &queue, early).unwrap();
        // Same pair again (a duplicate send that dedups): no second entry.
        register_copy_reference(dir.path(), &copy, &queue, SystemTime::now()).unwrap();
        // A DIFFERENT queue for the same copy (re-send elsewhere in-dir
        // before the cross-directory ban): a second entry is correct.
        let queue2 = dir.path().join("queue2.batch.json");
        register_copy_reference(dir.path(), &copy, &queue2, SystemTime::now()).unwrap();
        let index: CopyReferenceIndexV1 =
            serde_json::from_slice(&std::fs::read(references_index_path(dir.path())).unwrap())
                .unwrap();
        assert_eq!(index.entries.len(), 2);
        assert_eq!(index.entries[0].registered_at_unix, unix_seconds(early));
    }

    /// The registration index file is never classified (not a copy, not a
    /// queue) and never deleted, through full plan+execute runs.
    #[test]
    fn reference_index_file_is_never_deleted_or_classified() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "n1");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy);
        let index_path = references_index_path(dir.path());

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        for bucket in [
            &plan.summary().reclaimable_copies,
            &plan.summary().referenced_copies,
            &plan.summary().uncertain_copies,
            &plan.summary().legacy_retained_copies,
            &plan.summary().young_copies,
        ] {
            assert!(
                !bucket
                    .iter()
                    .any(|n| n.ends_with(REFERENCES_INDEX_FILE_NAME)),
                "the index file must never appear in any classification bucket"
            );
        }
        session.execute(&plan).unwrap();
        assert!(index_path.exists(), "the index file is never deleted");
    }

    /// Concurrent registration vs reclamation: both hold the same exclusive
    /// lock; a session cannot start while a registration owns the lock, and
    /// registrations from "two app instances" land in a valid index.
    #[test]
    fn concurrent_registration_serializes_with_reclamation_sessions() {
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let a = copy_path(dir.path(), "a", "p1");
        let b = copy_path(dir.path(), "b", "p2");
        std::fs::write(&a, "{}").unwrap();
        std::fs::write(&b, "{}").unwrap();
        let qa = dir.path().join("a.batch.json");
        let qb = dir.path().join("b.batch.json");

        // Instance 1 holds the lock while registering.
        let guard = try_acquire_reclaim_lock(dir.path()).unwrap();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let thread_dir = dir.path().to_path_buf();
        let registrar = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            done_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            register_copy_reference(&thread_dir, &a, &qa, SystemTime::now()).unwrap();
            drop(guard);
        });
        started_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        // Instance 2's reclamation session must be rejected while instance
        // 1 owns the critical section.
        assert!(
            ReclaimSession::acquire(dir.path()).is_err(),
            "a reclamation session cannot start during a registration critical section"
        );
        done_tx.send(()).unwrap();
        registrar.join().unwrap();

        // After release, instance 2 acquires and registers its own copy.
        register_copy_reference(dir.path(), &b, &qb, SystemTime::now()).unwrap();
        let index: CopyReferenceIndexV1 =
            serde_json::from_slice(&std::fs::read(references_index_path(dir.path())).unwrap())
                .unwrap();
        assert_eq!(
            index.entries.len(),
            2,
            "both instances' registrations land in one valid index"
        );
    }

    // ------------------------------------------------------------------
    // Identity + policy binding
    // ------------------------------------------------------------------

    /// Plan an aged candidate, REPLACE the file at the
    /// same path with a fresh file, execute — the replacement is preserved
    /// and the entry is skipped.
    #[test]
    fn fresh_replacement_at_the_candidate_path_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "5150");
        std::fs::write(&copy, b"original").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy);

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().reclaimable_copies.len(), 1);

        // A replacement appears at the same path between plan and execute
        // (new inode, fresh mtime).
        replace_fresh(&copy, b"replacement");

        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert_eq!(
            report.identity_skipped.len(),
            1,
            "the identity check catches the replacement"
        );
        assert!(
            copy.exists(),
            "a replacement at a planned candidate path is never deleted"
        );
        let content = std::fs::read(&copy).unwrap();
        assert_eq!(content, b"replacement");
    }

    /// A replacement back-dated with set_modified
    /// to PASS the age floor is still caught by the identity check (the
    /// planned mtime differs; on unix the inode differs too).
    #[test]
    fn old_mtime_replacement_is_caught_by_identity_even_when_age_passes() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "5251");
        std::fs::write(&copy, b"original").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy);

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();

        // Replacement whose mtime is back-dated beyond the age floor: the
        // AGE check would pass it; identity must not.
        replace_fresh(&copy, b"backdated replacement");
        let backdated = SystemTime::now() - MIN_AGE - Duration::from_secs(30);
        std::fs::File::options()
            .write(true)
            .open(&copy)
            .unwrap()
            .set_modified(backdated)
            .unwrap();

        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert_eq!(report.identity_skipped.len(), 1);
        let content = std::fs::read(&copy).unwrap();
        assert_eq!(content, b"backdated replacement");
    }

    /// Touching/modifying the ORIGINAL between plan and
    /// execute makes it fresh — it is preserved. (The mtime touch also
    /// changes the observed identity, so the entry is skipped by the
    /// identity guard; the ORIGINAL-min-age reaplication in `execute`
    /// guards the same direction with defense in depth — see the
    /// young-bucket assertion in
    /// `registered_released_copy_is_reclaimable_and_legacy_and_fresh_copies_are_not`.)
    #[test]
    fn touched_original_between_plan_and_execute_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "5352");
        std::fs::write(&copy, b"original").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy);

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();

        // The original is touched fresh (same inode, new mtime).
        let fresh = SystemTime::now();
        std::fs::File::options()
            .write(true)
            .open(&copy)
            .unwrap()
            .set_modified(fresh)
            .unwrap();

        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert_eq!(report.identity_skipped.len(), 1);
        assert!(
            copy.exists(),
            "a file touched fresh between plan and execute is preserved"
        );
    }

    /// Corrupt queue state appearing AFTER planning —
    /// the fresh re-evaluation under the lock reclassifies every entry as
    /// uncertain; all potentially referenced copies survive.
    #[test]
    fn corrupt_queue_after_planning_preserves_every_potentially_referenced_copy() {
        let dir = tempfile::tempdir().unwrap();
        let a = copy_path(dir.path(), "alpha", "c1");
        let b = copy_path(dir.path(), "beta", "c2");
        for p in [&a, &b] {
            std::fs::write(p, "{}").unwrap();
            age_file(p, MIN_AGE + Duration::from_secs(60));
            register_released(dir.path(), p);
        }

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().reclaimable_copies.len(), 2);

        // A queue becomes corrupt AFTER the plan (its references unknown).
        std::fs::write(
            dir.path().join("late-corrupt.batch.json"),
            b"\x00\xff garbage",
        )
        .unwrap();

        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert_eq!(
            report.stale_skipped.len(),
            2,
            "both entries reclassified as uncertain"
        );
        assert!(a.exists() && b.exists());
    }

    /// A corrupt registration index appearing AFTER planning also
    /// blocks execution (the registration state becomes unknown).
    #[test]
    fn corrupt_index_after_planning_preserves_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "c3c3");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy);

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().reclaimable_copies.len(), 1);

        std::fs::write(references_index_path(dir.path()), b"{ broken").unwrap();

        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert_eq!(report.stale_skipped.len(), 1);
        assert!(copy.exists());
    }

    /// Failed deletions are reported accurately
    /// (the copy stays, the failure names it).
    #[cfg(unix)]
    #[test]
    fn failed_deletions_are_reported_accurately() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "f41l");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy);

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().reclaimable_copies.len(), 1);

        // Make the directory undeletable-from (removal requires write on
        // the parent dir). The lock is already held, so the session keeps
        // working.
        let mut perms = std::fs::metadata(dir.path()).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o555);
        std::fs::set_permissions(dir.path(), perms.clone()).unwrap();

        let report = session.execute(&plan);
        // Restore first so the tempdir can be cleaned up even on failure.
        perms.set_mode(0o755);
        let _ = std::fs::set_permissions(dir.path(), perms);
        let report = report.unwrap();
        assert_eq!(report.removed_copies, 0);
        // The copy deletion failure is reported accurately (naming the
        // file); with the directory read-only the index prune write fails
        // too and is ALSO reported — nothing is silently swallowed.
        let copy_failures: Vec<_> = report
            .failed_removals
            .iter()
            .filter(|(kind, _)| kind.starts_with("copy:"))
            .collect();
        assert_eq!(
            copy_failures.len(),
            1,
            "the failed deletion must be reported accurately: {:?}",
            report.failed_removals
        );
        assert!(copy_failures[0].0.contains("proj-send-f41l.project.json"));
        assert!(
            report
                .failed_removals
                .iter()
                .any(|(kind, _)| kind == "index-prune"),
            "the prune failure is reported too: {:?}",
            report.failed_removals
        );
        assert!(copy.exists(), "a failed deletion leaves the copy in place");
    }

    /// A plan from ANOTHER SESSION (same directory) is
    /// rejected outright — plans are bound to their owning session.
    #[test]
    fn foreign_session_plan_execution_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "5f51");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir.path(), &copy);

        // Session A plans and is dropped.
        let plan = {
            let session_a = ReclaimSession::acquire(dir.path()).unwrap();
            let plan = session_a.plan(SystemTime::now(), MIN_AGE).unwrap();
            assert_eq!(plan.summary().reclaimable_copies.len(), 1);
            plan
        };
        // Session B (new token, same directory) must reject A's plan.
        {
            let session_b = ReclaimSession::acquire(dir.path()).unwrap();
            let err = session_b
                .execute(&plan)
                .expect_err("a foreign-session plan cannot authorize deletion");
            assert!(err.to_string().contains("E_PLAN_FOREIGN_SESSION"), "{err}");
            assert!(copy.exists());
        } // session_b dropped: the lock is free for the next part.

        // The stale-plan path WITHIN one session still works: a reference
        // added between plan and execute is skipped by fresh re-evaluation.
        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().reclaimable_copies.len(), 1);
        write_state(dir.path(), "late-reference", &copy);
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert_eq!(report.stale_skipped.len(), 1);
        assert!(copy.exists(), "a stale plan never authorizes deletion");
    }

    /// A plan bound to another DIRECTORY cannot be
    /// executed anywhere else.
    #[test]
    fn foreign_directory_plan_execution_is_rejected() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let copy = copy_path(dir_a.path(), "proj", "5f52");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        register_released(dir_a.path(), &copy);

        let plan = {
            let session = ReclaimSession::acquire(dir_a.path()).unwrap();
            session.plan(SystemTime::now(), MIN_AGE).unwrap()
        };
        let session_b = ReclaimSession::acquire(dir_b.path()).unwrap();
        let err = session_b
            .execute(&plan)
            .expect_err("a plan from another directory is rejected");
        assert!(err.to_string().contains("E_PLAN_FOREIGN_SESSION"), "{err}");
        assert!(copy.exists());
        // dir_b gained nothing deletable.
        assert_eq!(std::fs::read_dir(dir_b.path()).unwrap().count(), 1); // just .reclaim.lock
    }

    // ------------------------------------------------------------------
    // Queue-reference scenarios
    // ------------------------------------------------------------------

    #[test]
    fn copies_referenced_by_any_persisted_state_survive() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "cccc");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        // EVERY supported persisted status pins its input (JobStatus has
        // exactly these four variants): a queued job's input is about to
        // run, a running one's is in flight, a done/failed one's is the
        // owner-visible history the desktop can re-queue or retry.
        for (stem, status) in [
            ("queued", crate::JobStatus::Pending),
            ("running", crate::JobStatus::Running),
            ("done", crate::JobStatus::Done),
            ("failed", crate::JobStatus::Failed),
        ] {
            write_state_with_status(dir.path(), stem, &copy, status);
        }

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(plan.summary().reclaimable_copies.is_empty());
        assert_eq!(plan.summary().referenced_copies.len(), 1);
        assert_eq!(plan.summary().scanned_state_files, 4);

        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        // The execute-time report carries the fresh classification too.
        assert_eq!(report.summary.referenced_copies.len(), 1);
        assert!(copy.exists());
    }

    #[test]
    fn unreadable_state_file_makes_its_stem_copy_uncertain() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "dddd");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        // Corrupt state for the same stem: its references are unknown.
        std::fs::write(dir.path().join("proj-send-dddd.batch.json"), b"{ not json").unwrap();
        // An unrelated readable state must not mask the uncertainty.
        let other = copy_path(dir.path(), "unrelated", "eeee");
        std::fs::write(&other, "{}").unwrap();
        age_file(&other, MIN_AGE + Duration::from_secs(60));
        write_state(dir.path(), "unrelated-other-state", &other);

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        // The unreadable queue makes EVERY copy uncertain (including the
        // readable-state-pinned one: referenced outranks, but the point is
        // nothing is reclaimable while any queue is unreadable).
        assert_eq!(plan.summary().uncertain_copies.len(), 1);
        assert_eq!(plan.summary().referenced_copies.len(), 1);
        assert!(plan.summary().reclaimable_copies.is_empty());
        let report = session.execute(&plan).unwrap();
        assert!(copy.exists(), "uncertainty never deletes");
        assert!(other.exists(), "the pinned unrelated copy survives too");
        assert_eq!(report.removed_copies, 0);
    }

    /// An aged copy referenced ONLY by a corrupt
    /// queue with a DIFFERENT stem must be preserved as uncertain.
    #[test]
    fn differently_named_corrupt_queue_protects_the_aged_copy_it_references() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "f1f1");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        // A corrupt queue under a DIFFERENT name (a re-send into a renamed
        // queue crashed mid-write): it may be the only reference to the
        // aged copy.
        std::fs::write(dir.path().join("resend-target.batch.json"), b"{ truncated").unwrap();

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(
            plan.summary().reclaimable_copies.is_empty(),
            "a corrupt differently named queue must protect the aged copy"
        );
        assert_eq!(plan.summary().uncertain_copies.len(), 1);
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 0);
        assert!(copy.exists(), "unknown ownership stays unknown");
    }

    /// An unreadable queue of
    /// unknown contents coexists with several registered aged copies —
    /// none is deleted; once repaired, classification follows actual
    /// references (the stale-entry copy becomes reclaimable).
    #[test]
    fn unreadable_queue_protects_every_copy_until_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let a = copy_path(dir.path(), "alpha", "a1a1");
        let b = copy_path(dir.path(), "beta", "b2b2");
        for p in [&a, &b] {
            std::fs::write(p, "{}").unwrap();
            age_file(p, MIN_AGE + Duration::from_secs(60));
            // Registered in the known domain (their entries' queues are the
            // corrupt one below).
            register_at(
                dir.path(),
                p,
                &dir.path().join("unknown.batch.json"),
                SystemTime::now() - BEYOND_GRACE,
            );
        }
        std::fs::write(dir.path().join("unknown.batch.json"), b"\x00\xff garbage").unwrap();

        {
            let session = ReclaimSession::acquire(dir.path()).unwrap();
            let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
            assert_eq!(plan.summary().reclaimable_copies.len(), 0);
            assert_eq!(plan.summary().uncertain_copies.len(), 2);
            assert_eq!(plan.summary().unreadable_state_files.len(), 1);
            assert_eq!(session.execute(&plan).unwrap().removed_copies, 0);
        }
        assert!(a.exists() && b.exists());

        // Repair: the queue becomes readable and pins only `a`.
        write_state(dir.path(), "unknown", &a);
        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert_eq!(plan.summary().referenced_copies.len(), 1);
        // `b` is now genuinely unreferenced (its index entry's readable
        // queue does not name it — stale-by-proof) and reclaimable.
        assert_eq!(plan.summary().reclaimable_copies.len(), 1);
        assert_eq!(
            plan.summary().reclaimable_copies[0],
            b.display().to_string()
        );
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 1);
        assert!(a.exists(), "the referenced copy survives");
        assert!(!b.exists(), "the genuinely unreferenced copy is reclaimed");
        let index: CopyReferenceIndexV1 =
            serde_json::from_slice(&std::fs::read(references_index_path(dir.path())).unwrap())
                .unwrap();
        assert_eq!(
            index.entries.len(),
            1,
            "b's entry (copy deleted) is pruned; a's stays"
        );
    }

    #[test]
    fn state_files_and_output_dirs_are_deliberately_retained() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "ffff");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        write_state(dir.path(), "proj-send-ffff", &copy);
        let out_dir = dir.path().join("proj-send-ffff");
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::write(out_dir.join("report.json"), "{}").unwrap();

        // The persisted queue pins its input regardless of the state's age
        // (a crash-reloaded queue legitimately re-runs persisted state, and
        // the desktop can re-queue a finished job), and the group artifacts
        // (queue history + rendered outputs) are never touched by this
        // module — retained by policy.
        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(plan.summary().reclaimable_copies.is_empty());
        assert_eq!(plan.summary().referenced_copies.len(), 1);
        session.execute(&plan).unwrap();
        assert!(copy.exists());
        assert!(dir.path().join("proj-send-ffff.batch.json").exists());
        assert!(out_dir.exists());
    }

    /// An INSIDE queue whose jobs reference projects OUTSIDE the copies dir
    /// pins nothing inside; a registered copy whose entry names that queue
    /// is stale-by-proof and reclaimable.
    #[test]
    fn references_outside_the_directory_do_not_pin_inside_copies() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "abab");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        let inside_queue = dir.path().join("proj-send-abab.batch.json");
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("user.json"), "{}").unwrap();
        write_state_at(
            dir.path(),
            "proj-send-abab",
            &outside.path().join("user.json"),
        );
        // Known domain: the copy's index entry names the inside queue,
        // which is readable and does NOT name the copy — stale-by-proof.
        register_at(
            dir.path(),
            &copy,
            &inside_queue,
            SystemTime::now() - BEYOND_GRACE,
        );
        std::fs::create_dir_all(dir.path().join("proj-send-abab")).unwrap();

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(plan.summary().referenced_copies.is_empty());
        // The COPY itself is reclaimable (nothing inside the dir names it,
        // and its index entry proved stale).
        assert_eq!(plan.summary().reclaimable_copies.len(), 1);
        assert!(outside.path().join("user.json").exists());
        let report = session.execute(&plan).unwrap();
        assert_eq!(report.removed_copies, 1);
        assert!(!copy.exists());
    }

    #[test]
    fn queue_running_in_another_instance_pins_its_input() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "caca");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));
        write_state(dir.path(), "proj-send-caca", &copy);

        // Another process/instance runs the queue: hold the persistent
        // batch state lock for the stem (the scan does not consult locks —
        // the persisted reference alone pins the copy — but the scenario
        // must hold under a live run too).
        let lock_path = crate::batch_state_lock_path(&dir.path().join("proj-send-caca.batch.json"));
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        held.try_lock().unwrap();

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(plan.summary().reclaimable_copies.is_empty());
        assert_eq!(plan.summary().referenced_copies.len(), 1);
        drop(held);
    }

    /// The enqueue critical section — holding the reclamation lock
    /// while the state file is written excludes the re-send TOCTOU.
    #[test]
    fn reclaim_lock_excludes_concurrent_reclamations_and_the_enqueue_race() {
        let dir = tempfile::tempdir().unwrap();
        let copy = copy_path(dir.path(), "proj", "e0e0");
        std::fs::write(&copy, "{}").unwrap();
        age_file(&copy, MIN_AGE + Duration::from_secs(60));

        {
            let _enqueue_lock = try_acquire_reclaim_lock(dir.path()).unwrap();
            write_state(dir.path(), "proj-send-e0e0", &copy);
        }
        // A reclamation starting AFTER the enqueue acquires the lock fine
        // (the enqueue released it) and sees the reference.
        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(
            plan.summary().reclaimable_copies.is_empty(),
            "the enqueued copy is referenced"
        );
        assert_eq!(plan.summary().referenced_copies.len(), 1);
        drop(session);

        // Two simultaneous reclamations: only one acquires the lock.
        let s1 = ReclaimSession::acquire(dir.path()).unwrap();
        assert!(ReclaimSession::acquire(dir.path()).is_err());
        drop(s1);
        let _ = ReclaimSession::acquire(dir.path()).unwrap();
    }

    #[test]
    fn non_temporary_copy_files_are_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        // A user project that happens to sit in the folder and a random
        // json: the scan only classifies the `*-send-*.project.json` shape.
        let user_project = dir.path().join("my-real-project.json");
        std::fs::write(&user_project, "{}").unwrap();
        age_file(&user_project, MIN_AGE + Duration::from_secs(60));

        let session = ReclaimSession::acquire(dir.path()).unwrap();
        let plan = session.plan(SystemTime::now(), MIN_AGE).unwrap();
        assert!(plan.summary().reclaimable_copies.is_empty());
        session.execute(&plan).unwrap();
        assert!(user_project.exists());
    }

    /// The supported reference domain — a temporary-copy source into a
    /// queue in a different directory is rejected at the enqueue side.
    #[test]
    fn cross_directory_copy_enqueue_is_rejected() {
        let copies = tempfile::tempdir().unwrap();
        let queues = tempfile::tempdir().unwrap();
        let copy = copy_path(copies.path(), "proj", "d1d1");
        std::fs::write(&copy, "{}").unwrap();
        // Copy-shaped source into an outside queue: unsupported.
        assert!(
            ensure_queue_location_supported(&copy, &queues.path().join("x.batch.json")).is_err()
        );
        // Copy-shaped source into a SAME-directory queue: supported.
        assert!(ensure_queue_location_supported(
            &copy,
            &copies.path().join("proj-send-d1d1.batch.json")
        )
        .is_ok());
        // A non-copy project may be enqueued anywhere.
        let user = copies.path().join("my-real-project.json");
        std::fs::write(&user, "{}").unwrap();
        assert!(
            ensure_queue_location_supported(&user, &queues.path().join("x.batch.json")).is_ok()
        );
    }

    /// Non-copy sources never register (the registration gate is the copy
    /// shape).
    #[test]
    fn non_copy_sources_do_not_register() {
        let dir = tempfile::tempdir().unwrap();
        let user_project = dir.path().join("my-real-project.json");
        std::fs::write(&user_project, "{}").unwrap();
        let list = dir.path().join("queued.batch.json");
        register_temporary_copy_reference(&user_project, &list, SystemTime::now()).unwrap();
        assert!(
            !references_index_path(dir.path()).exists(),
            "a non-copy source must not create an index"
        );
    }
}
