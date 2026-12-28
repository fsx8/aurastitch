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

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates

RUN cargo build --release -p panobella-cli -p panobella-engine

FROM debian:bookworm-slim AS runtime
WORKDIR /work

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

COPY --from=builder /work/target/release/panobella-cli /usr/local/bin/panobella-cli
COPY --from=builder /work/target/release/panobella-engine /usr/local/bin/panobella-engine

ENTRYPOINT ["panobella-cli"]
