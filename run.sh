#!/usr/bin/env bash
# Start / stop / restart the searxng-rs instance used for testing.
#
#   ./run.sh start [port]
#   ./run.sh stop
#   ./run.sh restart [port]
#   ./run.sh status
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="$ROOT/target/release/searxng-rs"
PIDFILE="/tmp/opencode/searxng-rs.pid"
LOGFILE="/tmp/opencode/searxng-rs.log"
PORT="${2:-8081}"
BIND="${BIND:-127.0.0.1}"

start() {
    if [[ ! -x "$BIN" ]]; then
        echo "binary not found: $BIN (run ./build.sh build --release)" >&2
        exit 1
    fi
    mkdir -p "$(dirname "$PIDFILE")"
    setsid nohup "$BIN" --bind-address "$BIND" --port "$PORT" --log-level info \
        > "$LOGFILE" 2>&1 < /dev/null &
    echo $! > "$PIDFILE"
    sleep 1
    echo "started (pid $(cat "$PIDFILE")) on http://$BIND:$PORT"
}

stop() {
    if [[ -f "$PIDFILE" ]]; then
        kill "$(cat "$PIDFILE")" 2>/dev/null && echo "stopped"
        rm -f "$PIDFILE"
    else
        echo "not running"
    fi
}

case "${1:-status}" in
    start) start ;;
    stop) stop ;;
    restart) stop; sleep 1; start ;;
    status)
        if [[ -f "$PIDFILE" ]] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then
            echo "running (pid $(cat "$PIDFILE"))"
        else
            echo "not running"
        fi
        ;;
    *) echo "usage: $0 {start|stop|restart|status} [port]"; exit 1 ;;
esac
