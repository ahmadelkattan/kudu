#!/bin/bash
# Builds `solo` (release) and wraps it in a minimal app bundle, Solo Dev.app: bundle id
# app.solo.dev, LSUIElement (no Dock icon), signed with the self-signed identity "solo dev" so
# the Accessibility grant survives rebuilds. Without that identity it signs ad hoc and says so.
#
#     scripts/bundle-macos.sh [OUT_DIR]      # default: target/bundle
#
# SOLO_SIGN=identity|adhoc|auto (default auto). Signing with the identity makes codesign use its
# private key, and macOS asks in a dialog unless codesign is already allowed to use it (see the
# README). A dialog with nobody at the Mac would wait forever, so `auto` uses the identity only
# when run from a terminal, and signs ad hoc otherwise (scripts, tests, unattended sessions).
#
# Prints the bundle's path on the last line.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-target/bundle}"
IDENTITY="${SOLO_SIGN_IDENTITY:-solo dev}"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

cargo build --release --locked -p solo-cli >&2
APP="$OUT/Solo Dev.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/solo "$APP/Contents/MacOS/solo"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>app.solo.dev</string>
    <key>CFBundleName</key>
    <string>Solo Dev</string>
    <key>CFBundleDisplayName</key>
    <string>Solo Dev</string>
    <key>CFBundleExecutable</key>
    <string>solo</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHumanReadableCopyright</key>
    <string>solo (codename), development build</string>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >&2

MODE="${SOLO_SIGN:-auto}"
if [ "$MODE" = auto ]; then
    if [ -t 0 ] && [ -t 2 ]; then MODE=identity; else MODE=adhoc; fi
fi
if [ "$MODE" = identity ] && security find-identity -p codesigning 2>/dev/null | grep -q "\"$IDENTITY\""; then
    codesign --force --sign "$IDENTITY" --identifier app.solo.dev "$APP" >&2
    echo "signed with \"$IDENTITY\": the Accessibility grant survives rebuilds" >&2
else
    codesign --force --sign - --identifier app.solo.dev "$APP" >&2
    if [ "$MODE" = adhoc ]; then
        echo "signed ad hoc (SOLO_SIGN=adhoc, or not run from a terminal)." >&2
    else
        echo "WARNING: no \"$IDENTITY\" signing identity; signed ad hoc." >&2
    fi
    echo "         An ad-hoc build needs Accessibility granted again after every rebuild." >&2
fi
codesign --verify --strict "$APP" >&2
codesign -d -r- "$APP" 2>&1 | sed -n 's/^designated => /designated requirement: /p' >&2
echo "$APP"
