#!/usr/bin/env bash
# Installs a finished build with Homebrew from a tap that exists only during
# the test, runs the command-line tool on real photos, and removes everything
# again. Nothing is published, and /Applications is not touched.
#
# Usage: test-install.sh <output-dir of build-release.sh> [<empty app folder>]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$here/../.." && pwd -P)
dist=$(cd "${1:?usage: test-install.sh <dist-dir> [<empty app folder>]}" && pwd -P)
version=$(node -p "require('$root/crates/panobella-tauri/src-tauri/tauri.conf.json').version")
tap=release-test/local
source "$root/packaging/names.env"
cask=$app formula=$cli

export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_INSTALL_UPGRADE=1
# Uninstalling must not remove packages this Mac had before.
export HOMEBREW_NO_AUTOREMOVE=1 HOMEBREW_NO_ASK=1 HOMEBREW_NO_ANALYTICS=1 HOMEBREW_NO_ENV_HINTS=1

for item in "--cask $cask" "--formula $formula"; do
  # shellcheck disable=SC2086
  if brew list $item >/dev/null 2>&1; then
    echo "test-install: ${item#* } is installed already; not touching it" >&2
    exit 1
  fi
done

work=$(mktemp -d)
apps=${2:-$work/apps}
mkdir -p "$apps"
cleanup() {
  brew uninstall --cask "$cask" >/dev/null 2>&1 || true
  brew uninstall --formula "$formula" >/dev/null 2>&1 || true
  rm -f ${downloads[@]+"${downloads[@]}"}
  brew untrust --cask "$tap/$cask" >/dev/null 2>&1 || true
  brew untrust --formula "$tap/$formula" >/dev/null 2>&1 || true
  brew untap "$tap" >/dev/null 2>&1 || true
  rm -rf "$work"
}
downloads=()
trap cleanup EXIT

git init -q "$work/tap"
"$here/update-tap.sh" --allow-missing "$work/tap" "$version" "$dist"/SHA256SUMS-macos-arm64 "file://$dist"
git -C "$work/tap" add -A
git -C "$work/tap" -c user.name=test -c user.email=test@localhost commit -qm test
brew tap "$tap" "$work/tap"

echo "== style and audit"
brew style "$tap"

echo "== command-line tool"
brew install --formula "$tap/$formula"
downloads+=("$(brew --cache --formula "$tap/$formula")")
[[ "$(brew list --formula --versions "$formula")" == "$formula $version" ]]
brew audit --formula "$tap/$formula"
brew test "$tap/$formula"
"$(brew --prefix "$formula")/bin/$formula" stitch \
  -i "$root"/crates/panobella-tests/datasets/real-boat/*.jpg --out "$work/boat.png"
[[ -s "$work/boat.png" ]]

echo "== desktop app"
brew install --cask --appdir="$apps" "$tap/$cask"
downloads+=("$(brew --cache --cask "$tap/$cask")")
brew audit --cask "$tap/$cask"
bundle=$(find "$apps" -maxdepth 1 -name '*.app')
codesign --verify --deep --strict "$bundle"
# The cask removes the download mark; its caveats and the READMEs say so.
if xattr -r "$bundle" | grep com.apple.quarantine; then
  echo "test-install: the app is still quarantined, macOS would block it" >&2
  exit 1
fi
if [[ -n "${KEEP_UNTIL_ENTER:-}" ]]; then read -r -p "Installed in $apps; press Enter to remove it. "; fi

echo "== uninstall"
brew uninstall --cask "$cask"
brew uninstall --formula "$formula"
[[ ! -e "$bundle" ]]
echo "test-install: ok"
