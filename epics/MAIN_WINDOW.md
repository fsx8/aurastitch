# The Picture window

Outcome: one main window in which the panorama itself is the workplace. It
replaces the sidebar with 13 panels, the separate Panorama Editor window and
the Simple/Advanced switch.

**State (2026-12-28).** Slices 1 to 6 are done. Of slice 7 the first commit is
done: the Picture window is the default. Left: its second commit, which removes
the old window (waits for the owner), and slice 8 (a folder with several
panoramas).

Paths are relative to the desktop app folder. `core/`, `pipeline/`,
`project/`, `batch/` and `tests/` stand for the sibling crates of those names.
"Today" was read in the code on 2026-12-27, not measured, unless it says so.

## 1. The window and its rules

```
+--------------------------------------------------------------------------+
| name, n photos   [Frame][Photos][Points][Seams][Masks]   undo redo Export |
+---------------------------------------------------------+----------------+
|                                                         | column of the  |
|   stage: the panorama, live                             | mode (320 px)  |
|                                                         | --             |
|                                                         | Colour and tone|
+---------------------------------------------------------+ Blending       |
| photo strip   +   |  "All 6 photos connected, 2.9 px"   | Alignment      |
+---------------------------------------------------------+ Lens and camera|
                                                          +----------------+
```

Why: fixing a panorama starts with seeing something wrong at a place, so the
shortest way is to click that place. The mode only decides what a click means.

| Mode | Stage shows | Click | Drag | Column |
|---|---|---|---|---|
| Frame (start) | whole canvas, outside of the crop dimmed | nothing | crop edge or corner: resize; inside: move crop; outside: turn the view (yaw, pitch) | Projection, Horizon, Crop |
| Photos | outlines and numbers | select photo; Shift/Cmd adds | selected photo: move its pose; empty: pan | selected photo: pose, exposure, white balance, include, lens group |
| Points | photos as nodes, lines between connected pairs, coloured by error | line: open the pair; point: select | pair view: move a point | worst pairs, points of the pair, "Remove bad points and align again" |
| Seams | seam lines over the blended picture | a spot: list of photos that cover it, click one to use it there | paints a larger spot, then the same list | seam placement, spot size, own marks, "Remove all" |
| Masks | the selected photo, flat, with its mask; a switch shows the panorama | paints one dab | paint on the photo | hide/keep/erase, size, hardness, fill, copy, load, save |

**Column.** The four rows at the bottom open a deeper group in place of the
mode column; Esc or the back arrow returns. Export does the same. Every group
says in words what was decided ("Levelled automatically"). Once the user has
changed it: "Changed by you" and a "Back to automatic" button (one undo step).

**Keyboard.** `1`-`5` modes; `Cmd+E` export; `Cmd+Z`, `Shift+Cmd+Z`; `Esc`
closes the innermost thing (chooser, pair view, group, export); `Delete`
removes the selected point or photo; `Space`+drag pans; `Cmd+=`, `Cmd+-`,
`Cmd+0` zoom and fit; left/right in the strip changes the photo. Ctrl replaces
Cmd elsewhere. On the stage, Tab reaches crop edges, photos, lines or, in Seams
and Masks, a cursor: arrows move by 1 % of the view (Shift: 0.1 %), Enter does
what a click does, Space held paints. Single keys are ignored in text fields.
Old shortcuts keep working through the existing keymap; `Cmd+Shift+C` stays as
a second key for Export.

**Undo.** One gesture = one step, because every command already takes one
snapshot. Sliders commit on release. View changes (zoom, pan, mode) are never
undo steps. Adding photos and the alignment that follows are two steps.
Undo during alignment cancels it and then undoes.

**When work starts.**
- *Alignment* starts when photos are added and at least two are included; by
  itself in no other case. Further drops within 500 ms join the same run; a
  later drop cancels the run and starts again with all photos. Opening a
  project never aligns.
- *After a change that makes the solution old* (points, poses, lens, or
  including a photo that has no position; leaving a photo out and taking it
  back keep the positions) the status line says "Positions are out of date" with "Align
  again". Nothing is blocked, except that Export aligns first and says so.
