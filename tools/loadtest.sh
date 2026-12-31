#!/usr/bin/env bash
# Load test of searxng-rs with mock engines only (no live site is asked).
#
#   SXN_TARGET_VOL=sxn-target ./build.sh build --release   # the binary
#   tools/loadtest.sh                                      # or SXN_IMAGE=<image> tools/loadtest.sh
#
# nginx serves one JSON answer to three json_engine engines (plus the
# in-process demo engine; busybox httpd was too slow: its short listen queue
# dropped connections, which showed up as 1 s retransmits in the p99); oha (ghcr.io/hatoo/oha) sends searches with a
# new random query each (no two share a search), at concurrency 1, 16 and 64,
# as JSON and as HTML.  The memory of the instance is sampled with docker
# stats.  The limiter is off: this measures the search, not the bot filter.
#
# Environment: PORT (18112) and MOCK_PORT (18122) on 127.0.0.1, DURATION of
# each run (15s), CONCURRENCY ("1 16 64"), SXN_IMAGE (run that image instead
# of the binary of this checkout in the docker volume SXN_TARGET_VOL).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${PORT:-18112}"
MOCK_PORT="${MOCK_PORT:-18122}"
DURATION="${DURATION:-15s}"
CONCURRENCY="${CONCURRENCY:-1 16 64}"
VOLUME="${SXN_TARGET_VOL:-sxn-target}"
OHA="${OHA_IMAGE:-ghcr.io/hatoo/oha:latest}"
MOCK="${MOCK_IMAGE:-public.ecr.aws/nginx/nginx:alpine-slim}"
NAME="sxn-loadtest-$$"
WORK="$(mktemp -d)"

stop_sampler() {
    if [[ -n "${SAMPLER:-}" ]]; then
        kill "$SAMPLER" 2>/dev/null || true
        wait "$SAMPLER" 2>/dev/null || true
        unset SAMPLER
    fi
}

cleanup() {
    local status=$?
    trap - EXIT
    stop_sampler
    docker stop --time 5 "$NAME" "$NAME-mock" >/dev/null 2>&1 || true
    docker rm "$NAME" "$NAME-mock" >/dev/null 2>&1 || true
    for file in "$WORK/www/results.json" "$WORK/settings.yml" "$WORK/nginx.conf" \
        "$WORK/memory" "$WORK/oha.json"; do
        if [[ -f "$file" ]]; then rm -- "$file"; fi
    done
    if [[ -d "$WORK/www" ]]; then rmdir "$WORK/www"; fi
    rmdir "$WORK"
    exit "$status"
}
trap cleanup EXIT
chmod 755 "$WORK"

# ten results, like a page of a web engine
mkdir -p "$WORK/www"
{
    printf '{"results":['
    for i in 1 2 3 4 5 6 7 8 9 10; do
        [[ $i -gt 1 ]] && printf ','
        printf '{"url":"https://example%d.org/page/%d","title":"Result %d about the query","content":"The content of result %d, a sentence or two long like the snippet of a real engine."}' "$i" "$i" "$i" "$i"
    done
    printf ']}'
} > "$WORK/www/results.json"

engine() { # name
    cat <<EOF
  - name: $1
    engine: json_engine
    shortcut: $1
    categories: [general]
    # the mock speaks plain http (an engine is https only by default)
    enable_http: true
    search_url: http://127.0.0.1:$MOCK_PORT/results.json?engine=$1&q={query}&p={pageno}
    results_query: results
    url_query: url
    title_query: title
    content_query: content
EOF
}
{
    cat <<EOF
use_default_settings:
  engines:
    keep_only: []
server:
  limiter: false
search:
  formats: [html, json]
  # the result page asks the autocompleter for related searches: no live site
  autocomplete: ""
outgoing:
  request_timeout: 3.0
engines:
  - name: demo
    engine: demo_results
    categories: [general]
EOF
    engine mock-a
    engine mock-b
    engine mock-c
} > "$WORK/settings.yml"
chmod -R a+rX "$WORK"

cat > "$WORK/nginx.conf" <<EOF
worker_processes 1;
pid /tmp/nginx.pid;
events { worker_connections 4096; }
http {
    access_log off;
    keepalive_requests 1000000;
    server { listen 127.0.0.1:$MOCK_PORT backlog=4096; root /www; default_type application/json; }
}
EOF
docker run -d --rm --name "$NAME-mock" --network host -v "$WORK/www:/www:ro" \
    -v "$WORK/nginx.conf:/etc/nginx/nginx.conf:ro" "$MOCK" >/dev/null

