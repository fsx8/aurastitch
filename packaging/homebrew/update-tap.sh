#!/usr/bin/env bash
# Writes the cask and the formula of one release into a checkout of the tap.
# It changes files only; look at them, then commit and push the tap yourself,
# or let .github/workflows/homebrew-tap.yml do it.
#
# Usage: update-tap.sh [--allow-missing] <tap-checkout> <version> <checksum-file> [<download-url>]
#
# The checksum file is SHA256SUMS of the release. The download URL is the
# folder of the archives; test-install.sh points it at a local one.
# --allow-missing leaves placeholder checksums untouched when testing a single
# platform's checksum file (never used for a published tap update).
set -euo pipefail

allow_missing=0
if [[ "${1:-}" == --allow-missing ]]; then
  allow_missing=1
  shift
fi

usage="usage: update-tap.sh [--allow-missing] <tap-checkout> <version> <checksum-file> [<download-url>]"
tap=${1:?$usage}
version=${2:?$usage}
sums=${3:?$usage}
downloads=${4:-}
here=$(cd "$(dirname "$0")" && pwd -P)
from=$here/tap
source "$here/../names.env"

[[ -d "$tap" ]] || { echo "update-tap: no folder $tap" >&2; exit 1; }
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "update-tap: odd version $version" >&2; exit 1; }

lookup_sum() {
  local archive=${1//VERSION/$version}
  awk -v name="$archive" '$2 == name { print $1 }' "$sums"
}

write_cask() {
  local file="Casks/$app.rb"
  local archive="$app-VERSION-macos-arm64.zip"
  local sum
  sum=$(lookup_sum "$archive")
  [[ "$sum" =~ ^[0-9a-f]{64}$ ]] || { echo "update-tap: no checksum for ${archive//VERSION/$version}" >&2; exit 1; }
  mkdir -p "$tap/$(dirname "$file")"
  sed -E \
    -e "s/0{64}/$sum/" \
    -e "s/0\.0\.0/$version/g" \
    ${downloads:+-e "s|https://[^\"]*/releases/download/v[^/]*|$downloads|"} \
    "$from/$file" > "$tap/$file"
  echo "$file: $version $sum"
}

write_formula() {
  local file="Formula/$cli.rb"
  local archives=(
    "$cli-VERSION-macos-arm64.tar.gz"
    "$cli-VERSION-linux-arm64.tar.gz"
    "$cli-VERSION-linux-x86_64.tar.gz"
  )
  local map_file
  map_file=$(mktemp)
  local found=0
  for tmpl in "${archives[@]}"; do
    local archive=${tmpl//VERSION/$version}
    local sum
    sum=$(lookup_sum "$tmpl")
    if [[ "$sum" =~ ^[0-9a-f]{64}$ ]]; then
      printf '%s %s\n' "$archive" "$sum" >> "$map_file"
      echo "$file ($archive): $version $sum"
      found=$((found + 1))
    elif ((allow_missing == 0)); then
      rm -f "$map_file"
      echo "update-tap: no checksum for $archive" >&2
      exit 1
    fi
  done
  if ((found == 0)); then
    rm -f "$map_file"
    echo "update-tap: no matching formula checksums in $sums" >&2
    exit 1
  fi

  mkdir -p "$tap/$(dirname "$file")"
  awk -v ver="$version" -v dl="$downloads" -v map="$map_file" '
    BEGIN {
      while ((getline line < map) > 0) {
        split(line, parts, " ")
        sums[parts[1]] = parts[2]
      }
      close(map)
      current_archive = ""
    }
    {
      gsub(/0\.0\.0/, ver)
      if (dl != "") {
        sub(/https:\/\/[^"]*\/releases\/download\/v[^\/]*/, dl)
      }
      if ($0 ~ /^[[:space:]]*url[[:space:]]+"/) {
        s = $0
        sub(/^.*\//, "", s)
        sub(/".*$/, "", s)
        current_archive = s
      }
      if ($0 ~ /^[[:space:]]*sha256[[:space:]]+"0{64}"/ && current_archive != "" && (current_archive in sums)) {
        sub(/0{64}/, sums[current_archive])
        current_archive = ""
      }
      print
    }
  ' "$from/$file" > "$tap/$file"
  rm -f "$map_file"

  if ((allow_missing == 0)) && grep -qE '0{64}' "$tap/$file"; then
    echo "update-tap: unresolved placeholder checksum in $tap/$file" >&2
    exit 1
  fi
}

write_cask
write_formula
