# Batch List Format v1

AuraStitch batch lists are stored as JSON files (commonly `batch_state.json`, `*.aurastitch-batch`, or `*.batch.json`).

## Top-level

- `version`: integer. `1` for v1.
- `jobs`: array of job state records (stable order is preserved).
- `created_at`: optional RFC3339 UTC timestamp.

## Job record

Each entry in `jobs` is a `JobState`:

- `job`: job definition (see below)
- `status`: `Pending | Running | Done | Failed`
- `attempts`: integer
- `last_error`: optional string
- `last_error_code`: optional stable code (currently `E_JOB_FAILED`)
- `started_at` / `finished_at`: optional RFC3339 UTC timestamps

## Job definition

- `id`: stable job id (hex sha256). Legacy files may omit this and it will be derived on load/save.
- `name`: optional human label (not part of job identity).
- `project_path`: path to the job's project JSON.
- `output_dir`: directory where outputs/reports are written.
- `template_path`: optional template ref path (repro context).
- `inputs`: optional list of input image paths (repro context).
- `output_name`: optional naming hint (repro context).
- `format`: optional main-output format for the panorama file — `png` |
  `jpg`/`jpeg` | `tif`/`tiff`/`tiff8` | `tiff16` | `jp2` (`jpx`/`j2k` aliases)
  | `jxl`/`jxl16` (the JXL encoders are feature-gated). Omitted (legacy lists)
  = PNG, the historical behavior; the runner resolves it through the same
  rules as the desktop Create flow.
- `run_align_before`: optional Batch Builder wizard flag: align each project before stitching.
  Persisted hint only — the runner has no per-job align stage today
  (align-only is a runner-level CLI mode), so it is currently a no-op.
  Omitted (legacy lists) = unset.
- `delete_project_after`: optional Batch Builder wizard flag: delete the project file after success. When a
  job finishes successfully, the shared batch engines (`run_batch` /
  `run_batch_workers`) delete the job's generated project file — best-effort;
  deletion failures and refusals are warnings and never retroactively fail
  the `Done` job. Provenance policy (`aurastitch-paths`): only project files
  inside the job's own `output_dir` (the batch-managed folder where the
  wizard generate step and `batch scan`/`batch watch` write
  `<job>/project.json`) are eligible; the file is deleted through the
  auto-deletable provenance marker, so a project path pointing outside
  `output_dir` (a user-picked or project-owned file) is refused with a
  warning and never deleted. Failed/retried jobs never delete anything.
  Omitted (legacy lists) = unset.

## Runner alignment-only mode

The runner supports an `--align-only` mode (CLI `aurastitch-batch`): instead
of rendering, it reuses the alignment artifacts + camera-solution build and
writes `<stem>.aligned.project.json` next to each project, leaving inputs
untouched. Jobs honor the same queue/locking/resume machinery.

## Grouping (batch builder side)

The batch builder's scan supports, besides EXIF-time grouping, a
`fixed-count` grouping mode (`--grouping fixed-count --fixed-count N`):
inputs are grouped in stable relative-path order into N-image jobs, with the
remainder kept only if it still satisfies the minimum-images rule
(otherwise a `remainder_too_small` diagnostic).

Content-based detection (`content` grouping mode): images are ordered by EXIF capture time (ties broken
by relative path) within one camera/lens identity and cut into panoramas
wherever the inter-shot gap strictly exceeds `content_gap_multiple ×` the
median inter-shot interval (default multiple 3). Images without a usable
capture time are reported unassigned; a degenerate 0 s median (identical
timestamps) falls back to the absolute `pano_gap_seconds` threshold. The
Batch Builder wizard exposes this as the "By content (EXIF time)" detection
mode with a configurable split-gap multiple (fixed-count stays the default).

## Identity / dedup (v1)

Job identity is derived deterministically from:

1. `template_path` (if present)
2. `inputs` (if present; order-insensitive: sorted + dedup)
3. `output_name` (if present)

If none of the above exist (legacy jobs), identity falls back to `project_path` (and `output_dir` when present).

Path canonicalization (for identity only):

- `\\` is treated as `/`.
- repeated separators are collapsed.
- `.` components are removed.
- `..` components are resolved when possible.
- Windows drive letters are lower-cased (`C:` -> `c:`).

Note (v2 job identities): ids for newly added jobs are derived with a v2 scheme that resolves paths
through the filesystem before string canonicalization, so the same job reached via a symlink or
`..` alias derives one identity (non-existent paths fall back to the v1 rules above). Dedup checks
consider both the legacy v1 and the current v2 identity, so pre-v2 state files keep deduplicating
against new jobs. The file format version stays `1`.

## Crash safety / recovery

Batch list writes are atomic via a sibling temp file (`<state>.tmp`) and a rolling backup (`<state>.bak`) when overwriting an existing file.

On load, AuraStitch recovers from newer valid snapshots after interrupted saves:

- if `<state>.tmp` is newer than the primary file and parses cleanly, it is preferred over the primary file,
- otherwise the primary file is used when valid,
- if the primary file is invalid, AuraStitch attempts recovery from:

1. `<state>.tmp`
2. `<state>.bak`

UI/CLI surfaces a recovery note when a temp/backup snapshot was used.

## Append / merge behavior

- `append` preserves existing order and appends only new jobs.
- `append` skips duplicates by both stable job id and semantic job identity.
- `merge` supports explicit `keep|replace|skip` conflict policies and preserves job ids.

## Drag & drop (UI)

Batch list files are recognized by:

- filename suffix: `*.aurastitch-batch` or `*.batch.json`
- JSON sniffing (when the extension is `.json`)

Platform notes:

- Windows: file paths may include drive letters; identity canonicalization lower-cases the drive (`C:` -> `c:`).
- macOS/Linux: paths are treated case-sensitive for identity; keep consistent casing when sharing batch lists.
- When multiple batch lists are dropped together, AuraStitch loads each valid queue and reports invalid lists without discarding the valid ones.