secret="loadtest-$RANDOM$RANDOM"
if [[ -n "${SXN_IMAGE:-}" ]]; then
    docker run -d --rm --name "$NAME" --network host -v "$WORK:$WORK:ro" \
        -e SEARXNG_SECRET="$secret" -e SEARXNG_SETTINGS_PATH="$WORK/settings.yml" \
        -e SEARXNG_PORT="$PORT" -e SEARXNG_BIND_ADDRESS=127.0.0.1 "$SXN_IMAGE" >/dev/null
else
    target=/target
    [[ -f "$ROOT/.git" ]] && target="/target/wt/$(basename "$ROOT")"
    docker run -d --rm --name "$NAME" --network host -v "$VOLUME:/target:ro" -v "$WORK:$WORK:ro" \
        -e SEARXNG_SECRET="$secret" busybox:musl \
        "$target/release/searxng-rs" -s "$WORK/settings.yml" --port "$PORT" --bind-address 127.0.0.1 >/dev/null
fi

base="http://127.0.0.1:$PORT"
for _ in $(seq 50); do
    curl -sf "$base/healthz" >/dev/null 2>&1 && curl -sf "http://127.0.0.1:$MOCK_PORT/results.json" >/dev/null 2>&1 && break
    sleep 0.2
done
# every mock engine must answer, or the numbers would measure errors
check="$(curl -sf "$base/search?q=warmup&format=json")"
answered="$(jq -r '[.results[].engines[]] | unique | join(",")' <<<"$check")"
unresponsive="$(jq -c '.unresponsive_engines' <<<"$check")"
if [[ "$answered" != "demo,mock-a,mock-b,mock-c" || "$unresponsive" != "[]" ]]; then
    echo "the mock engines did not answer: engines=$answered unresponsive=$unresponsive" >&2
    exit 1
fi

memory() { docker stats --no-stream --format '{{.MemUsage}}' "$NAME" | cut -d/ -f1 | tr -d ' '; }
echo "instance: $(docker inspect -f '{{.Config.Image}}' "$NAME"), idle memory $(memory)"
echo "cpu: $(nproc) x $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | xargs), load average $(cut -d" " -f1-3 /proc/loadavg)"
printf '%-6s %4s %9s %8s %8s %8s %8s %10s %s\n' format conc "req/s" "p50 ms" "p95 ms" "p99 ms" "non-200" "errors" "peak memory"

for format in json html; do
    suffix=""
    [[ $format == json ]] && suffix="&format=json"
    for c in $CONCURRENCY; do
        # the peak memory of the run, sampled every second
        (while true; do memory; sleep 1; done) > "$WORK/memory" 2>/dev/null &
        SAMPLER=$!
        # Finish requests already issued at the end of the measurement window.
        docker run --rm --network host "$OHA" --no-tui --output-format json -z "$DURATION" -w -c "$c" \
            --rand-regex-url "$base/search\\?q=load[a-z]{10}$suffix" > "$WORK/oha.json"
        stop_sampler
        peak="$(sort -h "$WORK/memory" | tail -1)"
        jq -r --arg f "$format" --arg c "$c" --arg peak "$peak" '
            ([(.statusCodeDistribution // {}) | to_entries[] | select(.key != "200") | .value] | add // 0) as $bad
            | (if has("errorDistribution") then ([.errorDistribution[]] | add // 0) else "n/a" end) as $errors
            | [$f, $c, (.summary.requestsPerSec | floor),
               (.latencyPercentiles.p50 * 1000 | . * 10 | round / 10),
               (.latencyPercentiles.p95 * 1000 | . * 10 | round / 10),
               (.latencyPercentiles.p99 * 1000 | . * 10 | round / 10),
               $bad, $errors, $peak] | @tsv' "$WORK/oha.json" |
            awk -F'\t' '{ printf "%-6s %4s %9s %8s %8s %8s %8s %10s %s\n", $1, $2, $3, $4, $5, $6, $7, $8, $9 }'
        jq -r '(.errorDistribution // {}) | to_entries[] | "  \(.key): \(.value)"' "$WORK/oha.json" >&2
    done
done
echo "memory after the runs: $(memory)"