- *Preview:* the live renderer answers at once. An engine frame follows 400 ms
  after the last change. Never while a gesture is running.
- *Spinner:* only after 300 ms; progress text names the step.

**Cancel.** Esc or the button in the status line, for align, search and export.
The project stays as before the run. While aligning, the stage shows the photos
side by side; all controls that edit the project are disabled except undo and
adding photos, because a changed project makes the backend throw the result
away (`persist_align_solution_to_session`).

**A photo does not connect.** The others are placed and shown. A card at the
stage names the photo and the reason, with "Search more closely", "Set points
myself", "Leave it out". Export stays possible and says "5 of 6 photos".

**Old projects** open as saved, with their stored solution, framing and
points. A setting that no control shows keeps working and is listed in its
group as "Changed by you: <name>", with "Back to automatic". The base is
`collectHiddenAdvancedIndicators` in `src/uiMode.ts`. Only the settings in
section 3 marked "listed" need this.

**Planar mosaics, stereo, rigs, dual fisheye** stay supported: Alignment has
the mode; their settings appear there once the project uses them.

## 2. State and commands

**Stays:** the backend session (`SessionState`: one project, 50 undo
snapshots), `projectState` and jobs in `src/app/store.tsx`, all command names,
`PeCanvas`, `PeEngine` and `src/workbench/renderer/`, `useRenderExtras`,
`useCoalescedSlider`, `useMaskStrokeSession`, `seamTool.ts`, the keymap and
`menuTree.ts` with its native twin in `src-tauri/src/app_runtime.rs`.

**New:** folder `src/workbench/picture/`:

```
PictureWindow.tsx     frame, title bar, column host
pictureState.ts       mode, group, selected photos/point, brush; own zustand store, not saved
registry.ts           one line per mode and group: id, title, lazy component, stage tool, overlay
stage/                PictureStage.tsx around PeCanvas, viewport.ts, keyboardCursor.ts
strip/  status/       photo strip, status line, problem card
frame/ photos/ points/ seams/ masks/      one mode each, with its own css file
groups/colour/ blending/ alignment/ lens/ one group each
groups/GroupHeader.tsx, changed.ts        "Changed by you", "Back to automatic"
export/
```

A mode or group touches only its folder and its line in `registry.ts`. The
commit functions now inside `PanoramaEditorWindow.tsx` move to
`src/workbench/panoramaEditor/useEditorCommits.ts`, used by both windows.

**Replaced:** `tab` and `UiModeTabId`, `ui_mode`, `layout.sidebar`,
`layout.cp_table`, the `panorama_editor` window entry, `StaleSolutionGate`
(status line instead), `JobProgressDialog` for alignment (status line).

**Switch:** `PreferencesV1.classic_window: bool`, serde default false (the
Picture window), in
`src-tauri/src/settings.rs` and `src/app/types/preferences.ts`; `AppShell`
renders `PictureWindow` or `MainShell`, never both (both would set
`window.__peEngine`). In the browser harness: `?window=picture`, with
`scene=start|loose|aligning|finished|problem`, `view=<mode>`, `photos=<n>` and
`language=`. `mode=` was taken by the harness itself.

### Two faults the new window would inherit

1. *Stage geometry.* The live canvas maps the whole base canvas onto the whole
   element, whatever the proportions of either (`u_view_zoom`, `u_view_pan` in
   `core/Renderer.ts`). The engine frame lies over it with `contain` and shows
   only the crop. With automatic framing the base is often much larger than
   the crop (up to 65,536 px wide). Needed: `stage/viewport.ts` computes a fit
   (separate x and y scale; `u_view_zoom` is already a vec2) that shows the
   crop plus 6 % margin, or in Frame the crop plus up to 50 %; hit tests,
   overlays and the engine frame use the same transform. The engine frame is
   then shown at any zoom and pan, not only at the identity view; it is hidden
   while the view is rotated.
2. *Points.* The desktop alignment keeps the camera solution but not the
   matched points, so `cp_list` is empty afterwards. The command line keeps
   them.

### Backend: existing commands to use

