#!/usr/bin/env bash
# Build helper for miyami.
#
# The host has no C toolchain, therefore cargo runs inside a container
# (tools/builder.Dockerfile: rust:1.99-alpine + rustfmt + clippy) and produces
# a *statically linked* musl binary that runs directly on the host.
#
# Set SXN_TARGET_VOL=<docker volume> to keep the target directory in a docker
# volume (by default it is ./target of the checkout).  The main checkout uses
# the volume's root, a git worktree its own subdirectory /target/wt/<name>:
# cargo hashes path dependencies relative to the workspace, so two checkouts
# in one target directory would reuse each other's crates.
#
# The container runs as the current user so that the files stay owned by the user.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
IMAGE="${SXN_BUILD_IMAGE:-miyami-builder:1.99}"
CARGO_HOME_VOL="sxn-cargo-home"

usage() {
    cat <<EOF
usage: $0 [cargo args...]

Examples:
  $0 build --release
  $0 test --workspace
  $0 fmt --all
  $0 clippy --workspace --all-targets -- -D warnings
  SXN_TARGET_VOL=sxn-target $0 test --workspace   # shared target directory
EOF
}

if [[ $# -eq 0 ]]; then
    usage
    exit 1
fi

if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
    docker build -q -t "$IMAGE" -f "$ROOT/tools/builder.Dockerfile" "$ROOT/tools" >/dev/null
fi

volumes=(-v "$ROOT:$ROOT" -v "${CARGO_HOME_VOL}:/usr/local/cargo")
fix_perms="/usr/local/cargo"
target_env=()
if [[ -n "${SXN_TARGET_VOL:-}" ]]; then
    volumes+=(-v "${SXN_TARGET_VOL}:/target")
    target_dir=/target
    # a worktree has a .git file, the main checkout a .git directory
    [[ -f "$ROOT/.git" ]] && target_dir="/target/wt/$(basename "$ROOT")"
    target_env=(-e CARGO_TARGET_DIR="$target_dir")
    fix_perms="$fix_perms /target"
fi

# the cargo registry (and the shared target) live in docker volumes owned by root
docker run --rm "${volumes[@]}" alpine sh -c "chmod -R a+rwX $fix_perms" >/dev/null 2>&1 || true

exec docker run --rm -i \
    --user "$(id -u):$(id -g)" \
    -e HOME=/tmp \
    "${volumes[@]}" \
    -w "$ROOT" \
    -e CARGO_HOME=/usr/local/cargo \
    -e CARGO_TERM_COLOR=never \
    "${target_env[@]}" \
    "$IMAGE" \
    cargo "$@"
