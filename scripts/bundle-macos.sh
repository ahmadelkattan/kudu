#!/bin/bash
# Builds the binary (release) and wraps it in a minimal app bundle named, identified and signed
# by the names in crates/brand (`kudu brand`): LSUIElement (no Dock icon), signed with the active
# build's identity (the dev build's is the self-signed dev certificate) so the Accessibility
# grant survives rebuilds. Without that identity it signs ad hoc and says so.
#
#     scripts/bundle-macos.sh [OUT_DIR]      # default: target/bundle
#
# KUDU_SIGN=identity|adhoc|auto (default auto). Signing with the identity makes codesign use its
# private key, and macOS asks in a dialog unless codesign is already allowed to use it (see the
# README). A dialog with nobody at the Mac would wait forever, so `auto` uses the identity only
# when run from a terminal, and signs ad hoc otherwise (scripts, tests, unattended sessions).
#
# The model sidecar (I5, scripts/build-model-sidecar.sh) goes beside the binary when it has been
# built; without it the bundle classifies by rules only. KUDU_BUNDLE_SIDECAR=no leaves it out.
#
# Prints the bundle's path on the last line.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/brand.sh
OUT="${1:-target/bundle}"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

cargo build --release --locked -p kudu-cli >&2
brand_load target/release/kudu
IDENTITY=$(brand_env SIGN_IDENTITY "$BRAND_SIGNING_IDENTITY")
APP="$OUT/$BRAND_APP_BUNDLE"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/kudu "$APP/Contents/MacOS/$BRAND_BIN"
SIDECAR="target/model/release/$BRAND_MODEL_BIN"
if [ "$(brand_env BUNDLE_SIDECAR yes)" = yes ] && [ -x "$SIDECAR" ]; then
    cp "$SIDECAR" "$APP/Contents/MacOS/$BRAND_MODEL_BIN"
    echo "bundled the model sidecar ($BRAND_MODEL_BIN)" >&2
else
    echo "no model sidecar bundled (scripts/build-model-sidecar.sh builds it): rules only" >&2
fi
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>$BRAND_BUNDLE_ID</string>
    <key>CFBundleName</key>
    <string>$BRAND_DISPLAY_NAME</string>
    <key>CFBundleDisplayName</key>
    <string>$BRAND_DISPLAY_NAME</string>
    <key>CFBundleExecutable</key>
    <string>$BRAND_BIN</string>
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
    <string>$BRAND_DISPLAY_NAME, development build</string>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >&2

MODE=$(brand_env SIGN auto)
if [ "$MODE" = auto ]; then
    if [ -t 0 ] && [ -t 2 ]; then MODE=identity; else MODE=adhoc; fi
fi
if [ "$MODE" = identity ] && security find-identity -p codesigning 2>/dev/null | grep -q "\"$IDENTITY\""; then
    if [ -e "$APP/Contents/MacOS/$BRAND_MODEL_BIN" ]; then
        codesign --force --sign "$IDENTITY" "$APP/Contents/MacOS/$BRAND_MODEL_BIN" >&2
    fi
    codesign --force --sign "$IDENTITY" --identifier "$BRAND_BUNDLE_ID" "$APP" >&2
    echo "signed with \"$IDENTITY\": the Accessibility grant survives rebuilds" >&2
else
    if [ -e "$APP/Contents/MacOS/$BRAND_MODEL_BIN" ]; then
        codesign --force --sign - "$APP/Contents/MacOS/$BRAND_MODEL_BIN" >&2
    fi
    codesign --force --sign - --identifier "$BRAND_BUNDLE_ID" "$APP" >&2
    if [ "$MODE" = adhoc ]; then
        echo "signed ad hoc (${BRAND_ENV_PREFIX}SIGN=adhoc, or not run from a terminal)." >&2
    else
        echo "WARNING: no \"$IDENTITY\" signing identity; signed ad hoc." >&2
    fi
    echo "         An ad-hoc build needs Accessibility granted again after every rebuild." >&2
fi
codesign --verify --strict "$APP" >&2
codesign -d -r- "$APP" 2>&1 | sed -n 's/^designated => /designated requirement: /p' >&2
echo "$APP"