| For | Commands |
|---|---|
| photos | `project_add_images`, `project_remove_images`, `project_reorder_images`, `project_set_images_enabled`, `project_set_image_pose`, `project_set_image_photometric`, `project_set_image_wb_offsets`, `project_set_image_camera_override` |
| frame | `editor_set_projection`, `editor_set_projection_compression`, `editor_set_rectilinear_hfov`, `editor_set_rotation`, `editor_set_crop_rect`, `editor_reset_crop`, `editor_auto_crop`, `editor_set_output_size` |
| points | `cp_list`, `cp_add`, `cp_delete`, `cp_delete_all`, `optimizer_run` |
| seams, masks | `seam_constraint_*`, `mask_*` |
| settings | `project_set_photometric`, `project_set_optimize`, `project_lens_*` |
| pictures | `editor_render_preview`, `editor_get_render_extras`, `load_image_preview_by_id`, `sample_pixel_color`, `detail_view_render` |
| jobs | `job_start_align`, `job_start_create`, `job_cancel`, `job_get`, event `panobella://job` (the renaming may change it) |

### Backend: missing (all in slice 2)

Every new command is registered in `app_runtime.rs`, classified in
`src-tauri/src/ipc.rs` and mocked in `src/profile/`.

| Need | Where | Contract |
|---|---|---|
| Keep matched points | `pipeline/src/alignment_stage.rs`, `lib.rs` (`PreviewResult`), `src-tauri/src/commands/jobs.rs` | align and Optimize store them as V1 points with ids `auto_<n>` (as the command line does) before `build_camera_solution_with_placement`, because they are part of its hash |
| Align with points present | `commands/jobs.rs`, new `pipeline/src/auto_align.rs` | stored points switch automatic matching off (`compute_observations_graph_inner`), so the job itself must match: pairs with a new photo get new points, pairs of already placed photos keep theirs, so removed points do not return. `job_start_align {fresh: true}` drops all `auto_<n>` points first; other ids are never dropped |
| Excluded photos | `project/src/index_remap.rs`, `camera_solution.rs`, `src-tauri/src/services/session.rs`, `commands/jobs.rs` | a solution covers the included photos. `project_enabled_only` checks freshness on the full project, then remaps the poses and stamps the hash for the smaller one. With all photos included the hash must not change. (Built so that it never changes: ADR-0063) |
| Photos that do not connect | `project/src/project.rs` (`ProjectImageV1`), `core/src/alignment/pipeline.rs`, `commands/jobs.rs` | place the largest connected group (at least two photos, mean error under 10 px; on a tie the one with the first photo). The others get `enabled = false` and the new optional field `unplaced: "no_overlap" \| "few_points" \| "blurred"`. This replaces `verified_isolated_source`. Each later align tries them again (`Leave it out` ends that); when none connect, the job fails and changes nothing. The job succeeds and its result has `unplaced: [{image_id, reason, best_pair, points}]`. The card reads the project, so it survives saving and undo |
| Leave it out / take it back | `commands/project_properties.rs` | `project_set_images_enabled` and `project_set_image_enabled` clear `unplaced` |
| Search more closely | `core/src/alignment/closer_search.rs`, `pipeline/`, `commands/jobs.rs` | `job_start_closer_search {image_id}`: detect that photo and its possible neighbours with twice the keypoints, spread evenly (`KeypointSelection::SpatiallyEven`), match against all placed photos, normal acceptance gates, then solve; without a match the normal steps once more against every photo (more keypoints also give more look-alikes). Job kind `closer_search`; result `{connected, points, best_pair, mean_reprojection_error_px}`. Not connected: the project stays as it is. Never loosens a gate |
| Clean-edge crop | `core/src/panorama.rs` | `clean_crop_rect_from_rgba8_alpha(rgba, w, h, aspect) -> Option<CropRect>`: largest rectangle without a transparent pixel, linear in the pixels (histogram method); with an aspect, the largest of that shape. `editor_auto_crop {fit: "all" \| "clean", aspect: [w, h] \| null}`; no arguments = as today. "all" with a shape: the smallest of that shape around everything, inside the canvas. Rounded inwards when scaling up; nothing clean = an error, project unchanged |
| Frame again automatically | `commands/editor.rs` | `editor_reframe {parts: ["projection", "horizon", "crop"]}` applies `compute_optimal_output` from the stored solution; `apply_align_framing_to_session` shares the code (`src-tauri/src/services/framing.rs`). One undo step; without a current solution an error. "projection" = projection, canvas and direction; "horizon" = pitch and roll (0 in a projection the automatic one would not choose); "crop" = the automatic crop, or in a view of the user what the photos cover there. When the view changes, an existing crop follows |
| Which photos cover a spot | `commands/seam_spots.rs` | `seam_spot_candidates {x, y, radius}` in base pixels, fetched with `appPreviewImages`: `{current, image_ids, urls}`, best first, at most 8, with a 160 px crop each (transparent where the photo ends). A photo counts from half of the spot on. `current` = owner in the seam map, null while no solved seams belong to the project as it is. Without a current solution an error |
| Use another photo at a spot | none | one dab through `seam_constraint_apply_stroke` |
| Large canvases | `commands/seam_constraints.rs` | strokes fail above 64 megapixels of base canvas, which automatic framing can exceed, and an empty raster is allocated at base size. Author the raster at no more than 16 megapixels; loading already scales it. Existing larger rasters keep their size. Strokes stay in canvas pixels; the brush limit of 512 px counts on the raster, so it is larger on a large canvas. `seam_constraint_get_overlay` reports the size of the base canvas, over which its picture is stretched |
| Remove several points | `commands/control_points.rs` | `cp_delete_many {indices}`, one undo step; all indices from the same list, one out of range removes nothing |
| Defaults to go back to | `commands/project_lifecycle.rs` | `project_defaults`: the blank project a new session starts with |
| Cancel and progress in matching | `core/src/alignment/pipeline.rs`, `pipeline/src/auto_align.rs` | a cancel flag and a callback `(step, done, total)` checked per photo and per pair; job message `load 2/6`, `detect 3/6`, `match 4/15`; `picture/status/alignSteps.ts` puts them into words, `backendErrorText` in `src/app/jobTexts.ts` translates errors |

