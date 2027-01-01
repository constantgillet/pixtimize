# syntax=docker/dockerfile:1

# ---- Build stage ----
FROM rust:1-trixie AS builder

WORKDIR /app

# Build dependencies:
# - cmake + C toolchain + perl: required by aws-lc-rs (TLS)
# - libvips-dev + pkg-config: image processing (headers, static/shared libs, .pc)
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        cmake build-essential perl pkg-config libvips-dev \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src

RUN cargo build --release

# ---- Runtime stage ----
FROM debian:trixie-slim

# ca-certificates for outbound HTTPS; libvips42t64 (+ libglib2.0-0t64) are the shared
# libraries the binary links against at runtime.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates libvips42t64 libglib2.0-0t64 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/pixtimize /usr/local/bin/pixtimize

ENV PORT=3000
# glibc otherwise keeps a separate heap per thread, which roughly doubles the
# memory used by image processing.
ENV MALLOC_ARENA_MAX=2
EXPOSE 3000

CMD ["pixtimize"]
