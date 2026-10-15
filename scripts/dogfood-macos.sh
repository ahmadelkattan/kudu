#!/bin/bash
# The nightly dogfood note: appends one dated section to docs/dogfood.md with the daemon's
# status, the day's metrics, the last 40 lines of its timeline, the data folder's disk use and,
# with --budget, a 10-minute budget run against the running daemon.
#
#     scripts/dogfood-macos.sh                 # the last day with activity
#     scripts/dogfood-macos.sh 2026-10-14      # that day
#     scripts/dogfood-macos.sh --budget        # also the 10-minute budget run
#     scripts/dogfood-macos.sh --out FILE      # append to FILE instead
#
# The day defaults to the last day with activity, and a day counts as over at 05:00 the next
# morning (`kudu metrics --day last`), so running this after midnight still reports the evening
# just worked. It only talks to the running daemon (over its socket): it never opens the store
# itself, so it never reads the Keychain. The installed app's binary answers, so the CLI always
# matches the daemon. `KUDU_DB` and the dev key file pass through, for a test daemon.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/brand.sh

DAY=last
BUDGET=0
OUT=docs/dogfood.md
while [ $# -gt 0 ]; do
    case "$1" in
        --budget) BUDGET=1 ;;
        --out) OUT="${2:?--out needs a file}"; shift ;;
        -h|--help) sed -n '2,16p' "$0"; exit 0 ;;
        -*) echo "unknown option $1" >&2; exit 2 ;;
        *) DAY="$1" ;;
    esac
    shift
done

if [ ! -x target/release/kudu ]; then
    cargo build --release --locked -p kudu-cli
fi
brand_load target/release/kudu
K=$(brand_env DOGFOOD_BIN "$BRAND_APP/Contents/MacOS/$BRAND_BIN")
if [ ! -x "$K" ]; then
    echo "$BRAND_DISPLAY_NAME is not installed in ~/Applications: run scripts/install-macos.sh" >&2
    exit 1
fi

# The daemon's status as JSON says whether it runs; without one the CLI would open the store
# itself, which reads the Keychain (and may ask).
STATUS_JSON=$("$K" status --json)
json_field() { # the first string or number value of a top-level JSON field
    printf '%s\n' "$STATUS_JSON" | sed -n "s/^  \"$1\": \"\{0,1\}\([^\",]*\)\"\{0,1\},\{0,1\}$/\1/p" | head -1
}
PID=$(json_field pid)
if [ -z "$PID" ]; then
    echo "the daemon isn't running for this store: \`$BRAND_BIN install\` starts it" >&2
    exit 1
fi
DB=$(json_field db)
# Older daemons don't report their socket; it is always beside the store.
SOCKET=$(json_field socket)
SOCKET="${SOCKET:-$(dirname "$DB")/$BRAND_SOCKET_FILE}"

METRICS=$("$K" metrics --day "$DAY")
# The first line names the day: "range: 2026-10-14 to 2026-10-14 (local)".
DATE=$(printf '%s\n' "$METRICS" | sed -n '1s/^range: \([0-9-]*\) to .*/\1/p')
if [ -z "$DATE" ]; then
    echo "could not read the day from: $(printf '%s\n' "$METRICS" | head -1)" >&2
    exit 1
fi
TIMELINE=$("$K" timeline --day "$DATE" | tail -40)
STATUS=$("$K" status)
DISK=$(cd "$(dirname "$DB")" && du -sh . && ls -lh)

BUDGET_OUT=
if [ "$BUDGET" = 1 ]; then
    if [ ! -x target/release/kudu-budget ]; then
        cargo build --release --locked -p kudu-budget
    fi
    SECS=$(brand_env DOGFOOD_BUDGET_S 600)
    echo "budget: sampling pid $PID for $SECS s..." >&2
    BUDGET_OUT=$(target/release/kudu-budget --pid "$PID" --duration "$SECS" \
        --socket "$SOCKET" --label "end of day, $((SECS / 60)) min" 2>&1) || true
fi

{
    printf '\n## %s (%s)\n\n' "$DATE" "$(date -j -f %F "$DATE" +%A)"
    printf 'Written by `scripts/dogfood-macos.sh` at %s.\n\n' "$(date '+%F %H:%M')"
    printf '### Status\n\n```\n%s\n```\n\n' "$STATUS"
    printf '### Metrics\n\n```\n%s\n```\n\n' "$METRICS"
    printf '### Timeline (last 40 lines)\n\n```\n%s\n```\n\n' "$TIMELINE"
    printf '### Disk\n\n```\n%s\n```\n' "$DISK"
    if [ "$BUDGET" = 1 ]; then
        printf '\n### Budget\n\n```\n%s\n```\n' "$BUDGET_OUT"
    fi
    printf '\n### Notes\n\n- \n'
} >> "$OUT"
echo "appended $DATE to $OUT" >&2
