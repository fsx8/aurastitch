# Developer setup

## Requirements

- Rust toolchain (stable)
- A system C toolchain + linker (`cc`), typical of standard dev machines and CI runners

## Workspace

Default workspace builds use the `mock` stitcher backend for the side-by-side
compositor; real-photo alignment runs in every build through the pure-Rust ORB
detector (`alignment/features_orb.rs`) + the Rust bundle-adjustment solver:

```bash
cargo run -p aurastitch-cli -- --input crates/aurastitch-tests/datasets/indoor-5/*.ppm --output /tmp/out.ppm --metrics /tmp/metrics.json
cargo run -p aurastitch-tests
```

## Tauri UI (Linux notes)

Building the Tauri app on Linux requires system WebView dependencies (GTK/GLib, WebKit2GTK, etc.).
If `cargo build -p aurastitch-tauri` fails with missing `glib-2.0`/`gobject-2.0`/`gio-2.0` pkg-config errors,
install the appropriate development packages for your distro.

## Optional data that is not in the repository

`.cargo/config.toml` points two variables at the gitignored `local/` folder.
Tests that need the data skip when it is missing.

- `AURASTITCH_EMOR_DIR` (`local/emor`): the published EMoR tables, needed by
  `--photometric-response emor`. See
  [third-party notices](reference/third_party_notices.md).
- `AURASTITCH_LOCAL_FIXTURES` (`local/fixtures`): reference renders of another program for the two fusion comparison tests. They cannot be published.

Two test sets use public photos that are downloaded, not committed:
`cargo run -p aurastitch-tests --release --bin fetch-photos`. Tests over all
datasets skip them when they are missing.

The photos of the real-photo corpus are not in the repository either; see
`corpus/README.md`.