Not planned: dragging a loose photo to a rough place and matching from there.
"Set points myself" covers it; add it if closer search fails often.

## 3. Where everything goes

"Gone" means removed on purpose; the reason follows.

### Panels

| Panel | New place |
|---|---|
| Project Assistant | empty stage (drop area, Open, recent projects), status line, problem card. Grid assistant: Tools menu |
| Source Images | strip and Photos. The table with filters, sorting and bulk editing: "All photos" in Photos, over the stage. Brackets and exposure groups: there too |
| Lens Settings | Lens and camera: type, focal length, crop factor, lens groups, profiles, calibration. Gone: shear, mirror, the grid of single parameters, portrait switches (disabled dummies) |
| Crop | Frame. Gone: the per-photo strip (does nothing; the engine has one crop for the panorama) |
| Mask | Masks, all functions and the keys R G E D F K L |
| Image Parameters | Photos: pose, exposure and white balance of the selected photo; the table is part of "All photos". Response curve of a photo: Lens and camera. Gone: flare column (disabled) |
| Control Points | Points. Pair view = today's two panes with loupe, contrast, linked scrolling, automatic partner point. Generate, clean up: its menu. Gone: line types (disabled) |
| Optimizer | Alignment: what is solved, per photo; "Align again"; the report |
| Exposure | Colour and tone: matching, vignetting, response curve, HDR, RAW preprocessing. Seam placement: Seams. Deghosting: Blending |
| Project Settings | Alignment: placement from metadata, levelling, rig, stereo, viewpoint. Gone: read-only check boxes |
| Preview | gone: the picture is the preview. Output size: Export |
| Metadata | Export, "File details" |
| Create Panorama | Export: format (JPEG first), size, quality, place, layers, blend planes, colour profile, QTVR, PSD |

### Panorama Editor

