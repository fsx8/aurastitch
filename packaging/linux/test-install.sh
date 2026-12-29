#!/usr/bin/env bash
# Installs finished Linux release packages in clean containers, launches the
# desktop app under a virtual screen (xvfb), and stitches the real-boat photos
# with the command-line tool, comparing the output with the canonical baseline.
#
# Usage:
#   test-install.sh [--format all|deb|rpm|appimage|cli] [--evidence <dir>] <dist-dir>
#
# Environment overrides:
#   DEB_IMAGE       container image for .deb test      (default: ubuntu:24.04)
#   RPM_IMAGE       container image for .rpm test      (default: fedora:latest)
#   APPIMAGE_IMAGE  container image for .AppImage test (default: ubuntu:24.04)
#   CLI_IMAGE       container image for .tar.gz test   (default: debian:bookworm-slim)
#
# Needs docker. Run on the same architecture as the packages in <dist-dir>.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$here/../.." && pwd -P)
source "$root/packaging/names.env"

format=all
evidence=""
dist=""

while (($# > 0)); do
  case "$1" in
    --format)
      format=${2:?missing value for --format}
      shift 2
      ;;
    --evidence)
      evidence=${2:?missing value for --evidence}
      shift 2
      ;;
    -h | --help)
      sed -n '2,18p' "$0"
      exit 0
      ;;
    -*)
      echo "test-install: unknown option: $1" >&2
      exit 1
      ;;
    *)
      dist=$1
      shift
      ;;
  esac
done

[[ -n "$dist" ]] || { echo "usage: test-install.sh [--format all|deb|rpm|appimage|cli] [--evidence <dir>] <dist-dir>" >&2; exit 1; }
dist=$(cd "$dist" && pwd -P)

version=$(node -p "require('$root/crates/panobella-tauri/src-tauri/tauri.conf.json').version")

raw_arch=$(uname -m)
case "$raw_arch" in
  x86_64) arch=x86_64 ;;
  aarch64 | arm64) arch=arm64 ;;
  *)
    echo "test-install: unsupported architecture: $raw_arch" >&2
    exit 1
    ;;
esac

deb_image=${DEB_IMAGE:-ubuntu:24.04}
rpm_image=${RPM_IMAGE:-fedora:latest}
appimage_image=${APPIMAGE_IMAGE:-ubuntu:24.04}
cli_image=${CLI_IMAGE:-debian:bookworm-slim}

case "$format" in
  all | deb | rpm | appimage | cli) ;;
  *)
    echo "test-install: invalid --format '$format' (expected all, deb, rpm, appimage, or cli)" >&2
    exit 1
    ;;
esac

work=$(mktemp -d)
cleanup() { rm -rf "$work"; }
trap cleanup EXIT

if [[ -n "$evidence" ]]; then
  mkdir -p "$evidence"
  evidence=$(cd "$evidence" && pwd -P)
else
  evidence=$work/evidence
  mkdir -p "$evidence"
fi

dataset="$root/crates/panobella-tests/datasets/real-boat"
baseline="$root/crates/panobella-tests/baseline/real_photo/real-boat/panorama.png"

