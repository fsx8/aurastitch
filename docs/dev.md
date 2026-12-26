# Developer setup

## Requirements

- Rust toolchain (stable)
- A system C toolchain + linker (`cc`), typical of standard dev machines and CI runners

## Workspace

See the quick start in the [README](../README.md) and the command list in
[AGENTS.md](../AGENTS.md). The dataset runner checks every dataset against its
baseline, with the limits stored next to each dataset:

```bash
cargo run -p aurastitch-tests --release
```

## Frontend

`crates/aurastitch-tauri/` needs Node 26 (`.nvmrc`) and pnpm 12. `pnpm run check`
checks format, lint and types, `pnpm test` runs the unit tests, `pnpm run e2e`
the browser tests.

## Tauri UI (Linux notes)

Building the Tauri app on Linux requires system WebView dependencies (GTK/GLib, WebKit2GTK, etc.).
If `cargo build -p aurastitch-tauri` fails with missing `glib-2.0`/`gobject-2.0`/`gio-2.0` pkg-config errors,
install the appropriate development packages for your distro.

The desktop crate builds the command line tool a second time, to bundle it. For
lints and tests, `AURASTITCH_SIDECAR_STUB=1` puts a placeholder there instead.
Release builds refuse the variable.

## Optional data that is not in the repository

`.cargo/config.toml` points two variables at the gitignored `local/` folder.
Tests that need the data are ignored by default: run them with
`cargo test -p aurastitch-core -- --ignored <name>`. The other tests of the EMoR
response use a small synthetic model.

- `AURASTITCH_EMOR_DIR` (`local/emor`): the published EMoR tables, needed by
  `--photometric-response emor`. See
  [third-party notices](reference/third_party_notices.md).
- `AURASTITCH_LOCAL_FIXTURES` (`local/fixtures`): reference renders of another program for the two fusion comparison tests. They cannot be published.

Two test sets use public photos that are downloaded, not committed:
`cargo run -p aurastitch-tests --release --bin fetch-photos`. Tests over all
datasets skip them when they are missing.

The photos of the real-photo corpus are not in the repository either; see
`corpus/README.md`.
