#!/bin/bash
# The browser extension's end-to-end tests (I4) on this Mac: Chrome for Testing, headless, in a
# temporary profile with the extension loaded unpacked, its native host the binary built here,
# and a test daemon on a scratch store. Never the user's Chrome, profile or daemon, and never
# the focus (headless), so it may run while someone uses the Mac.
#
#     scripts/e2e-browser-macos.sh                  # the extension's own tests, then e2e 1-6
#     scripts/e2e-browser-macos.sh e2e_browser_2    # those matching
#     scripts/e2e-browser-macos.sh --budget [MIN]   # the budget: MIN minutes (30) with the
#                                                   # extension, then MIN without (the control)
#
# Downloads Chrome for Testing into target/cft/ the first time: the newest build for this
# macOS (150 is the last for macOS 12; 151 and later need macOS 13).
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/brand.sh

MAJOR=$(sw_vers -productVersion | cut -d. -f1)
ARCH=$([ "$(uname -m)" = arm64 ] && echo mac-arm64 || echo mac-x64)
if [ "$MAJOR" -le 12 ]; then MILESTONE=150; else MILESTONE=""; fi
if [ -z "$(ls -d target/cft/*/chrome-"$ARCH" 2>/dev/null)" ]; then
    INDEX=https://googlechromelabs.github.io/chrome-for-testing
    if [ -n "$MILESTONE" ]; then
        URL=$(curl -sSf "$INDEX/latest-versions-per-milestone-with-downloads.json" |
            /usr/bin/python3 -c "import json,sys; d=json.load(sys.stdin)['milestones']['$MILESTONE']; print([x['url'] for x in d['downloads']['chrome'] if x['platform']=='$ARCH'][0])")
    else
        URL=$(curl -sSf "$INDEX/last-known-good-versions-with-downloads.json" |
            /usr/bin/python3 -c "import json,sys; d=json.load(sys.stdin)['channels']['Stable']; print([x['url'] for x in d['downloads']['chrome'] if x['platform']=='$ARCH'][0])")
    fi
    VERSION=$(echo "$URL" | sed 's|.*/chrome-for-testing-public/\([^/]*\)/.*|\1|')
    echo "downloading Chrome for Testing $VERSION into target/cft/"
    mkdir -p "target/cft/$VERSION"
    curl -sSfL -o "target/cft/$VERSION/chrome.zip" "$URL"
    (cd "target/cft/$VERSION" && unzip -q chrome.zip && rm chrome.zip)
fi

if [ "${1:-}" = --budget ]; then
    MINUTES="${2:-30}"
    cargo build --release -q -p kudu-cli -p kudu-budget
    brand_load target/release/kudu
    brand_export E2E_BIN "$PWD/target/release/$BRAND_BIN"
    OUT="target/budget-browser-$(date +%Y%m%d-%H%M)"
    brand_export E2E_BUDGET_OUT "$PWD/$OUT"
    brand_export E2E_BUDGET_MINUTES "$MINUTES"
    for WITH in 1 0; do
        brand_export E2E_BUDGET_EXTENSION "$WITH"
        cargo test --release -q -p kudu-e2e --test browser -- --ignored --exact browser_budget --nocapture
    done
    echo "results in $OUT"
    exit 0
fi

cargo build -q -p kudu-cli
brand_load target/debug/kudu
brand_export E2E_BIN "$PWD/target/debug/$BRAND_BIN"
if command -v node >/dev/null; then
    node --test extension/test/*.test.mjs
else
    echo "SKIPPED: the extension's own tests need Node.js"
fi
cargo test -q -p kudu-e2e --test browser -- --ignored --test-threads=1 --nocapture "${1:-e2e_browser_}"