run_gui_check_in_container() {
  local label=$1 image=$2 pkg_file=$3 setup_script=$4
  echo "== start test: $label ($image)"
  mkdir -p "$evidence/$label"
  docker run --rm \
    -v "$dist":/dist:ro \
    -v "$evidence/$label":/evidence \
    -e "PKG_FILE=$pkg_file" \
    -e "VERSION=$version" \
    -e "CLI_NAME=$cli" \
    -e "LABEL=$label" \
    "$image" bash -euo pipefail -c "
      trap 'chmod -R a+rX /evidence 2>/dev/null || true' EXIT
      $setup_script
      echo \"launching: \$APP_CMD\"
      export HOME=\"\$(mktemp -d)\"
      export XDG_RUNTIME_DIR=\"\$(mktemp -d)\"
      export DBUS_SESSION_BUS_ADDRESS=/dev/null
      export WEBKIT_FORCE_SANDBOX=0
      cat > /tmp/smoke.sh <<'EOS'
set -euo pipefail
\$APP_CMD > /evidence/app.log 2>&1 &
APP_PID=\$!
found=\"\"
for i in \$(seq 1 60); do
  if xdotool search --onlyvisible --name '^Panobella\$' >/dev/null 2>&1; then
    found=yes
    break
  fi
  if ! kill -0 \"\$APP_PID\" 2>/dev/null; then
    echo \"::error::\$LABEL exited before showing a window\"
    cat /evidence/app.log
    exit 1
  fi
  sleep 1
done
if [ -z \"\$found\" ]; then
  echo \"::error::no visible window titled ^Panobella\$ within 60s for \$LABEL\"
  cat /evidence/app.log
  exit 1
fi
sleep 3
import -window root /evidence/xvfb-root.png
kill \"\$APP_PID\" 2>/dev/null || true
wait \"\$APP_PID\" 2>/dev/null || true
EOS
      export APP_CMD LABEL
      xvfb-run -a --server-args=\"-screen 0 1280x800x24\" bash /tmp/smoke.sh
      size=\$(stat -c%s /evidence/xvfb-root.png)
      echo \"\$LABEL screenshot: \${size} bytes\"
      if [ \"\$size\" -lt 10240 ]; then
        echo \"::error::\$LABEL window looks empty (screenshot of \${size} bytes)\"
        cat /evidence/app.log
        exit 1
      fi
      if grep -q 'panicked' /evidence/app.log; then
        echo \"::error::\$LABEL app log contains a panic\"
        cat /evidence/app.log
        exit 1
      fi
    "
  echo "== $label: ok"
}

test_deb() {
  local pkg="$app-$version-linux-$arch.deb"
  [[ -f "$dist/$pkg" ]] || { echo "test-install: missing $dist/$pkg" >&2; exit 1; }
  run_gui_check_in_container "deb" "$deb_image" "$pkg" '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    apt-get install -y --no-install-recommends \
      "/dist/$PKG_FILE" xvfb xauth xdotool imagemagick ca-certificates procps
    if ! command -v panobella-tauri >/dev/null 2>&1; then
      echo "deb did not install panobella-tauri on PATH" >&2
      exit 1
    fi
    ls /usr/share/applications/*[Pp]anobella*.desktop >/dev/null
    bundled=$(find /usr/lib -name "$CLI_NAME" -type f -executable 2>/dev/null | head -n 1 || true)
    if [[ -z "$bundled" ]]; then
      echo "deb did not install executable bundled $CLI_NAME under /usr/lib" >&2
      exit 1
    fi
    "$bundled" --version | grep -F "$VERSION"
    APP_CMD="panobella-tauri"
  '
}

test_rpm() {
  local pkg="$app-$version-linux-$arch.rpm"
  [[ -f "$dist/$pkg" ]] || { echo "test-install: missing $dist/$pkg" >&2; exit 1; }
  run_gui_check_in_container "rpm" "$rpm_image" "$pkg" '
    dnf install -y \
      "/dist/$PKG_FILE" xorg-x11-server-Xvfb xauth xdotool ImageMagick procps-ng
    if ! command -v panobella-tauri >/dev/null 2>&1; then
      echo "rpm did not install panobella-tauri on PATH" >&2
      exit 1
    fi
    ls /usr/share/applications/*[Pp]anobella*.desktop >/dev/null
    bundled=$(find /usr/lib /usr/lib64 -name "$CLI_NAME" -type f -executable 2>/dev/null | head -n 1 || true)
    if [[ -z "$bundled" ]]; then
      echo "rpm did not install executable bundled $CLI_NAME under /usr/lib*" >&2
      exit 1
    fi
    "$bundled" --version | grep -F "$VERSION"
    APP_CMD="panobella-tauri"
  '
}

test_appimage() {
  local pkg="$app-$version-linux-$arch.AppImage"
  [[ -f "$dist/$pkg" ]] || { echo "test-install: missing $dist/$pkg" >&2; exit 1; }
  run_gui_check_in_container "appimage" "$appimage_image" "$pkg" '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    apt-get install -y --no-install-recommends \
      xvfb xauth xdotool imagemagick ca-certificates procps \
      libglib2.0-0 libwayland-client0 libwayland-cursor0 libwayland-egl1 \
      libegl1 libgl1 libfontconfig1 libdbus-1-3
    cp "/dist/$PKG_FILE" /tmp/Panobella.AppImage
    chmod 0755 /tmp/Panobella.AppImage
    export APPIMAGE_EXTRACT_AND_RUN=1
    cd /tmp
    /tmp/Panobella.AppImage --appimage-extract >/dev/null
    bundled=$(find /tmp/squashfs-root -name "$CLI_NAME" -type f -executable 2>/dev/null | head -n 1 || true)
    if [[ -z "$bundled" ]]; then
      echo "AppImage did not bundle executable $CLI_NAME" >&2
      exit 1
    fi
    "$bundled" --version | grep -F "$VERSION"
    rm -rf /tmp/squashfs-root
    APP_CMD="/tmp/Panobella.AppImage"
  '
}

test_cli() {
  local pkg="$cli-$version-linux-$arch.tar.gz"
  [[ -f "$dist/$pkg" ]] || { echo "test-install: missing $dist/$pkg" >&2; exit 1; }
  echo "== start test: cli ($cli_image)"
  mkdir -p "$evidence/cli"
  docker run --rm \
    -v "$dist":/dist:ro \
    -v "$dataset":/dataset:ro \
    -v "$evidence/cli":/evidence \
    -e "PKG_FILE=$pkg" \
    -e "VERSION=$version" \
    -e "CLI_NAME=$cli" \
    "$cli_image" sh -eu -c '
      trap "chmod -R a+rX /evidence 2>/dev/null || true" EXIT
      mkdir -p /tmp/tool
      tar -xzf "/dist/$PKG_FILE" -C /tmp/tool --strip-components 1
      test -f /tmp/tool/LICENSE
      test -s /tmp/tool/THIRD_PARTY_LICENSES.txt
      "/tmp/tool/$CLI_NAME" --version | grep -F "$VERSION"
      "/tmp/tool/$CLI_NAME" stitch -i /dataset/*.jpg --out /evidence/boat.png
      test -s /evidence/boat.png
    '

  if [[ -f "$baseline" ]] && command -v compare >/dev/null 2>&1; then
    echo "== compare cli boat.png with canonical baseline"
    base_size=$(identify -format '%wx%h' "$baseline")
    got_size=$(identify -format '%wx%h' "$evidence/cli/boat.png")
    echo "dimensions: baseline=$base_size got=$got_size"
    if [[ "$base_size" != "$got_size" ]]; then
      echo "test-install: dimension mismatch ($got_size != $base_size)" >&2
      exit 1
    fi
    compare -metric RMSE "$baseline" "$evidence/cli/boat.png" null: 2> "$evidence/cli/rmse.txt" || true
    cat "$evidence/cli/rmse.txt"
    # real-boat's canonical baseline is rendered with bare project defaults
    # (new_capture_settings: false in quality_lab.json), whereas `stitch`
    # enables optimum seams, automatic deghosting and source white balance.
    # Measured RMSE between the two on Linux ARM is 0.0598, so use a loose
    # gross-geometry ceiling here to catch blank, cropped or broken stitches.
    python3 - "$evidence/cli/rmse.txt" <<'PY'
import re, sys
text = open(sys.argv[1]).read()
m = re.search(r"\(([\d.eE+-]+)\)", text)
if not m:
    raise SystemExit(f"could not parse RMSE from: {text!r}")
val = float(m.group(1))
print(f"normalized RMSE = {val}")
assert val < 0.12, f"RMSE too high: {val}"
PY
  elif [[ -f "$baseline" ]]; then
    echo "test-install: warning: ImageMagick 'compare' not installed on host; skipping pixel comparison" >&2
  fi
  echo "== cli: ok"
}

case "$format" in
  all)
    test_cli
    test_deb
    test_rpm
    test_appimage
    ;;
  cli) test_cli ;;
  deb) test_deb ;;
  rpm) test_rpm ;;
  appimage) test_appimage ;;
esac

echo "test-install: ok ($format)"
