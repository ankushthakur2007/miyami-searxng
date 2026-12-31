# Build the searxng-rs server.
#
# The build runs in a container (the host has no C toolchain) and produces a
# statically linked musl binary that runs on any Linux host.
FROM rust:1.100-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS builder

WORKDIR /build

# dependency cache layer
COPY Cargo.toml Cargo.lock ./
COPY crates/sxn-core/Cargo.toml crates/sxn-core/
COPY crates/sxn-engines/Cargo.toml crates/sxn-engines/
COPY crates/sxn-web/Cargo.toml crates/sxn-web/
COPY crates/sxn-server/Cargo.toml crates/sxn-server/
RUN mkdir -p crates/sxn-core/src crates/sxn-engines/src crates/sxn-web/src crates/sxn-server/src \
    && echo "" > crates/sxn-core/src/lib.rs \
    && echo "" > crates/sxn-engines/src/lib.rs \
    && echo "" > crates/sxn-web/src/lib.rs \
    && echo "fn main() {}" > crates/sxn-server/src/main.rs \
    && cargo build --release --locked

COPY . .
# make sure the real sources are compiled (the cache layer above used stubs)
RUN touch crates/*/src/lib.rs crates/sxn-server/src/main.rs \
    && cargo build --release --locked \
    && cp target/release/searxng-rs /build/searxng-rs \
    && (strip /build/searxng-rs || true)

FROM alpine:3.25@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e

RUN apk upgrade --no-cache \
    && apk add --no-cache ca-certificates tzdata wget \
    && addgroup -S searxng && adduser -S -G searxng searxng

COPY --from=builder /build/searxng-rs /usr/local/bin/searxng-rs
COPY deploy/settings.yml /etc/searxng/settings.yml

USER searxng
EXPOSE 8080

ENV SEARXNG_BIND_ADDRESS=0.0.0.0 \
    SEARXNG_PORT=8080 \
    SEARXNG_SETTINGS_PATH=/etc/searxng/settings.yml \
    SEARXNG_LOG_LEVEL=info

HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
    CMD wget -qO- http://127.0.0.1:8080/healthz > /dev/null || exit 1

# last, so a new version does not rebuild the layers above; set by CI (docker build --build-arg VERSION=... --build-arg REVISION=...)
ARG VERSION=dev
ARG REVISION=unknown
LABEL org.opencontainers.image.title="miyami" \
      org.opencontainers.image.description="A Rust rewrite of the SearXNG metasearch engine (searxng-rs)" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later" \
      org.opencontainers.image.source="https://github.com/ankushthakur2007/miyami-searxng" \
      org.opencontainers.image.version="$VERSION" \
      org.opencontainers.image.revision="$REVISION"

ENTRYPOINT ["/usr/local/bin/searxng-rs"]
