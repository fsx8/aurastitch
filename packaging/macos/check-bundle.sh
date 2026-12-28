#!/usr/bin/env bash
# Checks an app bundle before it is published: an intact signature, the right
# version, the licences, and nothing from the machine that built it.
#
# Usage: check-bundle.sh <app> <version>
set -euo pipefail

app=${1:?usage: check-bundle.sh <app> <version>}
version=${2:?usage: check-bundle.sh <app> <version>}
failed=0
fail() { echo "check-bundle: $*" >&2; failed=1; }

codesign --verify --deep --strict "$app" || fail "the signature does not match the files"

found=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
[[ "$found" == "$version" ]] || fail "version is $found, not $version"

for text in LICENSE THIRD_PARTY_LICENSES.txt; do
  [[ -n $(find "$app/Contents/Resources" -name "$text" -size +1k) ]] || fail "$text is missing"
done

# Files that never belong in a release.
while IFS= read -r file; do
  fail "unexpected file: ${file#"$app"/}"
done < <(find "$app" \( -name '.*' -o -name '*.map' -o -name '*.dSYM' -o -name '*.key' \
  -o -name '*.pem' -o -name '*.log' -o -name 'AGENTS.md' \) -print)

# Home folders of a Mac, a Linux machine or a Windows machine, and this one.
# `runner` is the user of the GitHub machines.
while IFS= read -r -d '' file; do
  hits=$(LC_ALL=C strings -a "$file" | grep -oE "(/Users/|/home/|C:\\\\Users\\\\)[A-Za-z0-9._-]+/[^\"' ]{0,60}" | sort -u | head -5 || true)
  if [[ -n "$hits" ]]; then fail "home folder in ${file#"$app"/}: $hits"; fi
  if LC_ALL=C grep -aqF -e "$HOME/" "$file"; then fail "the path of this home folder is in ${file#"$app"/}"; fi
done < <(find "$app" -type f -print0)

((failed == 0)) || exit 1
echo "check-bundle: $app is fine ($(du -sh "$app" | cut -f1 | tr -d ' '))"
