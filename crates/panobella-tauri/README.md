# Panobella Tauri App

Tauri v2 + React desktop app. The React frontend talks to a Tauri backend (`src-tauri/`) that calls into the Panobella crates via typed IPC commands.

## Dev

Needs Node 26 (`.nvmrc`) and pnpm 12.

```bash
cd crates/panobella-tauri
pnpm install
pnpm tauri dev
```

On macOS, run `bash setup_env.sh` from the repo root first to install native dependencies used across the workspace.

`pnpm tauri dev` starts the Vite dev server automatically. For normal desktop development, do not start `pnpm run dev` separately.

## Browser Dev Harness

For frontend-only work, you can open the app in a normal browser with a mocked desktop runtime:

```bash
cd crates/panobella-tauri
pnpm install
pnpm run browser:dev
```

This opens the Vite dev server directly to:

```text
http://127.0.0.1:1420/?mode=browser-mock&tab=source_images
```

You can switch the initial tab by editing the `tab=` query parameter in the URL.

Use this mode when you want Chrome DevTools, Chrome MCP, or Playwright MCP to inspect and debug the React UI in a normal browser. It exists to support frontend development without launching the Tauri shell every time.

This browser harness is for UI development and browser-based inspection with canned data. It is not the same as a supported browser product runtime:

- The shipped app still targets Tauri as the real runtime.
- Native filesystem dialogs, OS integration, and many IPC-backed flows remain desktop-only.
- The mocked runtime is intentionally shallow and only needs to be good enough to let browser tooling inspect the UI.

Opening the plain Vite root URL in a browser is still not a supported runtime for the app. The UI expects the Tauri desktop runtime and native IPC/window metadata to exist unless the browser mock is enabled.

## UI bits

The main window is the Picture window (`src/workbench/picture/`): Frame, Photos,
Points, Seams, Masks and Export. The older panels (`src/workbench/panels/`) can be
chosen in Preferences. In the browser harness, `?window=picture` opens the Picture
window with a sample set. `pnpm test` covers the components.

### Linux dependencies

On Linux, Tauri requires system WebView dependencies (GTK/GLib + WebKit2GTK). If `cargo` fails with missing
`glib-2.0`/`gobject-2.0`/`gio-2.0` pkg-config errors, install the matching `-dev` packages for your distro.

## GPU preview integration (optional)

The UI can launch the standalone WGPU preview window for the most recently generated preview image.

Build the preview binary:

```bash
cargo build -p panobella-wgpu-preview --features wgpu
```

Then either ensure `target/debug/panobella-wgpu-preview` is next to the Tauri binary, or set:

```bash
export PANOBELLA_WGPU_PREVIEW_BIN=/abs/path/to/panobella-wgpu-preview
```

## Tests

```bash
cd crates/panobella-tauri
pnpm install
pnpm run check
pnpm test
```
