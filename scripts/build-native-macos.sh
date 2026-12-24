#!/usr/bin/env bash
# Builds the native Rust + CPUI macOS .app bundle and .dmg disk image.
#
# Optional environment for Developer ID signing & notarization:
#   APPLE_SIGNING_IDENTITY  "Developer ID Application: ... (TEAMID)"
#   APPLE_API_KEY           App Store Connect key id
#   APPLE_API_ISSUER        App Store Connect issuer uuid
#   APPLE_API_KEY_PATH      path to AuthKey_<id>.p8
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MANIFEST="$ROOT/native/Cargo.toml"
VERSION="$(awk -F'"' '/^version =/{print $2; exit}' "$MANIFEST")"
ARCH="$(uname -m)"

cargo build --release --locked --manifest-path "$MANIFEST"

BIN="$ROOT/native/target/release/sniply"
ICON="$ROOT/native/assets/icon.icns"
BUNDLE_DIR="$ROOT/native/target/release/bundle"
APP="$BUNDLE_DIR/macos/Sniply.app"
DMG_DIR="$BUNDLE_DIR/dmg"
OUT="$DMG_DIR/Sniply_${VERSION}_${ARCH}.dmg"

[[ -x "$BIN" ]] || { echo "missing release binary at $BIN" >&2; exit 1; }
[[ -f "$ICON" ]] || { echo "missing icon at $ICON" >&2; exit 1; }

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN" "$APP/Contents/MacOS/sniply"
chmod +x "$APP/Contents/MacOS/sniply"
cp "$ICON" "$APP/Contents/Resources/icon.icns"
printf 'APPL????' > "$APP/Contents/PkgInfo"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh_CN</string>
  <key>CFBundleDisplayName</key>
  <string>Sniply</string>
  <key>CFBundleExecutable</key>
  <string>sniply</string>
  <key>CFBundleIconFile</key>
  <string>icon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>app.sniply.desktop</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Sniply</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>10.15</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSScreenCaptureUsageDescription</key>
  <string>Sniply needs Screen Recording access to capture the display under your cursor.</string>
</dict>
</plist>
EOF

SIGN_MODE="adhoc"
IDENTITY="${APPLE_SIGNING_IDENTITY:-}"
if [[ -z "$IDENTITY" ]]; then
  IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -n 1 || true)"
fi

if [[ -n "$IDENTITY" ]]; then
  if codesign --force --deep --options runtime --timestamp --sign "$IDENTITY" "$APP" 2>/dev/null; then
    SIGN_MODE="developer_id:$IDENTITY"
  else
    codesign --force --deep --sign - "$APP"
    SIGN_MODE="adhoc_fallback"
  fi
else
  codesign --force --deep --sign - "$APP"
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$DMG_DIR"
rm -f "$OUT"
hdiutil create -volname "Sniply" -srcfolder "$STAGE" -ov -format UDZO "$OUT" -quiet

if [[ "$SIGN_MODE" == developer_id:* ]]; then
  codesign --force --sign "$IDENTITY" --timestamp "$OUT"
fi

NOTARIZED="skipped"
if [[ "$SIGN_MODE" == developer_id:* && -n "${APPLE_API_KEY:-}" && -n "${APPLE_API_ISSUER:-}" && -n "${APPLE_API_KEY_PATH:-}" ]]; then
  xcrun notarytool submit "$OUT" --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" \
    --issuer "$APPLE_API_ISSUER" --wait
  xcrun stapler staple "$OUT"
  spctl -a -t open --context context:primary-signature -vv "$OUT"
  NOTARIZED="yes"
fi

echo "APP=$APP"
echo "DMG=$OUT"
echo "SIGN_MODE=$SIGN_MODE"
echo "NOTARIZED=$NOTARIZED"
shasum -a 256 "$OUT"
ls -lh "$APP/Contents/MacOS/sniply" "$OUT"
