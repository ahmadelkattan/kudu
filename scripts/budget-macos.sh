#!/bin/bash
# The daemon's budget under a realistic workload, measured from outside (kudu-budget --pid):
# CPU (average and p95, % of one core), memory, wakeups per second and SQLite page writes.
#
#     scripts/budget-macos.sh [MINUTES (60)] [IDLE_MINUTES (15)]
#
# Measures the daemon of the login item installed by scripts/install-macos.sh, or
# KUDU_BUDGET_PID with KUDU_BUDGET_SOCKET. Writes OUT (default target/budget-<time>/):
# daemon.json and daemon.txt from kudu-budget, workload.log, and the day's status and metrics.
#
# Workload: an app switch every 4–8 s (about 6 s) across six apps (TextEdit, Finder, Preview,
# Notes, Safari, and a separate Chrome instance on a local page, closed afterwards) for
# MINUTES − IDLE_MINUTES, then no switching for IDLE_MINUTES: with nobody at the Mac, idle
# must start 5 minutes after the last input. Switching pauses while someone is using the Mac
# (input in the last 3 minutes), so it never takes the focus from someone reading. Activation goes through
# AppKit in-process (JXA), not Apple Events, so no Automation permission is needed. Typing into
# TextEdit needs Accessibility or Automation for this terminal; without them the workload has
# no typing (the report says which).
set -uo pipefail
cd "$(dirname "$0")/.."
source scripts/brand.sh
MINUTES="${1:-60}"
IDLE_MINUTES="${2:-15}"

cargo build --release -q -p kudu-cli -p kudu-budget || exit 1
brand_load target/release/kudu || exit 1
LABEL=$(brand_env BUDGET_LABEL "$BRAND_LAUNCHD_LABEL")
OUT=$(brand_env BUDGET_OUT "target/budget-$(date +%Y%m%d-%H%M)")
mkdir -p "$OUT"
LOG="$OUT/workload.log"
say() { echo "$(date +%T) $*" | tee -a "$LOG"; }

PID=$(brand_env BUDGET_PID)
[ -z "$PID" ] && PID=$(launchctl print "gui/$(id -u)/$LABEL" 2>/dev/null | awk '$1 == "pid" {print $3; exit}')
SOCK=$(brand_env BUDGET_SOCKET "$BRAND_SOCKET")
if [ -z "$PID" ]; then
    echo "no daemon: install it (scripts/install-macos.sh) or set ${BRAND_ENV_PREFIX}BUDGET_PID" >&2
    exit 2
fi

hid_idle() { ioreg -c IOHIDSystem | awk '/HIDIdleTime/ {print int($NF/1000000000); exit}'; }
activate() {
    osascript -l JavaScript -e "ObjC.import('AppKit'); var a = \$.NSRunningApplication.runningApplicationsWithBundleIdentifier('$1'); if (a.count > 0) { a.objectAtIndex(0).activateWithOptions(2) }" >/dev/null 2>&1
}
activate_pid() {
    osascript -l JavaScript -e "ObjC.import('AppKit'); var a = \$.NSRunningApplication.runningApplicationWithProcessIdentifier($1); if (a) { a.activateWithOptions(2) }" >/dev/null 2>&1
}
front_app() { lsappinfo info -only bundleid "$(lsappinfo front)" | sed 's/.*="\(.*\)"/\1/'; }

# The page the browser stays on, in its own Chrome instance (the user's Chrome is untouched).
SCRATCH=$(mktemp -d "/tmp/${BRAND_BIN}-budget-chrome.XXXX")
cat > "$SCRATCH/page.html" <<'HTML'
<!doctype html><title>budget page</title><h1>A page left open</h1>
HTML
START_FRONT=$(front_app)
CHROME_PID=""
if [ -d "/Applications/Google Chrome.app" ]; then
    open -g -n -a "Google Chrome" --args --user-data-dir="$SCRATCH/profile" --no-first-run \
        --no-default-browser-check --disable-sync "file://$SCRATCH/page.html"
    sleep 6
    CHROME_PID=$(pgrep -f "MacOS/Google Chrome --user-data-dir=$SCRATCH/profile" | head -1)
    # Chrome brings its new window forward even with `open -g`: give the focus back at once.
    activate "$START_FRONT"
fi
cleanup() {
    [ -n "$CHROME_PID" ] && kill "$CHROME_PID" 2>/dev/null
    sleep 2
    rm -rf "$SCRATCH"
    [ -n "${START_FRONT:-}" ] && activate "$START_FRONT"
}
trap cleanup EXIT

say "daemon pid $PID, socket $SOCK; $MINUTES min, the last $IDLE_MINUTES without switching"
say "test Chrome pid ${CHROME_PID:-none}; HID idle $(hid_idle) s; frontmost $START_FRONT"
target/release/kudu-budget --pid "$PID" --duration $((MINUTES * 60)) --socket "$SOCK" \
    --label "$MINUTES-minute workload, last $IDLE_MINUTES minutes without switching" \
    --json "$OUT/daemon.json" >"$OUT/daemon.txt" 2>&1 &
BUDGET=$!

APPS=(com.apple.TextEdit com.apple.finder com.apple.Preview com.apple.Notes com.apple.Safari chrome)
switches=0
paused=0
end=$((SECONDS + (MINUTES - IDLE_MINUTES) * 60))
i=0
while [ $SECONDS -lt $end ]; do
    if [ "$(hid_idle)" -lt 180 ]; then
        paused=$((paused + 10))
        sleep 10
        continue
    fi
    app=${APPS[$((i % ${#APPS[@]}))]}
    i=$((i + 1))
    if [ "$app" = chrome ]; then
        [ -n "$CHROME_PID" ] && activate_pid "$CHROME_PID" || continue
    else
        activate "$app"
    fi
    switches=$((switches + 1))
    sleep $((4 + RANDOM % 5))
done
activate "$START_FRONT"
say "switching done: $switches switches, paused $paused s for someone at the Mac; now $IDLE_MINUTES min without switching"
say "HID idle at the start of the quiet phase: $(hid_idle) s"
wait $BUDGET
status=$?
say "kudu-budget exit $status"
cat "$OUT/daemon.txt" | tee -a "$LOG"
exit $status
