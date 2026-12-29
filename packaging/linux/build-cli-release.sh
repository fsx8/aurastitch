#!/usr/bin/env bash
# Builds and packs the Linux command-line tool archive for the architecture it
# runs on:
#
#   <cli>-<version>-linux-<arch>.tar.gz
#   SHA256SUMS-linux-cli-<arch>
#
# <arch> is x86_64 or arm64 (matching the macOS release naming).
#
# Usage: build-cli-release.sh <output-dir> [<prebuilt-cli-binary>]
# Needs the toolchain of rust-toolchain.toml (unless a prebuilt binary is
# passed), plus Node and pnpm as in crates/panobella-tauri/package.json for
# THIRD_PARTY_LICENSES.txt.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd -P)
mkdir -p "${1:?usage: build-cli-release.sh <output-dir> [<prebuilt-cli-binary>]}"
out=$(cd "$1" && pwd -P)
prebuilt=${2:-}
ui=$root/crates/panobella-tauri
source "$root/packaging/names.env"

conf() { node -p "require('$ui/src-tauri/tauri.conf.json').$1"; }
version=$(conf version)

raw_arch=$(uname -m)
case "$raw_arch" in
  x86_64) arch=x86_64 ;;
  aarch64 | arm64) arch=arm64 ;;
  *)
    echo "build-cli-release: unsupported architecture: $raw_arch" >&2
    exit 1
    ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [[ -n "$prebuilt" ]]; then
  tool=$prebuilt
  [[ -x "$tool" ]] || { echo "build-cli-release: not executable: $tool" >&2; exit 1; }
else
  # No paths of the build machine and no symbol tables in the program.
  mkdir -p "${CARGO_HOME:-$HOME/.cargo}"
  cargo_home=$(cd "${CARGO_HOME:-$HOME/.cargo}" && pwd -P)
  export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$root=/build --remap-path-prefix=$cargo_home=/cargo"
  export CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_INCREMENTAL=0

  (
    cd "$root"
    cargo build --release --locked -p "$cli"
  )
  target=${CARGO_TARGET_DIR:-$root/target}
  tool=$target/release/$cli
fi

[[ -x "$tool" ]] || { echo "build-cli-release: missing binary: $tool" >&2; exit 1; }

# Check version output.
reported=$("$tool" --version)
if [[ "$reported" != *"$version"* ]]; then
  echo "build-cli-release: --version printed '$reported', expected '$version'" >&2
  exit 1
fi

# Check that no build-machine home folders leaked into the binary.
if command -v strings >/dev/null 2>&1; then
  hits=$(LC_ALL=C strings -a "$tool" | grep -oE "(/Users/|/home/|C:\\\\Users\\\\)[A-Za-z0-9._-]+/[^\"' ]{0,60}" | sort -u | head -5 || true)
  if [[ -n "$hits" ]]; then
    echo "build-cli-release: home folder in $cli: $hits" >&2
    exit 1
  fi
fi
# Boundary-check $HOME/ so a substring like /etc/config/system is not flagged
# when $HOME is /config.
if LC_ALL=C grep -aqE "(^|[^A-Za-z0-9._/-])${HOME}/" "$tool"; then
  echo "build-cli-release: path of this home folder ($HOME/) is in $cli" >&2
  exit 1
fi

node "$root/packaging/third-party-licenses.mjs" > "$work/THIRD_PARTY_LICENSES.txt"
[[ -s "$work/THIRD_PARTY_LICENSES.txt" ]] || { echo "build-cli-release: empty THIRD_PARTY_LICENSES.txt" >&2; exit 1; }

pack=$cli-$version-linux-$arch
mkdir "$work/$pack"
cp "$tool" "$root/LICENSE" "$work/THIRD_PARTY_LICENSES.txt" "$work/$pack/"
chmod 0755 "$work/$pack/$cli"
chmod 0644 "$work/$pack/LICENSE" "$work/$pack/THIRD_PARTY_LICENSES.txt"

rm -f "$out/$pack.tar.gz"
tar -C "$work" --owner=0 --group=0 --numeric-owner --sort=name -cf - "$pack" | gzip -n > "$out/$pack.tar.gz"

(
  cd "$out"
  sha256sum "$pack.tar.gz" | tee "SHA256SUMS-linux-cli-$arch"
)
