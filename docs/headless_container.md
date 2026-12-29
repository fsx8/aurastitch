# Headless container

This repository ships a minimal container build suitable for running headless stitching jobs.

## Registry image

`.github/workflows/container-image.yml` is prepared to publish multi-arch
images (`linux/amd64` and `linux/arm64`) to
`ghcr.io/<owner>/panobella-headless` on each published, non-prerelease GitHub
release (tagged with `<version>`, `<major>.<minor>`, and `latest`). It has not
been published yet.

Started by hand without `push=true`, the workflow only builds and smoke-tests
both architectures.

## Build

```bash
docker build -f docker/headless/Dockerfile -t panobella-headless .
```

`rust-toolchain.toml` pins the compiler. `--build-arg RUST_IMAGE=…` changes the
base image.

## Run

Mount a working directory containing your inputs/projects:

```bash
docker run --rm \
  -v "$(pwd)":/work \
  -w /work \
  panobella-headless \
  --input images/*.jpg \
  --output out/pano.png \
  --force
```

Engine daemon mode:

```bash
docker run --rm \
  -p 9876:9876 \
  --entrypoint panobella-engine \
  panobella-headless \
  daemon --bind 0.0.0.0:9876
```

If you change Panobella and let others use it over a network, section 13 of its
[licence](../LICENSE) asks you to offer them the source of your version.

## Shared cache mode

For multi-worker/queue-style runs that share a cache directory between workers, enable shared cache
mode to prioritize integrity and handle concurrent writers safely.

- CLI (container entrypoint): add `--cache-shared` when using `--cache-dir ...`
- Engine runner: add `--shared-cache`
