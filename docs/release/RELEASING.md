# Releasing

A release is a version tag. GitHub builds the Mac app and command-line tool,
and the Linux packages (`AppImage`, `.deb`, `.rpm`, and the command-line tool),
puts them into a draft release, and a maintainer publishes it. Users install
the Mac app and the command-line tool (macOS and Linux) with Homebrew from our
own tap, or download the Linux packages directly. There is no Apple Developer
membership, and nothing here costs money: standard runners and build
attestations are free for public repositories.

| Part | Where |
|---|---|
| Mac build, ad-hoc signature, archives, checksums | `packaging/macos/build-release.sh` |
| Checks of the finished Mac bundle | `packaging/macos/check-bundle.sh` |
| Linux build, packages (`AppImage`, `.deb`, `.rpm`), checksums | `packaging/linux/build-release.sh` |
| Linux command-line archive and checks | `packaging/linux/build-cli-release.sh` |
| Linux clean-container start tests | `packaging/linux/test-install.sh` |
| Licence texts of the dependencies | `packaging/third-party-licenses.mjs` |
| Cask, formula and README of the tap | `packaging/homebrew/tap/` |
| Fills in version and checksums | `packaging/homebrew/update-tap.sh` |
| Trial installation with Homebrew | `packaging/homebrew/test-install.sh` |
| Text of the release page | `packaging/release-notes.md` |
| Headless container image | `docker/headless/Dockerfile` |
| Workflows | `release.yml`, `homebrew-tap.yml`, `container-image.yml` |

The name is in `packaging/names.env` (scripts and workflows), `tauri.conf.json`,
the cask and the formula with their file names, the README of the tap and the
text of the release page.

The files in `packaging/homebrew/tap/` hold version `0.0.0` and a checksum of
zeros on purpose; the tap holds the real ones. Edit them here, never in the tap.

## Checklist

1. Set `version` in `crates/panobella-tauri/src-tauri/tauri.conf.json`, run
   `pnpm run sync-version` in `crates/panobella-tauri/`, commit.
2. Rehearse: `gh workflow run release.yml`. It builds Mac and Linux, stitches
   real photos, installs the Mac packages with Homebrew, and runs the Linux
   packages in clean containers, but releases nothing. The files and start-test
   screenshots are artifacts of the run. Pass `-f linux=false` to run only Mac.
3. Tag and push: `git tag v1.2.3 && git push origin v1.2.3`.
4. Open the draft release. Write what changed. Download the `.zip`, allow the
   app as a user would, and go through the release script in
   `crates/panobella-tauri/OS_INTEGRATION.md`.
5. Publish the draft. Do not replace its files afterwards: the tap pins their
   checksums.
6. Update the tap: by itself if it is set up as below, otherwise by hand:

   ```sh
   gh release download v1.2.3 --pattern SHA256SUMS --dir /tmp/release
   packaging/homebrew/update-tap.sh ../homebrew-tap 1.2.3 /tmp/release/SHA256SUMS
   ```

   Then read the diff in the tap, commit and push it.
7. Check on a clean user account or another Mac:
   `brew update && brew install --cask fsx8/tap/panobella`, open the app, and
   from the second release on also upgrade and open it again.
8. After the first release: in the project's `README.md`, uncomment the text at
   "HOMEBREW", and correct what it says about building from source and "no
   release to download yet".

## Set up once

The tap is the public repository `fsx8/homebrew-tap`, which Homebrew users write
as `fsx8/tap`. It also serves another project; our files sit beside it. Copy
`packaging/homebrew/tap/README.md` there once.

To let `homebrew-tap.yml` update it after each published release:

```sh
ssh-keygen -t ed25519 -N '' -C panobella-release -f /tmp/tap-key
gh repo deploy-key add /tmp/tap-key.pub --repo fsx8/homebrew-tap --allow-write --title panobella-release
gh secret set HOMEBREW_TAP_DEPLOY_KEY --repo fsx8/panobella < /tmp/tap-key
gh variable set HOMEBREW_TAP --repo fsx8/panobella --body fsx8/homebrew-tap
rm /tmp/tap-key /tmp/tap-key.pub
```

The key can write to the tap and to nothing else. Deleting the variable turns
the workflow off.

## Why this way

As of December 2026:

