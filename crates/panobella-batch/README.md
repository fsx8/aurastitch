# panobella-batch

This crate implements Panobella batch list state (`batch_state.json`) and the batch runner.

## Locking strategy (multi-instance)

- Batch state is protected by a coarse lock file next to the state JSON: `batch_state.lock`.
  - Only one runner instance can operate on a given batch state file at a time.
  - If acquisition times out, the error message includes the lock owner info written in the lock.
  - The lock is an operating-system file lock: it ends with its process, and an
    old lock file is not removed to take it over.

- Cache concurrency:
  - `shared_cache=true` enables shared-cache mode (concurrent-writer safe via per-entry locks in
    `panobella-cache`). This is recommended when running multiple instances concurrently.
  - `shared_cache=false` is single-writer only. `panobella-engine` takes an exclusive cache writer
    lock (`<cache_dir>/.panobella-cache-writer.lock`) to prevent corruption across instances.

## Background autosave

The batch runner persists state changes via an internal background autosaver:

- Saves are atomic and crash-safe (`.tmp` + rename + best-effort `.bak`).
- Workers never block on disk writes for state autosave.
- Autosave failures are surfaced back to the caller instead of being silently ignored.

## Resource caps

- CLI batch runs support RAM and VRAM caps per runner.
- CLI batch runs also support a runner-wide CPU thread cap; Panobella lowers effective queue workers and/or per-job Rayon threads to stay within the requested cap.

## Job identity (v1/v2)

- Newly persisted jobs derive a v2 id from the filesystem-canonicalized project
  + template/input paths, so symlinked/aliased paths to the same job derive one
  identity.
- Ids already stored in existing state files are never rewritten.
- Dedup (queue append/merge) matches against both v1 and v2 identity keys, so
  pre-v2 state files keep deduplicating against newly enqueued jobs.

## Grouping diagnostics

- EXIF-time grouping records per-image `assigned` / `unassigned` events so grouping decisions are explainable.
- Capture times use normalized metadata from `panobella-core`: RFC3339 timestamps are preserved in UTC, and naive EXIF-style timestamps remain normalized but timezone-naive unless an explicit EXIF offset was available upstream.
- Grouping manifests can be exported and re-imported to reproduce or override heuristic grouping decisions across machines.
- `fixed-count` grouping (CLI `batch scan --grouping fixed-count --fixed-count N`): stable relative-path order, remainder kept only when it satisfies the minimum-images rule (otherwise an explicit `remainder_too_small` diagnostic).

## Per-job output format + align-only

- `BatchJob.format` (`png` | `jpg` | `tiff`/`tiff8` | `tiff16` | `jp2` | `jxl`/`jxl16`, JXL feature-gated) is honored by the runner through `output::BatchOutputFormat` with the Create-flow resolution rules; omitted = PNG (historical behavior).
- The runner binary's Run subcommand takes `--align-only`: solve each job's alignment + build the stored camera solution and write `<stem>.aligned.project.json` without rendering; the input project file is not modified.
