#!/usr/bin/env bash
# Builds the files a Linux release consists of, for the architecture it runs on:
#
#   <app>-<version>-linux-<arch>.AppImage
#   <app>-<version>-linux-<arch>.deb
#   <app>-<version>-linux-<arch>.rpm
#   <cli>-<version>-linux-<arch>.tar.gz
#   SHA256SUMS-linux-<arch>
#
# <arch> is x86_64 or arm64 (matching the macOS release naming). Build on
# Ubuntu 22.04 (native x86_64 or native arm64) so the binaries link against an
# older glibc and run on current distributions; ARM AppImages must be built on
# ARM.
#
# Usage: build-release.sh <output-dir>
# Needs the toolchain of rust-toolchain.toml, Node and pnpm as in
# crates/panobella-tauri/package.json, and the Linux Tauri/deb/rpm/AppImage
# build dependencies (WebKitGTK 4.1, GTK 3, patchelf, rpm, ...).
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd -P)
mkdir -p "${1:?usage: build-release.sh <output-dir>}"
out=$(cd "$1" && pwd -P)
ui=$root/crates/panobella-tauri
source "$root/packaging/names.env"

conf() { node -p "require('$ui/src-tauri/tauri.conf.json').$1"; }
version=$(conf version)

raw_arch=$(uname -m)
case "$raw_arch" in
  x86_64) arch=x86_64 ;;
  aarch64 | arm64) arch=arm64 ;;
  *)
    echo "build-release: unsupported architecture: $raw_arch" >&2
    exit 1
    ;;
esac

licenses=$ui/src-tauri/gen/resources/THIRD_PARTY_LICENSES.txt
cleanup() {
  rm -f "$licenses"
}
trap cleanup EXIT

# No paths of the build machine and no symbol tables in the programs.
mkdir -p "${CARGO_HOME:-$HOME/.cargo}"
cargo_home=$(cd "${CARGO_HOME:-$HOME/.cargo}" && pwd -P)
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$root=/build --remap-path-prefix=$cargo_home=/cargo"
export CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_INCREMENTAL=0
# Run linuxdeploy without FUSE inside CI runners/containers.
export APPIMAGE_EXTRACT_AND_RUN=1
# Avoid linuxdeploy's strip failing on newer ELF sections (e.g. .relr.dyn) or
# ARM64 shared libraries; the Rust binaries are already stripped above.
export NO_STRIP=true

cd "$ui"
pnpm install --frozen-lockfile
pnpm run build

mkdir -p "$(dirname "$licenses")"
node "$root/packaging/third-party-licenses.mjs" > "$licenses"
[[ -s "$licenses" ]] || { echo "build-release: empty THIRD_PARTY_LICENSES.txt" >&2; exit 1; }

pnpm tauri build --bundles appimage,deb,rpm

target=${CARGO_TARGET_DIR:-$root/target}
bundle_dir=$target/release/bundle

pick_one() {
  local dir=$1 pattern=$2
  local matches=()
  while IFS= read -r -d '' f; do
    matches+=("$f")
  done < <(find "$dir" -maxdepth 1 -type f -name "$pattern" -print0)
  if ((${#matches[@]} != 1)); then
    echo "build-release: expected exactly 1 file matching $pattern in $dir, found ${#matches[@]}: ${matches[*]:-none}" >&2
    exit 1
  fi
  printf '%s' "${matches[0]}"
}

appimage_src=$(pick_one "$bundle_dir/appimage" '*.AppImage')
deb_src=$(pick_one "$bundle_dir/deb" '*.deb')
rpm_src=$(pick_one "$bundle_dir/rpm" '*.rpm')

stem=$app-$version-linux-$arch
appimage_out=$stem.AppImage
deb_out=$stem.deb
rpm_out=$stem.rpm
cli_out=$cli-$version-linux-$arch.tar.gz

rm -f "$out/$appimage_out" "$out/$deb_out" "$out/$rpm_out" "$out/$cli_out"
cp "$appimage_src" "$out/$appimage_out"
chmod 0755 "$out/$appimage_out"
cp "$deb_src" "$out/$deb_out"
cp "$rpm_src" "$out/$rpm_out"

# Basic leak check on the desktop binary before packaging checksums.
app_bin=$target/release/panobella-tauri
if [[ -f "$app_bin" ]]; then
  if command -v strings >/dev/null 2>&1; then
    hits=$(LC_ALL=C strings -a "$app_bin" | grep -oE "(/Users/|/home/|C:\\\\Users\\\\)[A-Za-z0-9._-]+/[^\"' ]{0,60}" | sort -u | head -5 || true)
    if [[ -n "$hits" ]]; then
      echo "build-release: home folder in panobella-tauri: $hits" >&2
      exit 1
    fi
  fi
  # Boundary-check $HOME/ so a substring like /etc/config/system is not flagged
  # when $HOME is /config.
  if LC_ALL=C grep -aqE "(^|[^A-Za-z0-9._/-])${HOME}/" "$app_bin"; then
    echo "build-release: path of this home folder ($HOME/) is in panobella-tauri" >&2
    exit 1
  fi
fi

# Pack the command-line tool built alongside the app by build.rs.
cli_bin=$ui/src-tauri/gen/resources/$cli
"$root/packaging/linux/build-cli-release.sh" "$out" "$cli_bin"
rm -f "$out/SHA256SUMS-linux-cli-$arch"

(
  cd "$out"
  sha256sum "$appimage_out" "$deb_out" "$rpm_out" "$cli_out" | tee "SHA256SUMS-linux-$arch"
)
