# The build image used by ./build.sh: the rust toolchain plus rustfmt and clippy.
FROM rust:1.99-alpine
RUN rustup component add rustfmt clippy