| Tool | New place |
|---|---|
| Select, warped photos | Photos |
| Pan | Space+drag, wheel, trackpad in every mode |
| Roll, level, centre, automatic centre, reset view, numerical transform | Frame, Horizon. "Level" there runs `editor_reframe {horizon}`; today's button only sets roll to 0 |
| Projection, field of view, compression, presets | Frame, Projection: Flat, Vedutismo, Cylinder, Sphere as pictures, all others in a list; parameters below |
| Crop, automatic crop | Frame, Crop: Clean edges, Everything, Free; shape |
| Zoom, grid, info, preview mode (display/HDR), GPU note | View menu |
| Seams, seam tool | Seams |
| Blend wires (`grid_inspect`) | View menu |
| Mask brush, mask suggestions, exclusion rectangles | Masks |
| Layers (hide photos in the view) | eye on the strip tile, view only |
| Annotations | View menu, "Notes"; layer over the stage |
| Colour sampler | Colour and tone, "Pick a grey" and value readout |
| Blender, exposure compensation, exposure fusion | Blending |
| White balance, tone mapping, post process | Colour and tone |
| Parallax planes | Alignment, shown once the project uses them or from its menu |
| Detail Viewer | View menu, "Detail at full resolution"; stays its own window, because its size and position are independent of the view |

### Menus, dialogs, windows

| Today | New place |
|---|---|
| File, Edit, Help | unchanged; `Export PTGui project`, templates, recipes and recovery stay in File |
| View | plus modes, notes, grid, info; minus sidebar |
| Images, Control Points, Project | merged into `Photos` and `Points`; every command stays also in the command palette |
| Tools | Batch Stitcher, Batch Builder, grid assistant, external tools, hooks, plugins, metadata fix, diagnostics, job history, cache |
| Window list of tools | only windows that exist |
| Lens and camera database | Lens and camera, and Tools |
| Control points table dock | Points: "All points", over the stage |
| Preferences, command palette, shortcuts, About, recovery | unchanged; Preferences loses Simple/Advanced |
| Planar suggestion banner | card at the stage, same look as the problem card |
| "Keep existing alignment?" question | gone: old positions and points are always kept; "Align everything anew" is in Alignment |
| Simple/Advanced and its warning | gone: nothing is hidden any more |
| Stale solution dialog | gone: status line |

Listed only ("Changed by you: …", no control): retouch patches (no interface
today either), local warp, feather radius, seam precision, seam start method,
min-cut band, sequence lock, OCIO config. None has a control today. Reason: rare, and the command line and project file set them.

## 4. Slices

Rules for all: strings through `tr`, in en, es and fr; new commands are not
invented here (slice 2 has them); at the end `pnpm run check`, `pnpm test`,
`pnpm e2e`; no new accessibility warning. Slices that touch Rust also run
workspace clippy and tests.

Order: 1 and 2 at the same time; then 3, 4, 5 and 6 at the same time; then 7;
then 8.

**1. Shell, stage and Frame, behind the switch**
Files: `src/workbench/picture/` (all but the later folders), `AppShell.tsx`,
`useProjectDropHandling.ts`, `useEditorCommits.ts`,
`renderer/PeEngine.ts`, `PeOverlays.ts`, `core/`, `PeCanvas.tsx`,
`settings.rs`, `app/types/preferences.ts`, `src/profile/runtime.ts` (harness
parameters), `src/refactorGuardrails.test.ts`.
- Viewport first (section 2, fault 1), as its own commit; the old window must
  keep its look. Then crop handles for every projection: eight handles and
  Tab, sizes from the shared transform.
- Shell, strip (add, reorder, include, select), status line, alignment on
  drop, cancel, all rows of Frame. Modes and groups without content yet open
  the old panel in the column's place through `registry.ts`, so nothing is
  missing with the switch on. Export opens the old Create panel likewise.
- Clean edges are computed in the frontend from the photo outlines, so that they
  follow a drag; masks and lens profiles do not count there. The command of
  slice 2 replaces it where the exact result matters (export).
- The first alignment crops to clean edges in the undo step of its framing. A
  choice of projection and the crop it brings are one undo step. "Clean edges"
  stays true when photos are left out, taken back or aligned again.
- Colour and Blending both show the old Exposure panel. What is left of the
  Panorama Editor (layers, notes, colour sampler, grid, parallax planes) comes
  back with slices 6 and 7; until then it is in the old window.
