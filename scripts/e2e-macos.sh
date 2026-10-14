#!/bin/bash
# The planted end-to-end tests on a real Mac. They open apps, switch between them, post
# test-only lock notifications, and run a daemon under launchd with a test label; they leave
# every app as they found it and delete their scratch stores. Nothing here can show a
# permission dialog: Accessibility and Automation are checked without prompting, and a test
# that needs a missing one prints SKIPPED with the reason.
#
#     scripts/e2e-macos.sh            # everything
#     scripts/e2e-macos.sh e2e_4      # one test, by name
#
# For the full run, grant the app you run this from (Terminal, iTerm…): Accessibility, and
# Automation of TextEdit and Preview (README, "End-to-end tests").
set -uo pipefail
cd "$(dirname "$0")/.."
source scripts/brand.sh
FILTER="${1:-}"

echo "== permissions (checked without prompting)"
python3 - <<'PY'
import ctypes
ax = ctypes.cdll.LoadLibrary('/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices')
ax.AXIsProcessTrusted.restype = ctypes.c_bool
print("  Accessibility for this terminal:", "granted" if ax.AXIsProcessTrusted() else "NOT granted")
cs = ctypes.cdll.LoadLibrary('/System/Library/Frameworks/CoreServices.framework/CoreServices')
class AEDesc(ctypes.Structure):
    _fields_ = [("t", ctypes.c_uint32), ("h", ctypes.c_void_p)]
f = lambda s: int.from_bytes(s.encode(), 'big')
cs.AECreateDesc.argtypes = [ctypes.c_uint32, ctypes.c_void_p, ctypes.c_long, ctypes.POINTER(AEDesc)]
cs.AEDeterminePermissionToAutomateTarget.argtypes = [ctypes.POINTER(AEDesc), ctypes.c_uint32, ctypes.c_uint32, ctypes.c_bool]
cs.AEDeterminePermissionToAutomateTarget.restype = ctypes.c_int32
names = {0: "granted", -1743: "DENIED", -1744: "not yet asked", -600: "app not running"}
for b in ["com.apple.TextEdit", "com.apple.Preview"]:
    d = AEDesc(); bb = b.encode()
    cs.AECreateDesc(f('bund'), bb, len(bb), ctypes.byref(d))
    r = cs.AEDeterminePermissionToAutomateTarget(ctypes.byref(d), f('****'), f('****'), False)
    print(f"  Automation of {b}: {names.get(r, r)}")
PY

echo "== build"
cargo build -q -p kudu-cli || exit 1
brand_load target/debug/kudu || exit 1

# These tests take the focus and switch apps: never while someone is using the Mac.
idle=$(ioreg -c IOHIDSystem | awk '/HIDIdleTime/ {print int($NF/1000000000); exit}')
if [ "$(brand_env E2E_FORCE)" != 1 ] && [ "${idle:-0}" -lt 60 ]; then
    echo "someone used the keyboard or mouse ${idle} s ago; these tests switch apps and take the"
    echo "focus. Run them when the Mac is free (or set ${BRAND_ENV_PREFIX}E2E_FORCE=1)."
    exit 2
fi

BUNDLE_DIR=$(mktemp -d "/tmp/${BRAND_BIN}-e2e-bundle.XXXX")
e2e_cleanup() {
    rm -rf "$BUNDLE_DIR"
    launchctl bootout "gui/$(id -u)/$BRAND_LAUNCHD_LABEL.e2e" 2>/dev/null
    rm -f "$HOME/Library/LaunchAgents/$BRAND_LAUNCHD_LABEL.e2e.plist"
}
trap e2e_cleanup EXIT
env "${BRAND_ENV_PREFIX}SIGN=adhoc" scripts/bundle-macos.sh "$BUNDLE_DIR" </dev/null >"$BUNDLE_DIR/bundle.log" 2>&1 || { cat "$BUNDLE_DIR/bundle.log"; exit 1; }
brand_export E2E_BUNDLE "$BUNDLE_DIR/$BRAND_APP_BUNDLE"
brand_export E2E_BIN "$PWD/target/debug/$BRAND_BIN"

status=0
if [ -z "$FILTER" ] || [[ "appkit_live" == *"$FILTER"* ]]; then
    echo "== in-process AppKit test (real windows, real AX on its own process)"
    cargo test -q -p kudu-capture-macos --test appkit_live -- --ignored || status=1
fi
echo "== end-to-end tests"
cargo test -q -p kudu-e2e --test macos -- --ignored --test-threads=1 --nocapture $FILTER 2>&1 | tee "$BUNDLE_DIR/e2e.log"
[ "${PIPESTATUS[0]}" -eq 0 ] || status=1
echo "== skipped (permission missing):"
grep -o 'SKIPPED: .*' "$BUNDLE_DIR/e2e.log" || echo "  none"
exit $status
