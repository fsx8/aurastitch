#!/usr/bin/env bash
# Decides which jobs of ci.yml run, and writes that to $GITHUB_OUTPUT.
#
# A push or pull request runs the checks its files can affect. A push is
# compared with the last commit of the branch that passed, not with the commit
# before it, so a failed or cancelled run never hides behind a later push that
# touches something else. Whatever cannot be decided runs everything.
#
# Standard runners are free for a public repository, so every push checks Linux
# and macOS. In a private copy macOS minutes cost ten times as much as Linux
# ones: there it only runs by hand (scope "all") or with the label "full-ci".
# Windows only runs by hand (scope "windows"): nobody develops on it.
#
# Usage: plan.sh, or plan.sh classify < list-of-paths (to try the rules).
set -euo pipefail

rust=false desktop=false frontend=false container=false deps=false
all_linux() { rust=true desktop=true frontend=true container=true deps=true; }

# The first matching pattern wins; `*` also matches slashes here.
classify() {
  local file
  while IFS= read -r file; do
    case "$file" in
      .github/workflows/ci.yml | .github/ci-tests.toml | .github/actions/* | .github/scripts/*)
        all_linux ;;
      .github/* | packaging/* | site/*) ;; # release.yml / site.yml check these
      docker/* | .dockerignore) container=true ;;
      Cargo.toml | Cargo.lock | rust-toolchain.toml | .cargo/* | */Cargo.toml)
        rust=true container=true deps=true ;;
      deny.toml) deps=true ;;
      # The version in here is part of the frontend build.
      crates/panobella-tauri/src-tauri/tauri.conf.json) desktop=true frontend=true ;;
      # The help panel embeds these documents and checks their links.
      crates/panobella-tauri/src-tauri/* | crates/panobella-tauri/docs/* | docs/*)
        desktop=true ;;
      # Written by Rust, read by the frontend tests, compared by both.
      crates/panobella-tauri/e2e/__fixtures__/* | crates/panobella-tauri/src/*/golden/*)
        rust=true frontend=true ;;
      crates/panobella-tauri/*) frontend=true ;;
      crates/*) rust=true ;;
      *.md | LICENSE | epics/* | corpus/* | setup_env.sh | .gitignore | *.svg) ;;
      *) all_linux ;;
    esac
  done
  # The desktop crate is built from the Rust crates.
  if $rust; then desktop=true; fi
}

show() {
  printf 'rust=%s\ndesktop=%s\nfrontend=%s\ncontainer=%s\ndeps=%s\n' \
    "$rust" "$desktop" "$frontend" "$container" "$deps"
}

if [[ "${1:-}" == classify ]]; then
  classify
  show
  exit
fi

api() { gh api "repos/$GITHUB_REPOSITORY/$1" --jq "$2"; }

# Prints the changed paths, or fails when they are not known for certain.
changed_files() {
  local base=$1 head=$2 status
  [[ -n "$base" && -n "$head" ]] || return 1
  status=$(api "compare/$base...$head" '.status') || return 1
  # Diverged: history was rewritten, or main moved on under a pull request.
  # GitHub then compares with the merge base, which is right for the latter.
  [[ "$status" == ahead || "$status" == identical || "$EVENT" == pull_request ]] || return 1
  # The API lists 300 files at most. A rename counts for both of its paths.
  [[ $(api "compare/$base...$head" '.files | length') -lt 300 ]] || return 1
  api "compare/$base...$head" '.files[] | .filename, (.previous_filename // empty)'
}

private=$(gh api "repos/$GITHUB_REPOSITORY" --jq .private || echo true)
linux=true macos=false windows=false weekly=false
if [[ "$private" == false ]]; then macos=true; fi

case "$EVENT" in
  schedule) all_linux; macos=true weekly=true ;;
  workflow_dispatch)
    case "$SCOPE" in
      linux) all_linux; macos=false ;;
      windows) desktop=true rust=true linux=false macos=false windows=true ;;
      weekly) macos=false weekly=true ;;
      *) all_linux; macos=true ;;
    esac ;;
  *)
    if [[ "$EVENT" == pull_request ]]; then
      base=$PR_BASE head=$PR_HEAD
      if [[ "$FULL_CI" == true ]]; then macos=true; fi
    else
      head=$GITHUB_SHA
      base=$(api "actions/workflows/ci.yml/runs?branch=$GITHUB_REF_NAME&event=push&status=success&per_page=1" \
        '.workflow_runs[0].head_sha // empty' || true)
    fi
    if files=$(changed_files "$base" "$head"); then
      echo "Compared $base with $head:"
      echo "$files"
      classify <<<"$files"
    else
      echo "No commit to compare with: running everything."
      all_linux
    fi
    # Free runners: check the container with every change to the code.
    if [[ "$private" == false ]] && $rust; then container=true; fi ;;
esac

# Each entry is one runner; test-shard.sh says what the names cover. Linux
# runners have the fewest cores for the work, so there it is split further.
linux_runner=${LINUX_RUNNER:-ubuntu-latest}
lint=() shards=()
add() {
  local os=$1 shard
  shift
  lint+=("\"$os\"")
  for shard in "$@"; do shards+=("{\"os\":\"$os\",\"shards\":\"$shard\"}"); done
}
if $rust; then
  if $linux; then
    add "$linux_runner" core-lib regression cli workspace desktop
  fi
  # Pin macos-15 (matches release.yml) and run crates+desktop on one runner to
  # cut peak-hour GitHub macOS arm64 queue contention.
  if $macos; then add macos-15 crates-desktop; fi
  if $windows; then add windows-latest crates desktop; fi
elif $desktop; then
  add "$linux_runner" desktop
  if $macos; then add macos-15 desktop; fi
fi
list() { local IFS=,; echo "[$*]"; }

{
  show
  echo "weekly=$weekly"
  echo "linux=$linux"
  echo "lint_os=$(list ${lint[@]+"${lint[@]}"})"
  echo "test_shards=$(list ${shards[@]+"${shards[@]}"})"
} | tee -a "$GITHUB_OUTPUT"
