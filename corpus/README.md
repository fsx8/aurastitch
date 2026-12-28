# AuraStitch real-photo corpus

One place for every real-photo test case: the source frames, the reference
renders other stitchers made from them, AuraStitch's accepted ("golden")
render, and the gate that keeps those stitches working and fast.

The small in-repo regression datasets (`crates/aurastitch-tests/datasets/`,
run by `cargo run -p aurastitch-tests`) stay where they are: they are the
every-push CI tier. This corpus is the heavy tier: full-resolution captures,
minutes per full run.

## Layout

```text
corpus/
  README.md                  this file                        (committed)
  manifest.json              every case: files + SHA-256, origin, tags,
                             references, golden, gate limits  (committed)
  timings/<machine>.json     accepted wall times per machine  (committed)
  cases/<id>/
    project.aurastitch.json  case settings + golden camera solution (committed)
    source/                  the frames                       (local payload)
    references/              ptgui-13.10-trial.tif (+ .pts, execution.json),
                             ptgui-12.27.tif for real-boat,
                             library-<producer>-N.* merges,
                             lightroom-classic-*.tif
    golden/aurastitch.png    accepted AuraStitch render
    history/                 earlier versions of the project
  incoming/                  drop new sets here before importing
  runs/<stamp>/              gate outputs; passing cases are deleted
```

Everything except the committed files above is gitignored
(`corpus/.gitignore`): photos are large and partly private.
Without the payload, only the every-push datasets can run.

## Running the gate

```bash
cargo build -p aurastitch-cli --release
cargo run -p aurastitch-tests --release --bin corpus -- verify            # hashes
cargo run -p aurastitch-tests --release --bin corpus -- run               # all active cases
cargo run -p aurastitch-tests --release --bin corpus -- run --case VV-004 --keep
cargo run -p aurastitch-tests --release --bin corpus -- run --tag dng --skip-align
```

Per case `run` checks:

| stage | passes when |
|---|---|
| align | a fresh `align` from `source/` connects every frame; mean reprojection <= golden x 1.25 + 0.5 px; pairwise relative camera rotations within 0.2 deg, horizon within 0.2 deg and focal within 1 % of the golden solution; same projection, and canvas, crop and view within 1 % |
| render | `export` of the case project uses its stored camera solution (unless the golden was accepted without: `camera_solution_reused_at_render` in the manifest) and has the golden size, mean abs RGB diff <= 0.5, <= 0.1 % pixels off by more than 16, no 64 px block more than a quarter off, alpha agrees, SSIM >= 0.995; the golden file still has its recorded SHA-256 |
| speed | align and render wall times <= this machine's baseline x 1.15 + 0.3 s |

Per-case overrides go in the case's `gates` object in `manifest.json`
(`align_max_rel_rotation_deg`, `align_max_tilt_deg`, `align_max_focal_rel`,
`align_max_framing_delta`, `align_reprojection_rel`, `align_reprojection_abs_px`,
`render_min_ssim`, `render_max_mean_abs_diff`, `render_max_large_diff_frac`,
`render_max_worst_block_frac`, `render_max_alpha_mismatch_frac`).

Known regressions: `known_failures.<check> = { "max": x, "reason": "..." }` turns
exactly that check's failure into an `XFAIL` note while its value stays within
`max`; anything else, including a worse value, still fails. The checks are the
metric names in `summary.json` (`align_max_tilt_deg`, `render_mean_abs_diff`, ...).
The runner prints `XPASS` once the check passes again, and the entry must then be
removed.

Timing rules: before each case the gate samples how much CPU other programs
use. Above 30 % it notes a slow result instead of failing it, unless
`--strict-speed`. A slow stage is run twice more and the fastest run
counts. Every run ends with how many timings were really checked, and
warns when none were. Baselines are keyed by CPU model, core count and OS, so a
contributor's machine never compares against the reference machine. A machine with no
baseline gets a note, not a failure.
Never time while cargo builds or another render runs. Record or refresh this
machine's baselines (median of three cold runs; refuses on a busy machine,
and baselines recorded busy are never used as a gate):

```bash
cargo run -p aurastitch-tests --release --bin corpus -- record-timings [--case VV-004]
```

