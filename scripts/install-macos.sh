#!/bin/bash
# Builds and signs the app bundle, puts it in ~/Applications, and installs its daemon as a login
# item (`kudu install`). Run it again after every rebuild.
#
# The first run (and the first run after a rebuild) may ask you once, in a dialog, to let this
# build read the key in your login Keychain: choose "Always Allow" ("Allow" covers only the
# install, not the daemon; the install checks and asks again). The daemon itself never shows a
# dialog. A daemon already running is stopped first (it flushes), then the new one starts. The
# install ends by saying whether recording works and whether Accessibility is granted.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/brand.sh
# The model sidecar first (I5): seconds once built, about 8 minutes the very first time
# (llama.cpp). If it can't be built, Kudu still installs and classifies by rules only.
scripts/build-model-sidecar.sh >/dev/null || echo "the model sidecar didn't build: rules only" >&2
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
APP=$(scripts/bundle-macos.sh "$STAGE" | tail -1)
brand_load target/release/kudu
mkdir -p "$HOME/Applications"
DEST="${BRAND_APP:?}"
rm -rf "$DEST"
mv "$APP" "$DEST"
echo "installed $DEST"
"$DEST/Contents/MacOS/$BRAND_BIN" install "$@"
cat <<MSG

To use \`$BRAND_BIN\` from a terminal:

    alias $BRAND_BIN='"\$HOME/Applications/$BRAND_APP_BUNDLE/Contents/MacOS/$BRAND_BIN"'
MSG
