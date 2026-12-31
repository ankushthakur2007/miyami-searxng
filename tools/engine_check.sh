#!/usr/bin/env bash
# Query every engine of the running instance and report the result counts.
#
#   ./tools/engine_check.sh [base_url] [query]
set -uo pipefail

BASE="${1:-http://127.0.0.1:8081}"
QUERY="${2:-rust programming}"

ENCODED_QUERY=$(python3 -c 'import urllib.parse,sys;print(urllib.parse.quote(sys.argv[1]))' "$QUERY")

printf '%-22s %8s  %s\n' "ENGINE" "RESULTS" "ERROR"
printf '%-22s %8s  %s\n' "----------------------" "--------" "--------------------------------"

curl -s "$BASE/config" | python3 -c "
import json,sys
config = json.load(sys.stdin)
for engine in config['engines']:
    print(engine['name'])
" | while IFS= read -r engine; do
    [ -z "$engine" ] && continue
    encoded=$(python3 -c 'import urllib.parse,sys;print(urllib.parse.quote(sys.argv[1]))' "$engine")
    curl -s --max-time 40 "$BASE/search?q=$ENCODED_QUERY&engines=$encoded&format=json" |
    python3 -c "
import json,sys
engine = sys.argv[1]
try:
    data = json.load(sys.stdin)
except Exception:
    print('%-22s %8s  %s' % (engine, 'ERR', 'invalid json'))
    sys.exit(0)
count = len(data.get('results', []))
errors = [e[1] for e in data.get('unresponsive_engines', [])]
print('%-22s %8d  %s' % (engine, count, ', '.join(errors) if errors else '-'))
" "$engine"
done