- Done: with the switch on, drop six photos, see the panorama, change
  projection, horizon and crop, export. With it off, nothing has changed.
- Tests: unit tests of `viewport.ts` (fit, round trip of points, crop on a
  65,536 px base, for every projection); drop and cancel rules with fake
  timers; the "no React commit per pointer move" test for the new stage;
  e2e `picture-frame.spec.ts`; screenshots at 1280x800 and 1000x700, dark and
  light; `pnpm run test:gl-parity`.

**2. Backend for the new window**
Files: only the Rust files of the table in section 2, plus `ipc.rs`,
`app_runtime.rs`, `src/profile/mutations.ts` and `mockResponses.ts`,
`src/app/types/`. Not `settings.rs`.
- Commits: points and excluded photos; unplaced photos; closer search;
  cancel and progress; clean crop and reframe; seams and `cp_delete_many`.
  "Back to level" and "Back to automatic" in `frame/` use `editor_reframe`; the
  crop that follows is the one of slice 1, in the same undo step.
- Done: align, save, open and preview do no second solve (check the solver
  log), also with one photo excluded; `cp_list` returns the points.
- Tests: Rust tests for each contract; a project written before this change
  opens with a fresh solution (keep one as a fixture); add a photo after
  removing a point and the point stays away; the real-photo sets
  (`real-boat`, `real-boat-fullres`, `real-library`, `real-lookout`) and the
  corpus unchanged. An ADR for "a solution covers the included photos" and
  "the desktop keeps matched points".

**3. Photos and the problem card**
Files: `picture/photos/`, `picture/status/ProblemCard.tsx`. Moves
`SourceImagesPanel` parts and the `ImageParametersPanel` table into "All
photos".
- Done: every Source Images and Image Parameters function of section 3 works;
  a set with one loose photo shows the card and all three ways out work.
- Tests: the two panels' existing tests, ported; card for each reason; e2e
  with a mock project that has a loose photo.
- Built differently from the first plan: the exposure of a photo is its final
  brightness and replaces the matched one, so there is "Back to automatic"
  (`exposure_automatic` of `project_set_image_photometric`). A higher kelvin
  offset makes a photo cooler; Warmth counts the other way. The closer search
  does not lock the window (`status/closerSearch.ts`). In Frame and Photos the
  picture leaves room at the right for loose photos, so that none covers a
  handle of the crop.
- Left for slice 6: the response curve of a single photo has no place in this
  window until "Lens and camera" gets it.

**4. Points**
Files: `picture/points/`. The pair panes move out of `ControlPointsPanel.tsx`
into `points/PairView.tsx`; the old panel imports them until slice 7.
- "Remove bad points" selects those above max(3 x median, 5 px), shows the
  number before it acts, never takes a pair below 5 points.
- Done: three clicks from the finished picture to a new alignment without
  the bad points. Tests: ported panel tests, the selection rule, e2e.

**5. Seams and Masks**
Files: `picture/seams/`, `picture/masks/`, `stage/keyboardCursor.ts`.
- Uses `evaluateSeamToolGuard`; when seams are off or simple, one button turns
  on the optimum seams instead of an error. The chooser draws its pictures
  from the photos on the graphics card, at once, with the rule of
  `seam_spot_candidates` (`seams/spot.ts`). The command itself is only asked
  where those are too coarse for a small spot, or without WebGL. After a choice
  the spot shows the new photo at once (live overlay), the engine frame
  follows.
- A mask belongs to one photo and reaches beyond what the panorama uses of it,
  so it is painted on the flat photo, not on the panorama. The strokes on
  screen use the arithmetic of the backend; the stored mask is only read when
  something else has changed it. Choosing nothing in the strip is not possible
  in Masks.
- "Fill" fills an outline that was painted before, not similar colors.
- Done: a person is swapped in three clicks and undone in one; the same with
  the keyboard only. Tests: ported `PeSeam.interactions`, `mask-brush`,
  `mask-load-save`; guard cases; keyboard e2e.

