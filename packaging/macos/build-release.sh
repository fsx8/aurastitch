#!/usr/bin/env bash
# Builds the files a macOS release consists of, for the architecture it runs on:
#
#   <app>-<version>-macos-<arch>.zip           the desktop app
#   <cli>-<version>-macos-<arch>.tar.gz        the command-line tool
#   SHA256SUMS-macos-<arch>                    their checksums
#
# The app is signed ad hoc: the signature seals its files, but names no
# developer, so macOS blocks a downloaded copy until the user allows it. Names
# come from names.env and tauri.conf.json, the version from the latter.
#
# Usage: build-release.sh <output-dir>
# Needs the toolchain of rust-toolchain.toml, and Node and pnpm as in
# crates/panobella-tauri/package.json. Runs the same way locally and in
# .github/workflows/release.yml.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd -P)
mkdir -p "${1:?usage: build-release.sh <output-dir>}"
out=$(cd "$1" && pwd -P)
ui=$root/crates/panobella-tauri
source "$root/packaging/names.env"

conf() { node -p "require('$ui/src-tauri/tauri.conf.json').$1"; }
name=$(conf productName)
version=$(conf version)
arch=$(uname -m)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# No paths of the build machine and no symbol tables in the programs.
mkdir -p "${CARGO_HOME:-$HOME/.cargo}"
cargo_home=$(cd "${CARGO_HOME:-$HOME/.cargo}" && pwd -P)
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$root=/build --remap-path-prefix=$cargo_home=/cargo"
export CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_INCREMENTAL=0

cd "$ui"
pnpm install --frozen-lockfile
pnpm run build
pnpm tauri build --bundles app

target=${CARGO_TARGET_DIR:-$root/target}
bundle=$work/$name.app
ditto "$target/release/bundle/macos/$name.app" "$bundle"
tool=$bundle/Contents/Resources/gen/resources/$cli

node "$root/packaging/third-party-licenses.mjs" > "$work/THIRD_PARTY_LICENSES.txt"
cp "$work/THIRD_PARTY_LICENSES.txt" "$bundle/Contents/Resources/"

codesign --force --sign - --timestamp=none --identifier "$(conf identifier).cli" "$tool"
codesign --force --sign - --timestamp=none "$bundle"
"$root/packaging/macos/check-bundle.sh" "$bundle" "$version"

stem=$app-$version-macos-$arch
rm -f "$out/$stem.zip"
ditto -c -k --norsrc --noextattr --keepParent "$bundle" "$out/$stem.zip"

pack=$cli-$version-macos-$arch
mkdir "$work/$pack"
cp "$tool" "$root/LICENSE" "$work/THIRD_PARTY_LICENSES.txt" "$work/$pack/"
COPYFILE_DISABLE=1 tar -C "$work" --uid 0 --gid 0 --uname root --gname wheel -czf "$out/$pack.tar.gz" "$pack"

cd "$out"
shasum -a 256 "$stem.zip" "$pack.tar.gz" | tee "SHA256SUMS-macos-$arch"
