# Development toolchain for short-lived Cargo commands.
FROM rust:1.99-alpine@sha256:44819b27be4c97b0e4d7203bd2e02c4820f97700211b6a37fb4c246a2de59383
RUN rustup component add rustfmt clippy \
    && addgroup -S -g 1000 builder \
    && adduser -S -D -u 1000 -G builder builder \
    && chown -R builder:builder /usr/local/cargo
ENV HOME=/home/builder
USER builder
# This image executes CLI build tasks. Their exit status is the health signal.
HEALTHCHECK NONE