- Homebrew marks every cask download as quarantined, and macOS then checks the
  app when it is first opened. The option to skip this was
  [deprecated in Homebrew 5.0](https://brew.sh/2025/11/12/homebrew-5.0.0/) and
  is gone; the last code for it was
  [removed in July 2026](https://github.com/Homebrew/brew/pull/23363).
- The official cask repository only takes apps that
  [pass Gatekeeper](https://docs.brew.sh/Acceptable-Casks), which ours cannot
  without a membership. Other taps may hold them.
- Since [Homebrew 6.0](https://brew.sh/2026/06/11/homebrew-6.0.0/) a third-party
  tap needs the user's [trust](https://docs.brew.sh/Tap-Trust). Installing by the
  full name, `fsx8/tap/…`, gives it to that one package.
- macOS opens an app that is not notarized only
  [after the user allows it](https://support.apple.com/102445) in System
  Settings. Control-click and Open no longer does it since macOS 15.

| Way | User types | Needs | Warning | Updates | We maintain |
|---|---|---|---|---|---|
| **Cask with the ready-made app** (chosen, app) | `brew install --cask fsx8/tap/panobella` | 28 MB download, 68 MB on disk, under a minute | none: the cask removes the download mark and says so | `brew upgrade` | cask, release build |
| **Formula with the ready-made tool** (chosen, command line) | `brew install fsx8/tap/panobella-cli` | 11 MB download, 29 MB on disk, seconds | none | `brew upgrade` | formula, release build |
| Formula with Homebrew bottles for the tool | the same | about the same | none | `brew upgrade` | also bottle builds for every macOS version |
| Formula that builds the tool from source | the same | Rust and about 1 GB while building; minutes | none | builds again each time | formula that follows our toolchain |
| Formula that builds the app from source | `brew install fsx8/tap/…`, then link the app into Applications | Rust, Node, pnpm, Xcode tools and about 3 GB while building; many minutes | none, the app is made on the Mac | builds again each time | the most: npm and Cargo downloads inside a formula |
| Plain `.zip` or `.dmg` | nothing: download, unpack, drag | as the cask | blocked until allowed, again after each update | by hand | release build only |

Sizes are those of 0.1.0. A full build of app and tool took seven minutes with a
warm compiler cache on an M1; expect much longer without one.

The release page also offers the cask's `.zip` for people without Homebrew. A
`.dmg` would add a build step that needs a graphical session and change nothing
for the user.

The cask removes the quarantine mark from the app, so it opens like any other.
That switches off a check of macOS, so we say it before the install command in
both READMEs, and again in the cask's caveats, and offer the `.zip` to people who
would rather have macOS ask. Without it every user would have to go through System
Settings, again after each upgrade, because an ad-hoc signature is different for
every version. The checksum in the tap and the build attestation show that the
file is the one we built, not that it is harmless.

The mark is removed with `preflight_steps`, from the unpacked copy, before
Homebrew moves the app. Afterwards it can fail with "Operation not permitted":
macOS guards apps in `/Applications`, and Homebrew's sandboxed steps
[no longer borrow the terminal's rights](https://github.com/Homebrew/brew/commit/1ecf913242).
If Homebrew closes this way one day, installing fails visibly. Then remove the
step, and put the Open Anyway steps back into the caveats and the READMEs.

The command-line tool gets no mark in the first place, because Homebrew only marks
casks.

Only Apple Silicon is released. macOS 27 no longer runs on Intel, Homebrew
[stops supporting Intel Macs](https://docs.brew.sh/Support-Tiers) in September
2027, and we have no Intel Mac to test the app on. `release.yml` can build for
Intel when started by hand, so this is easy to revisit.

## Updates

Homebrew updates the app; the app does not update itself or ask any server.
A built-in updater was removed before the first release. To bring one back, it
needs an address that we own and a signing key, and the cask needs
`auto_updates true`, which tells Homebrew to leave the app alone.

## With an Apple Developer membership

Sign with a "Developer ID Application" certificate and the hardened runtime
instead of `--sign -` in `build-release.sh`, notarize with `xcrun notarytool`,
staple the ticket, and remove `preflight_steps` and the caveats from the cask.
The app may move to the official cask repository once it is
[well known enough](https://docs.brew.sh/Package-Acceptance-Policy).

## Linux

`release.yml` builds native `x86_64` and `arm64` packages on `ubuntu-22.04` and
`ubuntu-22.04-arm`, so binaries link against glibc 2.35 and ARM AppImages are
built on ARM:

- `panobella-<version>-linux-<arch>.AppImage`
- `panobella-<version>-linux-<arch>.deb`
- `panobella-<version>-linux-<arch>.rpm`
- `panobella-cli-<version>-linux-<arch>.tar.gz`

One file per format and processor, plus checksums (`SHA256SUMS-linux-<arch>`,
merged into `SHA256SUMS` on the draft release) and GitHub build attestations.

After building, `packaging/linux/test-install.sh` installs each package in a
clean container (`ubuntu:24.04` for `.deb` and `.AppImage`, `fedora:latest` for
`.rpm`, `debian:bookworm-slim` for the command-line `.tar.gz`), launches the
desktop app under `xvfb`, checks that the window renders and the bundled
`panobella-cli` runs, stitches `real-boat` with the standalone CLI archive, and
compares the result with the canonical baseline. Screenshots, logs and the
stitched image are uploaded as `linux-start-test-<arch>` artifacts.

The Homebrew formula (`packaging/homebrew/tap/Formula/panobella-cli.rb`) covers
macOS Apple Silicon, Linux `arm64`, and Linux `x86_64`.

The container workflow (`.github/workflows/container-image.yml`) builds a
multi-arch headless image (`linux/amd64` and `linux/arm64`) for
`ghcr.io/<owner>/panobella-headless` from `docker/headless/Dockerfile`. It only
pushes on a published non-prerelease release (or when started by hand with
`push=true`). Running `gh workflow run container-image.yml` performs a dry run
that builds and smoke-tests both architectures without publishing.

Flathub is not started: its rules forbid AI-written packaging files and
submissions.

## Windows

`release.yml` builds an unsigned NSIS installer when started by hand with
`other_platforms`. It is not part of a release: nobody tests it regularly.
