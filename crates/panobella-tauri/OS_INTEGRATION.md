# Panobella OS integration

This document covers the desktop workflow behavior.

## File associations

- Project files: packaged builds register Panobella project handlers for `.panobella` and `.panobella-project`, and for the earlier `.aurastitch` and `.aurastitch-project`.
- Batch queue files: packaged builds register Panobella batch handlers for `.panobella-batch` (and the earlier `.aurastitch-batch`).
- Panorama outputs: packaged builds advertise the viewer for common local panorama image formats (`.jpg`, `.jpeg`, `.png`, `.tif`, `.tiff`).
- Existing `project.json` files remain openable from the OS with `Open With -> Panobella`; Panobella intentionally does not claim the generic `.json` extension.

Platform notes:

- macOS: Finder associations come from the packaged app bundle metadata; verify both double-click and `Open With` after the app is moved out of quarantine.
- Windows: installer registration is expected to populate Explorer associations for the dedicated Panobella extensions; generic `.json` files should still require explicit `Open With`.
- Linux: desktop-entry MIME registration should cover the dedicated Panobella extensions; if a desktop environment does not honor image-viewer handoff automatically, use `Open With` for panorama outputs.

## Drag and drop behavior

- Dropping image files into the editor imports them immediately.
- Dropping a project file opens it in a new Panobella window.
- Dropping a batch queue file opens it in the Batch Stitcher with per-job status and paths.

## Multi-window and session restore

- Each desktop window runs as its own Panobella process so projects stay isolated.
- Dirty-project close prompts include the project path (or `Untitled project`) before the window closes.
- Recent files track projects, viewer inputs, and batch queues.
- Last-session restore reopens the last known set of windows in a deterministic order when no Panobella window is already active.

## Release QA script

Use this as a reviewer-facing packaged-app smoke script for macOS, Windows, and Linux.

### Test assets

- [ ] Have one packaged Panobella build for the target OS.
- [ ] Have one valid `.panobella` or `.panobella-project` file.
- [ ] Have one existing `project.json` file that is not already associated with Panobella.
- [ ] Have one panorama image (`.jpg`, `.jpeg`, `.png`, `.tif`, or `.tiff`).
- [ ] Have one batch queue file (`.panobella-batch` or known batch-state fixture).
- [ ] Have at least two source images available for drag/drop import.

### Common checks

- [ ] Launch the packaged app directly and confirm the editor opens without a startup error.
- [ ] Double-click the dedicated Panobella project file and confirm it opens in the editor.
- [ ] Use `Open With -> Panobella` on the existing `project.json` file and confirm it opens in the editor.
- [ ] Double-click the panorama output and confirm the standalone viewer opens instead of the editor.
- [ ] In the standalone viewer, confirm drag-to-look, zoom, reset, and fullscreen still work.
- [ ] Drag source images into an empty editor window and confirm they import immediately.
- [ ] Drag a project file into the editor and confirm a new Panobella window opens for that project.
- [ ] Drag a batch queue file into the editor and confirm the Batch Stitcher shows the queue inspector with per-job status/path rows.
- [ ] Open two different projects, modify one so it becomes dirty, close that window, and confirm the prompt names the dirty project path or `Untitled project`.
- [ ] Leave at least two Panobella windows open, quit the app, relaunch it, and confirm the same set of windows restores in the same order.
- [ ] After restore, confirm viewer windows still reopen in viewer mode and project windows still reopen in editor mode.

### macOS checks

- [ ] Move the packaged app out of quarantine or perform the normal first-run approval flow before testing associations.
- [ ] In Finder, confirm double-clicking the dedicated Panobella project file opens Panobella without showing a bundle-id or permission warning.
- [ ] In Finder, confirm `Open With -> Panobella` works for `project.json`.
- [ ] In Finder, confirm panorama images hand off to the standalone viewer build path, not the editor shell.
- [ ] Confirm fullscreen works from the standalone viewer under the packaged macOS app.

### Windows checks

- [ ] Install using the normal packaged Windows flow and confirm Explorer shows Panobella for the dedicated project/batch extensions.
- [ ] Confirm double-click on the dedicated Panobella project file opens the editor.
- [ ] Confirm `Open With -> Panobella` works for `project.json` and does not claim generic `.json` globally unless explicitly chosen.
- [ ] Confirm panorama image association opens the standalone viewer path.
- [ ] Confirm drag/drop from Explorer into the packaged app works for images, projects, and batch files.

