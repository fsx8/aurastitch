# syntax=docker/dockerfile:1

# Minimal headless build for AuraStitch (engine + CLI).
#
# Notes:
# - Builds the default features (no GPU) for portability.
# - rust-toolchain.toml pins the compiler; RUST_IMAGE only sets the base image.

ARG RUST_IMAGE=rust:stable-bookworm

FROM ${RUST_IMAGE} AS builder
WORKDIR /work

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates pkg-config \
  && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates

RUN cargo build --release -p aurastitch-cli -p aurastitch-engine

FROM debian:bookworm-slim AS runtime
WORKDIR /work

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

COPY --from=builder /work/target/release/aurastitch-cli /usr/local/bin/aurastitch-cli
COPY --from=builder /work/target/release/aurastitch-engine /usr/local/bin/aurastitch-engine

ENTRYPOINT ["aurastitch-cli"]