`record-timings` also prints PTGui 12.27's stitch time for each case
(`ptgui_12_27_stitch_s`, measured on the reference machine), so on that
machine it shows the margin over PTGui directly.

## Changing what "correct" means

A change that intentionally moves pixels or geometry fails the gate. That is the
point: accept it deliberately, after looking at the new render.

```bash
cargo run -p aurastitch-tests --release --bin corpus -- accept --case VV-004          # re-align + re-render
cargo run -p aurastitch-tests --release --bin corpus -- accept --case VV-004 --render-only
```

`accept` re-aligns from the frames, merges the new geometry (control points,
camera solution, lens groups, framing) into the case project while keeping its
photometric and output settings, renders the new golden, and records this
machine's timings. Commit the changed `manifest.json`, project and timings in
the same commit as the code change, and say in the message why the output moved.
`accept` records timings too; re-record them with `record-timings` when the
machine was busy. If the export fails, the accepted project and golden stay as
they were.

## Adding a case (e.g. waves + buildings)

1. Put the frames of one panorama in `corpus/incoming/<name>/` (any of
   jpg/tif/dng/heic/raw; one sweep per folder).
2. Import it as a candidate (default settings, fresh align):

   ```bash
   cargo run -p aurastitch-tests --release --bin corpus -- import \
     --from corpus/incoming/<name> --id <Name> --tags waves,buildings,parallax
   ```

3. Look at the result. If you want non-default settings (projection, seams,
   exposure), edit `cases/<Name>/project.aurastitch.json`.
4. `accept --case <Name>` renders the golden and makes the case active.
5. Optional references: put PTGui / Lightroom renders in
   `cases/<Name>/references/` and list them in the case's `references`
   (`kind`, `version`, `file`, `sha256`, `made_by`).

## Current cases

- 15 real sets (`Brava` ... `VV-037`): phone and camera captures as JPEG, TIFF
  and DNG, from two to 25 frames, single and multi-row.
- Three small public samples: `real-boat`, `real-newspaper`, `real-prague`.
- Five sets with waves and buildings (`Waves-*`), phone DNG and TIFF.
  `known_flaws` in the manifest lists what is wrong with their goldens and
  with VV-015: an improvement there should be accepted, not treated as a
  regression. Waves-CoastSun-01 has sun glitter on water and covers the
  spread-keypoint retry (ADR-0050).

References are second opinions, not targets:

- PTGui: 13.10 trial renders with watermarks (their `.pts` projects are
  encrypted), and a PTGui 12.27 render of `real-boat`. More 12.27 references
  can be made with `export-ptgui` and `-stitchnogui`. The manifest's
  `ptgui_12_27_stitch_s` is PTGui 12.27's headless stitch time on the
  reference machine (Apple M1, 8 cores) at the same output size, for comparing
  speed.
- Lightroom Classic 16.1: for the 15 sets and `real-prague`, in the projection
  of our golden. Uncovered canvas is white, not transparent. Slovenia and
  VV-015 have colour casts, and Brava, VV-004, VV-006 and VV-013 are extremely
  stretched towards one end (`made_by` in the manifest says so per file).
- `library-*` (VV-006, VV-008, VV-013, VV-015, Malaga): older merges made with
  Lightroom, Photoshop or PTGui; settings unknown.

`docs/review/tools/ptgui_scorecard.py` measures a golden (or a kept run
render) against the PTGui reference per dimension: registration, framing,
exposure, contrast, holes and sky steps.

## Rights and privacy

The frames of the 15 sets and the wave sets are the maintainer's own captures.
All rights are reserved and they are not published; only the manifest, the
projects and the timings are in the repository. Before any payload is
published:

- choose a licence for the photos;
- remove GPS and other personal metadata (the import check reads GPS tags of
  JPEG and TIFF but not of DNG: `gps_exif: null` means unchecked), and look
  for faces, number plates and private interiors;
- leave out the renders of other programs unless their terms are clear; the
  gate only needs the frames, the projects and the goldens.

The SHA-256 values in the manifest make any host verifiable: `verify` checks a
downloaded payload.
