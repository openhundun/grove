#!/usr/bin/env bash
# Builds Grove.app from a compiled grove binary: Info.plist, the icon, and an ad-hoc signature.
# Usage: bash script/bundle.sh [release|debug]
set -euo pipefail

readonly REPOSITORY_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly PROFILE="${1:-release}"
readonly APP="${REPOSITORY_DIR}/target/bundle/Grove.app"
readonly BINARY="${REPOSITORY_DIR}/target/${PROFILE}/grove"
readonly ICON_SOURCE="${REPOSITORY_DIR}/source/grove/assets/app-icon.png"
readonly VERSION="${GROVE_VERSION:-0.1.0}"

if [[ ! -x "$BINARY" ]]; then
    echo "error: missing target/${PROFILE}/grove; build it with cargo build --profile ${PROFILE} --package grove" >&2
    exit 1
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/grove"

# An .icns carries every size the Dock, Finder and Quick Look ask for.
readonly ICONSET="$(mktemp -d)/Grove.iconset"
mkdir -p "$ICONSET"
for size in 16 32 64 128 256 512; do
    sips -z "$size" "$size" "$ICON_SOURCE" --out "${ICONSET}/icon_${size}x${size}.png" >/dev/null
    sips -z "$((size * 2))" "$((size * 2))" "$ICON_SOURCE" --out "${ICONSET}/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Grove.icns"
rm -rf "$(dirname "$ICONSET")"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleDisplayName</key><string>Grove</string>
    <key>CFBundleExecutable</key><string>grove</string>
    <key>CFBundleIconFile</key><string>Grove</string>
    <key>CFBundleIdentifier</key><string>com.openhundun.grove</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>Grove</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${VERSION}</string>
    <key>CFBundleVersion</key><string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

# An ad-hoc signature is enough to launch a locally built app; distribution signing is separate.
codesign --force --sign - "$APP" >/dev/null 2>&1 || true
echo "$APP"
