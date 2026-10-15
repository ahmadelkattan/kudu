#!/bin/bash
# Builds and signs the app bundle, puts it in ~/Applications, and installs its daemon as a login
# item (`kudu install`). Run it again after every rebuild.
#
# The first run (and the first run after a rebuild) may ask you once, in a dialog, to let this
# build read the key in your login Keychain: choose "Always Allow". The daemon itself never
# shows a dialog.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/brand.sh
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

Next: grant Accessibility to $BRAND_DISPLAY_NAME (System Preferences → Security & Privacy →
Privacy → Accessibility → click the lock → tick "$BRAND_DISPLAY_NAME", or + and add
~/Applications/$BRAND_APP_BUNDLE). Then \`$BRAND_BIN status\` shows it granted within 30
seconds. To use \`$BRAND_BIN\` from a terminal:

    alias $BRAND_BIN='"\$HOME/Applications/$BRAND_APP_BUNDLE/Contents/MacOS/$BRAND_BIN"'
MSG
