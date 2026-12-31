#!/bin/sh
# Install or upgrade miyami using a registry image (or an existing local image).
set -eu

PORT="${MIYAMI_PORT:-8080}"
NAME="${MIYAMI_NAME:-miyami}"
IMAGE="${MIYAMI_IMAGE:-miyami:1.0.0-rc.1}"
SETTINGS="${MIYAMI_SETTINGS:-miyami-settings.yml}"
PULL="${MIYAMI_PULL:-0}"
BIND="${MIYAMI_BIND_ADDRESS:-127.0.0.1}"

if ! command -v docker > /dev/null 2>&1; then
    echo "docker is needed: https://docs.docker.com/get-docker/" >&2
    exit 1
fi

if [ "$PULL" = 1 ]; then
    echo "==> pulling $IMAGE"
    docker pull "$IMAGE"
else
    docker image inspect "$IMAGE" >/dev/null
fi

# Docker's bind mount requires an absolute path. Existing settings and
# their secret remain in use when upgrading an older installation.
case "$SETTINGS" in
    /*) ;;
    *) SETTINGS="$PWD/$SETTINGS" ;;
esac
ENV_FILE="${MIYAMI_ENV_FILE:-$SETTINGS.env}"
case "$ENV_FILE" in
    /*) ;;
    *) ENV_FILE="$PWD/$ENV_FILE" ;;
esac

if [ ! -f "$SETTINGS" ]; then
    echo "==> writing the settings to $SETTINGS"
    # The container's user needs to read the YAML. Keep the actual secret
    # in a separate host-only file instead of in the world-readable YAML.
    if [ ! -f "$ENV_FILE" ]; then
        (umask 077; printf 'SEARXNG_SECRET=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" > "$ENV_FILE")
    fi
    tmp_settings=$(mktemp "$SETTINGS.tmp.XXXXXX")
    if ! docker run --rm --entrypoint cat "$IMAGE" /etc/searxng/settings.yml > "$tmp_settings"; then
        rm -f "$tmp_settings"
        exit 1
    fi
    chmod 644 "$tmp_settings"
    mv "$tmp_settings" "$SETTINGS"
fi

set --
if [ -f "$ENV_FILE" ]; then
    set -- --env-file "$ENV_FILE"
fi

# Validate configuration before changing any existing container.
echo "==> checking the settings"
docker run --rm "$@" -v "$SETTINGS:/etc/searxng/settings.yml:ro,z" "$IMAGE" --check

# Reserve a separate candidate container. If it cannot start or fails health
# checks, its predecessor is restored with its original name and running state.
candidate=""
previous=""
previous_running=false
previous_renamed=false
cleanup() {
    status=$?
    trap - EXIT HUP INT TERM
    if [ "$status" -ne 0 ]; then
        if [ -n "$candidate" ]; then
            docker rm -f "$candidate" >/dev/null 2>&1 || true
        fi
        if [ -n "$previous" ]; then
            if [ "$previous_renamed" = true ]; then
                docker rename "$previous" "$NAME" || echo "restore container name failed: $previous" >&2
            fi
            if [ "$previous_running" = true ]; then
                docker start "$previous" >/dev/null || echo "restart failed: $previous" >&2
            fi
        fi
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' HUP TERM

echo "==> preparing $NAME on port $PORT"
candidate=$(docker create --name "$NAME-candidate-$$" --restart unless-stopped \
    --read-only --cap-drop ALL --security-opt no-new-privileges:true \
    --log-opt max-size=10m --log-opt max-file=3 \
    -p "$BIND:$PORT:8080" "$@" -v "$SETTINGS:/etc/searxng/settings.yml:ro,z" "$IMAGE")
previous=$(docker container inspect -f '{{.Id}}' "$NAME" 2>/dev/null || true)
if [ -n "$previous" ]; then
    previous_running=$(docker inspect -f '{{.State.Running}}' "$previous")
    if [ "$previous_running" = true ]; then
        docker stop "$previous" >/dev/null
    fi
    docker rename "$previous" "$NAME-previous-$$"
    previous_renamed=true
fi

docker rename "$candidate" "$NAME"
docker start "$candidate" >/dev/null
healthy=false
for i in $(seq 1 30); do
    if docker exec "$candidate" wget -qO- http://127.0.0.1:8080/healthz >/dev/null 2>&1; then
        healthy=true
        break
    fi
    sleep 2
done
if [ "$healthy" != true ]; then
    echo "==> the candidate did not become healthy; restoring the previous container" >&2
    docker logs --tail 30 "$candidate" >&2 || true
    exit 1
fi
if [ -n "$previous" ]; then
    docker rm "$previous" >/dev/null || echo "previous container retained: $previous" >&2
fi
trap - EXIT HUP INT TERM

echo
echo "miyami runs on http://$BIND:$PORT"
echo "  your settings: $SETTINGS  (edit it, then: docker restart $NAME)"
if [ -f "$ENV_FILE" ]; then
    echo "  your secret:   $ENV_FILE  (keep this file across upgrades)"
fi
echo "  the logs:      docker logs -f $NAME"
echo "  the stop:      docker rm -f $NAME"
