# Local publish — build and install (local-only distribution)

AuraStitch is distributed as local builds only: build the app and install it
directly. Local macOS
bundles can be sealed with an ad-hoc signature. Developer ID signing,
notarization, and update delivery belong to the dormant tag-triggered release
workflow; see `crates/aurastitch-tauri/docs/release/RELEASE_RUNBOOK.md`.

## macOS

Prereqs: Node 26 and pnpm 12 (`pnpm install`), Rust, and the usual Tauri macOS toolchain (Xcode CLT).

Two shapes:

**Bare binary** (fastest; no bundle):

```bash
cd crates/aurastitch-tauri
pnpm install
pnpm run build            # frontend → dist (embedded via tauri.conf frontendDist)
cargo build --release -p aurastitch-tauri
```

Binary: `target/release/aurastitch-tauri` (workspace target dir). Run it
directly — it serves the embedded frontend assets.

**Bundled `.app`** (recommended for install):

```bash
cd crates/aurastitch-tauri
pnpm install
pnpm run build
pnpm tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'

cd ../..
app=target/release/bundle/macos/AuraStitch.app
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict "$app"
"$app/Contents/Resources/gen/resources/aurastitch-cli" --help
```

The local bundle command disables updater artifacts. The ad-hoc signature
seals the app's resources for local verification. Automatic update checks
default to off. Updater signing uses the keypair and password in the
git-ignored `.updater-key/` directory.

Give the updater key a non-empty password: the Tauri CLI cannot read back a key
generated with an empty one.

If a signing pass fails, it can leave an `AuraStitch.app.tar.gz` without a `.sig`
file. Delete it; it is not a valid updater artifact.

Artifacts:

- App bundle: `target/release/bundle/macos/AuraStitch.app` — this is the
  install artifact; copy it to `/Applications`.
- Disk image: `target/release/bundle/dmg/AuraStitch_0.1.0_aarch64.dmg` —
  optional convenience; the `bundle_dmg.sh` step (AppleScript-driven) can
  fail without an interactive GUI session. The `.app` is all local install
  needs.
- Updater artifacts (ignore locally): `target/release/bundle/macos/AuraStitch.app.tar.gz*`

Note: `pnpm tauri build` only bundles when `bundle.active` is `true` in
`tauri.conf.json` (Tauri 2 defaults it off — without it the
build stops at the bare binary in `target/release/aurastitch-tauri`).

Install: copy `AuraStitch.app` to `/Applications`. Gatekeeper can block
first launch of a *quarantined* local build (e.g. one
that arrived via AirDrop/archive — a locally built copy run in place is not
quarantined). If quarantined: right-click the app → **Open** → **Open** (once
per app), or `xattr -dr com.apple.quarantine /Applications/AuraStitch.app`.

### Where the app finds its config

Config dir is resolved in `src-tauri/src/paths.rs::config_dir`:
`AURASTITCH_CONFIG_DIR` env override, else the OS convention for identifier
`dev.aurastitch.desktop` — `~/Library/Application Support/dev.aurastitch.desktop/`
on macOS (`settings.json` lives there; crash reports under `crashes/`).
Cache/scratch dirs: `AURASTITCH_CACHE_DIR` / `AURASTITCH_SCRATCH_DIR`
override, else `~/Library/Caches/dev.aurastitch.desktop/`. Per-project
caches live in `<project_dir>/.aurastitch-cache/`.

## Linux

WebKitGTK comes from the distro (`./setup_env.sh` at the repo root installs
the full set; see `crates/aurastitch-tauri/OS_INTEGRATION.md` and its distribution policy — jammy/22.04 is best-effort, 24.04 is the supported base).

**Deb / rpm** (recommended):

```bash
cd crates/aurastitch-tauri
pnpm install
pnpm run build
pnpm tauri build --bundles deb,rpm --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

- `target/release/bundle/deb/aurastitch_0.1.0_amd64.deb` → `sudo dpkg -i <deb>`
  (or `apt install ./…` to pull WebKitGTK deps automatically)
- `target/release/bundle/rpm/aurastitch-0.1.0-1.x86_64.rpm` → `sudo rpm -i <rpm>`

The binary lands as `aurastitch-tauri` on PATH via the package; config dir is
`~/.config/dev.aurastitch.desktop/` (same `AURASTITCH_CONFIG_DIR` override).

**Bare binary** works too (`pnpm install && pnpm run build && cargo build --release
-p aurastitch-tauri`), provided the WebKitGTK libs are installed.

## Windows

After `pnpm install` and `pnpm run build`, build the NSIS installer with
`pnpm tauri build --bundles nsis --config '{"bundle":{"createUpdaterArtifacts":false}}'`.
`target/release/bundle/nsis/AuraStitch_0.1.0_x64-setup.exe`. Unsigned local
builds trigger a SmartScreen "more info → run anyway" step; that is the
documented exception from the runbook appendix.

## Version bumping (local releases)

Edit `src-tauri/tauri.conf.json` `version`, then `pnpm run sync-version` (from
`crates/aurastitch-tauri/`) to keep `package.json` in lockstep. Tag-push
releases are not part of the local flow.

## Smoke test after install

Run the `OS_INTEGRATION.md` release QA script subset: app opens, project
created, images loaded, alignment runs, preview renders, export writes a
file. Preferences ▸ Updates is off by default; leave it off (no endpoint
serves `latest.json`, a manual check reports a network error — dormant by
design).
