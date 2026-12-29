#!/usr/bin/env bash
# Runs a part of the Rust test suite: test-shard.sh <shard>...
#
#   core-lib    unit tests of panobella-core
#   regression  its integration tests, and all of panobella-tests
#   cli         the command line tool and the Python module
#   workspace   every crate that has no shard of its own, new ones included
#   crates      the four above in one build, for a runner that does them all
#   desktop     the desktop crate
#
# Each shard is one Cargo call for its tests: Cargo picks the features of the
# shared dependencies per call, so a second one would compile the core again.
set -euo pipefail

# The settings that make the image tests fast.
fast=(--config .github/ci-tests.toml)
bin=$PWD/target/debug
exe=
if [[ "${RUNNER_OS:-}" == Windows ]]; then exe=.exe; fi

# A failure does not keep the rest from running.
failed=false
run() { "$@" || failed=true; }

nextest() { run cargo nextest run "${fast[@]}" --no-fail-fast "$@"; }
# nextest leaves out documentation examples.
doctest() { run cargo test "${fast[@]}" --doc "$@"; }
# The regression runner on its smallest dataset, as built for the tests.
runner() { run "$bin/panobella-tests$exe" --dataset indoor-5; }

# The Python tests compare the module with the command line tool, which the
# same call has built.
export PANOBELLA_CLI_BIN=$bin/panobella-cli$exe

for shard in "$@"; do
  echo "::group::$shard"
  case "$shard" in
    core-lib) nextest -p panobella-core --lib ;;
    regression)
      # Everything but the unit tests above; panobella-tests has no library.
      nextest -p panobella-core -p panobella-tests --bins --examples --test '*'
      runner ;;
    cli) nextest -p panobella-cli -p panobella-py ;;
    workspace)
      rest=(--workspace)
      for crate in core tests cli py tauri; do rest+=(--exclude "panobella-$crate"); done
      nextest "${rest[@]}"
      doctest "${rest[@]}" ;;
    crates)
      nextest --workspace --exclude panobella-tauri
      runner
      doctest --workspace --exclude panobella-tauri ;;
    desktop)
      # Little to compute, and by far the most dependencies: no optimisation.
      run cargo test -p panobella-tauri ;;
    crates-desktop)
      nextest --workspace --exclude panobella-tauri
      runner
      doctest --workspace --exclude panobella-tauri
      run cargo test -p panobella-tauri ;;
    *)
      echo "unknown shard: $shard" >&2
      exit 2 ;;
  esac
  echo "::endgroup::"
done

if $failed; then exit 1; fi
