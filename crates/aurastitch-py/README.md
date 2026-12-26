# aurastitch-py

Python bindings for AuraStitch automation workflows.

## Build (local)

Recommended: use `maturin`.

```bash
python3 -m pip install maturin
maturin develop -m crates/aurastitch-py/Cargo.toml
python3 -c "import aurastitch_py; print(aurastitch_py.abi_version())"
```

## Wheels vs source

- Wheels are recommended for end users when feasible.
- A source build fallback is supported as long as a Rust toolchain and Python headers are present.

## API surface

Module `aurastitch_py`:

- `abi_version() -> (major, minor, patch)`
- `open_project(path)` / `create_project_from_images(project_path, image_paths)` -> `PyProject`
- `PyProject.align(cache_dir, shared_cache=None)` -> JSON string with the solved cameras
- `PyProject.render(out_dir, cache_dir, shared_cache=None, on_progress=None, cancel=None)` -> JSON run report
- `export_from_tiles_rgb16(out_dir, output_path, format, project_json_path=None)` -> content hash of the written output
- `PyCancelHandle()` — set `handle.cancelled = True` (from any thread) to request cancellation at the next tile boundary; the render persists a resumable checkpoint and raises a `KeyboardInterrupt`-class error.

`align`, `render`, and `export_from_tiles_rgb16` release the GIL while running.
`on_progress` is called with dicts carrying `stage`, `progress`, and an
optional `eta_ms`.

A hermetic Python-level acceptance test drives progress callbacks and
cancellation through the built module (see
`crates/aurastitch-py/tests/`).