**6. Deeper groups and Export**
Files: `picture/groups/`, `picture/export/`, `src/app/store.tsx` (export
default `jpeg`; only this slice touches it).
- Reuses the contents of `PeSections`, `PePhotometricSections`,
  `panels/exposure/`, `panels/lensSettings/`, `OptimizerPanel`,
  `ProjectSettingsPanel`, `CreatePanoramaPanel`, `MetadataPanel`: move the
  inner parts, let the old panels import them.
- `changed.ts`: per group a pure function (project, defaults) -> list of
  changes, and the patch that takes them back. Defaults come from
  `for_new_capture`, not from serde defaults: slice 2 adds the read-only
  command `project_defaults` that returns a blank project (`blank_project`).
- Done: every row of section 3 has its place; a saved export choice wins over
  the JPEG default; transparent edges with JPEG are filled and it says so.
- Tests: `changed.ts` for each field; export arguments for every format equal
  to those of the old panel; ported panel tests.

If one agent is too slow for 6, split it at Export; the files do not overlap.

**7. The new window becomes the only one**
Two commits. First: switch on by default, menus and native twin, help pages,
docs, all e2e specs and screenshots on the new window. Second, after the owner
has used it for some days: delete `MainShell`, `SidebarNav`, `PanelHost`,
`MainToolbar`, `panels.ts`, the 13 panel files, `PanoramaEditorWindow`,
`PeSections`, `ControlPointsTableDock`, `StaleSolutionGate`,
`useUiModeGate`, `usePersistUiMode`, `uiMode.ts`, the preference, unused CSS,
strings and icons. `normalizeUiTabId` links (`?tab=`) map to a mode or group.
`settings.rs` must still read files with the old fields.
- Done: no import of the deleted files; no unused key in the locale files; the
  table of section 3 checked row by row in the running app; the README picture
  can be made. Tests: everything, plus the app built and started on macOS and
  Linux (WebKit differs from the Chrome used in e2e).

- First commit done. The native menu is built per window
  (`app_runtime::build_app_menu`); `menuTree.ts` stays the menu of the panels.
  The e2e specs of the panels stay on the panels until they are deleted.

**8. A folder with several panoramas**
Files: `picture/folder/`, `src-tauri/src/commands/batch_builder.rs`,
`batch/src/`.
- Drop a folder: `batch_builder_detect_groups` in content mode (pause between
  shots) shows the groups; photos can be moved between them; the list says
  "sorted by capture time". "Export all" writes projects with
  `use_empty_template` and starts the queue. A row shows waiting, running,
  done, problem; a problem row opens its project in this window.
- `run_align_before` is only a stored hint today: the runner needs the align
  step of slice 2, so that a loose photo is reported and not exported in
  silence. Give each row a small picture of its result.
- One project per window stays: a true multi-project session would change
  undo, autosave and every command, and the list does not need it.
- Done: folder with six panoramas to six files in three steps. Tests: groups,
  moved photos, a job with a loose photo, cancel, name clashes; e2e.

## 5. Look

- **Tokens:** only `--pt-*` from `src/workbench/theme.css`, mirrored in
  `tokens.ts`. The greys are already neutral; keep them. One accent, only
  for selection, focus, links and the Export button: the blue of the logo, with
  its steps for dark and light in `theme.css`, text on it is `--pt-on-accent`.
  No violet anywhere; `src/a11y/hue.test.ts` checks it. Remove what still tints
  or bypasses the tokens: `--pt-selection-soft` as a fill behind text or large
  areas (use `--pt-bg-field` plus an accent edge), the bluish `#9aa4ad` and `#d7dde2`
  in `theme.css`, daisyUI and `as-*` classes in everything that is moved. No
  checkerboard behind the stage: plain `--pt-canvas-bg`.
- **Components:** `PtButton`, `PtCheckbox`, `PtDropdown`, `PtField`,
  `PtNumberField`, `PtDisclosure`, `PtSectionHeader`, `PtAlert`,
  `InlineWarning`, icons from `icons/index.tsx`. New: segmented control,
  slider with number field, group header, card. Values that only exist at run
  time (viewport, strip) need `style=`: add those files to the allow list in
  `refactorGuardrails.test.ts` with a reason.
- **Sizes:** 13 px text, 28 px controls, 48 px title bar, 92 px strip; column
  288 px, 264 px below 1100 px width; 46 px around the framed picture. Usable at 1000x700, the start size.
