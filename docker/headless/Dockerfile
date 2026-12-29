# syntax=docker/dockerfile:1

# Minimal headless build for Panobella (engine + CLI).
#
# Notes:
# - Builds the default features (no GPU) for portability.
# - rust-toolchain.toml pins the compiler; RUST_IMAGE only sets the base image.

ARG RUST_IMAGE=rust:bookworm

FROM ${RUST_IMAGE} AS builder
WORKDIR /work

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates pkg-config \
  && rm -rf /var/lib/apt/lists/*

COPY rust-toolchain.toml ./
RUN version=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml) \
  && rustup toolchain install "$version" --profile minimal --no-self-update

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/work/target \
    cargo build --release --locked -p panobella-cli -p panobella-engine \
  && mkdir -p /out \
  && cp /work/target/release/panobella-cli /work/target/release/panobella-engine /out/

FROM debian:bookworm-slim AS runtime
WORKDIR /work

ARG VERSION=dev
LABEL org.opencontainers.image.title="Panobella headless" \
      org.opencontainers.image.description="Panorama stitcher CLI and engine daemon" \
      org.opencontainers.image.source="https://github.com/fsx8/panobella" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later" \
      org.opencontainers.image.version="${VERSION}"

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

COPY --from=builder /out/panobella-cli /usr/local/bin/panobella-cli
COPY --from=builder /out/panobella-engine /usr/local/bin/panobella-engine
COPY LICENSE /usr/share/doc/panobella/LICENSE

ENTRYPOINT ["panobella-cli"]
