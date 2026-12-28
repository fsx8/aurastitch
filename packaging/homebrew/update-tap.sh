#!/usr/bin/env bash
# Writes the cask and the formula of one release into a checkout of the tap.
# It changes files only; look at them, then commit and push the tap yourself,
# or let .github/workflows/homebrew-tap.yml do it.
#
# Usage: update-tap.sh <tap-checkout> <version> <checksum-file> [<download-url>]
#
# The checksum file is SHA256SUMS of the release. The download URL is the
# folder of the archives; test-install.sh points it at a local one.
set -euo pipefail

usage="usage: update-tap.sh <tap-checkout> <version> <checksum-file> [<download-url>]"
tap=${1:?$usage}
version=${2:?$usage}
sums=${3:?$usage}
downloads=${4:-}
here=$(cd "$(dirname "$0")" && pwd -P)
from=$here/tap
source "$here/../names.env"

[[ -d "$tap" ]] || { echo "update-tap: no folder $tap" >&2; exit 1; }
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "update-tap: odd version $version" >&2; exit 1; }

write() {
  local file=$1 archive=$2 sum
  archive=${archive//VERSION/$version}
  sum=$(awk -v name="$archive" '$2 == name { print $1 }' "$sums")
  [[ "$sum" =~ ^[0-9a-f]{64}$ ]] || { echo "update-tap: no checksum for $archive" >&2; exit 1; }
  mkdir -p "$tap/$(dirname "$file")"
  sed -E \
    -e "s/0{64}/$sum/" \
    -e "s/0\.0\.0/$version/g" \
    ${downloads:+-e "s|https://[^\"]*/releases/download/v[^/]*|$downloads|"} \
    "$from/$file" > "$tap/$file"
  echo "$file: $version $sum"
}

write "Casks/$app.rb" "$app-VERSION-macos-arm64.zip"
write "Formula/$cli.rb" "$cli-VERSION-macos-arm64.tar.gz"