- **Theme:** dark or light, by default as the system has it. The window opens
  in the right one.
- **Both themes** and `prefers-reduced-motion`; no transition above 150 ms.
- **Accessibility:** `pnpm run lint` prints 43 warnings today, 24 of them
  `jsx-a11y` and 19 about e2e tests. New files: none. Slice 7 removes the rest
  with the old files or fixes them, then sets the `jsx-a11y` rules in
  `vite.config.ts` to `error`. Modes are a radio group, not tabs of a form;
  the strip is a listbox; the status line is `role="status"`; the stage has a
  name and says what the cursor is on. Contrast 4.5:1 for text, 3:1 for marks,
  also over photos (dark edge around every line and number); never colour
  alone. Focus goes back to the opener when something closes.
- **Texts:** English is the key (`pnpm run i18n:extract`), Spanish and French
  by hand in the same commit. Plain words: "Flat", "Turn", "Clean edges", not
  "rectilinear", "yaw", "inner crop"; the exact term goes in the tooltip.
  Backend codes, never backend sentences. Allow 35 % more length. Slices 3-6
  all add keys to three JSON files: on a conflict keep both sides, then
  extract again.

## 6. Speed

On an Apple M1, release build, six photos of 12 megapixels and a set of 50.

| What | Target | How to check |
|---|---|---|
| frame while dragging or zooming | 95 % under 16 ms with 6 photos, under 33 ms with 50 | `PeEngine` renderer `stats.lastFrameMs` plus frame gaps from `requestAnimationFrame`, 300 scripted pointer moves, in the app's own web view |
| React commits per pointer move | 0 | instrumented test, in CI |
| click on a mode or group | under 100 ms to the drawn column | `performance.measure` in the harness |
| photos dropped to photos visible | under 1 s for 6, under 3 s for 50 | same |
| dropped to aligned picture | under 5 s for 6 | same, cold cache |
| engine frame after a change | under 1.5 s at 2048 px, solution fresh | job and preview log |
| cancel to idle | under 500 ms | slice 2 test with a slow set |
| start to usable empty window | not slower than before slice 1 (measure first, median of 5) | time from process start to the first `requestAnimationFrame` with the drop area |
| graphics memory for photos | at most 1 GiB, as today | `textures.ts` budget test |

The targets are goals, not measurements. Slice 1 records today's numbers in its
commit message; a slice may not make one worse by more than 10 %. Time in CI is
not stable, so only counts are tested there. Images load at 512 px first, then
2048 px; the strip uses the 512 px ones.

## 7. Risks and decisions

| Risk | Answer |
|---|---|
| **Slice 2 changes what counts as a fresh solution.** A mistake solves old projects again and moves their framing | same hash when all photos are included; old projects as fixtures; corpus before pushing |
| Stored points give a different solve than automatic matching when the user aligns again | the solution is reused until something changes; compare both on the real sets, accept under 0.2 px difference in mean error |
| The new viewport breaks hit tests or seam strokes in wrapping projections | first commit of slice 1, one shared transform, parity gate |
| Live picture and engine frame differ in colour and seams, visible as a jump | 150 ms fade; same extras; look at it on three real sets |
| WebKit on Linux is slow or lacks WebGL2 | the engine-frame fallback stays and must work in all modes: click and drag act, the picture follows after release |
| 50 or more photos in the strip | virtual list, grouped by row from the solved pitch |
| Two windows to care for between slices 1 and 7 | shared inner parts, no new features in the old one |

Decided here:
- Placed photos are shown even if one is loose: a result with a gap explains
  more than an error.
- Loose photos are excluded in the project, not only in the view: preview,
  export and command line then agree.
- Seam marks have no list with single entries: they are one raster. Undo,
  eraser and "Remove all" are enough.
- Export during old positions aligns first: a wrong file is worse than a wait.
- The switch is a preference, not a build flag: both windows stay tested.

Open: before the second commit of slice 7 the owner says that the old window can
go.

When this ships, move sections 1 and 2 to `docs/`, the decisions to
`DECISIONS.md`, and delete this file.