### Linux checks

- [ ] Install the packaged build with the intended desktop-entry flow for the distro/desktop under test.
- [ ] Confirm the desktop environment recognizes the dedicated Panobella project extension from the installed package metadata.
- [ ] Confirm `Open With -> Panobella` works for `project.json`.
- [ ] Confirm panorama image launch reaches the standalone viewer path; if the desktop environment does not auto-associate the image type, verify the same via `Open With`.
- [ ] Confirm drag/drop from the desktop file manager into the packaged app works for images, projects, and batch files.

### Failure capture

- [ ] If any check fails, record the OS version, package type, desktop environment/shell, exact step, and whether the failure was launch-routing, drag/drop, restore, or viewer-specific.
- [ ] Attach a screenshot or screen recording for shell-association failures when possible.
- [ ] Attach the exact test file names/paths used for the failed step.

## CI-covered subset

- Rust unit tests cover launch-argument parsing, path classification, batch queue summaries, and session-restore planning.
- Vitest covers editor drag/drop routing, standalone viewer behavior, and viewer runtime interaction basics.

## WebKitGTK QA (Linux)

WebKitGTK is the largest known risk of the Tauri choice; its quality varies by
distro and version. The automated counterpart is the `webkitgtk-smoke` CI job
(xvfb launch + screenshot evidence on two Ubuntu generations). Run this manual
section on real hardware before each Linux release:

- [ ] Fractional HiDPI: GNOME at 125% and 150% — sidebar/toolbar chrome stays crisp, no double-sized or blurry panels, and the Panorama Editor canvas hit-testing (pan/zoom gestures) lands on the cursor.
- [ ] IME: type CJK text via ibus into the Lens Settings focal-length field and the CP loupe — commit works, no double-input, no dead keys.
- [ ] Drag-drop: drag images, a project file, and a batch file from Files (Nautilus) into the window; routing matches the "Drag and drop behavior" section above.
- [ ] Canvas latency: open the Panorama Editor on a >12-image project; pan/zoom stays interactive (the live WebGL2 renderer falls back to engine frames if the webview has no WebGL2 — the GPU-live badge shows which path is active; verify both).
- [ ] Monitor ICC: open a project whose output differs visibly from the source on a wide-gamut monitor; the `monitor_preview` handoff matches the exported file's tone in the standalone viewer.

Known WebKitGTK fallback environment variables (set for a session, don't ship
them as defaults):

| Variable                            | When to use                                                                                                               |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
| `WEBKIT_DISABLE_DMABUF_RENDERER=1`  | Blank or black webview content, or corrupted compositing on NVIDIA/driver combinations (the most common modern breakage). |
| `WEBKIT_DISABLE_COMPOSITING_MODE=1` | Older stacks where the DMABUF flag alone doesn't help; disables accelerated compositing entirely (slower scrolling).      |
| `WEBKIT_FORCE_SANDBOX=0`            | Containers/CI without user namespaces; never on a user machine.                                                           |

## Linux distribution policy

- **Supported** (release-gating): Ubuntu 24.04 LTS, current Fedora, current
  rolling releases (Arch/openSUSE Tumbleweed) — distro `libwebkit2gtk-4.1-0`
  is the runtime dependency, so security updates ride the distro. This is the
  rationale for the Tauri model on Linux and for the packaging shape.
- **Best-effort** (no gating): Ubuntu 22.04 (verify `libwebkit2gtk-4.1-0`
  availability — tracked by the jammy leg of the `webkitgtk-smoke` job),
  Debian stable (usually fine), older LTS point releases.
- **Packaging shape**: `.deb`, `.rpm`, and `AppImage` (for both `x86_64` and
  `arm64`, built on Ubuntu 22.04 runners). `.deb`/`.rpm` keep WebKitGTK supplied
  by the distro; `AppImage` is also built for convenience on distributions
  without matching packages, though bundling WebKitGTK carries higher JIT and
  sandbox fragility.
- **Install surface**: the deb/rpm declare `libwebkit2gtk-4.1-0` (plus the
  GTK3 stack) as dependencies; desktop-entry MIME registration covers the
  dedicated Panobella extensions per the file-associations section above.
