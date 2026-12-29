# Developer setup

How to build Panobella, run it and test it. For the way a change gets merged,
see [CONTRIBUTING.md](../CONTRIBUTING.md). For how the code fits together, see
[architecture](architecture.md).

## What you need

| For | You need |
| --- | --- |
| Library and command line tool | [Rust](https://rustup.rs) and a C compiler. `rust-toolchain.toml` pins the Rust version; `rustup` installs it on the first build. |
| Desktop app | The same, plus Node 26 (`.nvmrc`) and pnpm 12. On Linux also the packages below. |

`target/` grows past 10 GB when you build everything, and the desktop app builds
the command line tool a second time (about 12 GB more). Building only the command
line tool needs far less.

### macOS

Install the Xcode command line tools (`xcode-select --install`). Then
`bash setup_env.sh` installs `pkg-config`, `cmake` and OpenSSL through Homebrew,
and Rust if it is missing.

### Linux

On Ubuntu 24.04, `bash setup_env.sh` installs what the desktop app needs. It runs:

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential \
  gcc \
  g++ \
  pkg-config \
  libglib2.0-dev \
  libgtk-3-dev \
  libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  libssl-dev \
  patchelf \
  curl \
  ca-certificates
```

If a build stops with missing `glib-2.0`, `gobject-2.0` or `gio-2.0`, one of these
packages is missing. Without the desktop app you only need `build-essential`.

## Run it

```bash
# Command line
cargo run -p panobella-cli --release -- stitch -i crates/panobella-tests/datasets/real-boat/*.jpg --out boat.png

# Desktop app (isolated from any installed Panobella release)
cd crates/panobella-tauri
pnpm install
pnpm run tauri:dev
```

`pnpm run tauri:dev` starts the frontend server on its own and uses
`src-tauri/tauri.dev.conf.json` (`Panobella Dev` / `com.panobella.desktop.dev`),
while debug builds store settings and caches under `Panobella-Dev` instead of
`Panobella`. That lets you keep the official release installed on the same
machine without sharing WebKit storage, settings, sessions or file associations.
The command line tool already stays separate: Homebrew installs into
`/opt/homebrew/bin/panobella-cli`, while local builds run from `target/`.

For work on the interface alone, `pnpm run browser:dev` opens it in a browser with
a simulated backend. That is much quicker to start. See the
[desktop app README](../crates/panobella-tauri/README.md).

## Edit loop

Check only the crate you are working on:

```bash
cargo check-core      # check the core library
cargo clippy-core     # the same with lints
cargo test-core       # its unit tests
cargo check-cli       # check the command line tool
cargo test-cli        # its tests
```

These short forms are defined in `.cargo/config.toml`. On an Apple M1, checking
the core library after a small edit takes about 2 seconds.

To run one test, add a part of its name: `cargo test-core seam_align`.

## Tests

```bash
# Everything except the desktop app
cargo test --workspace --exclude panobella-tauri

# The parts that most changes touch
cargo test -p panobella-core -p panobella-cli -p panobella-tests

# Everything
cargo test --workspace
```

The image tests are slow in a debug build. CI runs them lightly optimised, which
is about ten times faster. It needs
[cargo-nextest](https://nexte.st):

```bash
.github/scripts/test-shard.sh crates
```

The desktop crate builds the command line tool a second time, to bundle it. For
lints and tests, `PANOBELLA_SIDECAR_STUB=1` puts a placeholder there instead.
Release builds refuse the variable.

### Regression pictures

The dataset runner stitches small sets and compares the result with a stored
picture. The limits are stored next to each set:

```bash
# All sets
cargo run -p panobella-tests --release

# One set of real photos
cargo run -p panobella-tests --release -- --dataset real-boat

# Examples for one stage: exposure, masks, parallax, blending
cargo run -p panobella-tests --release -- --dataset final-quality-exposure-mismatch
cargo run -p panobella-tests --release -- --dataset final-quality-ghosting-mask
cargo run -p panobella-tests --release -- --dataset final-quality-parallax-edge
cargo run -p panobella-tests --release -- --dataset final-quality-blend-feather-radius
cargo run -p panobella-tests --release -- --dataset final-quality-blend-exposure-fusion
```

The new render is written to `target/panobella-tests/`, so that you can look at
it. The list of all sets is in the
[test README](../crates/panobella-tests/README.md).

### Desktop app

In `crates/panobella-tauri/`:

```bash
pnpm run check   # format, lint and types
pnpm test        # unit tests
pnpm run e2e     # browser tests with screenshots
```

### GPU

The GPU code is optional and tested separately. The tests skip themselves when
there is no usable GPU:

```bash
cargo test -p panobella-gpu --features wgpu
cargo test -p panobella-core --features gpu
cargo test -p panobella-cli --features gpu
```

## Optional data that is not in the repository

Two variables in `.cargo/config.toml` say where this data is expected. Git ignores
those folders. Tests that need the data are ignored by default: run them with
`cargo test -p panobella-core -- --ignored <name>`. The other tests of the EMoR
response use a small synthetic model.

- `PANOBELLA_EMOR_DIR`: the published EMoR tables, needed by
  `--photometric-response emor`. See
  [third-party notices](reference/third_party_notices.md).
- `PANOBELLA_LOCAL_FIXTURES`: reference renders of another
  program for the two fusion comparison tests. They cannot be published.

Two test sets use public photos that are downloaded, not committed:
`cargo run -p panobella-tests --release --bin fetch-photos`. Tests over all
datasets skip them when they are missing.

The photos of the real-photo corpus are not in the repository either; see
[corpus](../corpus/README.md).
