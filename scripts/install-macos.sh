#!/bin/bash
# Builds and signs Solo Dev.app, puts it in ~/Applications, and installs its daemon as a login
# item (`solo install`). Run it again after every rebuild.
#
# The first run (and the first run after a rebuild) may ask you once, in a dialog, to let this
# build read solo's key in your login Keychain: choose "Always Allow". The daemon itself never
# shows a dialog.
set -euo pipefail
cd "$(dirname "$0")/.."
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
APP=$(scripts/bundle-macos.sh "$STAGE" | tail -1)
mkdir -p "$HOME/Applications"
DEST="$HOME/Applications/Solo Dev.app"
rm -rf "$DEST"
mv "$APP" "$DEST"
echo "installed $DEST"
"$DEST/Contents/MacOS/solo" install "$@"
cat <<MSG

Next: grant Accessibility to Solo Dev (System Preferences → Security & Privacy → Privacy →
Accessibility → click the lock → tick "Solo Dev", or + and add ~/Applications/Solo Dev.app).
Then \`solo status\` shows it granted within 30 seconds. To use \`solo\` from a terminal:

    alias solo="\$HOME/Applications/Solo Dev.app/Contents/MacOS/solo"
MSG
